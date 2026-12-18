// Spinlock self-tests and SMP stress test (only in builds with --cfg selftest).

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::serial_println;
use crate::arch::x86_64::{cpu, interrupts, smp};
use crate::sched::bkl;
use crate::sched::spin::{self, level, IrqSpinLock, LockError, RwSpinLock, SpinLock};
use crate::time::ticks;

macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            serial_println!("[LOCK TEST] FAIL: {}", format_args!($($msg)*));
            STOP.store(true, Ordering::SeqCst);
            return;
        }
    };
}

static STOP: AtomicBool = AtomicBool::new(false);
static OUTER: SpinLock<u32> = SpinLock::new("test-outer", level::TEST_OUTER, 0);
static INNER: SpinLock<u32> = SpinLock::new("test-inner", level::TEST_INNER, 0);
static IRQ_LOCK: IrqSpinLock<u32> = IrqSpinLock::new("test-irq", level::TEST_IRQ, 0);
static COUNTER: SpinLock<u64> = SpinLock::new("test-counter", level::TEST_INNER, 0);
static DONE: AtomicU64 = AtomicU64::new(0);
static CPUS_SEEN: AtomicU64 = AtomicU64::new(0);
static HOLDING: AtomicBool = AtomicBool::new(false);
static HOLD_CPU: AtomicU64 = AtomicU64::new(u64::MAX);

const ROUNDS: u64 = 20_000;

static RW: RwSpinLock = RwSpinLock::new("test-rw");
/// rw_holder's way of holding RW: 1 writing, 2 reading, 3 writing with interrupts off and
/// no spinning (its CPU does no work the lock code can see), 4 writing – 500 ms working,
/// then 700 ms with interrupts off (a CPU that stops while it holds the lock).
static RW_MODE: AtomicU64 = AtomicU64::new(0);
/// The rw holder's timeline for a failure message: (µs since it took the lock, its CPU's timer
/// ticks) when it took it, when interrupts went off, when it let go.
static RW_T: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

fn wait_for(ms: u64, cond: impl Fn() -> bool) -> bool {
    let end = ticks() + ms;
    while !cond() {
        if ticks() > end {
            return false;
        }
        crate::time::sleep_ms(1);
    }
    true
}

/// Like wait_for, but spinning on the HPET without the BKL: the holder of test 7 may sit on
/// CPU 0 with interrupts off, and then the PIT ticks (and sleep_ms) stand still until it is done.
fn spin_until(us: u64, cond: impl Fn() -> bool) -> bool {
    bkl::unlocked(|| {
        let start = crate::arch::x86_64::clock::stamp();
        while !cond() {
            if crate::arch::x86_64::clock::elapsed_us(start) > us {
                return false;
            }
            core::hint::spin_loop();
        }
        true
    })
}

/// Task: ROUNDS non-atomic increments under a spinlock, without the BKL.
fn incrementer(_: usize) {
    bkl::unlocked(|| {
        for _ in 0..ROUNDS {
            let mut g = COUNTER.lock();
            let v = core::hint::black_box(*g);
            core::hint::spin_loop();
            *g = v + 1;
            CPUS_SEEN.fetch_or(1 << cpu::id(), Ordering::Relaxed);
        }
    });
    DONE.fetch_add(1, Ordering::SeqCst);
}

/// Task: holds OUTER for ~150 ms (without the BKL) so the test sees the report.
fn holder(_: usize) {
    bkl::unlocked(|| {
        let _g = OUTER.lock();
        HOLD_CPU.store(cpu::id() as u64, Ordering::SeqCst);
        HOLDING.store(true, Ordering::SeqCst);
        let end = ticks() + 150;
        while ticks() < end {
            core::hint::spin_loop();
        }
        HOLDING.store(false, Ordering::SeqCst);
    });
    DONE.fetch_add(1, Ordering::SeqCst);
}

