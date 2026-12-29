// UPDATE TEST – tests/update-test.sh starts QEMU from an A/B disk image (tools/mkab.py: "DeSo
// boot" with the selector, slots A and B and /EFI/DESO/STATE; "DeSo system") on an NVMe
// disk, again and again, with the phase "update <step>".  Every start says which slot it came
// from and the state it finds:
//
//   [UPDATE TEST] booted <A|B|-> state <copy k generation g active X trial Y started s A … B …>
//
// and the script checks that line against what the previous starts must have led to.  Steps:
//
//   report    nothing else (the script made the state itself – a trial, a damaged copy …)
//   update    desoupdate through the shell (the shell hands it the SYSCTL handle) with this
//             disk's own signed slot file – the other slot is tried at the next start
//   confirm   BOOT_OK refused from outside init and with a wrong generation (state unchanged),
//             then the real init (`init test /bin/sleep`) confirms the start after its services
//             ran 10 s
//   badsig    desoupdate with a damaged file: refused before anything changes (the state the
//             same, generation included)
//   badback   desoupdate whose read-back differs (a byte changed, one byte less, one more after
//             the write) or fails: each refused, the slot stays "being written", never started
//   race      eight BOOT_UPDATE_BEGINs at once: exactly one wins; its END from another process
//             refused; desoupdate while another one runs refused, after that one was killed fine;
//             /esp closed to every other program before, during and after it
//   okrace    (a trial) init's BOOT_OK while others keep trying to begin an update: neither
//             write is lost
//   hung      (a trial) the real init with a service that hangs at once: never confirmed
//   dup       a clone of the disk connected (and a foreign ESP): no state, no /esp, every action
//             refused
//   power S   desoupdate stopped at step S (S1–S5) – POWER OFF, the script kills QEMU
//
// docs/ARCHITECTURE.md, "A/B start".

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::bootab;
use crate::sched::{self, TaskId};
use crate::serial_println;
use crate::time::ticks;
use crate::userspace::syscalls::{ERROR_ACCESS_DENIED, ERROR_INVALID_ARGUMENT, ERROR_IO, ERROR_OUT_OF_MEMORY};
use crate::userspace::*;

macro_rules! check {
    ($c:expr, $($a:tt)*) => {
        if !$c {
            return Err(alloc::format!($($a)*));
        }
    };
}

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

fn report() -> String {
    let s = bootab::describe();
    serial_println!("[UPDATE TEST] booted {} state {}", bootab::state::slot_name(bootab::slot()), s);
    s
}

/// The shell with a script on stdin and the SYSCTL handle in slot 4 (as init gives it – the kernel
/// hands out the root handles in a row, so HW_ROOT takes slot 3 first): its output.
fn shell_opts(script: &str) -> SpawnOptions {
    SpawnOptions { stdin: Some(script.as_bytes().to_vec()), capture: true, hw_root: true, sysctl: true, ..SpawnOptions::default() }
}

fn shell(script: &str, ms: u64) -> Result<String, String> {
    let opts = shell_opts(script);
    let id = exec("/bin/sh", &["sh"], "/", &opts).map_err(|_| String::from("cannot start /bin/sh"))?;
    if !wait_for(ms, || sched::task_info(id).is_none()) {
        let _ = sched::request_exit(id);
        return Err(String::from("the shell did not finish"));
    }
    Ok(String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned())
}

fn stop_file(what: Option<&str>) {
    let _ = crate::fs::remove("/tmp/desoupdate-stop");
    let _ = crate::fs::remove("/tmp/desoupdate-hang");
    if let Some(w) = what {
        let _ = crate::fs::create("/tmp/desoupdate-stop");
        let _ = crate::fs::write("/tmp/desoupdate-stop", 0, w.as_bytes());
    }
}

/// desoupdate with the slot file of the running slot (it is signed – the same kernel).
fn desoupdate(ms: u64) -> Result<String, String> {
    let s = bootab::state::slot_name(bootab::slot());
    shell(&alloc::format!("desoupdate /esp/EFI/DESO/{s}.EFI /esp/EFI/DESO/{s}.SIG\n"), ms)
}

/// desoupdate through a shell of its own – that shell's PID; its update has the program's (`bootab::test_owner`).
fn desoupdate_task() -> Result<TaskId, String> {
    let s = bootab::state::slot_name(bootab::slot());
    let opts = shell_opts(&alloc::format!("desoupdate /esp/EFI/DESO/{s}.EFI /esp/EFI/DESO/{s}.SIG\n"));
    exec("/bin/sh", &["sh"], "/", &opts).map_err(|_| String::from("cannot start /bin/sh"))
}

