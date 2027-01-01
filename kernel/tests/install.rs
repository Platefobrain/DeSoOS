// INSTALL TEST (tests/install-test.sh): one start of QEMU from a stick of make-usb.sh --with-disk with a
// computer's NVMe disk next to it (tests/installdisk.py), or from that disk alone.  `opt/deso/phase` =
// "install <step>"; the NVMe disk is mostly one of another maker for DeSo OS (QEMU's `use-intel-id`), so
// everything goes the way of a real SSD.
//
// From the stick (init and usbd run, the stick's ESP is /usb0):
//   try       desoinstall through the shell with both right answers – it must refuse; what it said
//             goes to the log, the script knows which reason must be there
//   noerase    the disk's name, then "erase" instead of ERASE: not confirmed; what was found is logged
//   live      refusals without another disk image: wrong name, no answer, a pipe instead of the
//             keyboard, the stick or nothing as the target, a partition in use; INSTALL_* from the
//             shell's process, from another program with the handle, from a copy of desoinstall;
//             the sealed programs of /bin changed, removed, replaced
//   install   the installation; an old DeSoFS mounted and unused is unmounted by it
//   busy      desoinstall killed half-way: everything let go; then another one, held half-way
//             while every other way of writing to its partitions is tried; then it goes on to its end
//   stop X    a power loss at step X (K1–K7 in the kernel, P1 / P2 in the program)
//   oldcopy   the copy of the old boot sector reads back unchanged: the installation ends there
// RECOVERY TEST (tests/recovery-test.sh), from the stick next to a disk that was installed and then harmed:
//   repair       desoinstall --repair with both right answers; what it said about the versions is logged
//   tryrepair    the same – it must refuse, nothing changed
//   norepair     the disk's name, then "repair": not confirmed
//   repair stop X  a power loss at step X of a repair
//   copy         the first half of `files`: mounted to read, a file copied to the stick's /disk
//   nodisk       a stick without a "DeSo system": no /disk at all
//   files        a damaged superblock, by the guide: mounted, a file copied to the stick's /disk,
//                check, repair; nothing can be written to the disk before and after
//   nofiles      both superblocks damaged: repair refuses
//   restore      the snapshot "before" brought back
//   held X       "repair" / "restore" of files, or a snapshot's "create" / "delete", held between its claim
//                and its first write: everybody else at the partition; killed there; ended by an
//                error – the claim and the grant gone every time
//   nosnap       a snapshot made or deleted from the stick on the locked disk: refused
//   sound        `desofs check` of the disk's volume: no error
// From the installed disk:
//   first     slot A, /disk read-write from the disk started from; a write outside the two
//             partitions refused by the partition and by the driver; a file written
//   again     that file is there [with the stick connected /disk stays the disk's]
//   gone      a new /disk: that file is not there
//   other     "DeSo system" on another disk: /disk is still the start disk's
//   seed      a file, a second one, the snapshot "before", the second file removed
//   kept      the first file is there, the second not      restored   both are there
//   esp       /esp closed to every program
//   late X    a command sent and not waited for (data, flush, sb, flush2, read): the disk is off, nobody
//             touches its memory; `stuck`: the controller does not even stop
//   after     the start after that: a file is the old one or the new one, whole
//   halt      a file written, then `halt`; reboot – the same with `reboot`
//   busyhalt  the same while others write all the time
//   counted   the start after that: the files of those writers, each whole
//   unsafe    the partition table is not sound: the system runs, nothing can be written to the disk

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::block::{self, gpt};
use crate::fs::DiskMount;
use crate::time::ticks;
use crate::userspace::syscalls::ERROR_ACCESS_DENIED;
use crate::userspace::*;
use crate::{bootab, install, sched, serial_println};

macro_rules! check {
    ($c:expr, $($a:tt)*) => {
        if !$c {
            return Err(alloc::format!($($a)*));
        }
    };
}

type Res<T> = Result<T, String>;

const DISK: &str = "nvme0n1";
const MARK: &str = "/disk/install-mark";
const ANSWERS: &str = "nvme0n1\nERASE\n";
const STOP: &str = "/tmp/desoinstall-stop";
const HANG: &str = "/tmp/desoinstall-hang";
fn wait_for(ms: u64, cond: impl Fn() -> bool) -> bool {
    let end = ticks() + ms;
    while !cond() {
        if ticks() > end {
            return false;
        }
        crate::time::sleep_ms(5);
    }
    true
}

/// The shell with a script on its input and the SYSCTL handle in slot 4 (as init gives it).
fn shell_opts(script: &str) -> SpawnOptions {
    SpawnOptions { stdin: Some(script.as_bytes().to_vec()), capture: true, hw_root: true, sysctl: true, ..SpawnOptions::default() }
}

fn start_shell(script: &str) -> Res<sched::TaskId> {
    exec("/bin/sh", &["sh"], "/", &shell_opts(script)).map_err(|_| String::from("cannot start /bin/sh"))
}

fn finish(id: sched::TaskId, ms: u64) -> Res<String> {
    if !wait_for(ms, || sched::task_info(id).is_none()) {
        let _ = sched::request_exit(id);
        return Err(String::from("the shell did not finish"));
    }
    let t = String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned();
    for l in t.lines().filter(|l| !l.trim().is_empty()) {
        serial_println!("[INSTALL TEST] | {}", l);
    }
    Ok(t)
}

fn shell(script: &str) -> Res<String> {
    finish(start_shell(script)?, 150_000)
}

/// desoinstall on the disk, with these answers.
fn desoinstall(answers: &str) -> Res<String> {
    shell(&alloc::format!("desoinstall {}\n{}", DISK, answers))
}

fn part(kind: &str, name: &str) -> Res<usize> {
    let disk = block::find(DISK).ok_or("no NVMe disk")?;
    block::partitions_of(disk)
        .into_iter()
        .find(|&i| block::partition_kind(i) == Some(kind) && block::partition_id(i).is_some_and(|p| p.0 == name))
        .ok_or_else(|| alloc::format!("no partition {}", name))
}

fn boot_part() -> Res<usize> {
    part(gpt::ESP_NAME, gpt::DESO_BOOT_NAME)
}

fn system_part() -> Res<usize> {
    part(gpt::DESO_SYSTEM_NAME, gpt::DESO_SYSTEM_NAME)
}