/// Task: holds RW for 400 ms (without the BKL) the way RW_MODE says.
fn rw_holder(_: usize) {
    bkl::unlocked(|| {
        let mode = RW_MODE.load(Ordering::SeqCst);
        let (w, r) = if mode == 2 { (None, Some(RW.read())) } else { (Some(RW.write()), None) };
        HOLD_CPU.store(cpu::id() as u64, Ordering::SeqCst);
        HOLDING.store(true, Ordering::SeqCst);
        // (µs with interrupts on, µs with interrupts off)
        let (on, off) = match mode {
            3 => (0, 400_000),
            4 => (500_000, 700_000),
            _ => (400_000, 0),
        };
        let start = crate::arch::x86_64::clock::stamp();
        let me = cpu::id();
        let ticks_now = || if me == 0 { crate::time::ticks() } else { smp::counters(me).0 };
        RW_T[0].store(0, Ordering::SeqCst);
        RW_T[1].store(ticks_now(), Ordering::SeqCst);
        while crate::arch::x86_64::clock::elapsed_us(start) < on {
            core::hint::spin_loop();
        }
        RW_T[2].store(crate::arch::x86_64::clock::elapsed_us(start), Ordering::SeqCst);
        RW_T[3].store(ticks_now(), Ordering::SeqCst);
        if off > 0 {
            interrupts::disable();
            let start = crate::arch::x86_64::clock::stamp();
            while crate::arch::x86_64::clock::elapsed_us(start) < off {
                crate::arch::x86_64::tlb::poll_from_wait();
                core::hint::spin_loop();
            }
            RW_T[4].store(crate::arch::x86_64::clock::elapsed_us(start), Ordering::SeqCst);
            RW_T[5].store(ticks_now(), Ordering::SeqCst);
            interrupts::enable();
        } else {
            RW_T[4].store(RW_T[2].load(Ordering::SeqCst), Ordering::SeqCst);
            RW_T[5].store(ticks_now(), Ordering::SeqCst);
        }
        HOLDING.store(false, Ordering::SeqCst);
        drop(w);
        drop(r);
    });
    DONE.fetch_add(1, Ordering::SeqCst);
}

