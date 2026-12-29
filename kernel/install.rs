// The installation on an internal disk and the repair of its start (docs/ARCHITECTURE.md, "Installing",
// "Recovery") – the kernel's part: INSTALL_CHECK or INSTALL_REPAIR_CHECK, INSTALL_BEGIN and INSTALL_END.
// The program (user/bin/desoinstall.rs) checks the signatures, asks the user and copies the files; the
// kernel alone decides which disk and which partitions, holds them, invalidates what was there, formats,
// and writes the valid boot state last.
//
// Who may ask: only a process started from the sealed /bin/desoinstall (`Process::tool`, set at its
// spawn) that also has the SYSCTL handle.  An installation belongs to the process that checked
// the disk; when that process ends – finished, failed or killed – its hold is gone (`process_ended`).
//
// CHECK changes nothing.  BEGIN: both partitions claimed (block::claim – nobody else's write,
// format, repair or mount reaches them, and no write to the whole disk), every check done again
// under the claim and the same two partitions found, writes granted (block/grants.rs), then
//   1. the old boot state invalidated: the older copy of STATE zeroed and flushed, then the current
//      one, read back.  From here on the old system does not start.  No STATE to be found – the
//      FAT32 boot sectors zeroed instead.  An error here ends it: nothing else was written;
//   2. "DeSo boot" formatted (FAT32), "DeSo system" formatted (DeSoFS);
//   3. "DeSo boot" mounted at TARGET for the installer's process alone.
// The program writes and reads back the files, STATE among them with both copies zero.  END: TARGET
// unmounted, the place of STATE checked, a valid copy written (generation 1, active A, both slots
// good) – the last write of the installation.  So a power loss leaves the whole old system, the
// whole new one, or a disk that starts nothing.
//
// A repair (REPAIR_CHECK instead of CHECK) is the same with "DeSo boot" alone: "DeSo system" is
// neither claimed nor granted nor formatted – on a locked disk no write can reach it.  Between the
// check and BEGIN "DeSo boot" is at TARGET to read, for the installer's process alone: it looks at
// the versions of the old kernels.  Refused when the "DeSo system" is of a format this system does not
// know: the kernel of this stick would start without /disk.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::block::{self, gpt, grants, SECTOR_SIZE};
use crate::bootab::{self, state};
use crate::fs::fat32::Fat32;
use crate::fs::{FileSystem, FileType, FsError};
use crate::serial_println;

pub const CHECK: u64 = crate::shell::SYSCTL_INSTALL_CHECK;
pub const REPAIR_CHECK: u64 = crate::shell::SYSCTL_INSTALL_REPAIR_CHECK;
pub const BEGIN: u64 = crate::shell::SYSCTL_INSTALL_BEGIN;
pub const END: u64 = crate::shell::SYSCTL_INSTALL_END;

/// Where the installer (and nobody else) sees "DeSo boot" between BEGIN and END.
pub const TARGET: &str = "/target";
/// The files of an installed "DeSo boot" partition.
const FILES: [&str; 6] = ["/EFI/BOOT/BOOTX64.EFI", "/EFI/DESO/A.EFI", "/EFI/DESO/A.SIG", "/EFI/DESO/B.EFI", "/EFI/DESO/B.SIG", "/EFI/DESO/STATE"];

const MIB: u64 = 1024 * 1024;
const BOOT_MIN: u64 = 512 * MIB;
const BOOT_MAX: u64 = 8192 * MIB;
const SYSTEM_MIN: u64 = 64 * MIB;
/// How much of a partition's start and end is looked at to tell "nothing" from "something".
const LOOK: usize = 64 * 1024;

/// Whether `op` is one of the installer's actions.
pub fn is_install_op(op: u64) -> bool {
    matches!(op, CHECK | REPAIR_CHECK | BEGIN | END)
}

/// One of the two partitions, as found in the table and registered as a disk.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Part {
    index: usize,
    unique: [u8; 16],
    start: u64,
    sectors: u64,
}