fn stop_file(what: Option<&str>) {
    let _ = crate::fs::remove(STOP);
    let _ = crate::fs::remove(HANG);
    if let Some(w) = what {
        let _ = crate::fs::write_file(STOP, w.as_bytes());
    }
}

/// `run` while init and usbd serve the stick this system started from.
fn with_stick(run: impl FnOnce() -> Res<String>) -> Res<String> {
    block::usbdisk::AUTO.store(true, core::sync::atomic::Ordering::SeqCst);
    block::usbdisk::changed();
    let _ = crate::fs::remove("/tmp/usbw-done");
    let opts = SpawnOptions { stdin: Some(Vec::new()), capture: true, hw_root: true, sysctl: true, input: true, blk: true, ..SpawnOptions::default() };
    let id = exec("/bin/init", &["init", "test", "/bin/usbtest", "hold"], "/", &opts).map_err(|_| String::from("cannot start init"))?;
    let up = wait_for(60_000, || block::ublk::list().iter().any(|s| s.probed()) && crate::fs::stat("/usb0").is_ok());
    // The usb-disks task decides about /disk once the sticks were quiet for a while.
    crate::time::sleep_ms(block::usbdisk::SETTLE_MS + 1000);
    let r = if up { run() } else { Err(String::from("the stick did not appear (/usb0)")) };
    block::usbdisk::AUTO.store(false, core::sync::atomic::Ordering::SeqCst);
    let _ = crate::fs::write_file("/tmp/usbw-done", b"1");
    if !wait_for(30_000, || sched::task_info(id).is_none()) {
        let _ = sched::request_exit(id);
    }
    r
}

/// The whole installation; Ok – what was on the partitions before.
fn installed() -> Res<String> {
    let t = desoinstall(ANSWERS)?;
    check!(t.contains("desoinstall: done - "), "desoinstall did not finish");
    check!(install::test_holder() == 0, "the partitions are still held");
    for p in [boot_part()?, system_part()?] {
        check!(!block::is_claimed(p) && crate::fs::mounts_of_disk(p).is_empty(), "disk {} is still claimed or mounted", p);
    }
    Ok(found(&t))
}

fn found(t: &str) -> String {
    let line = |key: &str| t.lines().find_map(|l| l.split_once(key)).map(|p| p.1.trim().to_string()).unwrap_or_default();
    alloc::format!("was on DeSo boot: {}; on DeSo system: {}", line("Now on \"DeSo boot\":"), line("Now on \"DeSo system\":"))
}

/// Every write to `p` from outside must fail; `what` says who.
fn no_write(p: usize, what: &str) -> Res<()> {
    let sectors = block::with_device(p, |d| d.sector_count()).map_err(|e| e.to_string())?;
    for lba in [0, sectors / 2, sectors - 1] {
        let r = block::write(p, lba, &[0x55; 512]);
        check!(r.is_err(), "{}: a write to disk {} sector {} went through", what, p, lba);
    }
    Ok(())
}

fn live() -> Res<String> {
    let (boot, system) = (boot_part()?, system_part()?);
    let t = shell("desoinstall\n")?;
    check!(t.contains("can be installed on: desoinstall nvme0n1"), "the list does not offer the disk");
    for (answers, why) in [("nvme0\nERASE\n", "not confirmed"), ("nvme0n1\nyes\n", "not confirmed"), ("nvme0n1\n", "not confirmed"), ("", "not confirmed")] {
        let t = desoinstall(answers)?;
        check!(t.contains(why) && !t.contains("preparing"), "answers {:?}: no refusal", answers);
    }
    let stick = block::ublk::list().iter().map(|s| s.name.clone()).next().unwrap_or_default();
    for target in [stick.as_str(), "nvme0n1p3", "nvme7n1", "0"] {
        let t = shell(&alloc::format!("desoinstall {}\n{}\nERASE\n", target, target))?;
        check!(t.contains("not an internal NVMe disk"), "target {:?}: no refusal", target);
    }
    // The answers from a pipe.
    crate::fs::write_file("/tmp/answers", ANSWERS.as_bytes()).map_err(|e| e.to_string())?;
    let t = shell("cat /tmp/answers | desoinstall nvme0n1\n")?;
    check!(t.contains("on the keyboard"), "answers from a pipe: no refusal");
    // A partition somebody uses.
    check!(matches!(crate::fs::mount_disk(system, "/old"), DiskMount::DeSoFs(_)), "the old DeSoFS cannot be mounted");
    let pin = crate::fs::MountPin::take("/old");
    let t = desoinstall(ANSWERS)?;
    check!(t.contains("in use by 1 program"), "a partition in use: no refusal");
    drop(pin);
    // Who may ask: not a process of another program, with or without the handle.
    let disk = block::find(DISK).unwrap_or(0) as u64;
    for (op, arg) in [(install::CHECK, 0), (install::CHECK, disk + 1), (install::REPAIR_CHECK, disk + 1), (install::BEGIN, disk + 1), (install::END, 0)] {
        let r = install::sysctl(op, arg, sched::current_id() as u64, false);
        check!(matches!(r, Err((ERROR_ACCESS_DENIED, _))), "INSTALL action {} from another program: {:?}", op, r);
    }
    let r = install::sysctl(install::BEGIN, disk + 1, 1 << 40, true);
    check!(matches!(r, Err((ERROR_ACCESS_DENIED, _))), "BEGIN without CHECK: {:?}", r);
    let t = shell("cp /bin/desoinstall /tmp/desoinstall\n/tmp/desoinstall\n")?;
    check!(t.contains("no SYSCTL handle"), "a copy got the SYSCTL handle from the shell");
    let id = exec("/tmp/desoinstall", &["desoinstall"], "/", &shell_opts("")).map_err(|_| String::from("cannot start the copy"))?;
    let t = finish(id, 30_000)?;
    check!(t.contains("only /bin/desoinstall installs"), "a copy with the SYSCTL handle was heard");
    // The programs stay what they are, and none is added.
    for (name, _) in crate::initrd::FILES {
        let p = alloc::format!("/bin/{}", name);
        let p = p.as_str();
        let before = crate::fs::read_file(p).map_err(|e| alloc::format!("{}: {}", p, e))?;
        let tries = [
            ("write", crate::fs::write_file(p, b"x").is_err()),
            ("append", crate::fs::append_file(p, b"x").is_err()),
            ("truncate", crate::fs::truncate(p, 0).is_err()),
            ("remove", crate::fs::remove(p).is_err()),
            ("rename", crate::fs::rename(p, "/bin/moved").is_err()),
            ("replace", crate::fs::rename("/tmp/desoinstall", p).is_err()),
        ];
        for (what, refused) in tries {
            check!(refused, "{} of {} went through", what, p);
        }
        check!(crate::fs::read_file(p).is_ok_and(|b| b == before), "{} changed", p);
    }
    check!(crate::fs::rename("/bin", "/bin2").is_err(), "/bin renamed");
    check!(crate::fs::write_file("/bin/new", b"x").is_err() && crate::fs::mkdir("/bin/dir").is_err(), "something new in /bin");
    check!(crate::fs::mount("/bin", alloc::boxed::Box::new(crate::fs::ramfs::RamFs::new())).is_err(), "something mounted over /bin");
    shell("cp /bin/hello /bin/usbd\ncp /bin/hello /bin/new\nrm /bin/netd\ntouch /etc/services/new.svc\n")?;
    check!(crate::fs::stat("/bin/new").is_err() && crate::fs::stat("/bin/netd").is_ok() && crate::fs::stat("/etc/services/new.svc").is_err(), "a program changed /bin or /etc/services");
    for p in [boot, system] {
        check!(!block::is_claimed(p), "disk {} claimed by a refused installation", p);
    }
    Ok(String::from("wrong or missing answers, other targets, a pipe, a partition in use, other programs, copies: refused; no program of /bin can be changed, none added"))
}

