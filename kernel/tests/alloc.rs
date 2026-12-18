// Heap and frame allocator on their own locks – self-tests
// (selftest build only, --cfg selftest).  Everything here runs WITHOUT the Big Kernel
// Lock, on many CPUs at once.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::userspace::*;
use crate::arch::x86_64::{cpu, smp, tlb};
use crate::sched::bkl;
use crate::serial_println;
use crate::time::ticks;

macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            serial_println!("[ALLOC TEST] FAIL: {}", format_args!($($msg)*));
            STOP.store(true, Ordering::SeqCst);
            crate::time::set_tick_hook(None);
            return;
        }
    };
}

static STOP: AtomicBool = AtomicBool::new(false);
static DONE: AtomicU64 = AtomicU64::new(0);
static BAD: AtomicU64 = AtomicU64::new(0);
static CPUS: AtomicU64 = AtomicU64::new(0);
static OPS: AtomicU64 = AtomicU64::new(0);
static IRQ_ALLOCS: AtomicU64 = AtomicU64::new(0);

const BIG_ROUNDS: usize = 12;
/// More than SHRINK_AT (512 KiB) – every free shrinks the heap
/// (TLB shootdown), every allocation grows it (map_page) – without the BKL.
const BIG_WORDS: usize = 640 * 1024 / 8;
const SMALL_ROUNDS: u64 = 1500;

fn wait_for(ms: u64, mut cond: impl FnMut() -> bool) -> bool {
    let end = ticks() + ms;
    while !cond() {
        if ticks() > end {
            return false;
        }
        crate::time::sleep_ms(1);
    }
    true
}

fn pattern(i: usize, round: usize, j: usize) -> u64 {
    ((i as u64) << 56) ^ ((round as u64) << 40) ^ j as u64 ^ 0x5A5A_0000_0000
}

// ------------------------------------------------------------
// Block taken on one CPU, freed on another (per-CPU heap lists)
// ------------------------------------------------------------

/// Producer -> consumer channel: (address, size, pattern seed, allocating CPU).
static XCHAN: crate::sched::spin::SpinLock<Vec<(usize, usize, u32, u8)>> =
    crate::sched::spin::SpinLock::new("alloc-xchan", crate::sched::spin::level::TEST_INNER, Vec::new());
static X_PRODUCED: AtomicU64 = AtomicU64::new(0);
static X_FREED: AtomicU64 = AtomicU64::new(0);
/// Freed on a different CPU than allocated.
static X_CROSS: AtomicU64 = AtomicU64::new(0);
static X_PRODUCERS_LEFT: AtomicU64 = AtomicU64::new(0);
const X_ROUNDS: u32 = 6000;
/// Sizes: all classes, including non-powers of 2 (rounded up to a class).
// Also large classes (up to 32 KiB) and class boundaries.
const X_SIZES: [usize; 17] = [8, 16, 24, 40, 64, 100, 128, 300, 512, 777, 1500, 2048, 2049, 4096, 6000, 12000, 32768];

fn x_byte(seed: u32, k: usize) -> u8 {
    (seed as usize).wrapping_mul(31).wrapping_add(k * 7) as u8 ^ 0xA5
}

fn x_fill(p: *mut u8, size: usize, seed: u32) {
    for k in 0..size {
        unsafe { *p.add(k) = x_byte(seed, k) };
    }
}

fn x_ok(p: *const u8, size: usize, seed: u32) -> bool {
    (0..size).all(|k| unsafe { *p.add(k) } == x_byte(seed, k))
}

fn x_layout(size: usize) -> core::alloc::Layout {
    core::alloc::Layout::from_size_align(size, 8).unwrap()
}

/// Producer: takes blocks, fills them with a pattern, keeps every fourth until the end
/// (checked at the end – frees by others must not touch it), hands the rest
/// to consumers through the channel.
fn x_producer(i: usize) {
    bkl::unlocked(|| {
        let mut kept: Vec<(usize, usize, u32)> = Vec::with_capacity(X_ROUNDS as usize / 4 + 1);
        for r in 0..X_ROUNDS {
            if STOP.load(Ordering::Relaxed) {
                break;
            }
            let size = X_SIZES[(r as usize + i * 5) % X_SIZES.len()];
            let seed = (i as u32) << 24 | r;
            let p = unsafe { alloc::alloc::alloc(x_layout(size)) };
            if p.is_null() {
                BAD.store(3, Ordering::SeqCst);
                break;
            }
            let at = cpu::id() as u8;
            x_fill(p, size, seed);
            if r % 4 == 0 {
                kept.push((p as usize, size, seed));
                continue;
            }
            // Bounded channel – we do not flood the heap.
            loop {
                {
                    let mut q = XCHAN.lock();
                    if q.len() < 256 {
                        q.push((p as usize, size, seed, at));
                        break;
                    }
                }
                crate::sched::yield_now();
            }
            X_PRODUCED.fetch_add(1, Ordering::Relaxed);
        }
        for &(p, size, seed) in kept.iter() {
            if !x_ok(p as *const u8, size, seed) {
                let _ = BAD.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst);
            }
            unsafe { alloc::alloc::dealloc(p as *mut u8, x_layout(size)) };
        }
    });
    X_PRODUCERS_LEFT.fetch_sub(1, Ordering::SeqCst);
    DONE.fetch_add(1, Ordering::SeqCst);
}

/// Consumer: checks the pattern (nobody wrote over the block in transit) and frees it
/// – usually on a different CPU than the one that took the block.
fn x_consumer(_: usize) {
    bkl::unlocked(|| loop {
        let item = XCHAN.lock().pop();
        match item {
            Some((p, size, seed, at)) => {
                if !x_ok(p as *const u8, size, seed) {
                    let _ = BAD.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst);
                }
                // Write over the block right before freeing it (like real code).
                unsafe { core::ptr::write_bytes(p as *mut u8, 0xEE, size) };
                if cpu::id() as u8 != at {
                    X_CROSS.fetch_add(1, Ordering::Relaxed);
                }
                CPUS.fetch_or(1 << cpu::id(), Ordering::Relaxed);
                unsafe { alloc::alloc::dealloc(p as *mut u8, x_layout(size)) };
                X_FREED.fetch_add(1, Ordering::Relaxed);
            }
            None => {
                if X_PRODUCERS_LEFT.load(Ordering::SeqCst) == 0 && XCHAN.lock().is_empty() {
                    break;
                }
                crate::sched::yield_now();
            }
        }
    });
    DONE.fetch_add(1, Ordering::SeqCst);
}

