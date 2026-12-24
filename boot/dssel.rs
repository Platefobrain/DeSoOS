// DSSEL – DeSo OS start selector (UEFI), /EFI/BOOT/BOOTX64.EFI on a "DeSo boot" partition.
//
// It holds no kernel.  It reads /EFI/DESO/STATE from its own partition (common/bootstate.rs),
// decides which slot starts (the rules: `bootstate::decide` – a trial runs once, a trial that
// never confirmed is rejected, only a good slot is a fallback, no valid state = recovery),
// writes the new state first when the rules say so (and flushes it), then loads
// /EFI/DESO/A.EFI or B.EFI – each a DSB with its kernel (boot/dsb.rs) – and starts it with
// the load options "DESOAB1 slot=<A|B> gen=<n> part=<32 hex>": the slot, the state generation it
// saw or wrote and the unique GUID of its partition.  DSB passes them to the kernel in BootInfo;
// init's SYSCTL_BOOT_OK checks them (kernel/bootab.rs).  docs/ARCHITECTURE.md, "A/B start".

#![no_std]
#![no_main]

use core::time::Duration;
use uefi::boot::{self, MemoryType, OpenProtocolAttributes, OpenProtocolParams};
use uefi::prelude::*;
use uefi::println;
use uefi::proto::device_path::DevicePath;
use uefi::proto::device_path::DevicePathNodeEnum;
use uefi::proto::device_path::media::PartitionSignature;
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::media::file::{File, FileAttribute, FileMode, RegularFile};
use uefi::CStr16;

#[path = "../common/bootstate.rs"]
#[allow(dead_code)]
mod bootstate;

use bootstate::State;

/// The largest slot file read (a DSB with its kernel is about 14 MiB).
const SLOT_MAX: usize = 64 * 1024 * 1024;

fn path(slot: u8, buf: &mut [u16; 32]) -> &CStr16 {
    let s: &str = if slot == bootstate::SLOT_A { "\\EFI\\DESO\\A.EFI" } else { "\\EFI\\DESO\\B.EFI" };
    CStr16::from_str_with_buf(s, buf).unwrap()
}

/// The unique GUID of the partition this program was loaded from (GPT signature of the
/// HardDrive node of its device path); zeros when there is none.
fn own_partition() -> [u8; 16] {
    let image = boot::image_handle();
    let Ok(li) = boot::open_protocol_exclusive::<LoadedImage>(image) else { return [0; 16] };
    let Some(dev) = li.device() else { return [0; 16] };
    drop(li);
    // Opened only to read it, while nothing else runs.
    let params = OpenProtocolParams { handle: dev, agent: image, controller: None };
    let Ok(dp) = (unsafe { boot::open_protocol::<DevicePath>(params, OpenProtocolAttributes::GetProtocol) }) else { return [0; 16] };
    for node in dp.node_iter() {
        if let Ok(DevicePathNodeEnum::MediaHardDrive(hd)) = node.as_enum() {
            if let PartitionSignature::Guid(g) = hd.partition_signature() {
                return g.to_bytes();
            }
        }
    }
    [0; 16]
}

fn open_root() -> Option<uefi::proto::media::file::Directory> {
    let mut fs = boot::get_image_file_system(boot::image_handle()).ok()?;
    fs.open_volume().ok()
}

fn open_file(root: &mut uefi::proto::media::file::Directory, p: &CStr16, mode: FileMode) -> Option<RegularFile> {
    root.open(p, mode, FileAttribute::empty()).ok()?.into_regular_file()
}