/// The real init with its services and `args` as its test program; its output.
fn init(args: &[&str]) -> Result<String, String> {
    init_with(args, || {})
}

/// The same; `each` runs every few milliseconds while init does.
fn init_with(args: &[&str], each: impl Fn()) -> Result<String, String> {
    let opts = SpawnOptions { stdin: Some(Vec::new()), capture: true, hw_root: true, sysctl: true, input: true, blk: true, ..SpawnOptions::default() };
    let mut all = alloc::vec!["init", "test"];
    all.extend_from_slice(args);
    let id: TaskId = exec("/bin/init", &all, "/", &opts).map_err(|_| String::from("cannot start /bin/init"))?;
    procs::set_init_pid(id);
    let ended = wait_for(120_000, || {
        each();
        sched::task_info(id).is_none()
    });
    procs::set_init_pid(0);
    if !ended {
        let _ = sched::request_exit(id);
        return Err(String::from("init did not end"));
    }
    Ok(String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned())
}

/// Made by the kernel once init's first BOOT_OK was refused: `svctest hangafter` waits for it.
const HANG_NOW: &str = "/tmp/hang-now";

/// The real init while the kernel refuses its next `n` BOOT_OK requests with `error`; the requests
/// are counted by bootab::test_asked().
fn refused(n: u64, error: i64, args: &[&str]) -> Result<String, String> {
    bootab::test_refuse(n, error);
    let out = init(args);
    bootab::test_refuse_end();
    out
}

fn init_lines(out: &str) -> String {
    out.lines().filter(|l| l.contains("boot ok")).collect::<Vec<_>>().join(" | ")
}

// The callers of the race steps: kernel tasks acting for made-up processes RACER + k.
const RACER: u64 = 1 << 40;
const RACERS: usize = 8;
static GO: AtomicBool = AtomicBool::new(false);
static CONFIRMED: AtomicBool = AtomicBool::new(false);
static DONE: AtomicU64 = AtomicU64::new(0);
static WON: AtomicU64 = AtomicU64::new(0);

fn wait_go() {
    while !GO.load(Ordering::SeqCst) {
        sched::yield_now();
    }
}

fn begin_once(k: usize) {
    wait_go();
    if bootab::sysctl(bootab::UPDATE_BEGIN, 0, RACER + k as u64, false, true).is_ok() {
        WON.fetch_add(1, Ordering::SeqCst);
    }
    DONE.fetch_add(1, Ordering::SeqCst);
}

/// Tries to begin until the start is confirmed, then once more (now it is allowed).
fn begin_until_confirmed(k: usize) {
    wait_go();
    loop {
        let last = CONFIRMED.load(Ordering::SeqCst);
        if bootab::sysctl(bootab::UPDATE_BEGIN, 0, RACER + k as u64, false, true).is_ok() {
            WON.fetch_add(1, Ordering::SeqCst);
            break;
        }
        if last {
            break;
        }
        sched::yield_now();
    }
    DONE.fetch_add(1, Ordering::SeqCst);
}

fn confirm_once(_: usize) {
    wait_go();
    if bootab::sysctl(bootab::BOOT_OK, 0, RACER, true, false).is_ok_and(|t| t.contains("confirmed")) {
        CONFIRMED.store(true, Ordering::SeqCst);
    }
    DONE.fetch_add(1, Ordering::SeqCst);
}

fn race(tasks: &[(fn(usize), usize)]) -> Result<u64, String> {
    GO.store(false, Ordering::SeqCst);
    DONE.store(0, Ordering::SeqCst);
    WON.store(0, Ordering::SeqCst);
    for &(f, k) in tasks {
        check!(sched::spawn("t-bootab", f, k).is_ok(), "cannot start a racing task");
    }
    GO.store(true, Ordering::SeqCst);
    check!(wait_for(60_000, || DONE.load(Ordering::SeqCst) == tasks.len() as u64), "the racing tasks did not end");
    Ok(WON.load(Ordering::SeqCst))
}

/// The generation in a state line.
fn generation(s: &str) -> u64 {
    s.split("generation ").nth(1).and_then(|t| t.split(' ').next()).and_then(|t| t.parse().ok()).unwrap_or(0)
}

/// Whoever of the racers has the update: its "process" ends.
fn end_racer() -> bool {
    let o = bootab::test_owner();
    bootab::process_ended(o);
    o >= RACER && bootab::test_owner() == 0
}