/// Large blocks: the heap grows and shrinks in parallel on several CPUs.
/// Largest heap size during the large-block test (blocks may
/// fit into holes – then the heap does not grow and there is nothing to return).
static PEAK: AtomicU64 = AtomicU64::new(0);

fn big(i: usize) {
    bkl::unlocked(|| {
        for round in 0..BIG_ROUNDS {
            if STOP.load(Ordering::Relaxed) {
                break;
            }
            let mut v: Vec<u64> = Vec::new();
            if v.try_reserve_exact(BIG_WORDS).is_err() {
                BAD.store(3, Ordering::SeqCst);
                break;
            }
            for j in 0..BIG_WORDS {
                v.push(pattern(i, round, j));
            }
            CPUS.fetch_or(1 << cpu::id(), Ordering::Relaxed);
            PEAK.fetch_max(crate::memory::heap_mapped_bytes() as u64, Ordering::Relaxed);
            if v.iter().enumerate().any(|(j, &x)| x != pattern(i, round, j)) {
                let _ = BAD.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst);
            }
            OPS.fetch_add(1, Ordering::Relaxed);
        }
    });
    DONE.fetch_add(1, Ordering::SeqCst);
}

/// Small blocks and frames at once.
fn small(i: usize) {
    bkl::unlocked(|| {
        let mut kept: Vec<Vec<u32>> = Vec::new();
        for r in 0..SMALL_ROUNDS {
            if STOP.load(Ordering::Relaxed) {
                break;
            }
            let len = 1 + ((r as usize * 131 + i * 17) % 300);
            let v: Vec<u32> = (0..len as u32).map(|x| x ^ (i as u32) << 24).collect();
            kept.push(v);
            if kept.len() > 24 {
                let old = kept.remove((r as usize * 7) % kept.len());
                if old.iter().enumerate().any(|(j, &x)| x != (j as u32) ^ (i as u32) << 24) {
                    let _ = BAD.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst);
                }
            }
            if r % 4 == 0 {
                match crate::memory::alloc_frame() {
                    Some(f) => {
                        let p = crate::memory::phys_to_virt(f) as *mut u64;
                        unsafe {
                            p.write_volatile(f ^ i as u64);
                            p.add(511).write_volatile(!f);
                            if p.read_volatile() != f ^ i as u64 || p.add(511).read_volatile() != !f {
                                let _ = BAD.compare_exchange(0, 2, Ordering::SeqCst, Ordering::SeqCst);
                            }
                        }
                        if !crate::memory::free_frame(f) {
                            let _ = BAD.compare_exchange(0, 4, Ordering::SeqCst, Ordering::SeqCst);
                        }
                    }
                    None => BAD.store(3, Ordering::SeqCst),
                }
            }
            CPUS.fetch_or(1 << cpu::id(), Ordering::Relaxed);
            OPS.fetch_add(1, Ordering::Relaxed);
        }
    });
    DONE.fetch_add(1, Ordering::SeqCst);
}

/// Allocation from the timer interrupt during test 2.
fn irq_hook(_: u64) {
    let v: Vec<u8> = alloc::vec![0xA5; 96];
    if v.iter().any(|&b| b != 0xA5) {
        let _ = BAD.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst);
    }
    IRQ_ALLOCS.fetch_add(1, Ordering::Relaxed);
}

fn bad_text(code: u64) -> &'static str {
    match code {
        1 => "heap block overwritten",
        2 => "frame contents overwritten",
        3 => "out of memory",
        4 => "free_frame refused a frame it had just given out",
        5 => "the same frame given to two owners (tag overwritten)",
        6 => "double free of a frame accepted",
        _ => "?",
    }
}

fn noop(_: usize) {}

// Per-CPU frame caches – every frame has a single owner, frames are freed
// on a different CPU than allocated, double-free is rejected for a cached frame too.
const F_PER: usize = 400;
static F_POOL: crate::sched::spin::SpinLock<Vec<u64>> =
    crate::sched::spin::SpinLock::new("alloc-fpool", crate::sched::spin::level::TEST_INNER, Vec::new());
static F_READY: AtomicU64 = AtomicU64::new(0);
static F_PUSHED: AtomicU64 = AtomicU64::new(0);
static F_TASKS: AtomicU64 = AtomicU64::new(0);

fn f_tag(i: usize, j: usize) -> u64 {
    ((i as u64) << 32 | j as u64) ^ 0x5a5a_0000_a5a5_0000
}

fn f_worker(i: usize) {
    CPUS.fetch_or(1 << cpu::id(), Ordering::SeqCst);
    let k = F_TASKS.load(Ordering::SeqCst);
    let mut mine: Vec<u64> = Vec::with_capacity(F_PER);
    for j in 0..F_PER {
        match crate::memory::alloc_frame() {
            Some(f) => {
                unsafe { *(crate::memory::phys_to_virt(f) as *mut u64) = f_tag(i, j) };
                mine.push(f);
            }
            None => {
                BAD.store(3, Ordering::SeqCst);
                break;
            }
        }
    }
    // Everyone has taken theirs – only now check the markers (a frame
    // handed to two owners would carry the second one's marker).
    F_READY.fetch_add(1, Ordering::SeqCst);
    while F_READY.load(Ordering::SeqCst) < k && !STOP.load(Ordering::SeqCst) {
        crate::sched::yield_now();
    }
    for (j, &f) in mine.iter().enumerate() {
        if unsafe { *(crate::memory::phys_to_virt(f) as *const u64) } != f_tag(i, j) {
            let _ = BAD.compare_exchange(0, 5, Ordering::SeqCst, Ordering::SeqCst);
        }
    }
    // Half goes to a shared pool; from the pool we free others' frames (on a different CPU).
    let half = mine.split_off(F_PER / 2);
    F_POOL.lock().extend_from_slice(&half);
    F_PUSHED.fetch_add(1, Ordering::SeqCst);
    while F_PUSHED.load(Ordering::SeqCst) < k && !STOP.load(Ordering::SeqCst) {
        crate::sched::yield_now();
    }
    let mut first = true;
    loop {
        let f = F_POOL.lock().pop();
        let Some(f) = f else { break };
        if !crate::memory::free_frame(f) {
            let _ = BAD.compare_exchange(0, 4, Ordering::SeqCst, Ordering::SeqCst);
        }
        if first {
            first = false;
            // The frame now sits in this CPU's cache – a second free must fail.
            if crate::memory::free_frame(f) {
                let _ = BAD.compare_exchange(0, 6, Ordering::SeqCst, Ordering::SeqCst);
            }
        }
    }
    for f in mine {
        if !crate::memory::free_frame(f) {
            let _ = BAD.compare_exchange(0, 4, Ordering::SeqCst, Ordering::SeqCst);
        }
    }
    DONE.fetch_add(1, Ordering::SeqCst);
}