/// Everything another process can do to the partitions while an installation holds them.
fn attack(boot: usize, system: usize) -> Res<()> {
    let disk = block::find(DISK).ok_or("no disk")?;
    check!(crate::fs::stat(install::TARGET).is_err() && crate::fs::write_file("/target/EFI/DESO/STATE", b"x").is_err(), "{} exists for others", install::TARGET);
    no_write(boot, "during the installation")?;
    no_write(system, "during the installation")?;
    for p in [boot, system] {
        let start = block::partition_id(p).map(|i| i.2).unwrap_or(0);
        let r = block::write(disk, start + 8, &[0x55; 512]);
        check!(r.is_err(), "a write to the whole disk reached partition disk {}", p);
        let m = crate::fs::mount_disk(p, "/m");
        check!(matches!(m, DiskMount::Nothing(_)), "disk {} mounted during the installation: {:?}", p, m);
        for cmd in ["format", "repair"] {
            let t = shell(&alloc::format!("desofs {} {} yes\n", cmd, p))?;
            // "Not a DeSoFS volume": the repair of a FAT32 partition ends there, before any write.
            let refused = ["the disk is busy", "is being installed", "not a DeSoFS volume"].iter().any(|why| t.contains(why));
            check!(refused, "desofs {} {} went through", cmd, p);
        }
        shell(&alloc::format!("desofs mount {}\n", p))?;
        check!(crate::fs::mounts_of_disk(p).iter().all(|m| m == install::TARGET), "disk {} mounted by desofs mount", p);
    }
    let t = shell(&alloc::format!("desofs format {} yes\n", disk))?;
    check!(t.contains("nothing changed"), "desofs format of the whole disk went through");
    let t = desoinstall(ANSWERS)?;
    check!(t.contains("another installation is running"), "a second installation: no refusal");
    let t = shell("desoupdate /usb0/EFI/BOOT/BOOTX64.EFI /usb0/EFI/DESO/KERNEL.SIG\n")?;
    check!(t.contains("not an A/B start"), "desoupdate during an installation: no refusal");
    Ok(())
}

/// "DeSo system" while `desofs repair` or `snapshot restore` works on it with its writes granted.
fn attack_files(system: usize) -> Res<()> {
    let disk = block::find(DISK).ok_or("no disk")?;
    no_write(system, "while its files are repaired")?;
    let start = block::partition_id(system).map(|i| i.2).unwrap_or(0);
    check!(block::write(disk, start + 8, &[0x55; 512]).is_err(), "a write to the whole disk reached it");
    let m = crate::fs::mount_disk(system, "/m");
    check!(matches!(m, DiskMount::Nothing(_)), "it was mounted: {:?}", m);
    for cmd in ["format {} yes", "check {}", "repair {} yes", "snapshot restore {} before yes", "snapshot create {} other", "snapshot delete {} before yes", "mount {}"] {
        let cmd = cmd.replace("{}", &system.to_string());
        let t = shell(&alloc::format!("desofs {}\n", cmd))?;
        check!(["busy", "being checked", "in use by another disk"].iter().any(|w| t.contains(w)), "desofs {} went through", cmd);
    }
    check!(crate::fs::mounts_of_disk(system).is_empty(), "it is mounted");
    for option in ["", "--repair "] {
        let t = shell(&alloc::format!("desoinstall {}{}\nnvme0n1\nERASE\n", option, DISK))?;
        check!(t.contains("is busy") && !t.contains("preparing"), "desoinstall {}: no refusal", option);
    }
    Ok(())
}

/// Nothing is left of a repair or a restore of files: not its claim, not its grant.
fn let_go(system: usize, what: &str) -> Res<()> {
    check!(!block::is_claimed(system), "{}: the partition is still held", what);
    check!(crate::fs::mounts_of_disk(system).is_empty(), "{}: the partition is still mounted", what);
    if block::find(DISK).is_some_and(block::is_read_only) {
        no_write(system, what)?;
    }
    Ok(())
}

