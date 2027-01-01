// MEM TEST (selftest build only) – no program and no set of programs can use up the kernel heap:
// every syscall has a class, gated calls reserve their quota before they work, bounded ones
// stay within their measured limits (plan V091-PLAN-ver11 §5 D, docs/ARCHITECTURE.md "Kernel
// heap").  Runs at the end of the self-tests and alone in the fw_cfg phase "mem"
// (tests/mem-mutants.sh: each mutant must make one part fail).
//
//   1/6 the gate closes: the test fills the heap with 4 KiB blocks until reserve(0) is refused –
//       at the line (maximum − reserve), to one block;
//   2/6 every gated call from the generated table (and every gated branch of sysctl / unlink)
//       gets ERROR_OUT_OF_MEMORY at the full heap (/bin/memtest2 gated);
//   3/6 the bounded calls work at the full heap (the same program); the table's rules and its
//       bounded sum; control C – the run's measurement against the quotas (heapacct::quota_check);
//   4/6 32 programs write to DeSoFS at once with the heap just under the gate: some are refused,
//       the rest finish; no grant ever put the heap plus the promises above the line; the heap
//       never came closer than 4 MiB to its maximum; nothing stays promised;
//   6/6 one budget for the heap and the large blocks: 4 tasks take blocks at once (one
//       each, then as many as they get) – two of
//       128 KiB from the heap, two of 256 KiB from the large-block area – up to the gate's line
//       (not to the refusal: the kernel's own infallible allocations need the rest), hold them:
//       budget = heap + large (a stable read), never above the maximum; all back after;
//   5/6 killed in the middle of writes – nothing stays promised, nothing given back twice;
//       up to 1000 programs wait (pipes, channels, wait_many, readkey) and hold no reservation –
//       others still get theirs; wait_many (exception W1): the right mask, no reservation and no
//       allocation after the wake, no observer left – woken, timed out, killed; a wait whose
//       condition holds keeps its ticket; the heap back where it was.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::userspace::*;
use crate::{sched, serial_println};
use crate::userspace::syscalls::{SYS_DEV_INFO, SYS_DEV_MAP, SYS_DMA_ALLOC, SYS_IRQ_BIND};
use crate::memory::heap::{self, GATE_LINE, HEAP_MAX_SIZE};
use crate::time::{sleep_ms, ticks};

macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            return Err(format!($($msg)*));
        }
    };
}

type R = Result<String, String>;

const MOUNT: &str = "/mt-mem";
const BLOCK: usize = 4096;
/// Blocks the fill may hold (the list itself is allocated before it starts).
const MAX_BLOCKS: usize = 16384;

/// The heap filled by the test with small blocks (a full heap is a full heap, not a promise).
struct Fill {
    blocks: Vec<Box<[u8; BLOCK]>>,
}

impl Fill {
    fn new() -> Self {
        Fill { blocks: Vec::with_capacity(MAX_BLOCKS) }
    }

    /// Adds blocks while a reservation of `room` would still fit (the room left is then below
    /// `room`).  false – the list is full.
    fn to(&mut self, room: usize) -> bool {
        while heap::reserve(room).is_some() {
            if self.blocks.len() == MAX_BLOCKS {
                return false;
            }
            self.blocks.push(Box::new([0u8; BLOCK]));
        }
        true
    }

    fn release(&mut self) {
        self.blocks.clear();
        self.blocks.shrink_to(MAX_BLOCKS);
    }
}

/// Room for no gated call: every quota is at least 16 KiB.
const FULL: usize = 16 * 1024;

fn wait_for(ms: u64, mut cond: impl FnMut() -> bool) -> bool {
    let end = ticks() + ms;
    while !cond() {
        if ticks() > end {
            return false;
        }
        sleep_ms(1);
    }
    true
}

fn start(args: &[&str], opts: SpawnOptions) -> Result<sched::TaskId, String> {
    exec("/bin/memtest2", args, "/", &opts).map_err(|e| format!("exec memtest2 {:?}: {}", args.get(1), e))
}

fn gone(id: sched::TaskId) -> bool {
    sched::task_info(id).is_none()
}

fn exit_code(id: sched::TaskId) -> Option<i64> {
    match exit_info(id)?.kind {
        ExitKind::Exit(c) => Some(c),
        _ => None,
    }
}

fn output(id: sched::TaskId) -> String {
    String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned()
}

fn msg(data: &[u8]) -> channel::Message {
    channel::Message { data: data.to_vec(), handles: Vec::new(), sender: 0 }
}

/// Promised now (bytes).
fn promised() -> usize {
    heap::reserved().0
}

