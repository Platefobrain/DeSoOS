// Common self-test support (only in builds with `--cfg selftest`).
//
// * Each test suite calls `begin()` at the start and `pass()` at the end –
//   `pass()` is reachable only if no `check!` failed
//   (every failure ends the suite early).  `finish()` compares the counters.
// * Automatic mode (./test.sh): QEMU gets the fw_cfg file
//   `opt/deso/autotest` and the `isa-debug-exit` device (port 0xf4).
//   After the tests (or on a panic / critical exception) the kernel shuts
//   QEMU down itself with an exit code: PASS -> 33, FAIL -> 35 ((value << 1) | 1).
//   Without that file (plain ./run-qemu.sh, real hardware) nothing
//   changes – the shell starts after the tests.
// * Restart phase: tests/test.sh starts QEMU a second time on the same test disk with
//   the fw_cfg file `opt/deso/phase` = "restart"; then only RESTART TEST part 2 runs
//   (DeSoFS written in the first start must be there, mounted at /disk by itself).
// * One-stick phases: `opt/deso/phase` = "onestick1" / "onestick2 [TAG]" – QEMU started from an
//   image made by tools/mkusb.py (make-usb.sh --with-disk), nothing else attached (ONE STICK TEST).
// * USB restart phase: a third start, `opt/deso/phase` = "usbrestart", QEMU without the virtio
//   and NVMe disks – only USB RESTART TEST (the writable stick of the first start becomes /disk
//   by itself, with the last known good time and a file the first start left on it).
// * SDK phase (tests/sdk-test.sh): `opt/deso/phase` = "sdk NAME" and the program itself – built
//   outside the repository with sdk/deso-build.sh – in the fw_cfg file `opt/deso/sdkprog`; only
//   SDK TEST runs (the program onto /disk/bin through the shell, then run by name).
// * PKG phase (tests/pkg-test.sh): `opt/deso/phase` = "pkg b1" – only PKG TEST: desopkg
//   against tests/repo-stub.py on a fresh DeSoFS volume, through init and the shell; "pkg b2" –
//   part 2 on the same volume (crash points, the lock, the shell against gc, damaged files);
//   "pkg b3" – part 3 on another fresh volume (a package's previous version from the disk);
//   "pkg p1" … "pkg p9" – power losses (p1–p8 end with "POWER OFF" and QEMU is killed, the next
//   start checks the disk); "pkg m" – the short sequence the mutant builds must fail.
// * UPDATE phase (tests/update-test.sh): `opt/deso/phase` = "update <step>" – only UPDATE TEST: QEMU
//   started from an A/B disk (tools/mkab.py), the step says what this start does (report, update,
//   confirm, badsig, badback, okretry, power S1..S5 and more); the script checks the slot and state each start reports.
// * INSTALL phase (tests/install-test.sh): `opt/deso/phase` = "install <step>" – only INSTALL TEST
//   (kernel/tests/install.rs); the fw_cfg file `opt/deso/nvmelock` treats QEMU's NVMe disk like a real one.
// * IOMMU phase (tests/iommu-modes.sh, tests/iommu-mutants.sh): `opt/deso/phase` = "iommu CASE" –
//   only IOMMU TEST ("only") or one case of IOMMU MODES TEST ("off", "require-absent",
//   "require-failed" – the last makes the IOMMU's enabling fail at startup).
// * Audio phase (tests/audio-mutants.sh): `opt/deso/phase` = "audio" – only AUDIO TEST (audiod on
//   QEMU's HD Audio controller), then QEMU is powered off.
// * FS phase (tests/fs-mutants.sh): `opt/deso/phase` = "fs" – only ABI TEST, DESOFS TEST and FILE
//   TEST (rename, write_atomic and the cleanup of its temporary files), after the other cores start.
// * CLOCK phase (tests/clock-mutants.sh): `opt/deso/phase` = "clock" – only CLOCK TEST (the ticks
//   against the HPET across a 500 ms PIT mask), after the other cores start.
// * MEM phase (tests/mem-mutants.sh): `opt/deso/phase` = "mem" – only MEM TEST (the kernel heap
//   gate), then the heap report and QEMU is powered off.
// * Soak phase (tests/soak.sh): `opt/deso/phase` = "soak <seconds> <seed> [ram]"; the boot
//   tests are skipped and `init test /bin/soak <seconds>:<seed>[:ram]` runs instead – all workers
//   at once for hours, checkpoints for leaks and DeSoFS (user/tests/soak.rs).
// * Heap calibration phase (tests/memcal.sh): `opt/deso/phase` = "memcal"; the boot tests are
//   skipped and `init test /bin/memcal` runs the heavy syscalls on a quiet system – the kernel
//   heap measurement's clean windows give how much each call holds at once ([MEM-CAL] lines).
// * Loop mode (`LOOP=nobkl:400 tests/test.sh`): the fw_cfg file `opt/deso/loop`
//   holds "suite:rounds".  The suites up to SMP start run once (the system needs
//   them), then only the named suite runs, round after round, until a round fails;
//   the others are skipped.  Result: "[RESULT-LOOP] suite=… rounds=… passed=… …".
//   For rare failures that show up once in hundreds of runs.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use crate::arch::x86_64::port::{inb, outb, outw};
use crate::serial_println;