pub fn self_test() {
    serial_println!("[ALLOC TEST] Starting heap / frame allocator tests without BKL...");
    crate::selftest::begin();
    STOP.store(false, Ordering::SeqCst);
    let n = smp::online_count();
    let k = n.clamp(2, 4);
    crate::sched::reap();
    let (_, _, dl0) = crate::sched::spin::stats();

    // 1. Large blocks: the heap grows (map_page) and shrinks (unmap + TLB shootdown)
    //    on several CPUs at once, without the BKL.
    let mapped0 = crate::memory::heap_mapped_bytes();
    let used0 = crate::memory::heap_used_bytes();
    let (rq0, _, _, _, _) = tlb::stats();
    DONE.store(0, Ordering::SeqCst);
    BAD.store(0, Ordering::SeqCst);
    CPUS.store(0, Ordering::SeqCst);
    OPS.store(0, Ordering::SeqCst);
    PEAK.store(0, Ordering::SeqCst);
    for i in 0..k {
        check!(crate::sched::spawn("alloc-big", big, i).is_ok(), "spawn big");
    }
    check!(wait_for(120_000, || DONE.load(Ordering::SeqCst) == k as u64), "big allocators did not finish ({} / {})", DONE.load(Ordering::SeqCst), k);
    let bad = BAD.load(Ordering::SeqCst);
    check!(bad == 0, "big blocks: {}", bad_text(bad));
    crate::sched::reap();
    let (rq1, _, _, _, _) = tlb::stats();
    let mapped1 = crate::memory::heap_mapped_bytes();
    let cpus = CPUS.load(Ordering::SeqCst).count_ones();
    check!(n == 1 || cpus >= 2, "big allocators ran on {} CPU", cpus);
    check!(mapped1 <= mapped0 + 640 * 1024, "heap did not shrink back ({} -> {} KiB)", mapped0 / 1024, mapped1 / 1024);
    check!(
        rq1 > rq0 || n == 1 || PEAK.load(Ordering::SeqCst) <= mapped0 as u64,
        "no TLB shootdown from heap shrinking"
    );
    serial_println!(
        "[ALLOC TEST] 1/6 {} tasks x {} x 640 KiB on {} CPUs without BKL: heap grows and shrinks ({} shootdowns), data intact PASS",
        k,
        BIG_ROUNDS,
        cpus,
        rq1 - rq0
    );

    // 2. Small blocks + frames on several CPUs, the timer interrupt allocates too,
    //    while the test task (with the BKL) creates and ends tasks
    //    (stacks: map/unmap in another kernel region).
    let frames0 = crate::memory::free_frame_count();
    DONE.store(0, Ordering::SeqCst);
    CPUS.store(0, Ordering::SeqCst);
    OPS.store(0, Ordering::SeqCst);
    IRQ_ALLOCS.store(0, Ordering::SeqCst);
    crate::time::set_tick_hook(Some(irq_hook));
    for i in 0..k {
        check!(crate::sched::spawn("alloc-small", small, i).is_ok(), "spawn small");
    }
    let mut spawned = 0;
    while DONE.load(Ordering::SeqCst) < k as u64 && spawned < 2000 {
        if crate::sched::spawn("alloc-noop", noop, 0).is_ok() {
            spawned += 1;
        }
        crate::time::sleep_ms(1);
    }
    let finished = wait_for(120_000, || DONE.load(Ordering::SeqCst) == k as u64);
    crate::time::set_tick_hook(None);
    check!(finished, "small allocators did not finish ({} / {})", DONE.load(Ordering::SeqCst), k);
    let bad = BAD.load(Ordering::SeqCst);
    check!(bad == 0, "small blocks / frames: {}", bad_text(bad));
    let irq = IRQ_ALLOCS.load(Ordering::SeqCst);
    check!(irq > 0, "no allocation from the timer interrupt");
    wait_for(2_000, || {
        crate::sched::reap();
        crate::sched::tasks().iter().all(|t| t.name != "alloc-noop" && t.name != "alloc-small")
    });
    let used1 = crate::memory::heap_used_bytes();
    check!(used1 <= used0 + 16 * 1024, "heap used {} -> {} bytes (leak?)", used0, used1);
    let frames1 = crate::memory::free_frame_count();
    let heap_pages = (crate::memory::heap_mapped_bytes() as u64).saturating_sub(mapped0 as u64) / 4096;
    // Headroom for page tables of kernel regions (stack slots of 2000 tasks, heap),
    // which linger for a while – a real leak is frames on every round.
    check!(frames1 + heap_pages + 64 >= frames0, "frames {} -> {} (+{} heap pages)", frames0, frames1, heap_pages);
    serial_println!(
        "[ALLOC TEST] 2/6 {} tasks x {} small blocks + frames, {} allocs in the timer IRQ, {} task stacks meanwhile, nothing lost PASS",
        k,
        SMALL_ROUNDS,
        irq,
        spawned
    );

    // 3. Blocks taken on one CPU, freed on another (per-CPU heap
    //    lists) – patterns intact, nothing is lost.
    let used_x0 = crate::memory::heap_used_bytes();
    DONE.store(0, Ordering::SeqCst);
    CPUS.store(0, Ordering::SeqCst);
    X_PRODUCED.store(0, Ordering::SeqCst);
    X_FREED.store(0, Ordering::SeqCst);
    X_CROSS.store(0, Ordering::SeqCst);
    X_PRODUCERS_LEFT.store(k as u64, Ordering::SeqCst);
    for i in 0..k {
        check!(crate::sched::spawn("alloc-xprod", x_producer, i).is_ok(), "spawn producer");
        check!(crate::sched::spawn("alloc-xcons", x_consumer, i).is_ok(), "spawn consumer");
    }
    check!(wait_for(120_000, || DONE.load(Ordering::SeqCst) == 2 * k as u64), "cross-CPU tasks did not finish ({} / {})", DONE.load(Ordering::SeqCst), 2 * k);
    let bad = BAD.load(Ordering::SeqCst);
    check!(bad == 0, "cross-CPU blocks: {}", bad_text(bad));
    let (produced, freed, cross) =
        (X_PRODUCED.load(Ordering::SeqCst), X_FREED.load(Ordering::SeqCst), X_CROSS.load(Ordering::SeqCst));
    check!(produced == freed, "blocks lost in the channel: {} sent, {} freed", produced, freed);
    check!(n == 1 || cross > 0, "no block freed on another CPU ({} blocks)", freed);
    *XCHAN.lock() = Vec::new();
    crate::sched::reap();
    let used_x1 = crate::memory::heap_used_bytes();
    check!(used_x1 <= used_x0 + 16 * 1024, "heap used {} -> {} bytes after cross-CPU frees (leak?)", used_x0, used_x1);
    serial_println!(
        "[ALLOC TEST] 3/6 {} producer(s) + {} consumer(s): {} blocks, {} freed on another CPU, patterns intact PASS",
        k,
        k,
        freed,
        cross
    );

    // 4. Per-CPU frame caches.  Rejections without the lock: address 0, unaligned,
    // outside RAM, reserved (bitmap), double-free (also from the CPU cache);
    // then k tasks with F_PER frames each, half freed on another CPU.
    crate::sched::reap();
    // Reference point taken after the tasks from step 3 are reaped (stacks come back
    // at reap) – measuring right away ended with MORE free frames than at the start.
    let fr0 = {
        let (mut last, mut stable) = (u64::MAX, 0);
        for _ in 0..400 {
            crate::sched::reap();
            let now = crate::memory::free_frame_count() as u64;
            if now == last {
                stable += 1;
                if stable >= 10 {
                    break;
                }
            } else {
                (last, stable) = (now, 0);
            }
            crate::time::sleep_ms(5);
        }
        crate::memory::free_frame_count()
    };
    let (bitmap_phys, _) = crate::memory::bitmap_info();
    check!(
        !crate::memory::free_frame(0) && !crate::memory::free_frame(0x1234) && !crate::memory::free_frame(1 << 50) && !crate::memory::free_frame(bitmap_phys),
        "free_frame accepted 0 / unaligned / non-RAM / reserved frame"
    );
    let f = crate::memory::alloc_frame();
    check!(f.is_some(), "alloc_frame");
    let f = f.unwrap_or(0);
    check!(crate::memory::free_frame(f) && !crate::memory::free_frame(f), "double free of a frame in the CPU cache accepted");
    DONE.store(0, Ordering::SeqCst);
    BAD.store(0, Ordering::SeqCst);
    CPUS.store(0, Ordering::SeqCst);
    F_READY.store(0, Ordering::SeqCst);
    F_PUSHED.store(0, Ordering::SeqCst);
    F_TASKS.store(k as u64, Ordering::SeqCst);
    serial_println!("[ALLOC TEST]   4/6 starting {} frame workers ({} free frames)", k, fr0);
    for i in 0..k {
        check!(crate::sched::spawn("alloc-frames", f_worker, i).is_ok(), "spawn frame worker");
    }
    if !wait_for(60_000, || DONE.load(Ordering::SeqCst) == k as u64) {
        // Where they are stuck: the phase counters, the pool, each worker's state.
        serial_println!(
            "[ALLOC TEST] frame workers stuck: ready {} pushed {} done {} of {}, pool {} frames, free frames {}",
            F_READY.load(Ordering::SeqCst),
            F_PUSHED.load(Ordering::SeqCst),
            DONE.load(Ordering::SeqCst),
            k,
            F_POOL.lock().len(),
            crate::memory::free_frame_count()
        );
        for t in crate::sched::tasks().iter().filter(|t| t.name == "alloc-frames") {
            serial_println!("[ALLOC TEST]   task {} {:?} cpu {:?} (last {}), {} switches, {} ticks", t.id, t.state, t.cpu, t.last_cpu, t.switches, t.cpu_ticks);
        }
    }
    check!(DONE.load(Ordering::SeqCst) == k as u64, "frame workers did not finish ({} / {})", DONE.load(Ordering::SeqCst), k);
    let bad = BAD.load(Ordering::SeqCst);
    check!(bad == 0, "frame caches: {}", bad_text(bad));
    *F_POOL.lock() = Vec::new();
    crate::sched::reap();
    let fcpus = CPUS.load(Ordering::SeqCst).count_ones();
    let fr1 = crate::memory::free_frame_count();
    check!(wait_for(2_000, || { crate::sched::reap(); crate::memory::free_frame_count() >= fr0 }), "frames {} -> {} after the per-CPU cache test", fr0, fr1);
    serial_println!(
        "[ALLOC TEST] 4/6 frame caches: {} tasks x {} frames on {} CPU(s), each frame one owner, half freed on another CPU, double free / reserved / bad addresses refused, count back to {} PASS",
        k,
        F_PER,
        fcpus,
        fr0
    );

    // 5. Allocator locks: nobody reported a deadlock during the test.
    let (acq, cont, dl) = crate::sched::spin::stats();
    check!(dl == dl0, "{} deadlock report(s) during the test", dl - dl0);
    serial_println!("[ALLOC TEST] 5/6 spinlocks so far: {} taken, {} contended, 0 deadlock reports PASS", acq, cont);

    // 6. The heap measurement itself (memory/heapacct.rs): every case checks the
    //    counters of the task it ran in exactly; the global peak is only an extra check.
    let Some(m) = measure_cases() else { return };
    serial_println!(
        "[ALLOC TEST] 6/6 heap measurement, 10 cases: write {} calls alloc_max {} B, slept {} x 1 ms until CPU {} -> {}{}, \
CPU lists {}, refill/drain of {} blocks counted once, overflow counters stop at u64::MAX PASS",
        m.write_calls,
        m.write_max,
        m.sleeps,
        m.from,
        m.to,
        if m.from == m.to { " (no wake-up on another CPU seen)" } else { "" },
        if m.cache_on { "on" } else { "off" },
        m.batch
    );

    crate::selftest::pass();
}