pub fn self_test() {
    serial_println!("[MEM TEST] Starting kernel heap tests (classes, reservations, waits)...");
    crate::selftest::begin();
    let heap_before = heap::in_use();
    let base = promised();
    let under0 = heap::reserved().1;
    let mut fill = Fill::new();
    let disk = match crate::fs::desofs::test_write::formatted_ram(4096) {
        Ok(d) => d,
        Err(e) => {
            serial_println!("[MEM TEST] FAIL: a DeSoFS volume for the test: {}", e);
            return;
        }
    };
    let _ = crate::fs::mkdir(MOUNT);
    if crate::fs::mount_disk(disk, MOUNT) != crate::fs::DiskMount::DeSoFs(None) {
        serial_println!("[MEM TEST] FAIL: mount the test volume");
        crate::block::remove(disk);
        return;
    }
    // The one budget matches its two parts before anything (and after everything, below).
    if let Err(e) = heap::budget_matches() {
        serial_println!("[MEM TEST] FAIL: the budget before the test: {}", e);
        return;
    }
    let parts: [(&str, fn(&mut Fill, usize) -> R); 6] = [
        ("the gate closes", part1),
        ("gated calls at the full heap", part2),
        ("bounded calls at the full heap, the table, control C", part3),
        ("many writers at the gate", part4),
        ("kills, 1000 waiters, wait_many (W1), the heap back", part5),
        ("one budget for the heap and the large blocks", part6),
    ];
    let mut ok = true;
    for (k, (name, f)) in parts.iter().enumerate() {
        let r = f(&mut fill, base);
        fill.release();
        match r {
            Ok(line) => serial_println!("[MEM TEST] {}/6 {}: {} PASS", k + 1, name, line),
            Err(e) => {
                serial_println!("[MEM TEST] FAIL: {}: {}", name, e);
                ok = false;
                break;
            }
        }
    }
    let _ = crate::fs::unmount(MOUNT);
    let _ = crate::fs::remove(MOUNT);
    crate::block::remove(disk);
    if ok {
        // Ended processes reaped before the heap is compared.
        let _ = crate::selftest::settled_free_frames();
        let under = heap::reserved().1 - under0;
        let now = heap::in_use();
        if under != 0 {
            serial_println!("[MEM TEST] FAIL: {} tickets given back too often (underflow)", under);
            return;
        }
        let (_, peak, budget_under) = heap::budget();
        if budget_under != 0 || peak > HEAP_MAX_SIZE {
            serial_println!("[MEM TEST] FAIL: the budget: {} give-backs below zero, peak {} KiB (maximum {} KiB)", budget_under, peak / 1024, HEAP_MAX_SIZE / 1024);
            return;
        }
        if let Err(e) = heap::budget_matches() {
            serial_println!("[MEM TEST] FAIL: the budget after the test: {}", e);
            return;
        }
        let diff = now as i64 - heap_before as i64;
        let high_water = HIGH_WATER.load(Ordering::SeqCst) as i64;
        if diff > 2 * 1024 * 1024 + high_water || diff < -2 * 1024 * 1024 {
            serial_println!("[MEM TEST] FAIL: the heap did not come back: {} KiB before, {} KiB after (allowed: ±2048 KiB + {} KiB capacity left by the first round of waiters)", heap_before / 1024, now / 1024, high_water / 1024);
            return;
        }
        // The heap watch works: looks were taken (every 100 ms and between suites), and the
        // large blocks counted by size are the ones counted by who asked.
        let w = heap::watch_report();
        let by_who: u64 = w.sites.iter().map(|s| s.2).sum::<u64>() + w.sites_full;
        if w.samples == 0 || w.sampled_min_kib == 0 || w.large_allocs != by_who || w.large_frees > w.large_allocs {
            serial_println!(
                "[MEM TEST] FAIL: the heap watch: {} looks, smallest largest block {} KiB, {} large allocations by size but {} by who asked, {} frees",
                w.samples,
                w.sampled_min_kib,
                w.large_allocs,
                by_who,
                w.large_frees
            );
            return;
        }
        serial_println!(
            "[MEM TEST] heap watch: {} looks (the longest gap {} ms), the largest block at least {} KiB (at {}), {} large allocations",
            w.samples,
            w.gap_max_ms,
            w.sampled_min_kib,
            w.sampled_min_at,
            w.large_allocs
        );
        crate::selftest::pass();
    }
}

// 1/5 ------------------------------------------------------------------------------------------

fn part1(fill: &mut Fill, _base: usize) -> R {
    // reserve(0) refused = the heap in use plus the promises above the line.
    while heap::reserve(0).is_some() {
        check!(fill.blocks.len() < MAX_BLOCKS, "{} blocks of 4 KiB and reserve(0) still fits – the gate does not close", MAX_BLOCKS);
        fill.blocks.push(Box::new([0u8; BLOCK]));
    }
    let c = heap::committed();
    // Others allocate and free meanwhile: one block of ours plus 64 KiB of theirs.
    check!(c > GATE_LINE, "refused at {} KiB, below the line {} KiB", c / 1024, GATE_LINE / 1024);
    check!(c <= GATE_LINE + BLOCK + 64 * 1024, "refused only at {} KiB, the line is {} KiB", c / 1024, GATE_LINE / 1024);
    Ok(format!("{} blocks of 4 KiB, reserve(0) refused at {} KiB in use + promised (the line {} KiB = {} MiB − {} MiB reserve)", fill.blocks.len(), c / 1024, GATE_LINE / 1024, HEAP_MAX_SIZE >> 20, heap::KERNEL_RESERVE >> 20))
}

// 2/5 and 3/5 ----------------------------------------------------------------------------------