fn held(op: &str) -> Res<String> {
    const HOLD: &str = "/tmp/desofs-hold";
    const HELD: &str = "/tmp/desofs-held";
    let system = system_part()?;
    let (cmd, done) = match op {
        "repair" => (alloc::format!("desofs repair {} yes\n", system), "- done"),
        "restore" => (alloc::format!("desofs snapshot restore {} before yes\n", system), "back to snapshot before"),
        "create" => (alloc::format!("desofs snapshot create {} held\n", system), "snapshot held created"),
        _ => (alloc::format!("desofs snapshot delete {} before yes\n", system), "snapshot before deleted"),
    };
    let paused = || -> Res<sched::TaskId> {
        let _ = crate::fs::remove(HELD);
        crate::fs::write_file(HOLD, op.as_bytes()).map_err(|e| e.to_string())?;
        let id = start_shell(&cmd)?;
        check!(wait_for(60_000, || crate::fs::stat(HELD).is_ok()), "desofs {} never got there", op);
        Ok(id)
    };
    let_go(system, "before")?;
    // Everybody else, then to its end.
    let id = paused()?;
    let r = attack_files(system);
    let _ = crate::fs::remove(HOLD);
    let t = finish(id, 120_000)?;
    r?;
    check!(t.contains(done), "desofs {} did not end well", op);
    let_go(system, "after its end")?;
    // Killed.
    let id = paused()?;
    let _ = sched::request_exit(id);
    check!(wait_for(60_000, || sched::task_info(id).is_none()), "a killed desofs {} did not end", op);
    let _ = crate::fs::remove(HOLD);
    let_go(system, "after a kill")?;
    // An error: nothing to repair any more, no such snapshot, that name again.
    let t = shell(&cmd.replace("before", "none"))?;
    check!(["nothing to repair", "no snapshot named", "already exists"].iter().any(|w| t.contains(w)), "no error");
    let_go(system, "after an error")?;
    sound()?;
    Ok(alloc::format!("desofs {}: attacked from every side, killed, ended by an error - its partition held to the end, no write left given", op))
}

fn sound() -> Res<String> {
    let t = shell(&alloc::format!("desofs check {}\n", system_part()?))?;
    check!(t.contains("result: 0 errors"), "the volume is not sound");
    Ok(String::from("desofs check: 0 errors"))
}

/// The guide's first step: the volume to read, a file copied to the stick this system started from.
fn copy() -> Res<String> {
    let system = system_part()?;
    let_go(system, "before")?;
    let t = shell(&alloc::format!("desofs mount {}\n", system))?;
    check!(t.contains("mounted at /desofs"), "the damaged volume does not mount");
    let own = crate::fs::mounted_disk("/disk").and_then(|d| block::with_device(d, |d| d.parent()).ok().flatten());
    check!(own.is_some() && own != block::find(DISK), "/disk is not the stick's");
    check!(crate::fs::write_file("/desofs/new", b"x").is_err(), "a file written to the locked disk");
    shell("cp /desofs/keep /disk/keep\n")?;
    let copy = crate::fs::read_file("/disk/keep").map_err(|e| e.to_string())?;
    check!(copy == pattern(), "the copy of the file differs");
    shell("desofs unmount\n")?;
    let_go(system, "after the copy")?;
    Ok(String::from("mounted to read, a file copied to the stick's /disk"))
}

/// The guide's order: a copy first, then the repair.
fn files() -> Res<String> {
    copy()?;
    let system = system_part()?;
    let t = shell(&alloc::format!("desofs check {}\n", system))?;
    check!(t.contains("ERROR"), "desofs check sees no damage");
    let t = shell(&alloc::format!("desofs repair {}\n", system))?;
    check!(t.contains("To continue type") && t.contains("Copy important files first"), "desofs repair without yes");
    let_go(system, "after a plan")?;
    let t = shell(&alloc::format!("desofs repair {} yes\n", system))?;
    check!(t.contains("- done"), "desofs repair");
    let_go(system, "after the repair")?;
    Ok(String::from("mounted to read, a file copied to the stick, check, repair; no write to the disk before and after"))
}