/// What an installation will write to – compared between CHECK and BEGIN.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Plan {
    disk: usize,
    uid: u64,
    boot: Part,
    system: Part,
    /// Only the start is repaired: "DeSo boot" is made anew, "DeSo system" not touched.
    repair: bool,
}

impl Plan {
    /// The partitions that are held, granted and written.
    fn written(&self) -> Vec<usize> {
        if self.repair && !cfg!(install_mutant = "repairall") { vec![self.boot.index] } else { vec![self.boot.index, self.system.index] }
    }
}

struct Session {
    /// The process that checked (and may begin and end).
    owner: u64,
    plan: Plan,
    /// The claims, from BEGIN to the end: "DeSo boot", then "DeSo system" (not in a repair).
    held: Option<Vec<block::Claim>>,
    /// TARGET is mounted: to read after REPAIR_CHECK, to write after BEGIN.
    target: bool,
    /// BEGIN went through: END may come.
    begun: bool,
    /// Read errors of "DeSo boot" at the check: one more while the program looked at it, and the
    /// disk is not used.
    errors: u64,
}

static SESSION: crate::sched::sync::Mutex<Option<Session>> = crate::sched::sync::Mutex::new_named("install", None);
/// The owner of SESSION (0 – none): `process_ended` looks here first.
static OWNER: AtomicU64 = AtomicU64::new(0);

type Res<T> = Result<T, (i64, String)>;

fn no<T>(why: impl Into<String>) -> Res<T> {
    Err((crate::userspace::syscalls::ERROR_NOT_SUPPORTED, why.into()))
}

fn io<T>(why: impl Into<String>) -> Res<T> {
    Err((crate::userspace::syscalls::ERROR_IO, why.into()))
}

fn busy<T>(why: impl Into<String>) -> Res<T> {
    Err((crate::userspace::syscalls::ERROR_BUSY, why.into()))
}

/// Partition `i` is of this type and has this name.
fn named(i: usize, kind: &str, name: &str) -> bool {
    block::partition_kind(i) == Some(kind) && block::partition_id(i).is_some_and(|p| p.0 == name)
}

fn is_boot(i: usize) -> bool {
    named(i, gpt::ESP_NAME, gpt::DESO_BOOT_NAME)
}

fn is_system(i: usize) -> bool {
    named(i, gpt::DESO_SYSTEM_NAME, gpt::DESO_SYSTEM_NAME)
}

/// Internal disks: NVMe, whole.
fn internal_disks() -> Vec<usize> {
    (0..block::count()).filter(|&i| block::with_device(i, |d| d.parent().is_none() && d.name().starts_with("nvme")).unwrap_or(false)).collect()
}

fn name_of(i: usize) -> String {
    block::with_device(i, |d| String::from(d.name())).unwrap_or_default()
}

/// The disk for a human: model and serial number, size.
fn describe(disk: usize) -> String {
    block::with_device(disk, |d| {
        let text = d.description();
        format!("{}, {} MiB", text.split(" at PCI").next().unwrap_or(&text), d.sector_count() * SECTOR_SIZE as u64 / MIB)
    })
    .unwrap_or_default()
}

/// The stick this system started from: (its boot partition, where that is mounted).
fn source() -> Res<(usize, String)> {
    if bootab::slot() != 0 {
        return no("this system started from an installed disk - start from the USB stick made by make-usb.sh to install");
    }
    let want = bootab::partition();
    if want == [0u8; 16] {
        return no("the partition this system started from is not known (no GPT on the stick?) - make the stick again with make-usb.sh");
    }
    let mut it = (0..block::count()).filter(|&i| block::partition_id(i).is_some_and(|p| p.1 == want));
    match (it.next(), it.next()) {
        (Some(i), None) => match crate::fs::mounts_of_disk(i).first() {
            Some(m) => Ok((i, m.clone())),
            None => no("the stick this system started from is not mounted"),
        },
        (None, _) => no(format!("the stick this system started from is not here (partition {})", bootab::guid_text(&want))),
        _ => no(format!("two partitions with the GUID of the stick this system started from ({}) - remove the copy", bootab::guid_text(&want))),
    }
}