/// The result of /bin/memtest2 gated – parts 2 and 3 read it.
static mut GATED: Option<String> = None;

fn gated_result() -> Option<String> {
    unsafe { (*core::ptr::addr_of!(GATED)).clone() }
}

/// The list the program gets: every gated number with the handles its rights row asks for,
/// the gated sysctl actions with a harmless argument, unlink / unlinkat on DeSoFS.
fn gated_list() -> (String, usize) {
    use crate::userspace::abi_generated::{GATE, HEAP_CLASS, HEAP_GATED};
    let mut s = String::new();
    let mut n = 0;
    for (nr, &c) in HEAP_CLASS.iter().enumerate() {
        if c != HEAP_GATED {
            continue;
        }
        s.push_str(&format!("G {}", nr));
        for g in GATE.iter().filter(|g| g.0 == nr as u64) {
            s.push_str(&format!(" {}:{:x}:{:x}", g.1, g.2, g.3));
        }
        s.push('\n');
        n += 1;
    }
    // sysctl: disk 999 (none), stress 601 s (refused before it runs), a RAM disk of 1 MiB – each
    // harmless if the gate did not refuse it.
    for op in 1..=crate::shell::SYSCTL_LAST {
        let arg = match op {
            crate::shell::SYSCTL_RAMDISK => 1,
            crate::shell::SYSCTL_STRESS => 601,
            _ => 999,
        };
        if let crate::userspace::heapgate::Need::Gated(_) = crate::userspace::heapgate::sysctl_need(op, if op == crate::shell::SYSCTL_RAMDISK { 1 } else { 0 }) {
            s.push_str(&format!("S {} {}\n", op, arg));
            n += 1;
        }
    }
    s.push_str(&format!("U {}/no-such-file\nA no-such-file\n", MOUNT));
    (s, n + 2)
}

fn part2(fill: &mut Fill, _base: usize) -> R {
    let (list, expected) = gated_list();
    let (ctrl, ctrl_k) = channel::new();
    let (done, done_k) = channel::new();
    let opts = SpawnOptions {
        stdin: Some(Vec::new()),
        capture: true,
        hw_root: true,
        sysctl: true,
        input: true,
        blk: true,
        settime: true,
        screen: true,
        chans: alloc::vec![(9, ctrl), (10, done)],
        ..SpawnOptions::default()
    };
    let id = start(&["memtest2", "gated", MOUNT], opts)?;
    let send = ctrl_k.send(msg(list.as_bytes()), false);
    check!(send.is_ok(), "the list to memtest2: {:?}", send.err().map(|e| e.0));
    let ready = ctrl_k.recv_timeout(30_000);
    check!(matches!(&ready, Ok(m) if m.data == b"ready"), "memtest2 not ready: {:?} {}", ready.err(), output(id).trim());
    // Full: no gated call fits; kept full until the program says it is done (it closes its end).
    let _ = heap::commit_max_reset();
    check!(fill.to(FULL), "fill: block list full");
    let _ = ctrl_k.send(msg(b"go"), true);
    let mut in_use_max = 0usize;
    let end = ticks() + 60_000;
    while !done_k.peer_closed() && !gone(id) && ticks() < end {
        if !fill.to(FULL) {
            break;
        }
        in_use_max = in_use_max.max(heap::in_use());
        sleep_ms(1);
    }
    let done_ok = done_k.peer_closed();
    fill.release();
    let res = ctrl_k.recv_timeout(30_000);
    let _ = wait_for(10_000, || gone(id));
    check!(done_ok, "memtest2 did not finish at the full heap: {}", output(id).trim());
    let text = match res {
        Ok(m) => String::from_utf8_lossy(&m.data).into_owned(),
        Err(e) => return Err(format!("no result from memtest2 ({}): {}", e, output(id).trim())),
    };
    unsafe { GATED = Some(text.clone()) };
    let field = |k: &str| -> String { text.split_whitespace().find_map(|w| w.strip_prefix(k)).unwrap_or("").into() };
    let bad = text.split("bad=[").nth(1).and_then(|t| t.split(']').next()).unwrap_or("?").trim().to_string();
    let skipped = text.split("skipped=[").nth(1).and_then(|t| t.split(']').next()).unwrap_or("?").trim().to_string();
    check!(field("full=") == "yes", "memtest2 never saw the full heap: {}", text);
    check!(bad.is_empty(), "gated calls not refused at the full heap (nr=result): {} – {}", bad, text);
    let tested: usize = field("tested=").parse().unwrap_or(0);
    let refused: usize = field("refused=").parse().unwrap_or(0);
    // Calls needing a device are skipped when no device is free (a service holds it).
    let need_dev = [SYS_DEV_INFO, SYS_DEV_MAP, SYS_IRQ_BIND, SYS_DMA_ALLOC];
    let skipped_ok = skipped.split_whitespace().all(|n| n.parse::<u64>().map(|n| need_dev.contains(&n)).unwrap_or(false));
    check!(skipped_ok, "gated calls without a handle to try them with: {}", skipped);
    let n_skipped = skipped.split_whitespace().count();
    check!(tested + n_skipped == expected && refused == tested, "tested {} + skipped {} of {}, refused {}: {}", tested, n_skipped, expected, refused, text);
    // The reserve: the heap in use stayed within the line plus the bounded sum.
    let limit = GATE_LINE + crate::userspace::abi_generated::HEAP_SUM.4 as usize * 1024;
    check!(in_use_max <= limit, "the heap reached {} KiB at the full gate – more than the line + the bounded sum ({} KiB)", in_use_max / 1024, limit / 1024);
    Ok(format!(
        "{} of {} gated calls and branches refused with ERROR_OUT_OF_MEMORY (brk: its end unchanged){}; the heap at most {} KiB (line {} KiB + bounded sum {} KiB)",
        refused,
        expected,
        if n_skipped > 0 { format!(", {} skipped – no free device: {}", n_skipped, skipped) } else { String::new() },
        in_use_max / 1024,
        GATE_LINE / 1024,
        crate::userspace::abi_generated::HEAP_SUM.4
    ))
}