/// The state file, whole; None when it is missing or short.
fn read_state(root: &mut uefi::proto::media::file::Directory) -> Option<[u8; bootstate::FILE]> {
    let mut buf = [0u16; 32];
    let mut f = open_file(root, CStr16::from_str_with_buf("\\EFI\\DESO\\STATE", &mut buf).ok()?, FileMode::Read)?;
    let mut b = [0u8; bootstate::FILE];
    let mut n = 0;
    while n < b.len() {
        match f.read(&mut b[n..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    (n == b.len()).then_some(b)
}

/// Writes copy `k` of the state in place and flushes it.
fn write_state(root: &mut uefi::proto::media::file::Directory, k: usize, s: &State) -> bool {
    let mut buf = [0u16; 32];
    let Ok(p) = CStr16::from_str_with_buf("\\EFI\\DESO\\STATE", &mut buf) else { return false };
    let Some(mut f) = open_file(root, p, FileMode::ReadWrite) else { return false };
    let mut b = [0u8; bootstate::COPY];
    s.encode(&mut b);
    f.set_position((k * bootstate::COPY) as u64).is_ok() && f.write(&b).is_ok() && f.flush().is_ok()
}

/// Loads slot `slot` and starts it with the load options; returns only when it could not be
/// loaded or its start returned.
fn start(root: &mut uefi::proto::media::file::Directory, slot: u8, generation: u64, part: &[u8; 16]) {
    let mut pb = [0u16; 32];
    let Some(mut f) = open_file(root, path(slot, &mut pb), FileMode::Read) else {
        println!("DSSEL: slot {}: no file", bootstate::slot_name(slot));
        return;
    };
    let size = match f.set_position(RegularFile::END_OF_FILE).and_then(|_| f.get_position()) {
        Ok(s) if s > 0 && s as usize <= SLOT_MAX => s as usize,
        _ => {
            println!("DSSEL: slot {}: bad size", bootstate::slot_name(slot));
            return;
        }
    };
    let Ok(mem) = boot::allocate_pool(MemoryType::LOADER_DATA, size) else {
        println!("DSSEL: slot {}: no memory", bootstate::slot_name(slot));
        return;
    };
    let data = unsafe { core::slice::from_raw_parts_mut(mem.as_ptr(), size) };
    let mut n = 0;
    if f.set_position(0).is_err() {
        return;
    }
    while n < size {
        match f.read(&mut data[n..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    if n != size {
        println!("DSSEL: slot {}: short read", bootstate::slot_name(slot));
        return;
    }
    let child = match boot::load_image(boot::image_handle(), boot::LoadImageSource::FromBuffer { buffer: data, file_path: None }) {
        Ok(h) => h,
        Err(e) => {
            println!("DSSEL: slot {}: not loadable ({:?})", bootstate::slot_name(slot), e.status());
            return;
        }
    };
    // "DESOAB1 slot=X gen=N part=<32 hex>" – kept alive for DSB (never freed).
    let mut opts = [0u8; 96];
    let mut w = Writer { b: &mut opts, n: 0 };
    let _ = core::fmt::write(&mut w, format_args!("DESOAB1 slot={} gen={} part=", bootstate::slot_name(slot), generation));
    for x in part {
        let _ = core::fmt::write(&mut w, format_args!("{:02x}", x));
    }
    let len = w.n;
    let Ok(keep) = boot::allocate_pool(MemoryType::LOADER_DATA, len) else { return };
    unsafe { core::ptr::copy_nonoverlapping(opts.as_ptr(), keep.as_ptr(), len) };
    if let Ok(mut li) = boot::open_protocol_exclusive::<LoadedImage>(child) {
        unsafe { li.set_load_options(keep.as_ptr(), len as u32) };
    }
    println!("DSSEL: starting slot {} (STATE generation {})", bootstate::slot_name(slot), generation);
    if let Err(e) = boot::start_image(child) {
        println!("DSSEL: slot {} returned ({:?})", bootstate::slot_name(slot), e.status());
    }
}

struct Writer<'a> {
    b: &'a mut [u8],
    n: usize,
}

impl core::fmt::Write for Writer<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let s = s.as_bytes();
        if self.n + s.len() > self.b.len() {
            return Err(core::fmt::Error);
        }
        self.b[self.n..self.n + s.len()].copy_from_slice(s);
        self.n += s.len();
        Ok(())
    }
}

/// No slot may start: say so and give the firmware back (its next boot option – e.g. the
/// rescue stick – may start instead).
fn recovery(why: &str) -> Status {
    println!("DSSEL: {}", why);
    println!("DSSEL: recovery - start DeSo OS from the stick and repair this disk (docs/GUIDE.md, \"When DeSo OS does not start\")");
    boot::stall(Duration::from_secs(10));
    Status::LOAD_ERROR
}

#[entry]
fn dssel() -> Status {
    uefi::helpers::init().unwrap();
    let part = own_partition();
    let Some(mut root) = open_root() else { return recovery("cannot open the boot partition") };
    let file = read_state(&mut root);
    let cur = file.as_ref().and_then(|f| bootstate::current(f));
    // Mutant (tests/update-test.sh --mutants): a started trial counts as never started, so a
    // trial that never confirms is tried again and again – no way back.
    #[cfg(boot_mutant = "noabfallback")]
    let cur = cur.map(|(k, mut s)| {
        s.started = false;
        (k, s)
    });
    let Some(d) = bootstate::decide(cur.map(|c| c.1)) else {
        return recovery("STATE has no valid copy - which slot is good is unknown");
    };
    let (k, s) = cur.unwrap();
    let mut generation = s.generation;
    let mut write_ok = true;
    if let Some(n) = d.write {
        write_ok = match bootstate::next(k, &s, n) {
            Some((w, n)) if write_state(&mut root, w, &n) => {
                generation = n.generation;
                true
            }
            _ => false,
        };
        if !write_ok {
            println!("DSSEL: STATE could not be written - starting the stable slot");
        }
    }
    let (first, then) = if write_ok { (d.first, d.then) } else { (d.on_write_fail, 0) };
    start(&mut root, first, generation, &part);
    if then != 0 {
        println!("DSSEL: trying slot {}", bootstate::slot_name(then));
        start(&mut root, then, generation, &part);
    }
    recovery("no good slot could be started")
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