/// The one partition of `disk` that `is`, from the strictly checked table `list`, as registered.
fn find_part(disk: usize, list: &[gpt::GptPartition], is: fn(&gpt::GptPartition) -> bool, name: &str, kind: &str) -> Res<Part> {
    let mut it = list.iter().filter(|p| is(p));
    let p = match (it.next(), it.next()) {
        (Some(p), None) => p,
        (None, _) => return no(format!("no partition with the name \"{}\" and the type \"{}\" on this disk - prepare it first (docs/GUIDE.md)", name, kind)),
        _ => return no(format!("more than one \"{}\" partition on this disk", name)),
    };
    let index = block::partitions_of(disk)
        .into_iter()
        .find(|&i| block::partition_id(i).is_some_and(|id| id.1 == p.unique && id.2 == p.first_sector) && block::with_device(i, |d| d.sector_count()) == Ok(p.sectors));
    match index {
        Some(index) => Ok(Part { index, unique: p.unique, start: p.first_sector, sectors: p.sectors }),
        None => no("the partition table changed since this system started - restart it"),
    }
}

/// Whether the first and the last LOOK bytes of the partition are all zero.
fn blank(p: &Part) -> Result<bool, block::BlockError> {
    let mut b = vec![0u8; LOOK];
    let mut zero = true;
    for at in [0, p.sectors - (LOOK / SECTOR_SIZE) as u64] {
        block::read(p.index, at, &mut b)?;
        zero &= b.iter().all(|&x| x == 0);
    }
    Ok(zero)
}

/// A file on "DeSo boot" that DeSo OS did not put there (the first one met); None – none.
fn foreign_file(fs: &mut Fat32) -> Result<Option<String>, FsError> {
    // At most a few names belong here – a directory with more of them has a foreign one.
    let mut list = |dir: &str| fs.read_dir_max(dir, 64);
    let is = |e: &crate::fs::DirEntry, name: &str, kind: FileType| e.name.eq_ignore_ascii_case(name) && e.kind == kind;
    let many = |r: Result<Vec<crate::fs::DirEntry>, FsError>, dir: &str| match r {
        Err(FsError::TooMany) => Ok(Err(format!("{}/... (many files)", dir))),
        Err(e) => Err(e),
        Ok(v) => Ok(Ok(v)),
    };
    let root = match many(list("/"), "")? {
        Ok(v) => v,
        Err(f) => return Ok(Some(f)),
    };
    // "NvVars": QEMU's firmware without a variable store writes it to an ESP by itself.
    if let Some(e) = root.iter().find(|e| !is(e, "EFI", FileType::Directory) && !is(e, "NvVars", FileType::File)) {
        return Ok(Some(format!("/{}", e.name)));
    }
    if root.iter().all(|e| !is(e, "EFI", FileType::Directory)) {
        return Ok(None);
    }
    let efi = match many(list("/EFI"), "/EFI")? {
        Ok(v) => v,
        Err(f) => return Ok(Some(f)),
    };
    if let Some(e) = efi.iter().find(|e| !is(e, "BOOT", FileType::Directory) && !is(e, "DESO", FileType::Directory)) {
        return Ok(Some(format!("/EFI/{}", e.name)));
    }
    let ours = efi.iter().any(|e| is(e, "DESO", FileType::Directory));
    for e in &efi {
        let dir = format!("/EFI/{}", e.name);
        let v = match many(list(&dir), &dir)? {
            Ok(v) => v,
            Err(f) => return Ok(Some(f)),
        };
        for f in &v {
            let path = format!("{}/{}", dir, f.name);
            // A boot program without our directory next to it is somebody else's.
            if f.kind != FileType::File || !FILES.iter().any(|x| x.eq_ignore_ascii_case(&path)) || !ours {
                return Ok(Some(path));
            }
        }
    }
    Ok(None)
}