fn part3(_fill: &mut Fill, _base: usize) -> R {
    let text = gated_result().unwrap_or_default();
    let bb = text.split("bounded_bad=[").nth(1).and_then(|t| t.split(']').next()).unwrap_or("?").trim().to_string();
    let bounded: u64 = text.split_whitespace().find_map(|w| w.strip_prefix("bounded=")).and_then(|v| v.parse().ok()).unwrap_or(0);
    check!(bb.is_empty() && bounded >= 8, "bounded calls failed at the full heap: [{}] ({} tried) – {}", bb, bounded, text);
    // The table: class rules and the bounded sum (as tools/abigen.py checked them).
    if let Err(e) = crate::userspace::heapgate::check_table() {
        return Err(format!("the heap table: {}", e));
    }
    // One write alone on a quiet system: its clean windows give `write` a measured peak (64 KiB
    // pieces to DeSoFS), so control C checks it against the quota whatever ran before.
    let w = start(&["memtest2", "writer", "99", "0", MOUNT], SpawnOptions { stdin: Some(Vec::new()), capture: true, ..SpawnOptions::default() })?;
    check!(wait_for(30_000, || gone(w)), "a lone writer did not end");
    check!(exit_code(w) == Some(12 * 13), "a lone writer at a free heap: code {:?} (12 writes expected)", exit_code(w));
    let _ = crate::fs::remove(&format!("{}/w99", MOUNT));
    // Control C: this run's measurement against the classes and quotas.
    let q = crate::memory::heapacct::quota_check();
    for l in &q.lines {
        serial_println!("{}", l);
    }
    check!(q.ok(), "control C: quota_over={} none_alloc={} switch_over={} bounded_sum_kib={} task_over={} irq_over={} reserve_over={}", q.quota_over, q.none_alloc, q.switch_over, q.bounded_sum_kib, q.task_over, q.irq_over, q.reserve_over);
    Ok(format!(
        "{} bounded calls worked (close, seek, munmap, kill, wait for a killed child and for one that exited at the full heap, unlink on ramfs, an unknown sysctl action, irq_read / screen when held); table rules and the bounded sum hold; control C: no quota over, no `none` call allocated, bounded off the CPU <= 1 KiB, bounded sum {} KiB <= {} KiB, system tasks and interrupts within limits",
        bounded,
        q.bounded_sum_kib,
        crate::userspace::abi_generated::HEAP_SUM.4
    ))
}

// 4/5 ------------------------------------------------------------------------------------------

const WRITERS: usize = 32;

fn part4(fill: &mut Fill, base: usize) -> R {
    // Room for two writes (256 KiB each) under the line.
    let room = 2 * 256 * 1024;
    // They open their files now and sleep until START – the heap is filled meanwhile.
    let start_ms = crate::time::uptime_ms() + 8000;
    let mut ids = Vec::new();
    for i in 0..WRITERS {
        let (a, b) = (format!("{}", i), format!("{}", start_ms));
        ids.push(start(&["memtest2", "writer", &a, &b, MOUNT], SpawnOptions { stdin: Some(Vec::new()), capture: true, ..SpawnOptions::default() })?);
    }
    check!(wait_for(7000, || ids.iter().all(|&id| matches!(sched::task_info(id).map(|t| t.state), Some(sched::State::Blocked)))), "writers not waiting for the start");
    check!(fill.to(room + BLOCK), "fill: block list full");
    check!(crate::time::uptime_ms() < start_ms, "the fill took past the writers' start");
    let _ = heap::commit_max_reset();
    let _ = crate::memory::heapacct::window_peak_reset();
    let all = wait_for(120_000, || {
        let _ = fill.to(room + BLOCK);
        ids.iter().all(|&id| gone(id))
    });
    let peak = crate::memory::heapacct::window_peak_reset() as usize;
    let commit = heap::commit_max_reset();
    fill.release();
    check!(all, "writers did not finish");
    let (mut ok, mut refused) = (0i64, 0i64);
    for &id in &ids {
        match exit_code(id) {
            Some(c) if (0..=168).contains(&c) => {
                ok += c / 13;
                refused += c % 13;
            }
            other => return Err(format!("a writer ended with {:?}: {}", other, output(id).trim())),
        }
    }
    check!(ok > 0 && refused > 0, "{} writes done, {} refused – expected some of both", ok, refused);
    check!(commit <= GATE_LINE, "a grant put the heap plus the promises at {} KiB – above the line {} KiB", commit / 1024, GATE_LINE / 1024);
    let margin = HEAP_MAX_SIZE.saturating_sub(peak);
    check!(margin >= 4 * 1024 * 1024, "the heap came {} KiB close to its maximum (peak {} KiB) – less than 4 MiB", margin / 1024, peak / 1024);
    check!(wait_for(2000, || promised() <= base), "{} KiB still promised after the writers ({} KiB before)", promised() / 1024, base / 1024);
    for i in 0..WRITERS {
        let _ = crate::fs::remove(&format!("{}/w{}", MOUNT, i));
    }
    Ok(format!(
        "{} writers of 12 × 64 KiB at once with room for 2 writes: {} done, {} refused; the most at a grant {} KiB <= the line {} KiB; the heap at most {} KiB, {} KiB from its maximum (>= 4 MiB); nothing promised after",
        WRITERS,
        ok,
        refused,
        commit / 1024,
        GATE_LINE / 1024,
        peak / 1024,
        margin / 1024
    ))
}