static STARTED: AtomicU32 = AtomicU32::new(0);
static PASSED: AtomicU32 = AtomicU32::new(0);
static AUTOTEST: AtomicBool = AtomicBool::new(false);
static RESTART: AtomicBool = AtomicBool::new(false);
static USB_RESTART: AtomicBool = AtomicBool::new(false);
/// ONE STICK TEST: 1 / 2 – the start from a `make-usb.sh --with-disk` image; the
/// build tag the second start expects (up to 8 bytes, packed little-endian; 0 – none).
static ONE_STICK: AtomicU32 = AtomicU32::new(0);
static ONE_STICK_TAG: AtomicU64 = AtomicU64::new(0);
/// SDK phase: the program's name (len 0 = not an SDK start; u8::MAX = a bad phase).
static mut SDK_NAME: ([u8; 32], u8) = ([0; 32], 0);
/// PKG phase (tests/pkg-test.sh): an index into PKG_PARTS + 1 (0 = not a PKG start,
/// u32::MAX = bad).
static PKG_PHASE: AtomicU32 = AtomicU32::new(0);
/// UPDATE TEST's step (tests/update-test.sh): its text, its length (0 – none; u8::MAX – bad).
static mut UPDATE_STEP: ([u8; 24], u8) = ([0; 24], 0);
/// INSTALL TEST's step (tests/install-test.sh), the same way.
static mut INSTALL_STEP: ([u8; 24], u8) = ([0; 24], 0);
/// Soak phase: its length in seconds (0 = not a soak start) and the seed.
static SOAK_SECS: AtomicU64 = AtomicU64::new(0);
static SOAK_SEED: AtomicU64 = AtomicU64::new(0);
static SOAK_RAM: AtomicBool = AtomicBool::new(false);
/// Heap calibration phase (tests/memcal.sh).
static MEMCAL_PHASE: AtomicBool = AtomicBool::new(false);
/// IOMMU phase: an index into IOMMU_CASES + 1 (0 = not an IOMMU start, u32::MAX = bad).
static IOMMU_PHASE: AtomicU32 = AtomicU32::new(0);
/// Audio phase: only AUDIO TEST.
static AUDIO_PHASE: AtomicBool = AtomicBool::new(false);
/// MEM phase (tests/mem-mutants.sh): only MEM TEST.
static MEM_PHASE: AtomicBool = AtomicBool::new(false);
/// FS phase (tests/fs-mutants.sh): only ABI TEST, DESOFS TEST and FILE TEST.
static FS_PHASE: AtomicBool = AtomicBool::new(false);
/// CLOCK phase (tests/clock-mutants.sh): only CLOCK TEST.
static CLOCK_PHASE: AtomicBool = AtomicBool::new(false);
/// A check outside the suites failed ([RESULT-CLOCK]) – the run fails without a suite of its own.
static FAILED_OUTSIDE: AtomicBool = AtomicBool::new(false);

/// Fails the run from a check outside the suites (its FAIL line printed by the caller).
pub fn mark_failed() {
    FAILED_OUTSIDE.store(true, Ordering::SeqCst);
}

/// The cases an IOMMU start can run.
pub const IOMMU_CASES: &[&str] = &["only", "off", "require-absent", "require-failed"];

pub fn begin() {
    STARTED.fetch_add(1, Ordering::SeqCst);
}