/// What `blank` can say about a partition without a file system we know.
fn unknown_contents(p: &Part) -> Res<String> {
    match blank(p) {
        Ok(true) => Ok(String::from("nothing found at the start and end (the middle was not checked)")),
        Ok(false) => Ok(String::from("UNRECOGNISED DATA")),
        Err(e) => io(format!("read error: {}", e)),
    }
}

/// What is on "DeSo boot" now; Err – files that are not ours, or directories that cannot be read
/// to tell (a repair takes those: they are what it is for, and the user is told).
fn boot_contents(p: &Part, owner: u64, repair: bool) -> Res<String> {
    let Ok(mut fs) = Fat32::open_for(p.index, owner) else { return unknown_contents(p) };
    match foreign_file(&mut fs) {
        Ok(Some(f)) => no(format!("\"DeSo boot\" holds a file that is not DeSo OS's: {} - nothing is installed over it", f)),
        Ok(None) if fs.stat("/EFI/DESO").is_ok() => Ok(String::from("an old DeSo OS installation")),
        Ok(None) => Ok(String::from("an empty FAT32")),
        Err(FsError::Io(e)) => io(format!("read error: {}", e)),
        Err(_) if repair => Ok(String::from("a DAMAGED FAT32 (files that are not DeSo OS's cannot be ruled out)")),
        Err(e) => no(format!("the FAT32 of \"DeSo boot\" is damaged ({}): files that are not DeSo OS's cannot be ruled out - 'desoinstall --repair' if DeSo OS was installed here, otherwise format the partition with another system first", e)),
    }
}

fn system_contents(p: &Part) -> Res<String> {
    if crate::fs::desofs::has_marker(p.index) {
        return Ok(match crate::fs::desofs::scan_volume(p.index) {
            Ok((r, _)) => {
                let used = r.used_counted.unwrap_or(r.used_stored) * crate::fs::desofs::layout::BLOCK as u64;
                format!("DeSoFS: {} files and directories, {} MiB", r.nodes.saturating_sub(1), used.div_ceil(MIB))
            }
            Err(_) => String::from("a damaged DeSoFS"),
        });
    }
    unknown_contents(p)
}