// 5/5 ------------------------------------------------------------------------------------------

/// What the first round of waiters left as capacity (structures grown to its size), when a
/// second round showed it does not grow again – allowed in the final heap comparison.
static HIGH_WATER: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Starts up to `max` waiters of the six kinds, 16 processes below the limit an ordinary
/// program has (MAX_PROCS − PROC_RESERVE), so a program started after them can still start
/// its own child.
fn spawn_waiters(max: usize) -> Result<(Vec<sched::TaskId>, [usize; 6]), String> {
    use crate::userspace::process::{LIVE_PROCS, MAX_PROCS, PROC_RESERVE};
    let room_line = MAX_PROCS - PROC_RESERVE - 16;
    let mut ids = Vec::new();
    let mut per_kind = [0usize; 6];
    for i in 0..max {
        if LIVE_PROCS.load(Ordering::SeqCst) >= room_line {
            break;
        }
        let k = i % KINDS.len();
        // readkey waits for the keyboard (no buffer); the others get an empty one.
        let opts = SpawnOptions { stdin: if KINDS[k] == "rk" { None } else { Some(Vec::new()) }, ..SpawnOptions::default() };
        match exec("/bin/memtest2", &["memtest2", "waiter", KINDS[k]], "/", &opts) {
            Ok(id) => {
                ids.push(id);
                per_kind[k] += 1;
            }
            Err(ExecError::TooManyProcesses) => break,
            Err(e) => return Err(format!("waiter {}: {}", i, e)),
        }
    }
    Ok((ids, per_kind))
}

const WAITERS: usize = 1000;
const KINDS: [&str; 6] = ["pr", "pw", "cr", "cs", "wm", "rk"];

static NOSLEEP_Q: crate::sched::sync::WaitQueue = crate::sched::sync::WaitQueue::new();
static NOSLEEP_FLAG: AtomicBool = AtomicBool::new(false);

fn nosleep_waker(_: usize) {
    sleep_ms(20);
    NOSLEEP_FLAG.store(true, Ordering::SeqCst);
    NOSLEEP_Q.wake_all();
}