pub fn pass() {
    PASSED.fetch_add(1, Ordering::SeqCst);
}

/// Free frames after the processes from previous tests are cleaned up – the
/// baseline for the leak test.  Processes of the previous suite (e.g. killed by
/// #PF) are cleaned up by reap in the idle loop shortly after they end; measuring before
/// the cleanup finished gave MORE free frames at the end of the suite than at the start
/// (a false "frames leaked" in IPC TEST).
/// Waits until the count stays unchanged for 10 consecutive samples 5 ms apart (max 2 s).
/// 3 samples (15 ms) were sometimes too short (IPC TEST ended with MORE free frames
/// than at the start), and the end of a suite checks "no fewer than
/// at the start" – freeing leftovers of the previous suite is not a leak.
pub fn settled_free_frames() -> u64 {
    let mut last = u64::MAX;
    let mut stable = 0;
    for _ in 0..400 {
        crate::sched::reap();
        let now = crate::sched::stack::free_frames_flushed();
        if now == last {
            stable += 1;
            if stable >= 10 {
                return now;
            }
        } else {
            stable = 0;
            last = now;
        }
        crate::time::sleep_ms(5);
    }
    last
}

/// Summary; `true` if all started suites passed.
pub fn finish() -> bool {
    let started = STARTED.load(Ordering::SeqCst);
    let passed = PASSED.load(Ordering::SeqCst);
    // Plain spinlocks taken with and without the BKL (spin.rs `note_bkl_mix`): a kernel lock
    // fails the run (its name is in a `[LOCK] taken with and without the BKL` line above);
    // test locks (LOCK TEST 8/8) do not.
    let (mixed, known, mixed_test) = crate::sched::spin::bkl_mixed();
    serial_println!("[LOCK] mixed BKL locks: {} (kernel), {} (known), {} (tests)", mixed, known, mixed_test);
    if mixed != 0 {
        let names = crate::sched::spin::bkl_mixed_names();
        let mut list = alloc::string::String::new();
        for n in &names {
            if !list.is_empty() {
                list.push_str(", ");
            }
            list.push('\'');
            list.push_str(n);
            list.push('\'');
        }
        serial_println!("[LOCK] FAIL: {} kernel spinlock kind(s) taken with and without the BKL - must be IrqSpinLock: {}", mixed, list);
    }
    let ok = started > 0 && started == passed && mixed == 0 && !FAILED_OUTSIDE.load(Ordering::SeqCst);
    serial_println!(
        "[DeSo OS] Self-tests: {}/{} suites passed - {}",
        passed,
        started,
        if ok { "ALL PASSED" } else { "FAILED" }
    );
    ok
}

// ------------------------------------------------------------
// QEMU: fw_cfg (automatic mode detection) + isa-debug-exit
// ------------------------------------------------------------

const FW_CFG_SELECTOR: u16 = 0x510;
const FW_CFG_DATA: u16 = 0x511;
const FW_CFG_SIGNATURE: u16 = 0x0000;
const FW_CFG_FILE_DIR: u16 = 0x0019;
const AUTOTEST_FILE: &[u8] = b"opt/deso/autotest";
const LOOP_FILE: &[u8] = b"opt/deso/loop";
/// "restart": the second start of tests/test.sh – only RESTART TEST part 2 runs.
const PHASE_FILE: &[u8] = b"opt/deso/phase";

const DEBUG_EXIT_PORT: u16 = 0xf4;
const EXIT_PASS: u8 = 0x10; // QEMU exits with code 33
const EXIT_FAIL: u8 = 0x11; // QEMU exits with code 35

fn fw_cfg_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        *b = unsafe { inb(FW_CFG_DATA) };
    }
}

/// INSTALL TEST: the fw_cfg file `opt/deso/nvmelock` – QEMU's NVMe disk is treated as a real one
/// (locked; asked before the phase is known).
pub fn nvme_lock() -> bool {
    fw_cfg_has_file(b"opt/deso/nvmelock")
}

/// Whether QEMU has a fw_cfg file with this name.  On real hardware ports
/// 0x510/0x511 do not exist – the "QEMU" signature will not match.
fn fw_cfg_has_file(name: &[u8]) -> bool {
    fw_cfg_find(name).is_some()
}

