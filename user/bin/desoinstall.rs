// desoinstall [disk] – DeSo OS from the USB stick onto an internal NVMe disk
// (docs/ARCHITECTURE.md, "Installing" and "Recovery"; docs/GUIDE.md, "Installing on a disk" and "When
// DeSo OS does not start").
//
//   desoinstall            the internal disks and whether DeSo OS can go there (changes nothing)
//   desoinstall nvme0n1    installs on that disk, into its two prepared partitions "DeSo boot" and
//                          "DeSo system" – nothing else on the disk is written
//   desoinstall --repair nvme0n1
//                          the disk does not start any more: "DeSo boot" alone made anew with this
//                          stick's kernel; the files on "DeSo system" are not touched
//
// 1. SYSCTL_INSTALL_CHECK: the kernel checks the disk and says what is on both partitions now;
// 2. the signatures of the stick's kernel and selector (the key store /etc/desopkg/keys,
//    common/slotsig.rs) – nothing is installed that would not start;
// 3. two questions, always both, never answered by an option or a pipe: the disk's name, then ERASE;
// 4. SYSCTL_INSTALL_BEGIN: the kernel holds both partitions for this process, invalidates the old
//    boot state, formats both and mounts "DeSo boot" at /target (visible to this process only);
// 5. the kernel into slots A and B, both signatures, the selector, STATE with both copies empty;
//    flushed, read back piece by piece, compared (SHA-256 and length);
// 6. SYSCTL_INSTALL_END: the kernel writes the valid STATE – only now the disk starts DeSo OS.
// A repair goes the same way: 1. SYSCTL_INSTALL_REPAIR_CHECK (the old "DeSo boot" is then at /target to
// read), 3. REPAIR instead of ERASE, 4. "DeSo boot" alone.  Before that question: the version of this
// stick's kernel and of the ones in the slots (common/efiver.rs, only from a file whose signature is
// good), and a warning when the stick's is the older one.
// A power loss from 4 to 6 leaves a disk that starts nothing: start from the stick, install again.
//
// Only the shell gives this program the SYSCTL handle (slot 4), and the kernel hears these actions
// only from the sealed /bin/desoinstall.  Exit codes: 0 done, 1 usage, 2 refused, 3 not
// confirmed, 4 disk.
#![no_std]
#![no_main]

extern crate alloc;

#[macro_use]
#[allow(unused_imports)]
extern crate desolib;
#[allow(unused_imports)]
use desolib as deso;

#[path = "../../common/desocrypto/mod.rs"]
#[allow(dead_code)]
mod desocrypto;
#[path = "../../common/slotsig.rs"]
mod slotsig;
#[path = "../../common/bootstate.rs"]
#[allow(dead_code)]
mod bootstate;
#[path = "../../common/efiver.rs"]
mod efiver;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

entry!(main);

const KEYS: &str = "/etc/desopkg/keys";
/// The largest boot file.
const EFI_MAX: usize = 64 * 1024 * 1024;
const TARGET: &str = "/target";
/// What has to be typed before anything is erased (no Polish letter: not every keyboard has them).
const ERASE: &str = "ERASE";
/// The same before a repair.
const REPAIR: &str = "REPAIR";

struct Fail(i32, String);

fn fail<T>(code: i32, msg: impl Into<String>) -> Result<T, Fail> {
    Err(Fail(code, msg.into()))
}

/// The self-test image only (INSTALL TEST): the step /tmp/desoinstall-stop names – there
/// desoinstall writes the step to /tmp/desoinstall-hang and waits as long as the first file is there
/// (a power loss, or the test kills it or lets it go on).
#[cfg(selftest)]
fn stop_point(at: &str) {
    const STOP: &str = "/tmp/desoinstall-stop";
    if read_file(STOP, 16).is_ok_and(|b| b.trim_ascii() == at.as_bytes()) {
        let _ = write_whole("/tmp/desoinstall-hang", at.as_bytes());
        while deso::stat(STOP).is_ok() {
            deso::sleep_ms(100);
        }
    }
}
#[cfg(not(selftest))]
fn stop_point(_at: &str) {}