fn part5(fill: &mut Fill, base: usize) -> R {
    let mut notes: Vec<String> = Vec::new();

    // a) Killed in the middle of writes: what they promised comes back, once.
    let under0 = heap::reserved().1;
    let mut ids = Vec::new();
    for i in 0..4 {
        ids.push(start(&["memtest2", "killme", &format!("{}/k{}", MOUNT, i)], SpawnOptions { stdin: Some(Vec::new()), capture: true, ..SpawnOptions::default() })?);
    }
    sleep_ms(300);
    for &id in &ids {
        let _ = sched::request_exit(id);
    }
    check!(wait_for(10_000, || ids.iter().all(|&id| gone(id))), "killed writers did not end");
    // Waited for first, judged after the underflow check: a ticket given back twice can also
    // leave bytes promised (the second give-back that did not fit is only counted), and the
    // underflow is the exact reason then.
    let back = wait_for(2000, || promised() <= base);
    check!(heap::reserved().1 == under0, "a ticket of a killed call was given back twice ({} underflows)", heap::reserved().1 - under0);
    check!(back, "{} KiB still promised after 4 writers were killed ({} KiB before) – a ticket was not given back", promised() / 1024, base / 1024);
    for i in 0..4 {
        let _ = crate::fs::remove(&format!("{}/k{}", MOUNT, i));
    }
    notes.push(String::from("4 writers killed in the middle: nothing stays promised, nothing given back twice"));

    // b) Up to 1000 waiters hold no reservation; others still get theirs.  The waiters stop 16
    // processes below the limit an ordinary program has (MAX_PROCS − PROC_RESERVE), so the
    // program started after them can still start its own child.
    use crate::userspace::process::LIVE_PROCS;
    let _ = crate::selftest::settled_free_frames();
    let h_round0 = heap::in_use();
    let (ids, per_kind) = spawn_waiters(WAITERS)?;
    let n = ids.len();
    let asleep = wait_for(60_000, || ids.iter().all(|&id| matches!(sched::task_info(id).map(|t| t.state), Some(sched::State::Blocked))));
    let early: Vec<i64> = ids.iter().filter(|&&id| gone(id)).filter_map(|&id| exit_code(id)).take(5).collect();
    let res_waiting = promised();
    let other = heap::reserve(256 * 1024).is_some();
    let alive_id = start(&["memtest2", "alive", &format!("{}/alive", MOUNT)], SpawnOptions { stdin: Some(Vec::new()), capture: true, ..SpawnOptions::default() });
    let alive_ok = match &alive_id {
        Ok(id) => wait_for(30_000, || gone(*id)) && exit_code(*id) == Some(0),
        Err(_) => false,
    };
    for &id in &ids {
        let _ = sched::request_exit(id);
    }
    let all_gone = wait_for(60_000, || ids.iter().all(|&id| gone(id)));
    let _ = crate::fs::remove(&format!("{}/alive", MOUNT));
    check!(res_waiting <= base + 2 * 1024 * 1024, "{} KiB promised while {} programs wait – their tickets were not given back", res_waiting / 1024, n);
    check!(other, "a 256 KiB reservation refused while {} programs wait", n);
    check!(n >= 800, "only {} waiters started (the process limit, {} processes)", n, LIVE_PROCS.load(Ordering::SeqCst));
    check!(asleep, "not all {} waiters went to sleep (ended early: {:?})", n, early);
    check!(alive_ok, "a program writing to DeSoFS and starting another failed while {} programs wait: {:?}", n, alive_id.as_ref().map(|&id| output(id)));
    check!(all_gone, "killed waiters did not end");
    check!(wait_for(2000, || promised() <= base), "{} KiB still promised after the waiters ended", promised() / 1024);
    // A leak or a high-water mark?  The first round may leave structures grown to its size
    // (their capacity stays); a second round of the same size must not grow the heap again.
    let _ = crate::selftest::settled_free_frames();
    let h_round1 = heap::in_use();
    let (ids2, _) = spawn_waiters(n)?;
    let asleep2 = wait_for(60_000, || ids2.iter().all(|&id| matches!(sched::task_info(id).map(|t| t.state), Some(sched::State::Blocked))));
    for &id in &ids2 {
        let _ = sched::request_exit(id);
    }
    check!(wait_for(60_000, || ids2.iter().all(|&id| gone(id))), "killed waiters of the second round did not end");
    check!(asleep2, "not all {} waiters of the second round went to sleep", ids2.len());
    let _ = crate::selftest::settled_free_frames();
    let h_round2 = heap::in_use();
    let grew = h_round2 as i64 - h_round1 as i64;
    check!(
        grew <= 512 * 1024,
        "the heap grew by {} KiB in a second round of {} waiters (first round: {} -> {} KiB, second: -> {} KiB) – about {} B per process stays",
        grew / 1024,
        ids2.len(),
        h_round0 / 1024,
        h_round1 / 1024,
        h_round2 / 1024,
        grew.max(0) as usize / ids2.len().max(1)
    );
    let high_water = (h_round1 as i64 - h_round0 as i64).max(0) as usize;
    HIGH_WATER.store(high_water, Ordering::SeqCst);
    notes.push(format!("a second round of {} waiters: the heap {} -> {} -> {} KiB (no growth per round; {} KiB stays as capacity from the first)", ids2.len(), h_round0 / 1024, h_round1 / 1024, h_round2 / 1024, high_water / 1024));
    notes.push(format!(
        "{} waiters (pipe read {} / pipe write {} / channel recv {} / blocking send {} / wait_many {} / readkey {}): {} KiB promised while they waited, a 256 KiB reservation and a writer + spawn still worked, all ended",
        n, per_kind[0], per_kind[1], per_kind[2], per_kind[3], per_kind[4], per_kind[5], res_waiting / 1024
    ));

    // c) wait_many (exception W1): woken, timed out, killed – at the full heap.
    for case in ["wake", "timeout", "kill"] {
        let (x, k) = channel::new();
        let w1_calls = crate::userspace::heapgate::W1_CALLS.load(Ordering::Relaxed);
        crate::userspace::heapgate::W1_AFTER_WAKE_MAX.store(0, Ordering::Relaxed);
        let id = start(&["memtest2", "w1", case], SpawnOptions { stdin: Some(Vec::new()), capture: true, chans: alloc::vec![(3, x.clone())], ..SpawnOptions::default() })?;
        check!(wait_for(10_000, || x.observers(false).len() == 1), "w1 {}: wait_many never registered", case);
        check!(fill.to(FULL), "fill: block list full");
        let r0 = promised();
        match case {
            "wake" => {
                let _ = k.send(msg(b"wake"), true);
            }
            "kill" => {
                let _ = sched::request_exit(id);
            }
            _ => {}
        }
        let ended = wait_for(10_000, || {
            let _ = fill.to(FULL);
            x.observers(false).len() == 0 && (case == "kill" || crate::userspace::heapgate::W1_CALLS.load(Ordering::Relaxed) > w1_calls)
        });
        let r1 = promised();
        let after = crate::userspace::heapgate::W1_AFTER_WAKE_MAX.load(Ordering::Relaxed);
        fill.release();
        check!(ended, "w1 {}: wait_many did not end, or left an observer ({} registered)", case, x.observers(false).len());
        check!(r1 <= r0, "w1 {}: promised went from {} to {} KiB after the wake – a reservation", case, r0 / 1024, r1 / 1024);
        check!(after == 0, "w1 {}: {} bytes allocated between the wake and the end of wait_many", case, after);
        if case != "kill" {
            let m = k.recv_timeout(20_000);
            let want: &[u8] = if case == "wake" { b"mask=1" } else { b"mask=0" };
            check!(matches!(&m, Ok(m) if m.data == want), "w1 {}: result {:?} (want {:?}): {}", case, m.as_ref().map(|m| String::from_utf8_lossy(&m.data).into_owned()), core::str::from_utf8(want).unwrap_or(""), output(id).trim());
        }
        check!(wait_for(10_000, || gone(id)), "w1 {}: memtest2 did not end", case);
        check!(x.observers(false).len() == 0, "w1 {}: an observer left after the end", case);
    }
    notes.push(String::from("wait_many (W1) woken / timed out / killed at the full heap: the right mask, no reservation, 0 bytes allocated after the wake, no observer left"));

    // d) The hook before a real sleep: not called when the condition already holds, called once
    // when the task really sleeps.
    let mut calls = 0;
    let (held, slept) = NOSLEEP_Q.wait_until_hooked(|| true, Some(10), &mut || calls += 1);
    check!(held && !slept && calls == 0, "a wait whose condition holds: held {} slept {} hook {}", held, slept, calls);
    NOSLEEP_FLAG.store(false, Ordering::SeqCst);
    check!(crate::sched::spawn("mem-waker", nosleep_waker, 0).is_ok(), "spawn the waker");
    let mut calls = 0;
    let (held, slept) = NOSLEEP_Q.wait_until_hooked(|| NOSLEEP_FLAG.load(Ordering::SeqCst), Some(5000), &mut || calls += 1);
    check!(held && slept && calls >= 1, "a real sleep: held {} slept {} hook {}", held, slept, calls);
    notes.push(String::from("the ticket goes only before a real sleep (a held condition keeps it)"));

    Ok(notes.join("; "))
}