/// The content of the file a repair must not lose.
fn pattern() -> Vec<u8> {
    (0..300_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect()
}

/// Every way a program has to change something on /esp; `when` – for the message.
pub fn esp_closed(when: &str) -> Res<()> {
    let list = || -> Vec<(String, u64)> {
        let mut v = Vec::new();
        for dir in ["/esp", "/esp/EFI", "/esp/EFI/BOOT", "/esp/EFI/DESO"] {
            v.extend(crate::fs::read_dir(dir).unwrap_or_default().into_iter().map(|e| (alloc::format!("{}/{}", dir, e.name), e.size)));
        }
        v
    };
    let sig = "/esp/EFI/DESO/A.SIG";
    let sel = "/esp/EFI/BOOT/BOOTX64.EFI";
    let sum = |p: &str| crate::fs::read_file(p).map(|b| crate::desocrypto::sha256::sha256(&b)).map_err(|e| alloc::format!("{}: {}", p, e));
    let before = (list(), sum(sig)?, sum(sel)?);
    check!(before.0.len() > 6, "/esp is not the installed one: {:?}", before.0);
    shell("cp /bin/hello /esp/new\ntouch /esp/new2\nmkdir /esp/dir\nrm /esp/EFI/DESO/A.SIG\ncp /bin/hello /esp/EFI/BOOT/BOOTX64.EFI\nmv /esp/EFI/DESO/A.SIG /esp/EFI/DESO/C.SIG\necho x > /esp/EFI/DESO/A.SIG\necho x >> /esp/EFI/BOOT/BOOTX64.EFI\n")?;
    let after = (list(), sum(sig)?, sum(sel)?);
    check!(before == after, "{}: a program changed /esp: {:?} -> {:?}", when, before.0, after.0);
    Ok(())
}

fn repair(answers: &str) -> Res<String> {
    shell(&alloc::format!("desoinstall --repair {}\n{}", DISK, answers))
}

/// What a repair said about the versions.
fn versions(t: &str) -> String {
    let warn = if t.contains("is OLDER than") { "WARNING older" } else if t.contains("is not known") { "WARNING unknown" } else { "no warning" };
    let slot = |s: &str| t.lines().find_map(|l| l.split_once(&alloc::format!("slot {}: ", s))).map(|p| p.1.split(' ').next().unwrap_or("").to_string()).unwrap_or_default();
    alloc::format!("slot A {}, slot B {}, {}", slot("A"), slot("B"), warn)
}

fn repaired() -> Res<String> {
    let system = system_part()?;
    let t = repair("nvme0n1\nREPAIR\n")?;
    check!(t.contains("desoinstall: done - "), "desoinstall --repair did not finish");
    check!(t.contains("\"DeSo system\" with your files is NOT touched"), "it does not say what it touches");
    check!(install::test_holder() == 0, "the partition is still held");
    let boot = boot_part()?;
    check!(!block::is_claimed(boot) && crate::fs::mounts_of_disk(boot).is_empty(), "\"DeSo boot\" is still claimed or mounted");
    if block::find(DISK).is_some_and(block::is_read_only) {
        no_write(boot, "after a repair")?;
    }
    let_go(system, "after a repair of the start")?;
    Ok(alloc::format!("{}; {}", found(&t).split("; on DeSo system").next().unwrap_or(""), versions(&t)))
}

fn busy() -> Res<String> {
    let (boot, system) = (boot_part()?, system_part()?);
    let paused = || -> Res<sched::TaskId> {
        stop_file(Some("P1"));
        let id = start_shell(&alloc::format!("desoinstall {}\n{}", DISK, ANSWERS))?;
        check!(wait_for(150_000, || crate::fs::stat(HANG).is_ok() || sched::task_info(id).is_none()), "desoinstall never got half-way");
        check!(crate::fs::stat(HANG).is_ok(), "desoinstall ended early: {}", finish(id, 1)?);
        Ok(id)
    };
    let id = paused()?;
    let holder = install::test_holder();
    check!(holder != 0, "nobody holds the partitions");
    let _ = sched::request_exit(holder as sched::TaskId);
    check!(wait_for(20_000, || install::test_holder() == 0), "a killed desoinstall still holds the partitions");
    finish(id, 20_000)?;
    for p in [boot, system] {
        check!(!block::is_claimed(p) && crate::fs::mounts_of_disk(p).is_empty(), "disk {} not free after a kill", p);
    }
    let locked = block::find(DISK).is_some_and(block::is_read_only);
    if locked {
        no_write(boot, "after a killed installation")?;
        no_write(system, "after a killed installation")?;
    }
    let id = paused()?;
    let r = attack(boot, system);
    stop_file(None);
    let t = finish(id, 150_000)?;
    r?;
    check!(t.contains("desoinstall: done - "), "the installation did not end well after all the attempts");
    if locked {
        no_write(boot, "after the installation")?;
        no_write(system, "after the installation")?;
    }
    Ok(String::from("killed half-way: all let go; the next one held its partitions against every other write, format, repair, mount and installation, and finished"))
}

fn stop(at: &str, command: &str) -> Res<String> {
    let program = at.starts_with('P');
    if program {
        stop_file(Some(at));
    } else {
        install::test_stop_at(at);
    }
    let id = start_shell(command)?;
    // The kernel says "POWER OFF at K…" itself.
    wait_for(150_000, || crate::fs::stat(HANG).is_ok() || sched::task_info(id).is_none());
    if program && crate::fs::stat(HANG).is_ok() {
        serial_println!("[INSTALL TEST] POWER OFF at {} - tests/install-test.sh kills QEMU now", at);
        crate::time::sleep_ms(120_000);
    }
    finish(id, 1000)?;
    Err(alloc::format!("desoinstall never reached {}", at))
}

/// /disk is the read-write DeSoFS of the disk this system started from.
fn own_disk() -> Res<usize> {
    check!(bootab::slot() == bootab::state::SLOT_A, "started slot {}, not A", bootab::slot());
    let boot = bootab::boot_partition().map_err(|e| e.1)?;
    let disk = block::with_device(boot, |d| d.parent()).ok().flatten();
    let mounted = crate::fs::mounted_disk("/disk").ok_or("no /disk")?;
    check!(block::with_device(mounted, |d| d.parent()).ok().flatten() == disk, "/disk (disk {}) is not on the start's disk", mounted);
    check!(block::partition_id(mounted).is_some_and(|p| p.0 == "DeSo system"), "/disk is not \"DeSo system\"");
    check!(!crate::fs::is_read_only(MARK), "/disk is read-only");
    check!(crate::fs::esp_disk() == Some(boot), "/esp is not the start's partition");
    Ok(mounted)
}

fn first() -> Res<String> {
    let system = own_disk()?;
    check!(crate::fs::stat(MARK).is_err(), "{} exists on a new disk", MARK);
    crate::fs::write_file(MARK, b"kept").map_err(|e| alloc::format!("{}: {}", MARK, e))?;
    let disk = block::with_device(system, |d| d.parent()).ok().flatten().unwrap_or(0);
    if block::is_read_only(disk) {
        // Behind "DeSo system" the disk belongs to others: the partition refuses, and with its own
        // check switched off the driver does.
        let sectors = block::with_device(system, |d| d.sector_count()).unwrap_or(0);
        let b = [0x55u8; 1024];
        let outside = |what: &str| -> Res<()> {
            for lba in [sectors - 1, sectors, sectors + 2048] {
                let r = block::write(system, lba, &b);
                check!(r.is_err(), "{}: a write at sector {} of {} went through", what, lba, sectors);
            }
            Ok(())
        };
        outside("the partition's check")?;
        block::TEST_SKIP_PARTITION_CHECK.store(true, core::sync::atomic::Ordering::SeqCst);
        let r = outside("the driver's check");
        block::TEST_SKIP_PARTITION_CHECK.store(false, core::sync::atomic::Ordering::SeqCst);
        r?;
        for lba in [0, 1, 34, 2048] {
            check!(block::write(disk, lba, &b).is_err(), "a write to the whole locked disk at sector {} went through", lba);
        }
        for p in block::partitions_of(disk).into_iter().filter(|&p| p != system && Some(p) != crate::fs::esp_disk()) {
            no_write(p, "somebody else's partition")?;
        }
        check!(block::control(disk, block::Control::Allow { start: 2048, len: 8 }).is_err(), "a third range was allowed");
    }
    Ok(alloc::format!("slot A, /disk = \"DeSo system\" (disk {}) read-write, a file written; {}", system, if block::is_read_only(disk) { "every write outside the two partitions refused, twice" } else { "the disk is not locked" }))
}

const STATE: &str = "/disk/state";

fn state(new: bool) -> Vec<u8> {
    alloc::vec![if new { b'n' } else { b'o' }; 9000]
}

/// A command sent to the disk and not waited for: the disk is off from then on.
fn late(kind: &str) -> Res<String> {
    use crate::drivers::nvme::test;
    let system = own_disk()?;
    let disk = block::find(DISK).ok_or("no disk")?;
    let sum = || block::control(disk, block::Control::MemorySum).map_err(|e| e.to_string());
    crate::fs::write_file(STATE, &state(false)).map_err(|e| e.to_string())?;
    crate::fs::write_file("/disk/state.new", &state(true)).map_err(|e| e.to_string())?;
    let start = ticks();
    test::STUCK.store(kind == "stuck", core::sync::atomic::Ordering::SeqCst);
    // The steps of a rename, one commit: the new blocks, a flush, the superblock, a flush.
    test::make_late(match kind {
        "data" | "stuck" => "W",
        "flush" => "F",
        "sb" => "FW",
        "flush2" => "FWF",
        "read" => "R",
        _ => return Err(String::from("which command?")),
    });
    let mut b = [0u8; 4096];
    let r = if kind == "read" { block::read(system, 64, &mut b).map_err(|e| e.to_string()) } else { crate::fs::rename("/disk/state.new", STATE).map_err(|e| e.to_string()) };
    check!(r.is_err(), "it was reported as done");
    let took = ticks() - start;
    let off = block::with_device(disk, |d| d.description()).map_err(|e| e.to_string())?;
    check!(off.contains("OFF UNTIL THE NEXT START"), "the disk works on after a command it did not finish");
    check!(took < 20_000, "{} ms until the error", took);
    check!(test::bus_master() == (kind != "stuck"), "the controller's access to memory: {}", test::bus_master());
    let before = sum()?;
    for round in 0..20u8 {
        check!(crate::fs::write_file(STATE, &[round; 5000]).is_err(), "a file was written afterwards");
        check!(crate::fs::write_file("/disk/more", &[round; 100]).is_err(), "a new file afterwards");
        check!(block::read(disk, round as u64, &mut b).is_err(), "a read went on");
        check!(block::write(system, 64, &[round; 4096]).is_err(), "a write went on");
        crate::time::sleep_ms(20);
    }
    check!(sum()? == before, "the disk's memory was used again");
    if kind == "read" {
        check!(test::refused().is_err(), "a controller of an unknown kind was taken");
        check!(!test::bus_master(), "a controller that fails while it is set up keeps its access to memory");
    }
    Ok(alloc::format!("{} – an error after {} ms, the disk off, 80 more attempts refused, its memory untouched", kind, took))
}

fn after() -> Res<String> {
    own_disk()?;
    let b = crate::fs::read_file(STATE).map_err(|e| e.to_string())?;
    check!(b == state(false) || b == state(true), "{} is neither the old nor the new one ({} bytes)", STATE, b.len());
    Ok(alloc::format!("{} is the {} one, whole", STATE, if b == state(true) { "new" } else { "old" }))
}

/// Writers of `busyhalt`: what each was told is saved, and writes past the file system.
const WRITERS: usize = 4;
static ACKS: [core::sync::atomic::AtomicU64; WRITERS] = [const { core::sync::atomic::AtomicU64::new(0) }; WRITERS];
static RAW: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

fn numbered(n: u64) -> Vec<u8> {
    n.to_le_bytes().repeat(700)
}

fn writer_task(w: usize) {
    use core::sync::atomic::Ordering::SeqCst;
    for n in 1u64.. {
        if crate::fs::write_file(&alloc::format!("/disk/w{}", w), &numbered(n)).is_ok() {
            ACKS[w].store(n, SeqCst);
        }
        crate::sched::yield_now();
    }
}

/// Writes a sector of somebody's own partition with what is already there, again and again.
fn raw_task(part: usize) {
    let last = block::with_device(part, |d| d.sector_count()).unwrap_or(1) - 1;
    let mut b = [0u8; 512];
    loop {
        if block::read(part, last, &mut b).is_ok() && block::write(part, last, &b).is_ok() {
            RAW.fetch_add(1, core::sync::atomic::Ordering::SeqCst);
        }
        crate::time::sleep_ms(1);
    }
}

/// A file system that cannot write its buffers, and one that says when it did.
struct Buffers {
    fails: bool,
}

impl crate::fs::FileSystem for Buffers {
    fn kind(&self) -> &'static str {
        "buffers"
    }
    fn source(&self) -> String {
        String::from("test")
    }
    fn stat(&mut self, _: &str) -> crate::fs::Result<crate::fs::Metadata> {
        Err(crate::fs::FsError::NotFound)
    }
    fn read_dir(&mut self, _: &str) -> crate::fs::Result<Vec<crate::fs::DirEntry>> {
        Ok(Vec::new())
    }
    fn read(&mut self, _: &str, _: u64, _: &mut [u8]) -> crate::fs::Result<usize> {
        Err(crate::fs::FsError::NotFound)
    }
    fn write(&mut self, _: &str, _: u64, _: &[u8]) -> crate::fs::Result<usize> {
        Err(crate::fs::FsError::NotFound)
    }
    fn truncate(&mut self, _: &str, _: u64) -> crate::fs::Result<()> {
        Err(crate::fs::FsError::NotFound)
    }
    fn create(&mut self, _: &str) -> crate::fs::Result<()> {
        Err(crate::fs::FsError::NotFound)
    }
    fn mkdir(&mut self, _: &str) -> crate::fs::Result<()> {
        Err(crate::fs::FsError::NotFound)
    }
    fn remove(&mut self, _: &str) -> crate::fs::Result<()> {
        Err(crate::fs::FsError::NotFound)
    }
    fn stats(&mut self) -> Option<crate::fs::FsStats> {
        None
    }
    fn sync(&mut self) -> crate::fs::Result<()> {
        if self.fails {
            return Err(crate::fs::FsError::ReadOnly);
        }
        serial_println!("[INSTALL TEST] the file system after the failing one: written");
        Ok(())
    }
}