/// A sysctl action; Ok = its text, Err = its text (or the error's).
fn action(op: u64, arg: u64) -> Result<String, String> {
    let Ok((r, w)) = deso::pipe() else { return Err(String::from("out of memory")) };
    let rc = deso::sysctl(deso::SYSCTL, op, arg, w);
    deso::close(w);
    let mut out = Vec::new();
    let mut buf = [0u8; 512];
    loop {
        let n = deso::read(r, &mut buf);
        if n <= 0 {
            break;
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
    deso::close(r);
    let text: String = String::from_utf8_lossy(&out).trim_end().into();
    match rc {
        0.. => Ok(text),
        _ if text.is_empty() => Err(String::from(deso::strerror(rc))),
        _ => Err(text),
    }
}

fn read_file(path: &str, max: usize) -> Result<Vec<u8>, i64> {
    let fd = deso::open(path, deso::O_READ);
    if fd < 0 {
        return Err(fd);
    }
    let mut v = Vec::new();
    let mut buf = alloc::vec![0u8; 64 * 1024];
    let end = loop {
        match deso::read(fd as u64, &mut buf) {
            0 => break 0,
            n if n < 0 => break n,
            n if v.len() + n as usize > max => break deso::ERROR_NO_SPACE,
            n => v.extend_from_slice(&buf[..n as usize]),
        }
    };
    deso::close(fd as u64);
    if end < 0 { Err(end) } else { Ok(v) }
}

fn write_whole(path: &str, data: &[u8]) -> Result<(), Fail> {
    let fd = deso::open(path, deso::O_WRITE | deso::O_CREATE | deso::O_TRUNC);
    if fd < 0 {
        return fail(4, format!("{}: {}", path, deso::strerror(fd)));
    }
    let mut done = 0;
    while done < data.len() {
        let end = (done + 64 * 1024).min(data.len());
        let n = deso::write(fd as u64, &data[done..end]);
        if n <= 0 {
            deso::close(fd as u64);
            return fail(4, format!("{}: {}", path, deso::strerror(if n < 0 { n } else { deso::ERROR_IO })));
        }
        done += n as usize;
    }
    deso::close(fd as u64);
    Ok(())
}

/// The SHA-256 and the length of a file, read to its end.  Any read error is an error, never
/// the end of the file.
fn hash_file(path: &str) -> Result<([u8; 32], u64), i64> {
    let fd = deso::open(path, deso::O_READ);
    if fd < 0 {
        return Err(fd);
    }
    let mut h = desocrypto::sha256::Sha256::new();
    let mut buf = alloc::vec![0u8; 64 * 1024];
    let mut len = 0u64;
    let end = loop {
        match deso::read(fd as u64, &mut buf) {
            0 => break 0,
            n if n < 0 => break n,
            n => {
                h.update(&buf[..n as usize]);
                len += n as u64;
            }
        }
    };
    deso::close(fd as u64);
    if end < 0 {
        return Err(end);
    }
    h.finish().map(|d| (d, len)).map_err(|_| deso::ERROR_IO)
}

/// One internal disk of the kernel's list.
struct Disk<'a> {
    number: u64,
    name: &'a str,
    about: &'a str,
    /// "yes" or "no: why".
    verdict: &'a str,
}

fn one_disk(line: &str) -> Option<Disk<'_>> {
    let (number, rest) = line.strip_prefix("disk ")?.split_once(' ')?;
    let mut f = rest.splitn(3, '|');
    Some(Disk { number: number.parse().ok()?, name: f.next()?, about: f.next()?, verdict: f.next()? })
}

fn disks(text: &str) -> Vec<Disk<'_>> {
    text.lines().filter_map(one_disk).collect()
}