// 6/6 ------------------------------------------------------------------------------------------

const P6_TASKS: usize = 4;
const P6_MAX: usize = 512;
const P6_ROUNDS: u64 = 3;
/// Per task, the blocks it holds (addresses; 0 = none).
static P6_BLOCKS: [[core::sync::atomic::AtomicUsize; P6_MAX]; P6_TASKS] =
    [const { [const { core::sync::atomic::AtomicUsize::new(0) }; P6_MAX] }; P6_TASKS];
/// The round the test is in (0 = stop), whether it is giving back, and per task the last round
/// it has its first block in (or none), reached the line in, and gave everything back in.
static P6_ROUND: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static P6_GIVE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static P6_FIRST: [core::sync::atomic::AtomicU64; P6_TASKS] = [const { core::sync::atomic::AtomicU64::new(0) }; P6_TASKS];
static P6_HELD: [core::sync::atomic::AtomicU64; P6_TASKS] = [const { core::sync::atomic::AtomicU64::new(0) }; P6_TASKS];
static P6_BACK: [core::sync::atomic::AtomicU64; P6_TASKS] = [const { core::sync::atomic::AtomicU64::new(0) }; P6_TASKS];
static P6_COUNT: [core::sync::atomic::AtomicUsize; P6_TASKS] = [const { core::sync::atomic::AtomicUsize::new(0) }; P6_TASKS];
static P6_EXITED: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

fn p6_layout(k: usize) -> core::alloc::Layout {
    // Tasks 0, 1: 128 KiB (the heap); 2, 3: 256 KiB (the large-block area).
    let size = if k < 2 { 128 * 1024 } else { 256 * 1024 };
    core::alloc::Layout::from_size_align(size, 16).unwrap_or(core::alloc::Layout::new::<u8>())
}