/// The end of this system by `command`; the script sees what comes after.
fn goes_down(command: &str, busy: bool) -> Res<String> {
    own_disk()?;
    crate::fs::write_file(STATE, &state(true)).map_err(|e| e.to_string())?;
    for (at, fails) in [("/bad", true), ("/good", false)] {
        let _ = crate::fs::mkdir(at);
        crate::fs::mount(at, alloc::boxed::Box::new(Buffers { fails })).map_err(|e| e.to_string())?;
    }
    if busy {
        WATCH.store(true, core::sync::atomic::Ordering::SeqCst);
        for w in 0..WRITERS {
            sched::spawn("busyhalt", writer_task, w)?;
        }
        sched::spawn("busyhalt-raw", raw_task, boot_part()?)?;
        check!(wait_for(60_000, || ACKS.iter().chain([&RAW]).all(|a| a.load(core::sync::atomic::Ordering::SeqCst) > 5)), "the writers do not write");
    }
    start_shell(&alloc::format!("{}\n", command))?;
    crate::time::sleep_ms(120_000);
    Err(alloc::format!("{}: the system still runs", command))
}

/// The CPU on which `halt` is to end: 0 has the clock, so the others notice; 1 – the other way round.
pub fn halt_cpu() -> Option<usize> {
    match crate::selftest::install() {
        Some("halt") => Some(0),
        Some("halt 1") => Some(1),
        _ => None,
    }
}