fn list() -> Result<(), Fail> {
    let text = action(deso::SYSCTL_INSTALL_CHECK, 0).or_else(|e| fail(2, e))?;
    let all = disks(&text);
    if all.is_empty() {
        println!("no internal NVMe disk");
        return Ok(());
    }
    for d in &all {
        println!("{:<10} {}", d.name, d.about);
        match d.verdict.strip_prefix("no: ") {
            None => {
                println!("           can be installed on: desoinstall {}", d.name);
                println!("           if DeSo OS is there but does not start: desoinstall --repair {} (keeps the files)", d.name);
            }
            Some(why) => println!("           cannot be installed on: {}", why),
        }
    }
    Ok(())
}

/// A signed boot file of the stick with its signature, checked.
fn signed(efi: &str, sig: &str, keys: &[u8]) -> Result<(Vec<u8>, Vec<u8>), Fail> {
    let read = |path: &str, max: usize| match read_file(path, max) {
        Ok(v) => Ok(v),
        Err(deso::ERROR_NOT_FOUND) => fail(2, format!("{} is missing - this stick was made without the installer (make-usb.sh needs the signing key)", path)),
        Err(e) => fail(4, format!("{}: {}", path, deso::strerror(e))),
    };
    let data = read(efi, EFI_MAX)?;
    let s = read(sig, slotsig::MAX_SIG)?;
    if !data.starts_with(b"MZ") {
        return fail(2, format!("{}: not an EFI program", efi));
    }
    match slotsig::verify(&data, &s, keys) {
        Ok(_) => Ok((data, s)),
        Err(e) => fail(2, format!("{}: signature: {}", efi, e)),
    }
}

/// Lines typed by the user.
struct Typed(Vec<u8>);

impl Typed {
    /// The next line without spaces around it; None – no input.
    fn line(&mut self) -> Option<String> {
        while !self.0.contains(&b'\n') {
            let mut b = [0u8; 128];
            let n = deso::read(0, &mut b);
            if n <= 0 {
                return None;
            }
            self.0.extend_from_slice(&b[..n as usize]);
        }
        let end = self.0.iter().position(|&c| c == b'\n')?;
        let line: Vec<u8> = self.0.drain(..=end).collect();
        core::str::from_utf8(&line).ok().map(|s| String::from(s.trim()))
    }
}

/// The version of a kernel file already found signed.
struct Version {
    text: String,
    /// Version, then the build time: two builds may have the same version.
    order: ([u32; 3], u64),
}

fn version(efi: &[u8]) -> Option<Version> {
    let (v, build) = efiver::read(efi)?;
    Some(Version { text: format!("{} (build {})", v, build), order: (efiver::parts(v)?, build) })
}

/// The kernel in a slot of the disk's old "DeSo boot" (at /target now); None – no file, no good
/// signature, no version in it.
fn slot_version(slot: &str, keys: &[u8]) -> Option<Version> {
    let efi = read_file(&format!("{}/EFI/DESO/{}.EFI", TARGET, slot), EFI_MAX).ok()?;
    let sig = read_file(&format!("{}/EFI/DESO/{}.SIG", TARGET, slot), slotsig::MAX_SIG).ok()?;
    slotsig::verify(&efi, &sig, keys).ok()?;
    version(&efi)
}

/// What is on the disk now against what the stick brings, for the user to decide.
fn compare(new: &Version, keys: &[u8]) {
    let slots = [("A", slot_version("A", keys)), ("B", slot_version("B", keys))];
    for (slot, v) in &slots {
        println!("  on the disk, slot {}: {}", slot, v.as_ref().map_or("unknown", |v| v.text.as_str()));
    }
    if slots.iter().flat_map(|s| &s.1).any(|v| v.order > new.order) {
        println!("WARNING: this stick is OLDER than the system on the disk. Files written by the newer one may not work - better use a newer stick.");
    } else if slots.iter().any(|s| s.1.is_none()) {
        println!("WARNING: the version of the system on the disk is not known - an older stick may not suit its files.");
    }
}