/// (size, selector) of a fw_cfg file.
fn fw_cfg_find(name: &[u8]) -> Option<(u32, u16)> {
    let mut sig = [0u8; 4];
    unsafe { outw(FW_CFG_SELECTOR, FW_CFG_SIGNATURE) };
    fw_cfg_bytes(&mut sig);
    if &sig != b"QEMU" {
        return None;
    }

    unsafe { outw(FW_CFG_SELECTOR, FW_CFG_FILE_DIR) };
    let mut count = [0u8; 4];
    fw_cfg_bytes(&mut count);
    let count = u32::from_be_bytes(count).min(1024);
    for _ in 0..count {
        // u32 size, u16 select, u16 reserved, char name[56] (big-endian)
        let mut entry = [0u8; 64];
        fw_cfg_bytes(&mut entry);
        let file = &entry[8..];
        let len = file.iter().position(|&b| b == 0).unwrap_or(file.len());
        if &file[..len] == name {
            let size = u32::from_be_bytes([entry[0], entry[1], entry[2], entry[3]]);
            let select = u16::from_be_bytes([entry[4], entry[5]]);
            return Some((size, select));
        }
    }
    None
}

// ------------------------------------------------------------
// Loop mode
// ------------------------------------------------------------

/// The suite to repeat (name, at most 15 bytes) and the number of rounds.
#[derive(Clone, Copy)]
struct LoopSpec {
    name: [u8; 16],
    len: usize,
    rounds: u32,
}

static mut LOOP: Option<LoopSpec> = None;

/// Reads `opt/deso/loop` ("suite:rounds") – once, at startup, on one CPU.
fn detect_loop() {
    let Some((size, select)) = fw_cfg_find(LOOP_FILE) else { return };
    let mut buf = [0u8; 32];
    let n = (size as usize).min(buf.len());
    unsafe { outw(FW_CFG_SELECTOR, select) };
    fw_cfg_bytes(&mut buf[..n]);
    let text = core::str::from_utf8(&buf[..n]).unwrap_or("").trim_matches(|c: char| c == '\0' || c.is_whitespace());
    let (name, rounds) = text.split_once(':').unwrap_or((text, "100"));
    let rounds = rounds.parse::<u32>().unwrap_or(0);
    if name.is_empty() || name.len() > 15 || rounds == 0 {
        serial_println!("[LOOP] bad loop request {:?} (expected suite:rounds, e.g. nobkl:400)", text);
        return;
    }
    let mut spec = LoopSpec { name: [0; 16], len: name.len(), rounds };
    spec.name[..name.len()].copy_from_slice(name.as_bytes());
    unsafe { LOOP = Some(spec) };
    serial_println!("[LOOP] loop mode: suite {} x {}", name, rounds);
}

fn loop_spec() -> Option<LoopSpec> {
    unsafe { *core::ptr::addr_of!(LOOP) }
}

/// Whether loop mode is on (the boot suites still run once).
pub fn looping() -> bool {
    loop_spec().is_some()
}

/// The suite names loop mode accepts (they run after SMP start and can repeat).  SVC TEST
/// is not among them: the `edu` test device keeps state from the first round.
pub const LOOPABLE: &[&str] = &["smp", "lock", "tlb", "alloc", "large", "nobkl", "files", "ipc", "rights", "abi", "startup", "crypto", "rng", "certs", "pkg", "desofs", "screen", "gui"];

/// Runs a repeatable suite: once normally; in loop mode only the named suite,
/// `rounds` times, stopping at the first failed round.
pub fn suite(name: &str, run: fn()) {
    let Some(spec) = loop_spec() else {
        crate::memory::heap::suite_begin(name);
        run();
        crate::memory::heap::suite_end(name);
        return;
    };
    let wanted = core::str::from_utf8(&spec.name[..spec.len]).unwrap_or("");
    if wanted != name {
        return;
    }
    let (mut min, mut max, mut total) = (u64::MAX, 0u64, 0u64);
    let (mut passed, mut ran) = (0u32, 0u32);
    for round in 1..=spec.rounds {
        serial_println!("[LOOP] {} round {}/{}", name, round, spec.rounds);
        let before = PASSED.load(Ordering::SeqCst);
        let t0 = crate::time::uptime_ms();
        run();
        let ms = crate::time::uptime_ms() - t0;
        (min, max, total) = (min.min(ms), max.max(ms), total + ms);
        ran += 1;
        if PASSED.load(Ordering::SeqCst) == before {
            serial_println!("[LOOP] {} FAILED in round {}/{}", name, round, spec.rounds);
            break;
        }
        passed += 1;
    }
    let avg = if ran > 0 { total / ran as u64 } else { 0 };
    serial_println!(
        "[RESULT-LOOP] suite={} rounds={} passed={} min_ms={} avg_ms={} max_ms={}",
        name,
        spec.rounds,
        passed,
        if min == u64::MAX { 0 } else { min },
        avg,
        max
    );
}