// ------------------------------------------------------------
// 6/6 – the heap measurement (selftest build, memory/heapacct.rs)
// ------------------------------------------------------------
//
// Inside a measuring scope only the blocks under test are allocated: no printing,
// no `Vec`, no spawning (those allocate too).  Kernel tasks never enter
// syscall_dispatch, so they may open a scope (heapacct::scope_begin / scope_read –
// the same functions and counters syscall_dispatch uses).

use crate::memory::heapacct as acct;

fn lay(size: usize) -> core::alloc::Layout {
    core::alloc::Layout::from_size_align(size, 8).unwrap()
}

/// The counted size of a block (`block_size`: class rounding).
fn bs(size: usize) -> u64 {
    crate::memory::heap::heapacct_block(lay(size)).0 as u64
}

fn take(size: usize) -> *mut u8 {
    unsafe { crate::memory::heap::heapacct_raw_alloc(lay(size)) }
}

fn give(p: *mut u8, size: usize) {
    unsafe { crate::memory::heap::heapacct_raw_dealloc(p, lay(size)) }
}

/// Waits without allocating (no sleep queue, no printing): yields until `cond`.
/// Like `spin_until`, but without giving the CPU up (the timer may still preempt).
fn busy_until(ms: u64, mut cond: impl FnMut() -> bool) -> bool {
    let end = ticks() + ms;
    while !cond() {
        if ticks() > end {
            return false;
        }
        core::hint::spin_loop();
    }
    true
}