pub fn self_test() {
    serial_println!("[LOCK TEST] Starting spinlock tests...");
    crate::selftest::begin();
    STOP.store(false, Ordering::SeqCst);

    // 1. Basics: guard, held-lock counter, preemption, IF.
    check!(spin::held_count() == 0 && cpu::preempt_count() == 0, "start: held {} preempt {}", spin::held_count(), cpu::preempt_count());
    {
        let mut g = OUTER.lock();
        *g += 1;
        check!(spin::held_count() == 1, "held_count {} with one lock", spin::held_count());
        check!(cpu::preempt_count() == 1, "preemption not disabled under SpinLock");
        check!(interrupts::are_enabled(), "SpinLock disabled interrupts");
        let i = INNER.lock();
        check!(spin::held_count() == 2 && *i == 0, "nested lock");
    }
    check!(spin::held_count() == 0 && cpu::preempt_count() == 0, "after unlock: held {} preempt {}", spin::held_count(), cpu::preempt_count());
    {
        let _g = IRQ_LOCK.lock();
        check!(!interrupts::are_enabled(), "IrqSpinLock left interrupts on");
    }
    check!(interrupts::are_enabled(), "IrqSpinLock did not restore IF = 1");
    interrupts::disable();
    {
        let _g = IRQ_LOCK.lock();
    }
    let still_off = !interrupts::are_enabled();
    interrupts::enable();
    check!(still_off, "IrqSpinLock turned interrupts on (they were off)");
    serial_println!("[LOCK TEST] 1/8 SpinLock/IrqSpinLock: guard, preemption off, IF restored PASS");

    // 2. Detecting rule violations (no panic – RawSpin::check).
    {
        let _i = INNER.lock();
        let r = OUTER.raw().check();
        check!(
            r == Err(LockError::Order { held: "test-inner", held_level: level::TEST_INNER }),
            "order violation not detected: {:?}",
            r
        );
        check!(INNER.raw().check() == Err(LockError::Recursive), "recursion not detected");
    }
    {
        let _o = OUTER.lock();
        check!(INNER.raw().check() == Ok(()), "valid order rejected");
    }
    // In an interrupt handler, ordering is checked only against locks taken inside
    // the interrupt – a lock held by the interrupted code is not an ordering violation
    // (otherwise a false PANIC on an MSI interrupt during the stress test); recursion still is.
    {
        let _i = INNER.lock();
        interrupts::disable();
        cpu::set_in_interrupt(true);
        let in_irq = OUTER.raw().check();
        let rec = INNER.raw().check();
        cpu::set_in_interrupt(false);
        interrupts::enable();
        check!(in_irq == Ok(()), "interrupt handler: lock of the interrupted context counted as an order violation: {:?}", in_irq);
        check!(rec == Err(LockError::Recursive), "interrupt handler: recursion not detected");
        check!(OUTER.raw().check().is_err(), "task context: order violation must still be detected");
    }
    serial_println!("[LOCK TEST] 2/8 lock order and recursion detected (lockdep-lite; in an interrupt only against interrupt locks) PASS");

    // 3. Mutual exclusion across multiple CPUs, without the BKL.
    let n = smp::online_count();
    let k = n.clamp(2, 4);
    *COUNTER.lock() = 0;
    DONE.store(0, Ordering::SeqCst);
    CPUS_SEEN.store(0, Ordering::SeqCst);
    let (_, cont0, _) = spin::stats();
    for _ in 0..k {
        check!(crate::sched::spawn("t-spin", incrementer, 0).is_ok(), "spawn");
    }
    check!(wait_for(60_000, || DONE.load(Ordering::SeqCst) == k as u64), "incrementers did not finish ({} / {})", DONE.load(Ordering::SeqCst), k);
    let total = *COUNTER.lock();
    let (_, cont1, _) = spin::stats();
    let seen = CPUS_SEEN.load(Ordering::SeqCst).count_ones();
    check!(total == k as u64 * ROUNDS, "lost updates: {} != {}", total, k as u64 * ROUNDS);
    check!(n == 1 || seen >= 2, "spinlock tasks ran on only {} CPU", seen);
    serial_println!(
        "[LOCK TEST] 3/8 {} tasks x {} increments without BKL = {} (CPUs {}, {} contended) PASS",
        k,
        ROUNDS,
        total,
        seen,
        cont1 - cont0
    );

    // 4. Deadlock detector: another CPU holds the lock -> report, then acquire.
    if n > 1 {
        DONE.store(0, Ordering::SeqCst);
        check!(crate::sched::spawn("t-hold", holder, 0).is_ok(), "spawn holder");
        check!(wait_for(2_000, || HOLDING.load(Ordering::SeqCst)), "holder did not take the lock");
        let r = OUTER.raw().try_lock_for(1_000);
        check!(matches!(r, Err((c, f, _)) if c as u64 == HOLD_CPU.load(Ordering::SeqCst) && f.contains("tests/lock.rs")), "try_lock_for: {:?}", r);
        let (_, _, dl0) = spin::stats();
        // Report after 1 ms; the holder releases after 150 ms -> we get in.
        bkl::unlocked(|| drop(OUTER.lock_reporting_after(1_000)));
        let (_, _, dl1) = spin::stats();
        check!(dl1 == dl0 + 1, "deadlock report count {} -> {}", dl0, dl1);
        check!(wait_for(2_000, || DONE.load(Ordering::SeqCst) == 1), "holder did not finish");
        serial_println!("[LOCK TEST] 4/8 deadlock detector: holder CPU {} and site reported PASS", HOLD_CPU.load(Ordering::SeqCst));
    } else {
        serial_println!("[LOCK TEST] 4/8 deadlock detector skipped (1 CPU) PASS");
    }

    // 5. BKL: a context without the BKL stays without it after an interrupt; stats work.
    let (a0, _, _) = bkl::stats();
    let ok = bkl::unlocked(|| {
        let t = ticks() + 20;
        let mut ok = true;
        while ticks() < t {
            if bkl::held() {
                ok = false; // the interrupt left us holding the BKL
            }
            core::hint::spin_loop();
        }
        ok
    });
    let (a1, _, _) = bkl::stats();
    check!(ok, "BKL still held after an interrupt in a BKL-free section");
    check!(bkl::held(), "BKL not taken back after bkl::unlocked");
    check!(a1 > a0, "BKL statistics not counting");
    serial_println!("[LOCK TEST] 5/8 BKL-free section stays BKL-free across interrupts, {} BKL takes counted PASS", a1 - a0);

    // 6. Hang watchdog: the PIT clock stops (IRQ0 masked for more than
    //    10 s) – some CPU must report it (NMI collects the RIPs).  This CPU
    //    waits with interrupts enabled, giving up the BKL (other CPUs keep running).
    if n > 1 {
        let before = smp::watchdog_reports();
        let (probes0, _) = crate::time::gap_probes();
        let start = crate::arch::x86_64::clock::stamp();
        crate::arch::x86_64::irq::mask(0);
        bkl::unlocked(|| {
            while smp::watchdog_reports() == before && crate::arch::x86_64::clock::elapsed_us(start) < 60_000_000 {
                core::hint::spin_loop();
            }
        });
        crate::arch::x86_64::irq::unmask(0);
        check!(smp::watchdog_reports() > before, "watchdog did not report a stopped PIT clock");
        // The long gap also triggered the gap probe (NMI to CPU 0, time/mod.rs).
        let (probes1, rip) = crate::time::gap_probes();
        let hpet = crate::arch::x86_64::clock::hpet();
        check!(!hpet || probes1 > probes0, "no gap probe NMI during a 10 s PIT gap");
        serial_println!(
            "[LOCK TEST] 6/8 lockup watchdog: stopped PIT clock reported with NMI RIPs; gap probe caught CPU 0 at {:#x} PASS",
            rip
        );
    } else {
        serial_println!("[LOCK TEST] 6/8 lockup watchdog skipped (1 CPU) PASS");
    }

    // 7. Who holds a lock, and whether the holder's CPU works – judged by the last window of
    //    the wait: the rule (a holder that did nothing, or a new one, waits 60 s for the panic,
    //    one that ran 10 s), the window on made-up work, then reports for an rwlock held by a
    //    writer, a reader, a writer whose CPU does nothing visible and a writer that works
    //    first and then stops (the report says it ran, a "holder now" line that it stopped).
    let rule = spin::panic_rule_check();
    check!(rule.is_ok(), "panic rule: {:?}", rule);
    let window = spin::window_check();
    check!(window.is_ok(), "window: {:?}", window);
    if n > 1 {
        for (mode, what, want_ran, report_us) in [
            (1u64, "writer", true, 150_000),
            (2, "reader", true, 150_000),
            (3, "writer with interrupts off", false, 150_000),
            (4, "writer that stopped after working", false, 400_000),
        ] {
            RW_MODE.store(mode, Ordering::SeqCst);
            HOLDING.store(false, Ordering::SeqCst);
            DONE.store(0, Ordering::SeqCst);
            check!(crate::sched::spawn("t-rwhold", rw_holder, 0).is_ok(), "spawn rw holder");
            check!(spin_until(2_000_000, || HOLDING.load(Ordering::SeqCst)), "rw holder ({}) did not take the lock", what);
            let (_, _, dl0) = spin::stats();
            let lines0 = spin::holder_now_lines();
            // The report comes before the holder lets go (400 ms, 1200 ms in mode 4) -> then we
            // get in.  Mode 4, windows of 200 ms: the report (400 ms) sees work, the window
            // 600-800 ms none – one "holder now" line.
            let waited0 = crate::arch::x86_64::clock::stamp();
            crate::time::jump_arm();
            bkl::unlocked(|| drop(RW.write_reporting_after(report_us)));
            let jump = crate::time::jump_take();
            let waited_ms = crate::arch::x86_64::clock::elapsed_us(waited0) / 1000;
            // Diagnostics for a wrong verdict: window by window, what the holder's ticks and
            // spin rounds did; the lock the holder's CPU last spun for; the largest tick step.
            let diag = || {
                let hold = HOLD_CPU.load(Ordering::SeqCst) as usize;
                let ms_of = |stamp: u64| crate::arch::x86_64::clock::diff_us(waited0, stamp) / 1000;
                let mut t = alloc::string::String::new();
                for (from, to, dt, ds, v) in spin::wait_windows() {
                    let v = match v {
                        1 => "ran",
                        2 => "stopped",
                        _ => "-",
                    };
                    t.push_str(&alloc::format!("[{}-{} ms: ticks +{}, spin +{}, {}] ", from, to, dt, ds, v));
                }
                let round = match spin::last_spin_round(hold) {
                    Some((name, at, ok)) => alloc::format!("'{}' at {} ms{}", name, ms_of(at), if ok { "" } else { " (inconsistent)" }),
                    None => alloc::string::String::from("none"),
                };
                let step = if jump.0 == 0 { alloc::string::String::from("none") } else { alloc::format!("+{} at {} ms", jump.0, ms_of(jump.1)) };
                alloc::format!("windows {}; the holder CPU {}'s last spin round: {}; the largest tick step: {}", t, hold, round, step)
            };
            let (gap_us, stretched, print_us) = spin::wait_looks();
            let timeline = || {
                let t: [u64; 6] = core::array::from_fn(|i| RW_T[i].load(Ordering::SeqCst));
                alloc::format!(
                    "the waiter (CPU {}) waited {} ms, its longest pause between two looks {} ms (printing its report took {} ms), {} window(s) too long to judge; the holder (CPU {}): interrupts off at {} ms (its timer ticks {} -> {}), let go at {} ms (ticks {} while interrupts were off)",
                    cpu::id(),
                    waited_ms,
                    gap_us / 1000,
                    print_us / 1000,
                    stretched,
                    HOLD_CPU.load(Ordering::SeqCst),
                    t[2] / 1000,
                    t[1],
                    t[3],
                    t[4] / 1000,
                    t[5].wrapping_sub(t[3])
                )
            };
            let (_, _, dl1) = spin::stats();
            let (cpu, ran) = spin::last_holder_report();
            let lines = spin::holder_now_lines() - lines0;
            check!(dl1 == dl0 + 1, "{}: deadlock report count {} -> {}", what, dl0, dl1);
            check!(cpu as u64 == HOLD_CPU.load(Ordering::SeqCst), "{}: report names CPU {}, the holder is CPU {}", what, cpu, HOLD_CPU.load(Ordering::SeqCst));
            check!(ran == Some(want_ran), "{}: last verdict ran {:?}, want {}; {} \"holder now\" lines; {}; {}", what, ran, want_ran, lines, timeline(), diag());
            check!(mode != 4 || lines >= 1, "{}: no \"holder now\" line after the report (the report already said it stopped?); {}; {}", what, timeline(), diag());
            check!(wait_for(2_000, || DONE.load(Ordering::SeqCst) == 1), "rw holder ({}) did not finish", what);
            check!(RW.state() == (false, 0), "{}: RW not free afterwards: {:?}", what, RW.state());
        }
        serial_println!(
            "[LOCK TEST] 7/8 lock holders: rule {} cases, window {} cases; rwlock writer, reader (ran), writer with interrupts off and a writer that stopped after working (did nothing) reported PASS",
            rule.unwrap_or(0),
            window.unwrap_or(0)
        );
    } else {
        serial_println!(
            "[LOCK TEST] 7/8 lock holders: rule {} cases, window {} cases; reports skipped (1 CPU) PASS",
            rule.unwrap_or(0),
            window.unwrap_or(0)
        );
    }

    // 8. The rule "a plain SpinLock taken with and without the BKL must be an IrqSpinLock" is
    //    checked: A with the BKL and without it with IF = 1 – one report, counted as a test lock
    //    (never as a kernel lock); B with the BKL and without it only with IF = 0, C only with
    //    the BKL – no report.
    {
        // New locks each run (LOOP=lock:N): a lock remembers how it was taken.
        let mix_a: SpinLock<u32> = SpinLock::new("test-mix-a", level::TEST_OUTER, 0);
        let mix_b: SpinLock<u32> = SpinLock::new("test-mix-b", level::TEST_OUTER, 0);
        let mix_c: SpinLock<u32> = SpinLock::new("test-mix-c", level::TEST_OUTER, 0);
        let (k0, _, t0) = spin::bkl_mixed();
        bkl::with(|| {
            *mix_a.lock() += 1;
            *mix_b.lock() += 1;
            *mix_c.lock() += 1;
        });
        check!(!mix_a.raw().bkl_mix_reported(), "8/8 test-mix-a reported after one kind of taking only");
        let if_on = bkl::unlocked(|| {
            let on = !bkl::held() && interrupts::are_enabled();
            *mix_a.lock() += 1;
            interrupts::without_interrupts(|| *mix_b.lock() += 1);
            on
        });
        check!(if_on, "8/8 bkl::unlocked: still the BKL or interrupts off");
        let (k1, _, t1) = spin::bkl_mixed();
        // Taken again both ways: no second report.
        bkl::with(|| *mix_a.lock() += 1);
        bkl::unlocked(|| *mix_a.lock() += 1);
        let (k2, _, t2) = spin::bkl_mixed();
        check!(mix_a.raw().bkl_mix_reported(), "8/8 test-mix-a (with and without the BKL, IF = 1) not reported");
        check!(t1 == t0 + 1 && t2 == t1, "8/8 test locks reported {} -> {} -> {} (one expected, once)", t0, t1, t2);
        check!(k1 == k0 && k2 == k0, "8/8 the test lock counted as a kernel lock: {} -> {} -> {}", k0, k1, k2);
        check!(!mix_b.raw().bkl_mix_reported(), "8/8 test-mix-b reported (without the BKL only with IF = 0)");
        check!(!mix_c.raw().bkl_mix_reported(), "8/8 test-mix-c reported (only with the BKL)");
        serial_println!("[LOCK TEST] 8/8 BKL rule check: with and without the BKL (IF = 1) reported once as a test lock; with IF = 0 only, or with the BKL only, not reported PASS");
    }

    crate::selftest::pass();
}


/// SMP stress test (short – part of the self-tests).
pub fn stress_self_test() {
    serial_println!("[STRESS TEST] Starting SMP stress test (3 s)...");
    crate::selftest::begin();
    match crate::userspace::stress::run(3_000) {
        Ok(r) => {
            serial_println!("[STRESS TEST] 1/1 {} PASS", r);
            crate::selftest::pass();
        }
        Err(e) => serial_println!("[STRESS TEST] FAIL: {}", e),
    }
}