/// Loop mode with a name no suite has – a failure (called after the suites).
pub fn check_loop_name() {
    if let Some(spec) = loop_spec() {
        let wanted = core::str::from_utf8(&spec.name[..spec.len]).unwrap_or("");
        if !LOOPABLE.contains(&wanted) {
            serial_println!("[LOOP] unknown suite {:?} - repeatable suites: {}", wanted, LOOPABLE.join(", "));
            STARTED.fetch_add(1, Ordering::SeqCst);
        }
    }
}

/// Checks for automatic mode (once, at startup).
pub fn detect_autotest() {
    let on = fw_cfg_has_file(AUTOTEST_FILE);
    AUTOTEST.store(on, Ordering::SeqCst);
    if on {
        serial_println!("[TEST] Automatic test mode (QEMU will exit after the self-tests)");
        detect_loop();
        detect_phase();
    }
}

/// Reads `opt/deso/phase` – "restart" = the second start (tests/test.sh), "soak <seconds>
/// <seed>" = the long test (tests/soak.sh).
fn detect_phase() {
    let Some((size, select)) = fw_cfg_find(PHASE_FILE) else { return };
    let mut buf = [0u8; 48];
    let n = (size as usize).min(buf.len());
    unsafe { outw(FW_CFG_SELECTOR, select) };
    fw_cfg_bytes(&mut buf[..n]);
    let text = core::str::from_utf8(&buf[..n]).unwrap_or("").trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if text == "restart" {
        RESTART.store(true, Ordering::SeqCst);
        serial_println!("[TEST] Restart phase: only RESTART TEST part 2 (the disk from the first start)");
        return;
    }
    if text == "audio" {
        AUDIO_PHASE.store(true, Ordering::SeqCst);
        serial_println!("[TEST] Audio phase: only AUDIO TEST (audiod on the HD Audio controller)");
        return;
    }
    if text == "mem" {
        MEM_PHASE.store(true, Ordering::SeqCst);
        serial_println!("[TEST] MEM phase: only MEM TEST (the kernel heap gate)");
        return;
    }
    if text == "fs" {
        FS_PHASE.store(true, Ordering::SeqCst);
        serial_println!("[TEST] FS phase: only ABI TEST, DESOFS TEST and FILE TEST (rename, write_atomic, the cleanup of temporary files)");
        return;
    }
    if text == "clock" {
        CLOCK_PHASE.store(true, Ordering::SeqCst);
        serial_println!("[TEST] CLOCK phase: only CLOCK TEST (the ticks against the HPET)");
        return;
    }
    if text == "usbrestart" {
        USB_RESTART.store(true, Ordering::SeqCst);
        serial_println!("[TEST] USB restart phase: only USB RESTART TEST (the writable stick from the first start, no virtio / NVMe)");
        return;
    }
    let mut w = text.split_whitespace();
    let first = w.next();
    if first == Some("onestick1") || first == Some("onestick2") {
        let tag = w.next().unwrap_or("");
        if tag.len() > 8 || w.next().is_some() {
            serial_println!("[TEST] bad one-stick phase {:?}", text);
            STARTED.fetch_add(1, Ordering::SeqCst);
        }
        ONE_STICK_TAG.store(pack_tag(tag), Ordering::SeqCst);
        ONE_STICK.store(if first == Some("onestick1") { 1 } else { 2 }, Ordering::SeqCst);
        serial_println!("[TEST] One-stick phase {}: only ONE STICK TEST (started from a make-usb.sh --with-disk image)", if first == Some("onestick1") { 1 } else { 2 });
        return;
    }
    if first == Some("update") {
        let rest = text["update".len()..].trim();
        let ok = matches!(rest, "report" | "update" | "confirm" | "badsig" | "badback" | "race" | "okrace" | "okretry" | "oklimit" | "hung" | "dup")
            || rest.strip_prefix("power ").is_some_and(|p| matches!(p, "S1" | "S2" | "S3" | "S4" | "S5"));
        let mut b = [0u8; 24];
        if ok {
            b[..rest.len()].copy_from_slice(rest.as_bytes());
            serial_println!("[TEST] UPDATE phase {}: only UPDATE TEST (the A/B start)", rest);
        } else {
            serial_println!("[TEST] bad UPDATE phase {:?} - expected \"update\" and report / update / confirm / badsig / badback / race / okrace / okretry / oklimit / hung / dup / power S1..S5", text);
            STARTED.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { UPDATE_STEP = (b, if ok { rest.len() as u8 } else { u8::MAX }) };
        return;
    }
    if first == Some("install") {
        let rest = text["install".len()..].trim();
        let ok = matches!(rest, "try" | "nousun" | "live" | "install" | "busy" | "first" | "again" | "again stick" | "gone" | "other" | "unsafe" | "oldcopy")
            || matches!(rest, "repair" | "tryrepair" | "nonapraw" | "files" | "copy" | "nodisk" | "nofiles" | "restore" | "held repair" | "held restore" | "seed" | "kept" | "restored" | "esp")
            || rest.strip_prefix("repair ").unwrap_or(rest).strip_prefix("stop ").is_some_and(|p| matches!(p, "K1" | "K2" | "K3" | "K4" | "K5" | "K6" | "K7" | "P1" | "P2"));
        let mut b = [0u8; 24];
        if ok {
            b[..rest.len()].copy_from_slice(rest.as_bytes());
            serial_println!("[TEST] INSTALL phase {}: only INSTALL TEST", rest);
        } else {
            serial_println!("[TEST] bad INSTALL phase {:?} - the steps: kernel/tests/install.rs", text);
            STARTED.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { INSTALL_STEP = (b, if ok { rest.len() as u8 } else { u8::MAX }) };
        return;
    }
    if first == Some("pkg") {
        let part = w.next().and_then(|p| PKG_PARTS.iter().position(|x| *x == p));
        if let (Some(i), None) = (part, w.next()) {
            serial_println!("[TEST] PKG phase {}: only PKG TEST (desopkg against tests/repo-stub.py)", PKG_PARTS[i]);
            PKG_PHASE.store(i as u32 + 1, Ordering::SeqCst);
        } else {
            serial_println!("[TEST] bad PKG phase {:?} - expected \"pkg\" and one of {:?}", text, PKG_PARTS);
            PKG_PHASE.store(u32::MAX, Ordering::SeqCst);
            STARTED.fetch_add(1, Ordering::SeqCst);
        }
        return;
    }
    if first == Some("iommu") {
        let case = w.next().and_then(|c| IOMMU_CASES.iter().position(|x| *x == c));
        if let (Some(i), None) = (case, w.next()) {
            serial_println!("[TEST] IOMMU phase {}: only {}", IOMMU_CASES[i], if i == 0 { "IOMMU TEST" } else { "IOMMU MODES TEST" });
            IOMMU_PHASE.store(i as u32 + 1, Ordering::SeqCst);
            if IOMMU_CASES[i] == "require-failed" {
                // The unit's first invalidation never confirmed: enabling rolls back at startup.
                crate::iommu::amdvi::FAIL_STEP.store(crate::iommu::amdvi::STEPS.len(), Ordering::SeqCst);
            }
        } else {
            serial_println!("[TEST] bad IOMMU phase {:?} - expected \"iommu\" and one of {:?}", text, IOMMU_CASES);
            IOMMU_PHASE.store(u32::MAX, Ordering::SeqCst);
            STARTED.fetch_add(1, Ordering::SeqCst);
        }
        return;
    }
    if first == Some("sdk") {
        let name = w.next().unwrap_or("");
        let ok = !name.is_empty() && name.len() <= 32 && name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-') && w.next().is_none();
        let mut b = [0u8; 32];
        if ok {
            b[..name.len()].copy_from_slice(name.as_bytes());
            serial_println!("[TEST] SDK phase: only SDK TEST (the program {} from opt/deso/sdkprog)", name);
        } else {
            serial_println!("[TEST] bad SDK phase {:?} - expected \"sdk <name>\"", text);
            STARTED.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { SDK_NAME = (b, if ok { name.len() as u8 } else { u8::MAX }) };
        return;
    }
    if first == Some("memcal") {
        if w.next().is_none() {
            MEMCAL_PHASE.store(true, Ordering::SeqCst);
            serial_println!("[TEST] Heap calibration phase: only MEMCAL TEST (/bin/memcal on a quiet system)");
        } else {
            serial_println!("[TEST] bad memcal phase {:?} - expected \"memcal\"", text);
            STARTED.fetch_add(1, Ordering::SeqCst);
            MEMCAL_PHASE.store(true, Ordering::SeqCst);
            MEMCAL_BAD.store(true, Ordering::SeqCst);
        }
        return;
    }
    if first == Some("soak") {
        let secs = w.next().and_then(|s| s.parse::<u64>().ok()).filter(|&s| (60..=7 * 24 * 3600).contains(&s));
        let seed = w.next().and_then(|s| s.parse::<u64>().ok());
        let ram = match w.next() {
            None => Some(false),
            Some("ram") => Some(true),
            Some(_) => None,
        };
        match (secs, seed, ram, w.next()) {
            (Some(secs), Some(seed), Some(ram), None) => {
                SOAK_SECS.store(secs, Ordering::SeqCst);
                SOAK_SEED.store(seed, Ordering::SeqCst);
                SOAK_RAM.store(ram, Ordering::SeqCst);
                serial_println!("[TEST] Soak phase: {} s, seed {}{} (the boot tests are skipped)", secs, seed, if ram { ", on a RAM disk" } else { "" });
            }
            // A bad phase must not quietly run the normal tests instead: it fails.
            _ => {
                serial_println!("[TEST] bad soak phase {:?} - expected \"soak <60..604800 seconds> <seed> [ram]\"", text);
                STARTED.fetch_add(1, Ordering::SeqCst);
                SOAK_SECS.store(u64::MAX, Ordering::SeqCst);
            }
        }
    }
}

/// A bad memcal phase (fails at once instead of running the normal tests).
static MEMCAL_BAD: AtomicBool = AtomicBool::new(false);

/// The heap calibration start (tests/memcal.sh): Some(false) – run /bin/memcal; Some(true) –
/// a bad phase.
pub fn memcal() -> Option<bool> {
    MEMCAL_PHASE.load(Ordering::SeqCst).then(|| MEMCAL_BAD.load(Ordering::SeqCst))
}

/// The second start of tests/test.sh: the other self-tests are skipped.
pub fn restart() -> bool {
    RESTART.load(Ordering::SeqCst)
}

/// The third start of tests/test.sh (no virtio / NVMe disk): the writable USB stick as /disk.
pub fn usb_restart() -> bool {
    USB_RESTART.load(Ordering::SeqCst)
}

/// Up to 8 bytes of a build tag as one number (0 – no tag).
pub fn pack_tag(t: &str) -> u64 {
    let mut b = [0u8; 8];
    let n = t.len().min(8);
    b[..n].copy_from_slice(&t.as_bytes()[..n]);
    u64::from_le_bytes(b)
}

/// ONE STICK TEST: Some((1 or 2, the expected build tag packed)).
pub fn one_stick() -> Option<(u32, u64)> {
    match ONE_STICK.load(Ordering::SeqCst) {
        0 => None,
        n => Some((n, ONE_STICK_TAG.load(Ordering::SeqCst))),
    }
}

/// The soak start: Some((seconds, seed, on a RAM disk)); u64::MAX seconds = a bad phase
/// (fails at once).
pub fn soak() -> Option<(u64, u64, bool)> {
    match SOAK_SECS.load(Ordering::SeqCst) {
        0 => None,
        s => Some((s, SOAK_SEED.load(Ordering::SeqCst), SOAK_RAM.load(Ordering::SeqCst))),
    }
}

/// The SDK start: Some(the program's name); Some("") – a bad phase (fails at once).
pub fn sdk() -> Option<&'static str> {
    let (b, n) = unsafe { &*core::ptr::addr_of!(SDK_NAME) };
    match *n {
        0 => None,
        u8::MAX => Some(""),
        n => core::str::from_utf8(&b[..n as usize]).ok(),
    }
}

/// A fw_cfg file's bytes (at most `max`); None when QEMU has no such file or it is larger.
pub fn fw_cfg_file(name: &[u8], max: usize) -> Option<alloc::vec::Vec<u8>> {
    let (size, select) = fw_cfg_find(name)?;
    let size = size as usize;
    if size > max {
        return None;
    }
    let mut v = alloc::vec![0u8; size];
    unsafe { outw(FW_CFG_SELECTOR, select) };
    fw_cfg_bytes(&mut v);
    Some(v)
}

/// The parts of PKG TEST a start can run (tests/pkg-test.sh).
pub const PKG_PARTS: &[&str] = &["b1", "b2", "b3", "p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8", "p9", "m"];

/// The PKG start (tests/pkg-test.sh): Some(part); Some("") – a bad phase (fails at once).
pub fn pkg() -> Option<&'static str> {
    match PKG_PHASE.load(Ordering::SeqCst) {
        0 => None,
        n => Some(PKG_PARTS.get(n as usize - 1).copied().unwrap_or("")),
    }
}

/// The UPDATE start (tests/update-test.sh): Some(step); Some("") – a bad phase (fails at once).
pub fn update() -> Option<&'static str> {
    // Written once by detect_phase before any other core runs, only read afterwards.
    let (b, n) = unsafe { &*core::ptr::addr_of!(UPDATE_STEP) };
    match *n {
        0 => None,
        u8::MAX => Some(""),
        n => core::str::from_utf8(&b[..n as usize]).ok(),
    }
}

