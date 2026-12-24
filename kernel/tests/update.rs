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
//   badback   desoupdate whose read-back differs (a byte changed after the write): the slot
//             stays "being written", never started
//   power S   desoupdate stopped at step S (S1–S5) – POWER OFF, the script kills QEMU
//
// docs/ARCHITECTURE.md, "A/B start".

use alloc::string::String;
use alloc::vec::Vec;

use crate::bootab;
use crate::sched::{self, TaskId};
use crate::serial_println;
use crate::time::ticks;
use crate::userspace::syscalls::{ERROR_ACCESS_DENIED, ERROR_INVALID_ARGUMENT};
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

fn step(step: &str) -> Result<String, String> {
    check!(bootab::slot() != 0, "not an A/B start (the selector passed nothing)");
    let before = report();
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
            let r = bootab::sysctl(bootab::BOOT_OK, 0, false);
            check!(matches!(r, Err((ERROR_ACCESS_DENIED, _))), "BOOT_OK from outside init: {:?}", r.map_err(|e| e.0));
            // A wrong generation: refused, nothing written.
            let real = bootab::test_generation(None);
            bootab::test_generation(Some(real.wrapping_add(7)));
            let r = bootab::sysctl(bootab::BOOT_OK, 0, true);
            bootab::test_generation(Some(real));
            check!(matches!(r, Err((ERROR_INVALID_ARGUMENT, _))), "BOOT_OK with a wrong generation: {:?}", r.map_err(|e| e.0));
            check!(bootab::describe() == before, "a refused BOOT_OK changed the state: {}", bootab::describe());
            // The real init: services up 10 s, then BOOT_OK.
            let opts = SpawnOptions { stdin: Some(Vec::new()), capture: true, hw_root: true, sysctl: true, input: true, blk: true, ..SpawnOptions::default() };
            let id: TaskId = exec("/bin/init", &["init", "test", "/bin/sleep", "16000"], "/", &opts).map_err(|_| String::from("cannot start /bin/init"))?;
            procs::set_init_pid(id);
            let ended = wait_for(90_000, || sched::task_info(id).is_none());
            procs::set_init_pid(0);
            let out = String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned();
            if !ended {
                let _ = sched::request_exit(id);
            }
            check!(ended, "init did not end");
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
            stop_file(Some("badback"));
            let out = desoupdate(120_000);
            stop_file(None);
            let out = out?;
            check!(out.contains("read back differs"), "a read-back that differs: {}", out.trim());
            let after = report();
            Ok(alloc::format!("a read-back that differs: the slot stays being written ({})", after))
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