fn step(step: &str) -> Result<String, String> {
    check!(bootab::slot() != 0, "not an A/B start (the selector passed nothing)");
    let before = report();
    if step == "dup" {
        return dup(&before);
    }
    check!(!before.starts_with("none"), "no state: {}", before);
    match step {
        "report" => Ok(String::from("reported")),
        "update" => {
            let out = desoupdate(120_000)?;
            check!(out.contains("tried at the next start"), "desoupdate: {}", out.trim());
            let after = report();
            Ok(alloc::format!("desoupdate wrote the other slot: {}", after))
        }
        "confirm" => {
            // Outside init: refused, nothing written.
            let r = bootab::sysctl(bootab::BOOT_OK, 0, RACER, false, false);
            check!(matches!(r, Err((ERROR_ACCESS_DENIED, _))), "BOOT_OK from outside init: {:?}", r.map_err(|e| e.0));
            // A wrong generation: refused, nothing written.
            let real = bootab::test_generation(None);
            bootab::test_generation(Some(real.wrapping_add(7)));
            let r = bootab::sysctl(bootab::BOOT_OK, 0, RACER, true, false);
            bootab::test_generation(Some(real));
            check!(matches!(r, Err((ERROR_INVALID_ARGUMENT, _))), "BOOT_OK with a wrong generation: {:?}", r.map_err(|e| e.0));
            check!(bootab::describe() == before, "a refused BOOT_OK changed the state: {}", bootab::describe());
            // The real init: services up 10 s and answering, then BOOT_OK (the default heartbeat
            // asks its first question after 10 s).
            let out = init(&["/bin/sleep", "25000"])?;
            check!(out.contains("boot ok: slot"), "init did not confirm the start: {}", out.lines().filter(|l| l.contains("init:")).collect::<Vec<_>>().join(" | "));
            let after = report();
            Ok(alloc::format!("init confirmed the start ({}): {}", out.lines().find(|l| l.contains("boot ok")).unwrap_or("").trim(), after))
        }
        "badsig" => {
            stop_file(Some("badsig"));
            let out = desoupdate(120_000);
            stop_file(None);
            let out = out?;
            check!(out.contains("refused: signature"), "a damaged file: {}", out.trim());
            let after = report();
            check!(after == before, "a refused update changed the state: {} -> {}", before, after);
            Ok(String::from("a damaged slot file refused before anything changed (the state the same, generation included)"))
        }
        "badback" => {
            let mut after = String::new();
            for (mode, want) in [("badback", "read back differs"), ("backshort", "read back differs"), ("backlong", "read back differs"), ("backerr", "read back: ")] {
                stop_file(Some(mode));
                let out = desoupdate(120_000);
                stop_file(None);
                let out = out?;
                check!(out.contains(want) && out.contains("stays unfinished"), "{}: {}", mode, out.trim());
                check!(bootab::test_owner() == 0, "{}: the update still has an owner after its process ended", mode);
                after = report();
            }
            Ok(alloc::format!("a read-back with another byte, one byte less, one more and a read error: the slot stays being written ({})", after))
        }
        "race" => {
            let won = race(&core::array::from_fn::<_, RACERS, _>(|k| (begin_once as fn(usize), k)))?;
            check!(won == 1, "{} of {} BOOT_UPDATE_BEGINs at once accepted", won, RACERS);
            let s = bootab::describe();
            check!(generation(&s) == generation(&before) + 1, "one BEGIN accepted, but {} -> {}", before, s);
            let other = bootab::state::other(bootab::slot()) as u64;
            let r = bootab::sysctl(bootab::UPDATE_END, other, RACER + 100, false, true);
            check!(matches!(r, Err((ERROR_ACCESS_DENIED, _))), "END from another process: {:?}", r.map_err(|e| e.0));
            check!(bootab::describe() == s, "a refused END changed the state");
            check!(end_racer(), "the update did not end with its process");
            // Not /bin/desoupdate – the handle alone does not begin an update.
            for (op, arg) in [(bootab::UPDATE_BEGIN, 0), (bootab::UPDATE_END, other)] {
                let r = bootab::sysctl(op, arg, RACER, false, false);
                check!(matches!(r, Err((ERROR_ACCESS_DENIED, _))), "action {} from another program: {:?}", op, r.map_err(|e| e.0));
            }
            shell("cp /bin/desoupdate /tmp/desoupdate\n", 30_000)?;
            let s = bootab::state::slot_name(bootab::slot());
            let (efi, sig) = (alloc::format!("/esp/EFI/DESO/{s}.EFI"), alloc::format!("/esp/EFI/DESO/{s}.SIG"));
            let id = exec("/tmp/desoupdate", &["desoupdate", &efi, &sig], "/", &shell_opts("")).map_err(|_| String::from("cannot start the copy"))?;
            check!(wait_for(60_000, || sched::task_info(id).is_none()), "the copy did not end");
            let out = String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned();
            check!(!out.contains("is being written"), "a copy of desoupdate began an update: {}", out.trim());
            super::install::esp_closed("before an update")?;
            // The program: a second one is refused while the first runs; the first killed – fine.
            stop_file(Some("S2"));
            let sh = desoupdate_task()?;
            check!(wait_for(120_000, || crate::fs::stat("/tmp/desoupdate-hang").is_ok()), "desoupdate never reached S2");
            let first = bootab::test_owner();
            check!(first != 0 && first != sh, "the update's owner is {} (the shell is {})", first, sh);
            let out = desoupdate(120_000)?;
            check!(out.contains("another update is running"), "a second desoupdate: {}", out.trim());
            check!(bootab::test_owner() == first, "the refused desoupdate took the update away");
            super::install::esp_closed("while desoupdate runs")?;
            let _ = sched::request_exit(first);
            check!(wait_for(10_000, || sched::task_info(first).is_none() && sched::task_info(sh).is_none()), "desoupdate did not end after a kill");
            check!(bootab::test_owner() == 0, "a killed desoupdate still owns the update");
            super::install::esp_closed("after a killed desoupdate")?;
            stop_file(Some("late"));
            let out = desoupdate(120_000);
            stop_file(None);
            let out = out?;
            check!(out.contains("tried at the next start"), "desoupdate after a killed one: {}", out.trim());
            check!(out.contains("late write: refused"), "a handle of the finished update still writes: {}", out.trim());
            let after = report();
            Ok(alloc::format!("1 of {} BEGINs at once accepted, END only from its process, a second desoupdate refused, after a kill a new one finished; nobody else could begin one or write to /esp, not even the finished one through an old handle: {}", RACERS, after))
        }
        "okrace" => {
            let g = generation(&before);
            CONFIRMED.store(false, Ordering::SeqCst);
            let mut tasks: Vec<(fn(usize), usize)> = (1..RACERS).map(|k| (begin_until_confirmed as fn(usize), k)).collect();
            tasks.push((confirm_once, 0));
            let won = race(&tasks)?;
            check!(CONFIRMED.load(Ordering::SeqCst), "BOOT_OK not accepted");
            check!(won == 1, "{} updates begun", won);
            let after = report();
            // One write by BOOT_OK, one by the BEGIN after it: both there.
            check!(generation(&after) == g + 2, "two writes, but generation {} -> {}", g, generation(&after));
            check!(end_racer(), "the update did not end with its process");
            Ok(alloc::format!("BOOT_OK and a BEGIN at once: both writes there ({})", after))
        }
        "hung" => {
            let out = init(&["/bin/svctest", "hangecho"])?;
            check!(out.contains("svctest: echo hangs"), "echo did not hang: {}", out.lines().filter(|l| l.contains("svctest")).collect::<Vec<_>>().join(" | "));
            check!(!out.contains("boot ok"), "a start with a hung service was confirmed: {}", out.lines().find(|l| l.contains("boot ok")).unwrap_or(""));
            let after = report();
            check!(after == before, "the state changed: {} -> {}", before, after);
            Ok(String::from("a service that hangs at once: init did not confirm the start in 16 s"))
        }
        // init's attempts at BOOT_OK when the kernel refuses them (bootab::test_refuse).
        "oklimit" => {
            // Errors that never end: five attempts, not one more.
            let out = refused(u64::MAX, ERROR_IO, &["/bin/sleep", "75000"])?;
            check!(bootab::test_asked() == 5, "endless errors: {} attempts, expected 5: {}", bootab::test_asked(), init_lines(&out));
            check!(out.contains("boot ok failed 5 times"), "nothing said after 5 attempts: {}", init_lines(&out));
            // A final refusal: one attempt.
            let out = refused(u64::MAX, ERROR_INVALID_ARGUMENT, &["/bin/sleep", "35000"])?;
            check!(bootab::test_asked() == 1, "a final refusal: {} attempts, expected 1: {}", bootab::test_asked(), init_lines(&out));
            let after = report();
            check!(after == before, "the state changed: {} -> {}", before, after);
            Ok(String::from("endless errors: exactly 5 attempts; a final refusal: exactly 1; the state unchanged"))
        }
        "okretry" => {
            // A service hangs right after the first attempt (an error): no second one.
            let _ = crate::fs::remove(HANG_NOW);
            bootab::test_refuse(1, ERROR_IO);
            let out = init_with(&["/bin/svctest", "hangafter"], || {
                if bootab::test_asked() > 0 && crate::fs::stat(HANG_NOW).is_err() {
                    let _ = crate::fs::create(HANG_NOW);
                }
            });
            bootab::test_refuse_end();
            let asked = bootab::test_asked();
            let _ = crate::fs::remove(HANG_NOW);
            let out = out?;
            check!(out.contains("svctest: echo hangs"), "echo did not hang: {}", out.lines().filter(|l| l.contains("svctest")).collect::<Vec<_>>().join(" | "));
            check!(asked == 1 && bootab::describe() == before, "a service hung after the first attempt: {} attempts, state {}", asked, bootab::describe());
            // Two errors, then the kernel does it: confirmed by the third attempt.
            let out = refused(2, ERROR_OUT_OF_MEMORY, &["/bin/sleep", "55000"])?;
            let asked = bootab::test_asked();
            check!(asked == 3, "two errors: {} attempts, expected 3: {}", asked, init_lines(&out));
            check!(out.contains("confirmed (STATE generation"), "two errors, then no confirmation: {}", init_lines(&out));
            let after = report();
            Ok(alloc::format!("a service hung after the first attempt: no second one; two errors: confirmed by the third ({})", after))
        }
        s if s.starts_with("power ") => {
            let point = &s[6..];
            stop_file(Some(point));
            let opts = shell_opts(&alloc::format!("desoupdate /esp/EFI/DESO/{0}.EFI /esp/EFI/DESO/{0}.SIG\n", bootab::state::slot_name(bootab::slot())));
            let id = exec("/bin/sh", &["sh"], "/", &opts).map_err(|_| String::from("cannot start /bin/sh"))?;
            // desoupdate writes /tmp/desoupdate-hang at its stop point (its output reaches the
            // capture only when it ends – never, there).
            let hung = wait_for(120_000, || crate::fs::stat("/tmp/desoupdate-hang").is_ok() || sched::task_info(id).is_none());
            let hung = hung && crate::fs::stat("/tmp/desoupdate-hang").is_ok();
            if !hung {
                // The run ends (FAIL) – no waiting for a kill that never comes.
                stop_file(None);
                let _ = sched::request_exit(id);
                return Err(alloc::format!("desoupdate never reached {}: {}", point, String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).trim()));
            }
            serial_println!("[UPDATE TEST] POWER OFF at {} - tests/update-test.sh kills QEMU now", point);
            loop {
                crate::time::sleep_ms(1000);
            }
        }
        _ => Err(alloc::format!("unknown step {:?}", step)),
    }
}