/// Every check of `disk`; nothing is changed.  `held`: the claims of BEGIN on "DeSo boot" (0 before).
/// Ok – the plan and what to tell the user.
fn examine(disk: usize, held: u64, repair: bool) -> Res<(Plan, String)> {
    let (stick, mount) = source()?;
    if !internal_disks().contains(&disk) {
        return no("not an internal NVMe disk");
    }
    if block::with_device(stick, |d| d.parent()).ok().flatten() == Some(disk) {
        return no("this system started from this disk");
    }
    if !grants::possible(disk) {
        return no("writing to this disk is switched off in this version of DeSo OS");
    }
    let Some(uid) = block::uid(disk) else { return no("the disk is gone") };
    let errors = block::read_errors(disk);
    // The table before anything else: nothing below is where it seems otherwise.
    let list = match gpt::strict(disk) {
        Ok(l) => l,
        Err(gpt::Refusal::Read(e)) => return io(format!("the partition table cannot be read ({})", e)),
        Err(gpt::Refusal::Table(why)) => return no(format!("the partition table is not sound: {}", why)),
    };
    let boot = find_part(disk, &list, grants::is_boot, gpt::DESO_BOOT_NAME, gpt::ESP_NAME)?;
    let system = find_part(disk, &list, grants::is_system, gpt::DESO_SYSTEM_NAME, gpt::DESO_SYSTEM_NAME)?;
    let bytes = |p: &Part| p.sectors * SECTOR_SIZE as u64;
    if !(BOOT_MIN..=BOOT_MAX).contains(&bytes(&boot)) {
        return no(format!("\"DeSo boot\" has {} MiB - it must have 512 MiB to 8 GiB", bytes(&boot) / MIB));
    }
    if bytes(&system) < SYSTEM_MIN {
        return no(format!("\"DeSo system\" has {} MiB - it must have at least 64 MiB", bytes(&system) / MIB));
    }
    for d in internal_disks().into_iter().filter(|&d| d != disk) {
        if let Some(p) = block::partitions_of(d).into_iter().find(|&p| is_boot(p) || is_system(p)) {
            return no(format!("{} also has a DeSo partition ({}) - there must be only one disk with them", name_of(d), name_of(p)));
        }
    }
    if held == 0 {
        for p in [&boot, &system] {
            if block::is_claimed(p.index) || block::is_claimed(disk) {
                return busy(format!("{} is busy (being installed, checked, repaired or formatted)", name_of(p.index)));
            }
            // A repair of the start leaves "DeSo system" alone: it may be mounted.
            if repair && *p == system {
                continue;
            }
            for m in crate::fs::mounts_of_disk(p.index) {
                let users = crate::fs::mount_users(&m).unwrap_or(0);
                if users > 0 {
                    return busy(format!("{} ({}) is in use by {} program(s) - close them first", m, name_of(p.index), users));
                }
            }
        }
    }
    let parts = [boot.index, system.index];
    let before: u64 = parts.iter().map(|&p| block::read_errors(p)).sum();
    let on_boot = boot_contents(&boot, held, repair)?;
    if let Some(why) = crate::fs::desofs::too_new(system.index).filter(|_| repair) {
        return no(format!("this stick is too old for this disk: the DeSoFS on \"DeSo system\" has an {} - repair with a newer stick", why));
    }
    let on_system = system_contents(&system)?;
    // The end of both partitions, also where the file system was recognised.
    for p in [&boot, &system] {
        if let Err(e) = blank(p) {
            return io(format!("{}: read error ({}) - this disk is not used", name_of(p.index), e));
        }
    }
    // A read that failed on the way: whatever the file system code took it for, nothing is known
    // about this disk.
    if parts.iter().map(|&p| block::read_errors(p)).sum::<u64>() != before || block::read_errors(disk) != errors {
        return io("read errors on this disk - it is not used");
    }
    let plan = Plan { disk, uid, boot, system, repair };
    let line = |key: &str, p: &Part, found: &str| format!("{} {}, {} MiB\n{}-found {}\n", key, name_of(p.index), bytes(p) / MIB, key, found);
    let running = format!("{} {}", crate::shell::VERSION, crate::drivers::rtc::BUILD_EPOCH);
    let text = format!("name {}\ndisk {}\nsource {}\nrunning {}\n{}{}", name_of(disk), describe(disk), mount, running, line("boot", &boot, &on_boot), line("system", &system, &on_system));
    Ok((plan, text))
}

/// Every internal disk: one line each – its number, name, whether it can take DeSo OS and why not.
fn overview() -> String {
    let mut t = String::new();
    for d in internal_disks() {
        let verdict = match examine(d, 0, false) {
            Ok(_) => String::from("yes"),
            Err((_, why)) => format!("no: {}", why),
        };
        t += &format!("disk {} {}|{}|{}\n", d, name_of(d), describe(d), verdict);
    }
    t
}