fn install(name: &str, repair: bool) -> Result<(), Fail> {
    // Only typed answers count: no file or pipe instead of the keyboard.
    if !matches!(deso::handle_info(0), Ok((deso::KIND_CONSOLE, _))) {
        return fail(2, "the questions must be answered on the keyboard (no pipe, no file)");
    }
    let text = action(deso::SYSCTL_INSTALL_CHECK, 0).or_else(|e| fail(2, e))?;
    let Some(number) = disks(&text).iter().find(|d| d.name == name).map(|d| d.number) else {
        return fail(2, format!("{}: not an internal NVMe disk (desoinstall without a disk lists them)", name));
    };
    // 1. The disk.
    let check = if repair { deso::SYSCTL_INSTALL_REPAIR_CHECK } else { deso::SYSCTL_INSTALL_CHECK };
    let info = action(check, number + 1).or_else(|e| fail(2, format!("{}: {} - nothing changed", name, e)))?;
    let get = |key: &str| info.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(' ')).unwrap_or("");
    let stick = get("source");
    if get("name") != name || stick.is_empty() {
        return fail(2, "the kernel's answer is not understood - nothing changed");
    }
    // 2. The files.
    let keys = read_file(KEYS, 64 * 1024).unwrap_or_default();
    let unchanged = |f: Fail| Fail(f.0, format!("{} - nothing changed", f.1));
    let (kernel, kernel_sig) = signed(&format!("{}/EFI/BOOT/BOOTX64.EFI", stick), &format!("{}/EFI/DESO/KERNEL.SIG", stick), &keys).map_err(unchanged)?;
    let (selector, _) = signed(&format!("{}/EFI/DESO/DSSEL.EFI", stick), &format!("{}/EFI/DESO/DSSEL.SIG", stick), &keys).map_err(unchanged)?;
    // The kernel's checks of this disk are those of the kernel that runs now: it must be the one that
    // is installed – the same build, not only the same version.
    let Some(new) = version(&kernel) else {
        return fail(2, "the stick's kernel has no version in it - make the stick again with make-usb.sh - nothing changed");
    };
    if get("running").split_once(' ').and_then(|(v, b)| Some((efiver::parts(v)?, b.parse().ok()?))) != Some(new.order) {
        return fail(2, format!("the kernel on the stick ({}) is not the one running now - restart from this stick - nothing changed", new.text));
    }
    // 3. The questions.
    if repair {
        println!("The start of DeSo OS is going to be repaired on:");
    } else {
        println!("DeSo OS is going to be installed on:");
    }
    println!("  {}: {}", name, get("disk"));
    println!("  \"DeSo boot\"   {}", get("boot"));
    println!("  \"DeSo system\" {}", get("system"));
    if repair {
        println!("\"DeSo boot\" is made anew. \"DeSo system\" with your files is NOT touched.");
    } else {
        println!("Only these two partitions are written. Everything on them will be erased.");
    }
    println!("  kernel to install: {}", new.text);
    if repair {
        compare(&new, &keys);
    }
    let mut typed = Typed(Vec::new());
    print!("Type the name of the disk to go on: ");
    if typed.line().as_deref() != Some(name) {
        return fail(3, "not confirmed - nothing changed");
    }
    println!("Now on \"DeSo boot\":   {}", get("boot-found"));
    println!("Now on \"DeSo system\": {}", get("system-found"));
    let word = if repair { REPAIR } else { ERASE };
    if repair {
        println!("Everything on \"DeSo boot\" will be lost; both slots get this stick's kernel.");
        print!("Type {} to make \"DeSo boot\" anew: ", word);
    } else {
        println!("All of it will be lost (also what is not recognised or not found: only a part of the partitions is looked at).");
        print!("Type {} to erase both partitions and install: ", word);
    }
    if typed.line().as_deref() != Some(word) {
        return fail(3, "not confirmed - nothing changed");
    }
    // 4. The partitions.
    println!("desoinstall: preparing {}...", if repair { "\"DeSo boot\"" } else { "the partitions" });
    let answer = action(deso::SYSCTL_INSTALL_BEGIN, number + 1).or_else(|e| fail(2, e))?;
    if answer != format!("target {}", TARGET) {
        return fail(2, format!("the kernel's answer: {:?}", answer));
    }
    copy(&kernel, &kernel_sig, &selector).map_err(|f| Fail(f.0, format!("{} - {} starts nothing now: begin again", f.1, name)))?;
    // 6. The valid state, by the kernel.
    let text = action(deso::SYSCTL_INSTALL_END, 0).or_else(|e| fail(4, format!("{} - {} may start nothing now: begin again", e, name)))?;
    println!("desoinstall: done - {}", text);
    if repair {
        println!("If files are missing or damaged there, see 'desofs check' (docs/GUIDE.md, \"When DeSo OS does not start\").");
    }
    println!("Restart without the stick (or choose the disk in the firmware's boot menu).");
    Ok(())
}