fn p6_task(k: usize) {
    use core::sync::atomic::Ordering::SeqCst;
    crate::sched::bkl::unlocked(|| {
        let l = p6_layout(k);
        let mut round = 0;
        loop {
            // The next round (or stop).
            let end = ticks() + 30_000;
            while P6_ROUND.load(SeqCst) == round && ticks() < end {
                core::hint::spin_loop();
            }
            let r = P6_ROUND.load(SeqCst);
            if r == 0 || r == round {
                break;
            }
            round = r;
            // Take while the whole budget is below the gate's line (memory in use before the
            // test included); one block over at most.
            // At most 32 MiB per task: a budget that missed the area's blocks (the mutant
            // budgetskip) must not take every frame of the machine.
            let cap = (HEAP_MAX_SIZE / 2 / l.size()).min(P6_MAX);
            let mut n = 0;
            while n < cap && heap::budget().0 < GATE_LINE {
                let p = unsafe { alloc::alloc::alloc(l) };
                if p.is_null() {
                    break;
                }
                P6_BLOCKS[k][n].store(p as usize, SeqCst);
                n += 1;
                // A task that the scheduler lets run late would find the budget used up by the
                // others: nobody takes a second block before everyone has the first.
                if n == 1 {
                    P6_FIRST[k].store(round, SeqCst);
                    let end = ticks() + 15_000;
                    while P6_ROUND.load(SeqCst) == round && P6_FIRST.iter().any(|f| f.load(SeqCst) != round) && ticks() < end {
                        core::hint::spin_loop();
                    }
                }
            }
            // Also without a block – the others must not wait for it.
            P6_FIRST[k].store(round, SeqCst);
            P6_COUNT[k].store(n, SeqCst);
            P6_HELD[k].store(round, SeqCst);
            // Hold until the test has looked.
            let end = ticks() + 30_000;
            while P6_GIVE.load(SeqCst) != round && ticks() < end {
                core::hint::spin_loop();
            }
            for slot in P6_BLOCKS[k].iter().take(n) {
                let p = slot.swap(0, SeqCst);
                if p != 0 {
                    unsafe { alloc::alloc::dealloc(p as *mut u8, l) };
                }
            }
            P6_BACK[k].store(round, SeqCst);
        }
    });
    P6_EXITED.fetch_add(1, core::sync::atomic::Ordering::SeqCst);
}

fn part6(_fill: &mut Fill, _base: usize) -> R {
    use core::sync::atomic::Ordering::SeqCst;
    let before = heap::budget().0;
    P6_ROUND.store(0, SeqCst);
    P6_GIVE.store(0, SeqCst);
    P6_EXITED.store(0, SeqCst);
    for k in 0..P6_TASKS {
        P6_FIRST[k].store(0, SeqCst);
        P6_HELD[k].store(0, SeqCst);
        P6_BACK[k].store(0, SeqCst);
    }
    for k in 0..P6_TASKS {
        check!(sched::spawn("t-budget", p6_task, k).is_ok(), "spawn task {}", k);
    }
    let mut result: R = Ok(String::new());
    let mut held_kib = 0;
    let mut counts = [0usize; P6_TASKS];
    for r in 1..=P6_ROUNDS {
        P6_ROUND.store(r, SeqCst);
        if !wait_for(20_000, || (0..P6_TASKS).all(|k| P6_HELD[k].load(SeqCst) == r)) {
            result = Err(format!("round {}: the tasks did not reach the line", r));
            break;
        }
        // Everyone holds: the budget near the line, every task holding something, the one
        // budget equal to its two parts.
        let b = heap::budget().0;
        for k in 0..P6_TASKS {
            counts[k] = P6_COUNT[k].load(SeqCst);
        }
        held_kib = b / 1024;
        if b + 512 * 1024 < GATE_LINE {
            result = Err(format!("round {}: the tasks stopped at {} KiB, the line is {} KiB", r, b / 1024, GATE_LINE / 1024));
        } else if counts.iter().any(|&c| c == 0) {
            result = Err(format!("round {}: a task holds nothing (blocks held: {:?})", r, counts));
        } else if let Err(e) = heap::budget_matches() {
            result = Err(format!("round {}, all blocks held: {}", r, e));
        }
        P6_GIVE.store(r, SeqCst);
        if !wait_for(20_000, || (0..P6_TASKS).all(|k| P6_BACK[k].load(SeqCst) == r)) && result.is_ok() {
            result = Err(format!("round {}: the tasks did not give back", r));
        }
        if result.is_err() {
            break;
        }
    }
    // Stop the tasks (also after a failure – they must not hold the heap at the line).
    P6_ROUND.store(0, SeqCst);
    P6_GIVE.store(u64::MAX, SeqCst);
    check!(wait_for(35_000, || P6_EXITED.load(SeqCst) == P6_TASKS), "the tasks did not end");
    result?;
    let (_, peak, under) = heap::budget();
    check!(peak <= HEAP_MAX_SIZE, "the budget peaked at {} KiB – above the maximum {} KiB", peak / 1024, HEAP_MAX_SIZE / 1024);
    check!(under == 0, "{} give-backs below zero", under);
    // Everything given back: the budget below where it was + 128 KiB (the smallest block of the
    // part – 128 KiB and 256 KiB blocks never wait in the CPU lists), up to 2 s.  Not equal:
    // the rest of the kernel takes and frees its own memory meanwhile (lower after is normal).
    // Counting errors are the equality's job (`budget_matches`, below) and the underflow's.
    let back = wait_for(2_000, || heap::budget().0 < before + 128 * 1024);
    check!(back, "the budget did not come back: {} B before, {} B after (a block of the part kept?)", before, heap::budget().0);
    check!(heap::budget_matches().is_ok(), "after the test: {}", heap::budget_matches().err().unwrap_or_default());
    Ok(format!(
        "{} rounds: 4 tasks (2 × 128 KiB from the heap, 2 × 256 KiB from the area) to the line {} KiB – held {} KiB, blocks {:?}; budget = heap + large while held; peak {} KiB ≤ {} KiB; back",
        P6_ROUNDS,
        GATE_LINE / 1024,
        held_kib,
        counts,
        peak / 1024,
        HEAP_MAX_SIZE / 1024
    ))
}