fn spin_until(ms: u64, mut cond: impl FnMut() -> bool) -> bool {
    let end = ticks() + ms;
    while !cond() {
        if ticks() > end {
            return false;
        }
        crate::sched::yield_now();
    }
    true
}

struct Measured {
    write_calls: u64,
    write_max: u64,
    sleeps: u64,
    from: u64,
    to: u64,
    cache_on: bool,
    batch: u32,
}

// Case 3: A allocates, B frees.
static M3_PTR: AtomicU64 = AtomicU64::new(0);
static M3_STEP: AtomicU64 = AtomicU64::new(0);
static M3_A: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static M3_B: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
const M3_SIZE: usize = 3000;

fn store_scope(to: &[AtomicU64; 3], s: acct::Scope) {
    to[0].store(s.alloc, Ordering::SeqCst);
    to[1].store(s.run as u64, Ordering::SeqCst);
    to[2].store(s.rise, Ordering::SeqCst);
}

fn load_scope(from: &[AtomicU64; 3]) -> acct::Scope {
    acct::Scope { alloc: from[0].load(Ordering::SeqCst), run: from[1].load(Ordering::SeqCst) as i64, rise: from[2].load(Ordering::SeqCst) }
}

fn m3_a(_: usize) {
    acct::scope_begin();
    let p = take(M3_SIZE);
    M3_PTR.store(p as u64, Ordering::SeqCst);
    M3_STEP.store(1, Ordering::SeqCst);
    // B frees our block meanwhile; our counters must stay as they were.
    spin_until(10_000, || M3_STEP.load(Ordering::SeqCst) >= 2);
    store_scope(&M3_A, acct::scope_read());
    M3_STEP.store(3, Ordering::SeqCst);
}

fn m3_b(_: usize) {
    spin_until(10_000, || M3_STEP.load(Ordering::SeqCst) >= 1);
    acct::scope_begin();
    give(M3_PTR.load(Ordering::SeqCst) as *mut u8, M3_SIZE);
    store_scope(&M3_B, acct::scope_read());
    M3_STEP.store(2, Ordering::SeqCst);
}

// Case 4: the timer interrupt allocates, and frees a block of the task.
static M4_PTR: AtomicU64 = AtomicU64::new(0);
static M4_DONE: AtomicU64 = AtomicU64::new(0);
const M4_SIZE: usize = 5000;

fn m4_hook(_: u64) {
    if M4_DONE.load(Ordering::SeqCst) != 0 {
        return;
    }
    let q = take(96);
    give(q, 96);
    give(M4_PTR.load(Ordering::SeqCst) as *mut u8, M4_SIZE);
    M4_DONE.store(1, Ordering::SeqCst);
}

// Case 5: a kernel task's peak stays after it frees everything.
static M5: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
const M5_SIZE: usize = 16 * 1024;

fn m5_task(_: usize) {
    let (a0, _) = acct::life_read();
    let p = [take(M5_SIZE), take(M5_SIZE), take(M5_SIZE)];
    for q in p {
        give(q, M5_SIZE);
    }
    let (a1, _) = acct::life_read();
    M5[0].store(a0.run as u64, Ordering::SeqCst);
    M5[1].store(a1.run as u64, Ordering::SeqCst);
    M5[2].store(a1.rise, Ordering::SeqCst);
    M5[3].store(1, Ordering::SeqCst);
}

// Case 6: a kernel task that really sleeps inside its scope, until it wakes on another CPU.
static M6: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
const M6_SIZE: usize = 1000;
const M6_SLEEPS: u64 = 1000;

fn m6_task(_: usize) {
    acct::scope_begin();
    let p1 = take(M6_SIZE);
    let (cpu0, mut cpu1) = (cpu::id(), cpu::id());
    let mut sleeps = 0;
    // Sleeping allocates nothing (the sleep queue's links live in the task).
    while sleeps < M6_SLEEPS && cpu1 == cpu0 {
        crate::time::sleep_ms(1);
        sleeps += 1;
        cpu1 = cpu::id();
    }
    let p2 = take(M6_SIZE);
    let s = acct::scope_read();
    give(p1, M6_SIZE);
    give(p2, M6_SIZE);
    M6[0].store(s.alloc, Ordering::SeqCst);
    M6[1].store(s.run as u64, Ordering::SeqCst);
    M6[2].store(cpu0 as u64, Ordering::SeqCst);
    M6[3].store(cpu1 as u64, Ordering::SeqCst);
    M6[4].store(sleeps, Ordering::SeqCst);
    M6[5].store(1, Ordering::SeqCst);
}