/// The INSTALL start (tests/install-test.sh): Some(step); Some("") – a bad phase (fails at once).
pub fn install() -> Option<&'static str> {
    // As UPDATE_STEP: written once before any other core runs.
    let (b, n) = unsafe { &*core::ptr::addr_of!(INSTALL_STEP) };
    match *n {
        0 => None,
        u8::MAX => Some(""),
        n => core::str::from_utf8(&b[..n as usize]).ok(),
    }
}

/// The IOMMU start (tests/iommu-modes.sh, tests/iommu-mutants.sh): Some(case); Some("") – a bad
/// phase (fails at once).
pub fn iommu() -> Option<&'static str> {
    match IOMMU_PHASE.load(Ordering::SeqCst) {
        0 => None,
        n => Some(IOMMU_CASES.get(n as usize - 1).copied().unwrap_or("")),
    }
}

/// The audio start (tests/audio-mutants.sh): only AUDIO TEST.
pub fn audio() -> bool {
    AUDIO_PHASE.load(Ordering::SeqCst)
}

/// Restart, SDK, PKG, IOMMU, audio, soak or heap calibration start: the boot self-tests are skipped.
pub fn skip_boot() -> bool {
    restart() || usb_restart() || one_stick().is_some() || soak().is_some() || memcal().is_some() || sdk().is_some() || pkg().is_some() || update().is_some() || install().is_some() || iommu().is_some() || audio() || mem() || fs_phase() || clock_phase()
}

/// tests/fs-mutants.sh: only ABI TEST, DESOFS TEST and FILE TEST.
pub fn fs_phase() -> bool {
    FS_PHASE.load(Ordering::SeqCst)
}

/// CLOCK phase (tests/clock-mutants.sh).
pub fn clock_phase() -> bool {
    CLOCK_PHASE.load(Ordering::SeqCst)
}

/// tests/mem-mutants.sh: only MEM TEST.
pub fn mem() -> bool {
    MEM_PHASE.load(Ordering::SeqCst)
}

pub fn autotest() -> bool {
    AUTOTEST.load(Ordering::SeqCst)
}

/// In automatic mode exits QEMU with the result; otherwise does nothing.
pub fn exit_if_autotest(ok: bool) {
    if !autotest() {
        return;
    }
    serial_println!("[TEST] Exiting QEMU: {}", if ok { "PASS" } else { "FAIL" });
    unsafe { outb(DEBUG_EXIT_PORT, if ok { EXIT_PASS } else { EXIT_FAIL }) };
    // Should the device be missing – halt (test.sh will report a timeout).
    loop {
        unsafe { core::arch::asm!("cli; hlt") };
    }
}