/// Step 5: the files, flushed, read back.
fn copy(kernel: &[u8], kernel_sig: &[u8], selector: &[u8]) -> Result<(), Fail> {
    for dir in ["/EFI", "/EFI/BOOT", "/EFI/DESO"] {
        let rc = deso::mkdir(&format!("{}{}", TARGET, dir));
        if rc < 0 {
            return fail(4, format!("{}: {}", dir, deso::strerror(rc)));
        }
    }
    // Both copies empty: the kernel writes the valid one when everything else is there.
    #[cfg_attr(not(install_mutant = "earlystate"), allow(unused_mut))]
    let mut state = alloc::vec![0u8; bootstate::FILE];
    #[cfg(install_mutant = "earlystate")]
    if let Ok(first) = <&mut [u8; bootstate::COPY]>::try_from(&mut state[..bootstate::COPY]) {
        bootstate::State::fresh().encode(first);
    }
    let files: [(&str, &[u8]); 6] = [
        ("/EFI/DESO/STATE", &state),
        ("/EFI/DESO/A.EFI", kernel),
        ("/EFI/DESO/A.SIG", kernel_sig),
        ("/EFI/DESO/B.EFI", kernel),
        ("/EFI/DESO/B.SIG", kernel_sig),
        ("/EFI/BOOT/BOOTX64.EFI", selector),
    ];
    for (path, data) in &files {
        println!("desoinstall: {} ({} bytes)", path, data.len());
        write_whole(&format!("{}{}", TARGET, path), data)?;
        if *path == "/EFI/DESO/A.EFI" {
            stop_point("P1");
        }
    }
    action(deso::SYSCTL_SYNC, 0).or_else(|e| fail(4, format!("sync: {}", e)))?;
    println!("desoinstall: reading everything back...");
    for (path, data) in &files {
        let (sum, len) = hash_file(&format!("{}{}", TARGET, path)).or_else(|e| fail(4, format!("{}: read back: {}", path, deso::strerror(e))))?;
        if len != data.len() as u64 || sum != desocrypto::sha256::sha256(data) {
            return fail(4, format!("{}: read back differs ({} bytes, written {})", path, len, data.len()));
        }
    }
    stop_point("P2");
    Ok(())
}

fn main(args: deso::Args) -> i32 {
    if !matches!(deso::handle_info(deso::SYSCTL), Ok((deso::KIND_SYSCTL, _))) {
        eprintln!("desoinstall: no SYSCTL handle - run it from the shell");
        return 2;
    }
    let r = match (args.get(1), args.get(2)) {
        (None, _) => list(),
        (Some(d), None) if !d.starts_with('-') => install(d, false),
        (Some("--repair"), Some(d)) if !d.starts_with('-') && args.get(3).is_none() => install(d, true),
        _ => fail(1, "usage: desoinstall [disk]  or  desoinstall --repair <disk>"),
    };
    match r {
        Ok(()) => 0,
        Err(Fail(code, msg)) => {
            eprintln!("desoinstall: {}", msg);
            if code == 4 {
                eprintln!("desoinstall: if the disk stopped answering, it is not known what is on it: restart from the stick and do this again");
            }
            code
        }
    }
}