/// The clock after a start that had to get it going (kernel/time, `check_start`): it runs as the HPET says.
fn timer() -> Res<String> {
    use crate::arch::x86_64::clock;
    check!(clock::hpet(), "no HPET");
    let (t0, h0) = (ticks(), clock::stamp());
    crate::time::sleep_ms(500);
    let (t, h) = (ticks() - t0, clock::elapsed_us(h0) / 1000);
    check!(t.abs_diff(h) <= 20, "{} ticks in {} ms", t, h);
    Ok(alloc::format!("{} ticks in {} ms", t, h))
}

/// A kernel message while the shell edits a line: the line is below it, whole.
fn prompt() -> Res<String> {
    use crate::console;
    const LINE: &str = "\rdeso:/$ cat /di\x1b[K";
    let rows = || -> Res<Vec<String>> {
        console::with_framebuffer(|fb| {
            let (cols, rows) = (fb.cols.min(40), fb.rows);
            (0..rows).map(|r| (0..cols).map(|c| fb.visible_cell(c, r).ch).collect::<String>().trim_end().to_string()).filter(|l| !l.is_empty()).collect()
        })
        .ok_or_else(|| String::from("no screen"))
    };
    let after = |f: &dyn Fn()| -> Res<Vec<String>> {
        console::with_framebuffer(|fb| fb.write_bytes(b"\x1b[2J\x1b[H"));
        f();
        let r = rows();
        console::set_input_line(None);
        console::write_str("\n");
        r
    };
    let is_message = |l: &str, m: &str| l.starts_with('[') && l.ends_with(m);
    // 1. The message comes while the shell waits.
    let r = after(&|| {
        console::write_str(LINE);
        console::wait_with_line(Some(LINE.to_string()));
        serial_println!("first message");
        serial_println!("second message");
    })?;
    check!(r.len() == 3 && is_message(&r[0], "first message") && is_message(&r[1], "second message") && r[2] == "deso:/$ cat /di", "while it waits: {:?}", r);
    // 2. It comes between the line printed and the wait.
    let r = after(&|| {
        console::write_str(LINE);
        serial_println!(" a message too early");
        console::wait_with_line(Some(LINE.to_string()));
    })?;
    check!(r.len() == 2 && r[1] == "deso:/$ cat /di", "too early: {:?}", r);
    // 3. The line is locked (as in an NMI that interrupted its owner): printed, without waiting.
    let r = after(&|| {
        console::test_line_locked(|| serial_println!("locked"));
    })?;
    check!(r.len() == 1 && is_message(&r[0], "locked"), "locked: {:?}", r);
    Ok(String::from("the edited line stays below the kernel's messages"))
}

static WATCH: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Called by `halt` and `reboot` between the last sync and the end of the disks.
pub fn closed() {
    use core::sync::atomic::Ordering::SeqCst;
    if !WATCH.load(SeqCst) {
        return;
    }
    let now = || -> Vec<u64> { ACKS.iter().chain([&RAW]).map(|a| a.load(SeqCst)).collect() };
    crate::time::sleep_ms(300);
    let before = now();
    crate::time::sleep_ms(3000);
    let after = now();
    if before == after {
        serial_println!("[INSTALL TEST] closed: saved {:?}, nothing more in 3 s PASS", before);
    } else {
        serial_println!("[INSTALL TEST] FAIL: closed: a write went through after the last sync: {:?} -> {:?}", before, after);
    }
}

fn counted() -> Res<String> {
    own_disk()?;
    let mut t = String::from("saved");
    for w in 0..WRITERS {
        let b = crate::fs::read_file(&alloc::format!("/disk/w{}", w)).map_err(|e| e.to_string())?;
        let n = u64::from_le_bytes(b.get(..8).and_then(|b| b.try_into().ok()).ok_or("an empty file")?);
        check!(b == numbered(n), "/disk/w{} is not whole", w);
        t.push_str(&alloc::format!(" {}", n));
    }
    after()?;
    Ok(t)
}

fn mark() -> Res<String> {
    let system = own_disk()?;
    check!(crate::fs::read_file(MARK).is_ok_and(|b| b == b"kept"), "the file of the first start is not there");
    Ok(alloc::format!("/disk = disk {}, the file of the first start is there", system))
}