/// A clone of the start's disk is connected, and a third disk with an ESP of its own.
fn dup(before: &str) -> Result<String, String> {
    let esps = (0..crate::block::count()).filter(|&i| crate::block::partition_kind(i) == Some("EFI System")).count();
    check!(esps == 3, "{} EFI System partitions, expected 3 (the disk, its clone, a foreign one)", esps);
    check!(before.starts_with("none (2 partitions"), "the state was read: {}", before);
    check!(crate::fs::esp_disk().is_none() && crate::fs::stat("/esp").is_err(), "/esp is mounted: {:?}", crate::fs::esp_disk());
    let r = bootab::sysctl(bootab::BOOT_OK, 0, RACER, true, false);
    check!(matches!(r, Err((ERROR_IO, _))), "BOOT_OK: {:?}", r.map_err(|e| e.0));
    let r = bootab::sysctl(bootab::UPDATE_BEGIN, 0, RACER, false, true);
    check!(matches!(r, Err((ERROR_IO, _))), "BOOT_UPDATE_BEGIN: {:?}", r.map_err(|e| e.0));
    check!(bootab::test_owner() == 0, "a refused BEGIN left an owner");
    Ok(String::from("two partitions with the start's GUID: BOOT_OK and an update refused, no /esp although a foreign one is there"))
}

pub fn run(name: &str) {
    serial_println!("[UPDATE TEST] Starting: step {}...", name);
    crate::selftest::begin();
    match step(name) {
        Ok(msg) => {
            serial_println!("[UPDATE TEST] {}: {} PASS", name, msg);
            crate::selftest::pass();
        }
        Err(e) => serial_println!("[UPDATE TEST] FAIL: {}: {}", name, e),
    }
}