/// Step 1: the old system no longer starts.
fn invalidate(boot: &Part, owner: u64) -> Res<()> {
    #[cfg(install_mutant = "keepstate")]
    {
        let _ = (boot, owner);
        test_stop("K2");
        test_stop("K3");
        return Ok(());
    }
    #[cfg(not(install_mutant = "keepstate"))]
    {
        let zero = [0u8; state::COPY];
        let errors = block::read_errors(boot.index);
        if let Ok(p) = bootab::places(boot.index, owner) {
            let f = bootab::read_file(&p)?;
            // The older copy first: until the second write the current one still starts the old
            // system, whole.
            let current = state::current(&f).map_or(1, |(k, _)| k);
            bootab::write_raw(&p, 1 - current, &zero)?;
            test_stop("K2");
            bootab::write_raw(&p, current, &zero)?;
            if bootab::read_file(&p)?.iter().any(|&b| b != 0) {
                return io("the old boot state could not be cleared");
            }
        } else {
            if block::read_errors(boot.index) != errors {
                return io("read errors on this disk");
            }
            // No STATE: the FAT32 boot sector and its copy, so that no firmware finds a program.
            // Both read back: a disk may say "written" and keep the old bytes.
            let mut old = [0u8; SECTOR_SIZE];
            let e = |e| (crate::userspace::syscalls::ERROR_IO, format!("the old boot sector could not be cleared: {}", e));
            block::read(boot.index, 0, &mut old).map_err(e)?;
            let copy = match u16::from_le_bytes([old[50], old[51]]) as u64 {
                n if (1..=32).contains(&n) => n,
                _ => 6,
            };
            for at in [0, copy] {
                block::write_for(boot.index, owner, at, &[0u8; SECTOR_SIZE]).map_err(e)?;
            }
            block::flush_for(boot.index, owner).map_err(e)?;
            for at in [0, copy] {
                block::read(boot.index, at, &mut old).map_err(e)?;
                #[cfg(selftest)]
                if at != 0 && TEST_OLD_COPY.load(Ordering::SeqCst) {
                    old[0] = 0xEB;
                }
                if old.iter().any(|&b| b != 0) {
                    return io(if at == 0 { "the old boot sector could not be cleared" } else { "the copy of the old boot sector could not be cleared" });
                }
            }
        }
        test_stop("K3");
        Ok(())
    }
}

/// Everything BEGIN writes, the partitions held and granted (`owners`: one claim in a repair).
fn prepare(plan: &Plan, owners: &[u64], caller: u64) -> Res<()> {
    invalidate(&plan.boot, owners[0])?;
    if let Err(e) = crate::fs::fat32::mkfs_for(plan.boot.index, owners[0], "DESOBOOT", false) {
        return io(format!("formatting \"DeSo boot\": {} - the disk starts nothing now, begin again", e));
    }
    test_stop("K4");
    let Some(&system) = owners.get(1) else { return mount_target(plan, owners[0], caller, false) };
    let params = crate::fs::desofs::format::Params {
        uuid: crate::fs::desofs::format::random_uuid(),
        time: crate::drivers::rtc::now().to_unix(),
        label: "DESO",
    };
    if let Err(e) = crate::fs::desofs::format::format_held(plan.system.index, system, &params) {
        return io(format!("formatting \"DeSo system\": {} - the disk starts nothing now, install again", e));
    }
    test_stop("K5");
    mount_target(plan, owners[0], caller, false)
}

/// "DeSo boot" at TARGET for the installer's process alone; `closed` – to read.
fn mount_target(plan: &Plan, owner: u64, caller: u64, closed: bool) -> Res<()> {
    let mounted = Fat32::open_for(plan.boot.index, owner).and_then(|fs| crate::fs::mount_private(TARGET, alloc::boxed::Box::new(fs), caller, closed));
    mounted.or_else(|e| io(format!("{}: {}", TARGET, e)))
}

/// Lets go of everything an installation holds.
fn release(s: &mut Session) {
    if s.target {
        let _ = crate::fs::unmount_lost(TARGET);
        s.target = false;
    }
    s.begun = false;
    if s.held.is_some() {
        grants::take(s.plan.disk, &s.plan.written());
        s.held = None;
    }
}