fn step(step: &str) -> Res<String> {
    match step {
        "try" => with_stick(|| {
            let t = desoinstall(ANSWERS)?;
            check!(!t.contains("preparing") && !t.contains("done - "), "desoinstall was not refused");
            check!(t.contains("nothing changed"), "no \"nothing changed\"");
            Ok(String::from("refused"))
        }),
        "noerase" => with_stick(|| {
            let t = desoinstall("nvme0n1\nerase\n")?;
            check!(t.contains("not confirmed - nothing changed") && !t.contains("preparing"), "not refused");
            Ok(found(&t))
        }),
        "live" => with_stick(live),
        "install" => with_stick(|| {
            // An old volume that nobody uses is no obstacle.
            let old = system_part()?;
            if crate::fs::desofs::has_marker(old) {
                check!(matches!(crate::fs::mount_disk(old, "/old"), DiskMount::DeSoFs(_)), "the old DeSoFS cannot be mounted");
            }
            installed()
        }),
        "busy" => with_stick(busy),
        "first" => first(),
        "again" => mark(),
        "again stick" => with_stick(|| {
            let t = mark()?;
            let sticks = block::ublk::list().iter().filter(|s| s.disk_part().is_some()).count();
            check!(sticks == 0, "the stick got /disk");
            Ok(alloc::format!("{}, with a DeSo OS stick connected", t))
        }),
        "gone" => {
            own_disk()?;
            check!(crate::fs::stat(MARK).is_err(), "the file of the old system is still there");
            Ok(String::from("a new, empty /disk"))
        }
        "other" => {
            let others = (0..block::count()).filter(|&i| block::partition_kind(i) == Some(gpt::DESO_SYSTEM_NAME)).count();
            check!(others == 2, "{} \"DeSo system\" partitions, expected 2 (two disks)", others);
            mark()
        }
        "unsafe" => {
            check!(bootab::slot() == bootab::state::SLOT_A, "started slot {}, not A", bootab::slot());
            let disk = block::find(DISK).ok_or("no disk")?;
            for p in block::partitions_of(disk) {
                no_write(p, "a disk with an unsound table")?;
            }
            check!(crate::fs::mounted_disk("/disk").is_none() || crate::fs::is_read_only(MARK), "/disk is read-write");
            check!(crate::fs::write_file(MARK, b"new").is_err(), "a file was written to /disk");
            Ok(String::from("the system runs, nothing can be written to its disk"))
        }
        "oldcopy" => with_stick(|| {
            install::TEST_OLD_COPY.store(true, core::sync::atomic::Ordering::SeqCst);
            let t = desoinstall(ANSWERS)?;
            check!(t.contains("the copy of the old boot sector could not be cleared") && !t.contains("done - "), "not noticed");
            Ok(String::from("the copy of the old boot sector still there: noticed, nothing formatted"))
        }),
        "repair" => with_stick(repaired),
        "tryrepair" => with_stick(|| {
            let t = repair("nvme0n1\nREPAIR\n")?;
            check!(!t.contains("preparing") && !t.contains("done - "), "desoinstall --repair was not refused");
            check!(t.contains("nothing changed"), "no \"nothing changed\"");
            Ok(String::from("refused"))
        }),
        "norepair" => with_stick(|| {
            for answers in ["nvme0n1\nrepair\n", "nvme0n1\nERASE\n", "nvme0\nREPAIR\n", "nvme0n1\n"] {
                let t = repair(answers)?;
                check!(t.contains("not confirmed - nothing changed") && !t.contains("preparing"), "answers {:?}: not refused", answers);
            }
            Ok(String::from("wrong answers"))
        }),
        "files" => with_stick(files),
        "copy" => with_stick(copy),
        "nodisk" => with_stick(|| {
            shell("ls /disk\n")?;
            check!(crate::fs::mounted_disk("/disk").is_none() && crate::fs::stat("/disk").is_err(), "/disk is there: {:?}", crate::fs::mounted_disk("/disk"));
            let_go(system_part()?, "the computer's volume")?;
            Ok(String::from("no /disk"))
        }),
        "nofiles" => with_stick(|| {
            let system = system_part()?;
            let t = shell(&alloc::format!("desofs repair {0} yes\ndesofs mount {0}\n", system))?;
            check!(!t.contains("- done") && !t.contains("mounted at"), "a volume without a sound superblock");
            let_go(system, "after a refusal")?;
            Ok(String::from("refused, nothing written"))
        }),
        "restore" => with_stick(|| {
            let system = system_part()?;
            let t = shell(&alloc::format!("desofs snapshot restore {0} before\ndesofs snapshot restore {0} before yes\n", system))?;
            check!(t.contains("Copy important files first") && t.contains("back to snapshot before"), "not restored");
            let_go(system, "after the restore")?;
            Ok(String::from("the snapshot brought back from the stick"))
        }),
        "held repair" => with_stick(|| held("repair")),
        "held restore" => with_stick(|| held("restore")),
        "held create" => with_stick(|| held("create")),
        "held delete" => with_stick(|| held("delete")),
        "sound" => with_stick(sound),
        "nosnap" => with_stick(|| {
            let system = system_part()?;
            let t = shell(&alloc::format!("desofs snapshot create {0} new\ndesofs snapshot delete {0} before yes\n", system))?;
            check!(t.lines().filter(|l| l.contains("read-only")).count() == 2 && !t.contains("created") && !t.contains("deleted"), "not refused");
            let_go(system, "after the refusals")?;
            Ok(String::from("refused, nothing written"))
        }),
        "after" => after(),
        "counted" => counted(),
        "halt" | "halt 1" => goes_down("halt", false),
        "reboot" | "reboot cold" | "reboot firmware" | "reboot keyboard" | "reboot fault" => goes_down("reboot", false),
        "prompt" => prompt(),
        "timer legacy" | "timer pit" => timer(),
        "busyhalt" => goes_down("halt", true),
        s if s.starts_with("late ") => late(&s[5..]),
        "seed" => {
            let system = own_disk()?;
            let w = |p: &str| crate::fs::write_file(p, &pattern()).map_err(|e| alloc::format!("{}: {}", p, e));
            w("/disk/keep")?;
            w("/disk/lost")?;
            let t = shell(&alloc::format!("desofs snapshot create {} before\nrm /disk/lost\nsync\n", system))?;
            check!(t.contains("snapshot before created"), "no snapshot");
            check!(crate::fs::stat("/disk/lost").is_err(), "/disk/lost is still there");
            Ok(String::from("/disk/keep, and /disk/lost only in the snapshot"))
        }
        "kept" | "restored" => {
            own_disk()?;
            check!(crate::fs::read_file("/disk/keep").is_ok_and(|b| b == pattern()), "/disk/keep is lost or changed");
            let lost = crate::fs::read_file("/disk/lost").is_ok_and(|b| b == pattern());
            check!(lost == (step == "restored"), "/disk/lost is there: {}", lost);
            Ok(alloc::format!("slot A, the files are there{}", if lost { ", also the removed one" } else { "" }))
        }
        "esp" => {
            own_disk()?;
            esp_closed("an installed system")?;
            Ok(String::from("no program can change /esp"))
        }
        s if s.starts_with("stop ") => with_stick(|| stop(&s[5..], &alloc::format!("desoinstall {}\n{}", DISK, ANSWERS))),
        s if s.starts_with("repair stop ") => with_stick(|| stop(&s[12..], &alloc::format!("desoinstall --repair {}\nnvme0n1\nREPAIR\n", DISK))),
        _ => Err(alloc::format!("unknown step {:?}", step)),
    }
}

pub fn run(name: &str) {
    serial_println!("[INSTALL TEST] Starting: step {}...", name);
    crate::selftest::begin();
    match step(name) {
        Ok(msg) => {
            serial_println!("[INSTALL TEST] {}: {} PASS", name, msg);
            crate::selftest::pass();
        }
        Err(e) => serial_println!("[INSTALL TEST] FAIL: {}: {}", name, e),
    }
}