// Case 7: two tasks hold N bytes at the same time.
static M7_READY: AtomicU64 = AtomicU64::new(0);
static M7_GO: AtomicU64 = AtomicU64::new(0);
static M7_DONE: AtomicU64 = AtomicU64::new(0);
static M7_LIVE: AtomicU64 = AtomicU64::new(0);
static M7_CPUS: AtomicU64 = AtomicU64::new(0);
/// Tasks that saw both blocks held at once (each counts itself once).
static M7_BOTH: AtomicU64 = AtomicU64::new(0);
static M7_S: [[AtomicU64; 3]; 2] = [const { [const { AtomicU64::new(0) }; 3] }; 2];
const M7_SIZE: usize = 64 * 1024;

fn m7_task(i: usize) {
    bkl::unlocked(|| {
        acct::scope_begin();
        let p = take(M7_SIZE);
        let s = acct::scope_read();
        M7_CPUS.fetch_or(1 << cpu::id(), Ordering::SeqCst);
        M7_READY.fetch_add(1, Ordering::SeqCst);
        // Busy without yielding: this CPU stays taken, so the other task starts on another one
        // (yielding here let the first CPU run both tasks in turn while a woken idle CPU
        // came too late – "both tasks ran on one CPU").
        if busy_until(10_000, || M7_READY.load(Ordering::SeqCst) >= 2) {
            // Both hold their block now (each counted itself only after taking it).
            M7_BOTH.fetch_add(1, Ordering::SeqCst);
            M7_LIVE.fetch_max(acct::live(), Ordering::SeqCst);
        }
        spin_until(10_000, || M7_GO.load(Ordering::SeqCst) != 0);
        give(p, M7_SIZE);
        store_scope(&M7_S[i], s);
    });
    M7_DONE.fetch_add(1, Ordering::SeqCst);
}

macro_rules! mcheck {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            serial_println!("[ALLOC TEST] FAIL: heap measurement {}", format_args!($($msg)*));
            return None;
        }
    };
}