/// The installer's actions of sysctl.  `installer`: the process was started from the sealed
/// /bin/desoinstall.  Ok = the text for the output handle; Err = (error code, the text).
pub fn sysctl(op: u64, arg: u64, caller: u64, installer: bool) -> Res<String> {
    use crate::userspace::syscalls::{ERROR_ACCESS_DENIED, ERROR_INVALID_ARGUMENT};
    if !installer {
        return Err((ERROR_ACCESS_DENIED, String::from("only /bin/desoinstall installs")));
    }
    let mut session = SESSION.lock();
    if let Some(s) = session.as_ref().filter(|s| s.held.is_some() && s.owner != caller) {
        return busy(format!("another installation is running (process {})", s.owner));
    }
    match op {
        // 0 – the list of disks, otherwise a disk number + 1.
        CHECK if arg == 0 => Ok(overview()),
        REPAIR_CHECK if arg == 0 => Err((ERROR_INVALID_ARGUMENT, String::from("which disk?"))),
        CHECK | REPAIR_CHECK => {
            if session.as_ref().is_some_and(|s| s.held.is_some()) {
                return busy("the installation has begun");
            }
            if let Some(s) = session.as_mut() {
                release(s);
            }
            *session = None;
            OWNER.store(0, Ordering::SeqCst);
            let repair = op == REPAIR_CHECK;
            let (plan, text) = examine((arg - 1) as usize, 0, repair)?;
            let errors = block::read_errors(plan.boot.index);
            // No FAT32 there, or a damaged one – then there is nothing to look at.
            let target = repair && mount_target(&plan, 0, caller, true).is_ok();
            *session = Some(Session { owner: caller, plan, held: None, target, begun: false, errors });
            OWNER.store(caller, Ordering::SeqCst);
            Ok(text)
        }
        BEGIN => {
            let Some(s) = session.as_mut().filter(|s| s.owner == caller && s.held.is_none() && s.plan.disk as u64 + 1 == arg) else {
                return Err((ERROR_ACCESS_DENIED, String::from("this process has not checked this disk")));
            };
            let plan = s.plan;
            let parts = plan.written();
            // The look at the old kernels is over.
            release(s);
            if block::read_errors(plan.boot.index) != s.errors {
                return io("read errors on this disk - it is not used, nothing changed");
            }
            // Old mounts nobody uses go (their buffers written: nothing of the old system is lost
            // if the checks below still refuse).
            for &p in &parts {
                crate::fs::unmount_disk(p).or_else(|e| busy(e))?;
            }
            #[cfg(not(install_mutant = "noclaim"))]
            let owners = {
                let take = |p| crate::fs::desofs::claim_disk(p).or_else(|e| busy(format!("{}: {}", name_of(p), e)));
                let mut claims = Vec::new();
                for &p in &parts {
                    claims.push(take(p)?);
                }
                let ids: Vec<u64> = claims.iter().map(|c| c.id()).collect();
                s.held = Some(claims);
                ids
            };
            #[cfg(install_mutant = "noclaim")]
            let owners = {
                // The mutant holds two disks of its own instead of the partitions.
                let own = || block::create_ram_disk(1).ok().and_then(|d| block::claim(d, None).ok());
                let (Some(a), Some(b)) = (own(), own()) else { return busy("no memory") };
                s.held = Some(vec![a, b]);
                vec![0u64; parts.len()]
            };
            let r = (|| {
                // A mount that slipped in before the claims shows here (fs::mount refuses later ones).
                if parts.iter().any(|&p| !crate::fs::mounts_of_disk(p).is_empty()) {
                    return busy("a partition was mounted meanwhile");
                }
                let (now, _) = examine(plan.disk, owners[0].max(1), plan.repair)?;
                if now != plan {
                    return no("the disk is not the one that was checked - nothing changed");
                }
                grants::give(plan.disk, &parts).or_else(|e| no(e))?;
                serial_println!("[INSTALL] process {}: disk {} ({}), partitions {:?} held", caller, plan.disk, name_of(plan.disk), parts);
                test_stop("K1");
                prepare(&plan, &owners, caller)
            })();
            match r {
                Ok(()) => {
                    s.begun = true;
                    s.target = true;
                    Ok(format!("target {}", TARGET))
                }
                Err((code, why)) => {
                    serial_println!("[INSTALL] {}", why);
                    release(s);
                    *session = None;
                    OWNER.store(0, Ordering::SeqCst);
                    Err((code, why))
                }
            }
        }
        END => {
            if arg != 0 {
                return Err((ERROR_INVALID_ARGUMENT, String::from("install end takes no argument")));
            }
            let Some(s) = session.as_mut().filter(|s| s.owner == caller && s.begun) else {
                return Err((ERROR_ACCESS_DENIED, String::from("this process has no installation running")));
            };
            let boot = s.plan.boot.index;
            let owner = match &s.held {
                #[cfg(not(install_mutant = "noclaim"))]
                Some(c) => c[0].id(),
                _ => 0,
            };
            let r = (|| {
                crate::fs::unmount(TARGET).or_else(|e| io(format!("{}: {}", TARGET, e)))?;
                (s.begun, s.target) = (false, false);
                // Every file there, and STATE where it can be overwritten in place, both copies empty.
                let mut fs = Fat32::open_for(boot, owner).or_else(|e| io(format!("\"DeSo boot\": {}", e)))?;
                if let Some(f) = FILES.iter().find(|f| !fs.stat(f).is_ok_and(|m| m.kind == FileType::File && m.size > 0)) {
                    return no(format!("{} is missing", f));
                }
                let p = bootab::places(boot, owner)?;
                #[cfg(not(install_mutant = "earlystate"))]
                if bootab::read_file(&p)?.iter().any(|&b| b != 0) {
                    return no("STATE is not empty");
                }
                test_stop("K6");
                bootab::write_copy(&p, 0, &state::State::fresh())?;
                match state::current(&bootab::read_file(&p)?) {
                    Some((0, st)) if st == state::State::fresh() => Ok(()),
                    _ => io("STATE read back differs"),
                }
            })();
            release(s);
            let (name, repair) = (name_of(s.plan.disk), s.plan.repair);
            *session = None;
            OWNER.store(0, Ordering::SeqCst);
            match r {
                Ok(()) => {
                    serial_println!("[INSTALL] {} {}: STATE generation 1, active A", name, if repair { "repaired (\"DeSo boot\" alone)" } else { "installed" });
                    test_stop("K7");
                    Ok(format!("{} starts DeSo OS now", name))
                }
                Err((code, why)) => {
                    serial_println!("[INSTALL] {} not finished: {}", name, why);
                    Err((code, why))
                }
            }
        }
        _ => Err((ERROR_INVALID_ARGUMENT, String::new())),
    }
}

