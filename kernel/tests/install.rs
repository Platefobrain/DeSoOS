// INSTALL TEST (tests/install-test.sh): one start of QEMU from a stick of make-usb.sh --with-disk with a
// computer's NVMe disk next to it (tests/installdisk.py), or from that disk alone.  `opt/deso/phase` =
// "install <step>"; with `opt/deso/nvmelock` the NVMe disk is locked like a real one.
//
// From the stick (init and usbd run, the stick's ESP is /usb0):
//   try       desoinstall through the shell with both right answers – it must refuse; what it said
//             goes to the log, the script knows which reason must be there
//   nousun    the disk's name, then "usun" instead of USUN: not confirmed; what was found is logged
//   live      refusals without another disk image: wrong name, no answer, a pipe instead of the
//             keyboard, the stick or nothing as the target, a partition in use; INSTALL_* from the
//             shell's process, from another program with the handle, from a copy of desoinstall;
//             the sealed programs of /bin changed, removed, replaced
//   install   the installation; an old DeSoFS mounted and unused is unmounted by it
//   busy      desoinstall killed half-way: everything let go; then another one, held half-way
//             while every other way of writing to its partitions is tried; then it goes on to its end
//   stop X    a power loss at step X (K1–K7 in the kernel, P1 / P2 in the program)
// From the installed disk:
//   first     slot A, /disk read-write from the disk started from; a write outside the two
//             partitions refused by the partition and by the driver; a file written
//   again     that file is there [with the stick connected /disk stays the disk's]
//   gone      a new /disk: that file is not there
//   other     "DeSo system" on another disk: /disk is still the start disk's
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
const ANSWERS: &str = "nvme0n1\nUSUN\n";
const STOP: &str = "/tmp/desoinstall-stop";
const HANG: &str = "/tmp/desoinstall-hang";
/// The programs the kernel gives rights to by their path.
const SEALED: [&str; 6] = ["/bin/desoinstall", "/bin/desoupdate", "/bin/init", "/bin/sh", "/bin/services", "/bin/netconfig"];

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
    for (answers, why) in [("nvme0\nUSUN\n", "not confirmed"), ("nvme0n1\ntak\n", "not confirmed"), ("nvme0n1\n", "not confirmed"), ("", "not confirmed")] {
        let t = desoinstall(answers)?;
        check!(t.contains(why) && !t.contains("preparing"), "answers {:?}: no refusal", answers);
    }
    let stick = block::ublk::list().iter().map(|s| s.name.clone()).next().unwrap_or_default();
    for target in [stick.as_str(), "nvme0n1p3", "nvme7n1", "0"] {
        let t = shell(&alloc::format!("desoinstall {}\n{}\nUSUN\n", target, target))?;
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
    for (op, arg) in [(install::CHECK, 0), (install::CHECK, disk + 1), (install::BEGIN, disk + 1), (install::END, 0)] {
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
    // The programs with rights stay what they are.
    for p in SEALED {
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
    for p in [boot, system] {
        check!(!block::is_claimed(p), "disk {} claimed by a refused installation", p);
    }
    Ok(String::from("wrong or missing answers, other targets, a pipe, a partition in use, other programs, copies: refused; the 6 programs of /bin with rights cannot be changed"))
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

fn stop(at: &str) -> Res<String> {
    let program = at.starts_with('P');
    if program {
        stop_file(Some(at));
    } else {
        install::test_stop_at(at);
    }
    let id = start_shell(&alloc::format!("desoinstall {}\n{}", DISK, ANSWERS))?;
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
        "nousun" => with_stick(|| {
            let t = desoinstall("nvme0n1\nusun\n")?;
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
        s if s.starts_with("stop ") => with_stick(|| stop(&s[5..])),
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