fn measure_cases() -> Option<Measured> {
    let n = smp::online_count();

    // 1. A real syscall through syscall_dispatch: pipetest writes 200 KiB into a pipe in
    //    4 KiB pieces – every such write copies its piece into a kernel block (4 KiB),
    //    so the `write` row gains >= 50 calls with alloc >= 4 KiB, and rise <= alloc.
    let (c0, _, _, _) = acct::row(crate::userspace::syscalls::SYS_WRITE as usize);
    let opts = SpawnOptions { stdin: Some(Vec::new()), capture: true, ..SpawnOptions::default() };
    let id = exec("/bin/pipetest", &["pipetest"], "/", &opts).ok();
    mcheck!(id.is_some(), "case 1: /bin/pipetest did not start");
    let id = id.unwrap_or(0);
    mcheck!(wait_for(20_000, || crate::sched::task_info(id).is_none()), "case 1: pipetest did not finish");
    let ok = exit_info(id).map(|i| i.kind == ExitKind::Exit(0)).unwrap_or(false);
    mcheck!(ok, "case 1: pipetest failed");
    let (c1, _, wmax, wrise) = acct::row(crate::userspace::syscalls::SYS_WRITE as usize);
    mcheck!(c1 >= c0 + 50, "case 1: write calls {} -> {} (expected +50)", c0, c1);
    mcheck!(wmax >= bs(4096) && wrise <= wmax, "case 1: write alloc_max {} rise_max {} (expected alloc >= {}, rise <= alloc)", wmax, wrise, bs(4096));

    // 2. Free before allocating: a 40 KiB block from before the scope, then 30 KiB.
    let pre = take(40 * 1024);
    acct::scope_begin();
    give(pre, 40 * 1024);
    let q = take(30 * 1024);
    let s2 = acct::scope_read();
    give(q, 30 * 1024);
    let want = acct::Scope { alloc: bs(30 * 1024), run: bs(30 * 1024) as i64 - bs(40 * 1024) as i64, rise: 0 };
    mcheck!(s2 == want, "case 2: {:?}, expected {:?}", s2, want);

    // 3. Someone else's free: A allocates, B frees.
    M3_STEP.store(0, Ordering::SeqCst);
    mcheck!(crate::sched::spawn("acct-a", m3_a, 0).is_ok() && crate::sched::spawn("acct-b", m3_b, 0).is_ok(), "case 3: spawn");
    mcheck!(wait_for(10_000, || M3_STEP.load(Ordering::SeqCst) == 3), "case 3: tasks did not finish (step {})", M3_STEP.load(Ordering::SeqCst));
    let (sa, sb) = (load_scope(&M3_A), load_scope(&M3_B));
    let b = bs(M3_SIZE);
    mcheck!(sa == acct::Scope { alloc: b, run: b as i64, rise: b }, "case 3: A {:?} (expected exactly its {} B, untouched by B)", sa, b);
    mcheck!(sb == acct::Scope { alloc: 0, run: -(b as i64), rise: 0 }, "case 3: B {:?} (expected alloc 0, run -{}, rise 0)", sb, b);

    // 4. The timer interrupt allocates and frees a block of the task: the task's
    //    counters do not move, CPU 0's interrupt counters do.
    let x = take(M4_SIZE);
    M4_PTR.store(x as u64, Ordering::SeqCst);
    M4_DONE.store(0, Ordering::SeqCst);
    let irq0 = acct::irq_acc(0);
    acct::scope_begin();
    crate::time::set_tick_hook(Some(m4_hook));
    let fired = spin_until(5_000, || M4_DONE.load(Ordering::SeqCst) != 0);
    crate::time::set_tick_hook(None);
    let s4 = acct::scope_read();
    let irq1 = acct::irq_acc(0);
    mcheck!(fired, "case 4: the timer hook did not run");
    mcheck!(s4 == acct::Scope::default(), "case 4: task counters moved: {:?}", s4);
    mcheck!(irq1.alloc >= irq0.alloc + bs(96), "case 4: CPU 0 interrupt alloc {} -> {} (expected +{})", irq0.alloc, irq1.alloc, bs(96));

    // 5. A kernel task: its peak stays after it frees everything.
    M5[3].store(0, Ordering::SeqCst);
    mcheck!(crate::sched::spawn("acct-life", m5_task, 0).is_ok(), "case 5: spawn");
    mcheck!(wait_for(10_000, || M5[3].load(Ordering::SeqCst) == 1), "case 5: task did not finish");
    let (r0, r1, rise) = (M5[0].load(Ordering::SeqCst) as i64, M5[1].load(Ordering::SeqCst) as i64, M5[2].load(Ordering::SeqCst));
    let peak = r0 + 3 * bs(M5_SIZE) as i64;
    mcheck!(r1 == r0 && rise as i64 >= peak, "case 5: life run {} -> {}, rise {} (expected the same run, rise >= {})", r0, r1, rise, peak);

    // 6. A scope across a real sleep, waking on another CPU: a kernel task sleeps 1 ms at a
    //    time (up to 1000 times) until the scheduler runs it on a different CPU; the scope must
    //    hold both allocations, before and after.  The scheduler cannot be told where to run a
    //    task (no pinning), so a wake-up that never came on another CPU is reported, not a
    //    failure – the counters are still checked across the 1000 sleeps.
    for a in M6.iter() {
        a.store(0, Ordering::SeqCst);
    }
    mcheck!(crate::sched::spawn("acct-sleep", m6_task, 0).is_ok(), "case 6: spawn");
    // A woken task goes to the waking CPU if it is idle (the PIT tick: CPU 0), otherwise to
    // the first idle CPU.  So we wait in turns of 50 ms: asleep (CPU 0 idle – a task that slept
    // elsewhere comes to CPU 0) and busy (this task keeps CPU 0 – one that slept on CPU 0 wakes
    // elsewhere).
    let end6 = ticks() + 20_000;
    let mut busy = false;
    while M6[5].load(Ordering::SeqCst) == 0 && ticks() < end6 {
        let until = ticks() + 50;
        while M6[5].load(Ordering::SeqCst) == 0 && ticks() < until {
            if busy {
                crate::sched::yield_now();
                core::hint::spin_loop();
            } else {
                crate::time::sleep_ms(1);
            }
        }
        busy = !busy;
    }
    mcheck!(M6[5].load(Ordering::SeqCst) == 1, "case 6: task did not finish");
    let (a6, r6) = (M6[0].load(Ordering::SeqCst), M6[1].load(Ordering::SeqCst) as i64);
    let (from6, to6, sleeps6) = (M6[2].load(Ordering::SeqCst), M6[3].load(Ordering::SeqCst), M6[4].load(Ordering::SeqCst));
    mcheck!(a6 == 2 * bs(M6_SIZE) && r6 == 2 * bs(M6_SIZE) as i64, "case 6: alloc {} run {} after sleeping CPU {} -> {} (expected {})", a6, r6, from6, to6, 2 * bs(M6_SIZE));

    // 7. Two CPUs at once: each task has exactly its own N bytes, both blocks held at the same
    //    time, on two different CPUs (2+ CPUs: up to 5 tries – the scheduler cannot be told
    //    where to run a task).
    let b7 = bs(M7_SIZE);
    let mut cpus7 = 0;
    let mut tries7 = 0;
    while tries7 < 5 && (tries7 == 0 || (n > 1 && cpus7 < 2)) {
        tries7 += 1;
        for s in M7_S.iter() {
            for a in s.iter() {
                a.store(0, Ordering::SeqCst);
            }
        }
        M7_READY.store(0, Ordering::SeqCst);
        M7_GO.store(0, Ordering::SeqCst);
        M7_DONE.store(0, Ordering::SeqCst);
        M7_LIVE.store(0, Ordering::SeqCst);
        M7_CPUS.store(0, Ordering::SeqCst);
        M7_BOTH.store(0, Ordering::SeqCst);
        mcheck!(crate::sched::spawn("acct-two", m7_task, 0).is_ok() && crate::sched::spawn("acct-two", m7_task, 1).is_ok(), "case 7: spawn");
        let both = wait_for(10_000, || M7_BOTH.load(Ordering::SeqCst) == 2);
        M7_GO.store(1, Ordering::SeqCst);
        mcheck!(wait_for(10_000, || M7_DONE.load(Ordering::SeqCst) == 2), "case 7: tasks did not finish");
        mcheck!(both, "case 7: the two blocks were not held at the same time ({} of 2 tasks saw both)", M7_BOTH.load(Ordering::SeqCst));
        for i in 0..2 {
            let s = load_scope(&M7_S[i]);
            mcheck!(s == acct::Scope { alloc: b7, run: b7 as i64, rise: b7 }, "case 7: task {} {:?} (expected exactly {} B)", i, s, b7);
        }
        mcheck!(acct::peak_live() >= M7_LIVE.load(Ordering::SeqCst), "case 7: PEAK_LIVE {} below LIVE seen while both held ({})", acct::peak_live(), M7_LIVE.load(Ordering::SeqCst));
        cpus7 = M7_CPUS.load(Ordering::SeqCst).count_ones();
    }
    mcheck!(n == 1 || cpus7 >= 2, "case 7: both tasks ran on one CPU in {} tries", tries7);

    // 8. A known sequence: 64 + 32 + 16 KiB, free 32 KiB, 8 KiB.  PASS from the task's
    //    counters (exact); the global peak is an extra check only (others allocate too).
    acct::scope_begin();
    let a = take(64 * 1024);
    let b8 = take(32 * 1024);
    let c = take(16 * 1024);
    let live_mid = acct::live();
    give(b8, 32 * 1024);
    let d = take(8 * 1024);
    let s8 = acct::scope_read();
    give(a, 64 * 1024);
    give(c, 16 * 1024);
    give(d, 8 * 1024);
    let (k64, k32, k16, k8) = (bs(64 * 1024), bs(32 * 1024), bs(16 * 1024), bs(8 * 1024));
    let want = acct::Scope { alloc: k64 + k32 + k16 + k8, run: (k64 + k16 + k8) as i64, rise: k64 + k32 + k16 };
    mcheck!(s8 == want, "case 8: {:?}, expected {:?}", s8, want);
    mcheck!(acct::peak_live() >= live_mid, "case 8: PEAK_LIVE {} below LIVE seen at the peak ({})", acct::peak_live(), live_mid);

    // 9. Overflow: none so far; the arithmetic at its edges.
    let (ot, oi, ol, otb) = acct::overflows();
    mcheck!((ot, oi, ol, otb) == (0, 0, 0, 0), "case 9: overflow task={} irq={} live={} table={}", ot, oi, ol, otb);
    let mut sat = acct::Acc { alloc: u64::MAX, run: i64::MAX, rise: 0 };
    let edges = acct::sat_add(u64::MAX, 1) == (u64::MAX, true)
        && acct::sat_add(1, 2) == (3, false)
        && acct::run_add(i64::MAX, 1) == (i64::MAX, true)
        && acct::run_add(0, u64::MAX) == (i64::MAX, true)
        && acct::run_sub(i64::MIN, 1) == (i64::MIN, true)
        && acct::rise_after(5, -3) == 5
        && acct::rise_after(5, 9) == 9
        && acct::live_sub(0, 16).is_none()
        && acct::live_add(u64::MAX, 1).is_none()
        && acct::free_min_kib(64 << 20, 65 << 20) == 0
        && acct::margin_kib(64 << 20, u64::MAX, 8 << 20) < 0
        && acct::margin_kib(64 << 20, 0, 8 << 20) == 56 * 1024
        && sat.on_alloc(16) == 2
        && sat.alloc == u64::MAX
        && sat.run == i64::MAX;
    mcheck!(edges, "case 9: counter arithmetic wrong at u64::MAX / i64::MIN / i64::MAX");
    // The overflow counters themselves – the same functions on local counters (the real ones
    // set to u64::MAX would spoil this run's [RESULT-MEM]): a task's / an interrupt's
    // (`sat_inc_local`), LIVE_OVERFLOW / TABLE_OVERFLOW (`sat_inc_shared`), DEAD_OVERFLOW
    // (`sat_add_shared`) – they reach u64::MAX and stay there.
    let local = AtomicU64::new(u64::MAX - 1);
    acct::sat_inc_local(&local);
    let l1 = local.load(Ordering::SeqCst);
    acct::sat_inc_local(&local);
    let shared = AtomicU64::new(u64::MAX - 1);
    acct::sat_inc_shared(&shared);
    let s1 = shared.load(Ordering::SeqCst);
    acct::sat_inc_shared(&shared);
    let dead = AtomicU64::new(u64::MAX - 5);
    let hit = acct::sat_add_shared(&dead, 10);
    let errs = l1 == u64::MAX
        && local.load(Ordering::SeqCst) == u64::MAX
        && s1 == u64::MAX
        && shared.load(Ordering::SeqCst) == u64::MAX
        && hit
        && dead.load(Ordering::SeqCst) == u64::MAX
        && !acct::sat_add_shared(&AtomicU64::new(1), 2);
    mcheck!(errs, "case 9: an overflow counter did not stop at u64::MAX");
    // LIVE's own code on local counters: a free below zero and an add past u64::MAX leave it
    // unchanged and count one overflow each; a value above the heap counts one too.
    let (lv, pk, ov) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    acct::live_on_free(&lv, &ov, 16);
    let after_free = (lv.load(Ordering::SeqCst), ov.load(Ordering::SeqCst));
    lv.store(u64::MAX - 8, Ordering::SeqCst);
    acct::live_on_alloc(&lv, &pk, &ov, 16, 64 << 20);
    let after_wrap = (lv.load(Ordering::SeqCst), ov.load(Ordering::SeqCst));
    lv.store((64 << 20) - 8, Ordering::SeqCst);
    acct::live_on_alloc(&lv, &pk, &ov, 16, 64 << 20);
    let after_max = (lv.load(Ordering::SeqCst), pk.load(Ordering::SeqCst), ov.load(Ordering::SeqCst));
    mcheck!(
        after_free == (0, 1) && after_wrap == (u64::MAX - 8, 2) && after_max == ((64 << 20) + 8, (64 << 20) + 8, 3),
        "case 9: LIVE edges free {:?} wrap {:?} above the heap {:?}",
        after_free,
        after_wrap,
        after_max
    );

    // 10. Every allocator path counted exactly once: (a) a block from a non-empty CPU
    //     list, (b) enough blocks of its class to empty the list and refill it, (c) a
    //     large block (the slow path), (d) all freed, past the list limit (drain).
    //     Preemption off: one CPU, one set of lists.
    const SMALL: usize = 2048;
    let (_, limit) = crate::memory::heap::heapacct_block(lay(SMALL));
    let batch = limit.unwrap_or(8);
    let count = batch as usize + 2;
    let mut held = [0usize; 72];
    let held_n = count.min(held.len());
    crate::arch::x86_64::cpu::preempt_disable();
    let prime = take(SMALL);
    give(prime, SMALL); // the list of this class now has a block
    acct::scope_begin();
    for slot in held.iter_mut().take(held_n) {
        *slot = take(SMALL) as usize;
    }
    let big10 = take(40 * 1024);
    let s10a = acct::scope_read();
    for &p in held.iter().take(held_n) {
        give(p as *mut u8, SMALL);
    }
    give(big10, 40 * 1024);
    let s10b = acct::scope_read();
    crate::arch::x86_64::cpu::preempt_enable();
    let sum = held_n as u64 * bs(SMALL) + bs(40 * 1024);
    mcheck!(s10a.alloc == sum && s10a.run == sum as i64, "case 10: after (a)-(c) {:?} (expected alloc and run {})", s10a, sum);
    mcheck!(s10b.alloc == sum && s10b.run == 0, "case 10: after (d) {:?} (expected alloc {}, run 0)", s10b, sum);
    mcheck!(held.iter().take(held_n).all(|&p| p != 0) && !big10.is_null() && !prime.is_null(), "case 10: allocation failed");

    crate::sched::reap();
    Some(Measured { write_calls: c1 - c0, write_max: wmax, sleeps: sleeps6, from: from6, to: to6, cache_on: crate::memory::heap::heapacct_cache_on(), batch: held_n as u32 })
}