/// A process has ended and its handles are closed: its installation, unless finished, is over –
/// the partitions are free again and nothing may be written to them any more.
pub fn process_ended(id: u64) {
    if id == 0 || OWNER.load(Ordering::SeqCst) != id {
        return;
    }
    let mut session = SESSION.lock();
    if let Some(s) = session.as_mut().filter(|s| s.owner == id) {
        if s.held.is_some() {
            serial_println!("[INSTALL] process {} ended in the middle of an installation or a repair - {} starts nothing until that is done again", id, name_of(s.plan.disk));
        }
        release(s);
        *session = None;
        OWNER.store(0, Ordering::SeqCst);
    }
}

/// INSTALL TEST: the copy of the old boot sector reads back as if it were still there.
#[cfg(selftest)]
pub static TEST_OLD_COPY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// INSTALL TEST: the step at which the next installation loses its power (0 – none).
#[cfg(selftest)]
static STOP: AtomicU64 = AtomicU64::new(0);

#[cfg(selftest)]
fn stop_code(at: &str) -> u64 {
    at.bytes().fold(0, |c, b| c << 8 | b as u64)
}

/// INSTALL TEST: "K1" before the first write, "K2" one copy of STATE cleared, "K3" both, "K4"
/// "DeSo boot" formatted, "K5" "DeSo system" too, "K6" before the valid STATE, "K7" after it.
#[cfg(selftest)]
pub fn test_stop_at(at: &str) {
    STOP.store(stop_code(at), Ordering::SeqCst);
}

#[cfg(selftest)]
fn test_stop(at: &str) {
    if STOP.load(Ordering::SeqCst) == stop_code(at) {
        serial_println!("[INSTALL TEST] POWER OFF at {} - tests/install-test.sh kills QEMU now", at);
        loop {
            crate::time::sleep_ms(1000);
        }
    }
}

#[cfg(not(selftest))]
fn test_stop(_at: &str) {}

/// INSTALL TEST: the process whose installation holds the partitions (0 – none).
#[cfg(selftest)]
pub fn test_holder() -> u64 {
    SESSION.lock().as_ref().filter(|s| s.held.is_some()).map_or(0, |s| s.owner)
}
