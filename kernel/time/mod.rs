// System clock – ticks from the PIT (IRQ0), uptime, sleep.
//
// PIT channel 0 -> IRQ0 -> pit_tick_early() (before the BKL): TICKS follow the HPET – the
// interrupt triggers the update, the HPET says how many ticks are due; then on_tick() (waking
// tasks, the time slice, an optional hook).

// LKG – the last known good time: a lower bound for the wall clock that survives a restart.
pub mod lkg;

use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use crate::arch::x86_64::{interrupts, irq, pit};
use crate::serial_println;

/// Target tick frequency (1 tick ≈ 1 ms).
pub const HZ: u32 = 1000;

const TIMER_IRQ: u8 = 0;

static TICKS: AtomicU64 = AtomicU64::new(0);
// fn(u64) as usize; 0 = no hook.
static TICK_HOOK: AtomicUsize = AtomicUsize::new(0);

/// Interrupts the PIT really raised – not ticks: one interrupt may add many (the catch-up below) or none.
static PIT_IRQS: AtomicU64 = AtomicU64::new(0);

pub type TickHook = fn(ticks: u64);

/// Tick counter incremented even BEFORE the Big Kernel Lock
/// (exceptions.rs, IRQ0 vector) – system time stays accurate even when
/// the timer interrupt is queued waiting for the BKL.  The rest of the tick (waking
/// tasks, time slice) happens in on_tick, already under the BKL.
/// LOCK TEST 7 diagnostics (self-test): the largest single step of the tick count (the
/// HPET catch-up adds missed ticks at once) and when – only between `jump_arm` and `jump_take`.
#[cfg(selftest)]
static JUMP_ARMED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
#[cfg(selftest)]
static JUMP_MAX: AtomicU64 = AtomicU64::new(0);
#[cfg(selftest)]
static JUMP_AT: AtomicU64 = AtomicU64::new(0);

/// Clears the record and starts recording.
#[cfg(selftest)]
pub fn jump_arm() {
    crate::sched::spin::next_round_gen();
    JUMP_MAX.store(0, Ordering::Relaxed);
    JUMP_AT.store(0, Ordering::Relaxed);
    JUMP_ARMED.store(true, Ordering::Relaxed);
}

/// Stops recording: (the largest step, its clock stamp; 0 = none).
#[cfg(selftest)]
pub fn jump_take() -> (u64, u64) {
    JUMP_ARMED.store(false, Ordering::Relaxed);
    (JUMP_MAX.load(Ordering::Relaxed), JUMP_AT.load(Ordering::Relaxed))
}

pub fn pit_tick_early() {
    PIT_IRQS.fetch_add(1, Ordering::Relaxed);
    // Ticks follow the HPET, not the number of PIT interrupts: the interrupt only triggers the
    // update, the HPET measures the time.  CPU 0 waiting for the BKL with IF = 0 loses PIT
    // interrupts (the controller holds only one pending) – the next one adds every missing
    // tick.  A hypervisor may also deliver the lost interrupts afterwards, one after another
    // (QEMU/KVM by default); counting each as a tick counted that time twice (+32 s in a KVM
    // run).  Now the target is computed from the start of the comparison every time:
    //   target = TICKS_FIRST + HPET_TOTAL × period × PIT frequency (clockseq.rs)
    //   n = min(max(0, target − TICKS), STEP_MAX), and TICKS changes only by n.
    // An interrupt with nothing due (delivered late, or early) adds 0; the rest above the
    // limit follows in the next interrupts.  This handler is the only place that changes TICKS.
    //
    // CPU 0 with HPET on several CPUs only: before that (one CPU, no HPET) each interrupt adds
    // 1 tick – on a single CPU interrupts are lost only when the emulator gets no time from the
    // host, and tests with tight limits (sleep 30 ms -> 30..40) would then measure host stalls.
    use crate::arch::x86_64::{clock, cpu, smp};
    let mut n: u64 = 1;
    let mut old: Option<u64> = None;
    let period = clock::period_fs();
    let mhz = pit::actual_frequency_millihz();
    let started = CLOCK.started.load(SeqCst) != 0;
    if period != 0 && mhz != 0 && cpu::id() == 0 && (started || smp::active()) {
        let now = clock::stamp();
        let wide = clock::wide();
        if !started {
            // The first window: the start of the comparison, published at once.  No tick added.
            CLOCK.write(|_| {
                let first = TICKS.load(Ordering::Relaxed);
                TSC_LAST.store(clock::tsc(), Ordering::Relaxed);
                Snapshot { started: 1, ticks_first: first, hpet_first: now, hpet_total: 0, hpet_last: now, ticks_at_update: first }
            });
            n = 0;
            old = Some(CLOCK.ticks_first.load(SeqCst));
        } else {
            let last = CLOCK.hpet_last.load(SeqCst);
            // Interrupts CPU 0 took since the previous PIT tick, besides this one.
            let ints = INTS0.load(Ordering::Relaxed);
            let others = ints.wrapping_sub(INTS0_AT_TICK.swap(ints, Ordering::Relaxed)).saturating_sub(1);
            let d = clock::diff_us(last, now).clamp(0, 10_000_000);
            // Longest gap between PIT interrupts (CPU 0) and how many are > 2 ms.
            GAP_MAX_US.fetch_max(d as u64, Ordering::Relaxed);
            if d > 2000 {
                GAP_LONG.fetch_add(1, Ordering::Relaxed);
                record_gap(last, d as u64, others);
            }
            if !wide {
                wrap_check(period);
            }
            let mut want = 0u64;
            let mut before = 0u64;
            CLOCK.write(|c| {
                let first = c.ticks_first.load(SeqCst);
                let t = TICKS.load(Ordering::Relaxed);
                let (add, due, total) = update(first, c.hpet_total.load(SeqCst), c.hpet_last.load(SeqCst), now, wide, t, period, mhz);
                #[cfg(not(clock_mutant = "clockfloor"))]
                {
                    (n, want) = (add, due);
                }
                // The old rule: at least 1 tick per interrupt, a lead of the PIT kept only down
                // to −5 ms – every late interrupt above that counted again.
                #[cfg(clock_mutant = "clockfloor")]
                {
                    let _ = (add, due);
                    let mut acc = HPET_ACC_US.load(Ordering::Relaxed) + d;
                    n = ((acc / 1000).max(0) as u64).clamp(1, clockseq::STEP_MAX);
                    want = n;
                    acc -= n as i64 * 1000;
                    HPET_ACC_US.store(acc.max(-5_000), Ordering::Relaxed);
                }
                before = TICKS.fetch_add(n, Ordering::Relaxed);
                Snapshot {
                    started: 1,
                    ticks_first: first,
                    hpet_first: c.hpet_first.load(SeqCst),
                    hpet_total: total,
                    hpet_last: now,
                    ticks_at_update: before + n,
                }
            });
            old = Some(before);
            let (no_adv, extra, deferred, rest) = tally(n, want);
            NO_ADVANCE.fetch_add(no_adv, Ordering::Relaxed);
            CAUGHT_UP.fetch_add(extra, Ordering::Relaxed);
            if deferred > 0 {
                DEFERRED_IRQS.fetch_add(1, Ordering::Relaxed);
                DEFERRED_MAX.fetch_max(rest, Ordering::Relaxed);
            }
        }
    }
    let old = match old {
        Some(o) => o,
        None => TICKS.fetch_add(n, Ordering::Relaxed),
    };
    // LOCK TEST 7 diagnostics: the largest single step of the tick count while armed.
    #[cfg(selftest)]
    if JUMP_ARMED.load(Ordering::Relaxed) && n > JUMP_MAX.load(Ordering::Relaxed) {
        JUMP_MAX.store(n, Ordering::Relaxed);
        JUMP_AT.store(crate::arch::x86_64::clock::stamp(), Ordering::Relaxed);
    }
    // The heap watch: one look every 100 ms (self-test builds).
    #[cfg(selftest)]
    crate::memory::heap::tick_sample(old, old + n);
    #[cfg(not(selftest))]
    let _ = old;
}

// The arithmetic and the seqlock (clockseq.rs, also compiled by tests/clockhost on the host).
#[allow(dead_code)]
mod clockseq {
    type A64 = core::sync::atomic::AtomicU64;
    use core::sync::atomic::Ordering::SeqCst;
    include!("clockseq.rs");
}
pub use clockseq::Snapshot;
use clockseq::{hpet_delta, hpet_us, tally, ticks_us, update, wrap_risk, ClockSeq};
use core::sync::atomic::Ordering::SeqCst;

/// The comparison of the tick count with the HPET – written only by CPU 0's PIT handler.
static CLOCK: ClockSeq = ClockSeq {
    seq: AtomicU64::new(0),
    started: AtomicU64::new(0),
    ticks_first: AtomicU64::new(0),
    hpet_first: AtomicU64::new(0),
    hpet_total: AtomicU64::new(0),
    hpet_last: AtomicU64::new(0),
    ticks_at_update: AtomicU64::new(0),
};
#[cfg(clock_mutant = "clockfloor")]
static HPET_ACC_US: core::sync::atomic::AtomicI64 = core::sync::atomic::AtomicI64::new(0);
/// Ticks added beyond 1 by one interrupt – missed PIT interrupts made up (`cpus`, tests).
static CAUGHT_UP: AtomicU64 = AtomicU64::new(0);
/// PIT interrupts that added no tick (nothing due by the HPET: delivered late, or early).
static NO_ADVANCE: AtomicU64 = AtomicU64::new(0);
/// Interrupts whose increase the limit cut (more than STEP_MAX due), and the largest rest.
static DEFERRED_IRQS: AtomicU64 = AtomicU64::new(0);
static DEFERRED_MAX: AtomicU64 = AtomicU64::new(0);
/// 32-bit HPET only: gaps of at least half a wrap period by CPU 0's TSC – whole periods may
/// be missing from the system time (a risk, not a measurement: the TSC is coarse).
static HPET_WRAP_RISK: AtomicU64 = AtomicU64::new(0);
const WRAP_LOG: usize = 4;
static WRAP_GAP_MS: [AtomicU64; WRAP_LOG] = [const { AtomicU64::new(0) }; WRAP_LOG];
static TSC_LAST: AtomicU64 = AtomicU64::new(0);
/// Snapshots that found the writer busy 1000 times in a row.
static CLOCK_SNAPSHOT_FAIL: AtomicU64 = AtomicU64::new(0);
static GAP_MAX_US: AtomicU64 = AtomicU64::new(0);
static GAP_LONG: AtomicU64 = AtomicU64::new(0);

/// A 32-bit HPET wraps every 2^32 ticks (43 s in QEMU); a longer gap would be counted short by
/// whole periods and that time cannot be recovered.  The HPET itself cannot see it, so CPU 0's
/// TSC measures the gap (calibrated at boot, may be off – a gap just above the threshold may be
/// missed, one just below reported).  Lines printed later (rtc::clock_report).
fn wrap_check(period: u64) {
    use crate::arch::x86_64::{clock, lapic};
    let tsc = clock::tsc();
    let prev = TSC_LAST.swap(tsc, Ordering::Relaxed);
    let per_ms = lapic::tsc_per_ms();
    if per_ms == 0 || prev == 0 {
        return;
    }
    let gap_ms = tsc.wrapping_sub(prev) / per_ms;
    if wrap_risk(gap_ms, period) {
        let i = HPET_WRAP_RISK.fetch_add(1, Ordering::Relaxed) as usize;
        if i < WRAP_LOG {
            WRAP_GAP_MS[i].store(gap_ms, Ordering::Relaxed);
        }
    }
}

/// The comparison state of one PIT interrupt (all fields from the same update): Ok(None) before
/// the comparison started; Err when the writer was busy 1000 times in a row (counted).
pub fn clock_snapshot() -> Result<Option<Snapshot>, ()> {
    for _ in 0..1000 {
        if let Some(v) = CLOCK.try_read() {
            return Ok(if v.started == 0 { None } else { Some(v) });
        }
        core::hint::spin_loop();
    }
    CLOCK_SNAPSHOT_FAIL.fetch_add(1, Ordering::Relaxed);
    Err(())
}

/// (ms by the ticks, ms by the HPET) since the start, both from one update.
#[cfg(selftest)]
pub fn snapshot_ms(s: &Snapshot) -> (u64, u64) {
    let mhz = pit::actual_frequency_millihz();
    let period = crate::arch::x86_64::clock::period_fs();
    (ticks_us(s.ticks_at_update.saturating_sub(s.ticks_first), mhz) / 1000, hpet_us(s.hpet_total, period) / 1000)
}

/// The clock's error at that update in µs: ticks since the start minus HPET since the start.
pub fn snapshot_error_us(s: &Snapshot) -> i64 {
    let mhz = pit::actual_frequency_millihz();
    let period = crate::arch::x86_64::clock::period_fs();
    ticks_us(s.ticks_at_update.saturating_sub(s.ticks_first), mhz) as i64 - hpet_us(s.hpet_total, period) as i64
}

/// How long ago that update was, in µs (HPET now − HPET at the update; the same difference as
/// the kernel's, clockseq.rs).
pub fn snapshot_lag_us(s: &Snapshot) -> u64 {
    use crate::arch::x86_64::clock;
    hpet_us(hpet_delta(s.hpet_last, clock::stamp(), clock::wide()), clock::period_fs())
}

/// The clock counters: (no advance, deferred interrupts, largest deferred rest, wrap risk,
/// failed snapshots).
pub fn clock_counters() -> (u64, u64, u64, u64, u64) {
    (
        NO_ADVANCE.load(Ordering::Relaxed),
        DEFERRED_IRQS.load(Ordering::Relaxed),
        DEFERRED_MAX.load(Ordering::Relaxed),
        HPET_WRAP_RISK.load(Ordering::Relaxed),
        CLOCK_SNAPSHOT_FAIL.load(Ordering::Relaxed),
    )
}

/// The first gaps (ms by the TSC) with a wrap risk.
#[cfg(selftest)]
pub fn wrap_gaps() -> alloc::vec::Vec<u64> {
    let n = (HPET_WRAP_RISK.load(Ordering::Relaxed) as usize).min(WRAP_LOG);
    (0..n).map(|i| WRAP_GAP_MS[i].load(Ordering::Relaxed)).collect()
}

// --- Long gaps between PIT interrupts: who kept CPU 0 from taking them ---
//
// The PIT interrupt goes to CPU 0 only.  A gap > 2 ms means CPU 0 ran with
// interrupts disabled (or was stalled by firmware, e.g. an SMI) for that long.
// To find the culprit, another CPU watches the age of the last PIT interrupt
// from its own timer tick (`gap_probe`, every 10 ms); when it is older than
// PROBE_AFTER_US it sends an NMI to CPU 0 (delivered even with IF = 0).  The NMI
// handler records where CPU 0 was (RIP, IF and kernel-code addresses found on
// its stack – resolve them with `addr2line -e build/kernel.elf <address>`).
// When the gap ends, the PIT handler stores it with the probe attached.

/// Probe a gap after this long (well below the 40 ms gaps seen on real hardware,
/// well above normal jitter).
const PROBE_AFTER_US: u64 = 6_000;
/// Recorded gaps (the GAP_LOG longest of a boot).
const GAP_LOG: usize = 16;
const GAP_STACK: usize = 6;

/// Interrupts (any vector >= 32) taken by CPU 0, and the value at the last PIT tick.
static INTS0: AtomicU64 = AtomicU64::new(0);
static INTS0_AT_TICK: AtomicU64 = AtomicU64::new(0);

static GAP_N: AtomicUsize = AtomicUsize::new(0);
/// Other interrupts CPU 0 took during the gap: > 0 = CPU 0 was running with
/// interrupts enabled and only the PIT interrupt did not arrive; 0 = CPU 0 was
/// stuck with IF = 0 or stopped entirely (firmware SMI).
static GAP_INTS: [AtomicU64; GAP_LOG] = [const { AtomicU64::new(0) }; GAP_LOG];
static GAP_CS: [AtomicU64; GAP_LOG] = [const { AtomicU64::new(0) }; GAP_LOG];
static GAP_START_MS: [AtomicU64; GAP_LOG] = [const { AtomicU64::new(0) }; GAP_LOG];
static GAP_US: [AtomicU64; GAP_LOG] = [const { AtomicU64::new(0) }; GAP_LOG];
/// RIP of CPU 0 caught by the probe (0 = no probe for this gap).
static GAP_RIP: [AtomicU64; GAP_LOG] = [const { AtomicU64::new(0) }; GAP_LOG];
static GAP_FLAGS: [AtomicU64; GAP_LOG] = [const { AtomicU64::new(0) }; GAP_LOG];
static GAP_STK: [AtomicU64; GAP_LOG * GAP_STACK] = [const { AtomicU64::new(0) }; GAP_LOG * GAP_STACK];

/// Probe state: the gap being probed (HPET stamp of the last PIT interrupt
/// before it), whether CPU 0 expects the NMI, and what the NMI found.
static PROBE_FOR: AtomicU64 = AtomicU64::new(0);
static PROBE_NMI: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static PROBE_DONE_FOR: AtomicU64 = AtomicU64::new(0);
static PROBE_RIP: AtomicU64 = AtomicU64::new(0);
static PROBE_FLAGS: AtomicU64 = AtomicU64::new(0);
static PROBE_CS: AtomicU64 = AtomicU64::new(0);
static PROBE_STK: [AtomicU64; GAP_STACK] = [const { AtomicU64::new(0) }; GAP_STACK];
static PROBES: AtomicU64 = AtomicU64::new(0);

/// From the interrupt entry (every vector >= 32): counts CPU 0's interrupts.
pub fn count_interrupt() {
    if crate::arch::x86_64::cpu::id() == 0 {
        INTS0.fetch_add(1, Ordering::Relaxed);
    }
}

/// The self-test suite running when each recorded gap began (packed name, heap watch).
#[cfg(selftest)]
static GAP_SUITE: [AtomicU64; GAP_LOG * 2] = [const { AtomicU64::new(0) }; GAP_LOG * 2];

/// Keeps the GAP_LOG longest gaps of the boot (only CPU 0's PIT handler writes): a free slot
/// while there is one, then the shortest kept one if this gap is longer.
fn record_gap(start: u64, us: u64, others: u64) {
    let n = GAP_N.fetch_add(1, Ordering::Relaxed);
    let i = if n < GAP_LOG {
        n
    } else {
        let mut j = 0;
        for k in 1..GAP_LOG {
            if GAP_US[k].load(Ordering::Relaxed) < GAP_US[j].load(Ordering::Relaxed) {
                j = k;
            }
        }
        if us <= GAP_US[j].load(Ordering::Relaxed) {
            return;
        }
        j
    };
    #[cfg(selftest)]
    {
        let name = crate::memory::heap::watch::SUITE.get();
        GAP_SUITE[2 * i].store(name[0], Ordering::Relaxed);
        GAP_SUITE[2 * i + 1].store(name[1], Ordering::Relaxed);
    }
    GAP_RIP[i].store(0, Ordering::Relaxed);
    for k in 0..GAP_STACK {
        GAP_STK[i * GAP_STACK + k].store(0, Ordering::Relaxed);
    }
    GAP_INTS[i].store(others, Ordering::Relaxed);
    // No ticks were counted during the gap yet (they are added after this),
    // so the uptime is the moment the gap began.
    GAP_START_MS[i].store(uptime_ms(), Ordering::Relaxed);
    GAP_US[i].store(us, Ordering::Relaxed);
    if PROBE_DONE_FOR.load(Ordering::Acquire) == start {
        GAP_RIP[i].store(PROBE_RIP.load(Ordering::Relaxed), Ordering::Relaxed);
        GAP_FLAGS[i].store(PROBE_FLAGS.load(Ordering::Relaxed), Ordering::Relaxed);
        GAP_CS[i].store(PROBE_CS.load(Ordering::Relaxed), Ordering::Relaxed);
        for k in 0..GAP_STACK {
            GAP_STK[i * GAP_STACK + k].store(PROBE_STK[k].load(Ordering::Relaxed), Ordering::Relaxed);
        }
    }
}

/// From the timer tick of CPUs other than 0: is CPU 0 late with the PIT
/// interrupt?  Then one NMI per gap to see what it is doing.
pub fn gap_probe() {
    use crate::arch::x86_64::{clock, cpu, lapic, smp};
    if cpu::id() == 0 || !clock::hpet() {
        return;
    }
    let last = CLOCK.hpet_last.load(SeqCst);
    if last == 0 || clock::elapsed_us(last) < PROBE_AFTER_US {
        return;
    }
    let prev = PROBE_FOR.load(Ordering::Relaxed);
    if prev == last || PROBE_FOR.compare_exchange(prev, last, Ordering::AcqRel, Ordering::Relaxed).is_err() {
        return;
    }
    PROBE_NMI.store(true, Ordering::SeqCst);
    lapic::send_nmi_to(smp::apic_id(0));
}

/// From the NMI handler (before everything else): the probe NMI on CPU 0.
/// `true` = handled.  No locks, no allocation, no printing.
pub fn gap_nmi(rip: u64, cs: u64, rflags: u64, rsp: u64) -> bool {
    if crate::arch::x86_64::cpu::id() != 0 || !PROBE_NMI.swap(false, Ordering::AcqRel) {
        return false;
    }
    PROBE_RIP.store(rip, Ordering::Relaxed);
    PROBE_FLAGS.store(rflags, Ordering::Relaxed);
    PROBE_CS.store(cs, Ordering::Relaxed);
    let mut found = 0;
    // Only inside the current task's kernel stack (below TSS.RSP0): right at
    // system call entry CPU 0 runs kernel code still on the user's RSP, which may
    // point anywhere (unmapped, even into the kernel half).  RSP exactly on a page
    // boundary = empty stack, the page at RSP may be the guard page above it.
    // During a task switch the check may fail – then just no stack addresses.
    let top = crate::arch::x86_64::gdt::rsp0();
    let size = if top >= crate::sched::stack::TASK_STACKS_BASE { crate::sched::stack::STACK_SIZE } else { 256 * 1024 };
    if cs & 3 == 0 && rsp < top && top - rsp <= size && rsp & 0xfff != 0 {
        // Kernel-code addresses on the interrupted stack (return addresses),
        // from RSP up to the stack top (at most 16 KiB) – a kernel stack is mapped
        // as a whole.
        unsafe extern "C" {
            static __kernel_start: u8;
            static __text_end: u8;
        }
        let (lo, hi) = (core::ptr::addr_of!(__kernel_start) as u64, core::ptr::addr_of!(__text_end) as u64);
        let mut p = rsp & !7;
        let end = top.min(p + 16 * 1024);
        while p < end && found < GAP_STACK {
            let v = unsafe { core::ptr::read_volatile(p as *const u64) };
            if v >= lo && v < hi {
                PROBE_STK[found].store(v, Ordering::Relaxed);
                found += 1;
            }
            p += 8;
        }
    }
    for k in found..GAP_STACK {
        PROBE_STK[k].store(0, Ordering::Relaxed);
    }
    PROBE_DONE_FOR.store(PROBE_FOR.load(Ordering::Relaxed), Ordering::Release);
    PROBES.fetch_add(1, Ordering::Release);
    true
}

/// One recorded long gap between PIT interrupts.
pub struct Gap {
    /// Uptime when the gap began (ms).
    pub start_ms: u64,
    pub us: u64,
    /// Other interrupts CPU 0 took during the gap.
    pub ints: u64,
    /// Where the probe NMI caught CPU 0; rip 0 = not probed (e.g. before the
    /// other CPUs started, or too short).
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    /// Kernel-code addresses found on CPU 0's stack.
    pub stack: [u64; GAP_STACK],
}

/// Tests: the suite running when recorded gap `i` began ("boot" before the first).
#[cfg(selftest)]
pub fn gap_suite(i: usize) -> alloc::string::String {
    if i >= GAP_LOG {
        return alloc::string::String::from("?");
    }
    crate::memory::heap::watch::unpack([GAP_SUITE[2 * i].load(Ordering::Relaxed), GAP_SUITE[2 * i + 1].load(Ordering::Relaxed)])
}

pub fn gap_log() -> alloc::vec::Vec<Gap> {
    let n = GAP_N.load(Ordering::Relaxed).min(GAP_LOG);
    (0..n)
        .map(|i| {
            let mut stack = [0u64; GAP_STACK];
            for (k, s) in stack.iter_mut().enumerate() {
                *s = GAP_STK[i * GAP_STACK + k].load(Ordering::Relaxed);
            }
            Gap {
                start_ms: GAP_START_MS[i].load(Ordering::Relaxed),
                us: GAP_US[i].load(Ordering::Relaxed),
                ints: GAP_INTS[i].load(Ordering::Relaxed),
                rip: GAP_RIP[i].load(Ordering::Relaxed),
                cs: GAP_CS[i].load(Ordering::Relaxed),
                rflags: GAP_FLAGS[i].load(Ordering::Relaxed),
                stack,
            }
        })
        .collect()
}

/// (probe NMIs handled by CPU 0, RIP caught by the last one) – tests.
#[allow(dead_code)]
pub fn gap_probes() -> (u64, u64) {
    (PROBES.load(Ordering::Acquire), PROBE_RIP.load(Ordering::Relaxed))
}

/// (longest gap between PIT interrupts in µs, number of gaps > 2 ms).
pub fn tick_gaps() -> (u64, u64) {
    (GAP_MAX_US.load(Ordering::Relaxed), GAP_LONG.load(Ordering::Relaxed))
}

/// Ticks added beyond 1 by one PIT interrupt (missed interrupts made up from the HPET).
pub fn caught_up_ticks() -> u64 {
    CAUGHT_UP.load(Ordering::Relaxed)
}

fn on_tick(_irq: u8) {
    let now = TICKS.load(Ordering::Relaxed);
    // Time slice and waking sleeping tasks.
    crate::sched::on_tick(now);
    // PS/2 keyboard also without IRQ1 (laptops) – port polling.
    // The tick runs without the BKL, while the keyboard decoder and shell input
    // are still under the BKL – we poll only when the BKL is free right away
    // (otherwise on the next polling tick; IRQ1 takes it normally).
    // When the interrupted context already holds it, the interrupt may use it.
    if crate::drivers::keyboard::poll_due(now) {
        use crate::sched::bkl;
        if bkl::held() {
            crate::drivers::keyboard::poll_tick(now);
        } else if bkl::try_acquire_tagged(&bkl::tag::KBD_POLL) {
            crate::drivers::keyboard::poll_tick(now);
            bkl::release();
        }
    }
    let hook = TICK_HOOK.load(Ordering::Acquire);
    if hook != 0 {
        let hook: TickHook = unsafe { core::mem::transmute(hook) };
        hook(now);
    }
}

/// Programs the PIT, registers the IRQ0 handler and unmasks the line.
/// Interrupts are enabled by the caller (`interrupts::enable()`).
pub fn init() {
    let actual = pit::init(HZ);
    if !irq::register(TIMER_IRQ, on_tick) {
        panic!("time: IRQ0 already has a handler");
    }
    irq::unmask(TIMER_IRQ);
    #[cfg(selftest)]
    if crate::selftest::install() == Some("timer pit") {
        pit::stop();
    }

    let mhz = pit::actual_frequency_millihz();
    serial_println!(
        "[TIME] PIT channel 0: divisor {}, {}.{:03} Hz (target {} Hz, ~{} Hz)",
        pit::divisor(),
        mhz / 1000,
        mhz % 1000,
        HZ,
        actual
    );
}

// --- The timer really ticks ---
//
// Nearly every wait in the kernel sleeps until a tick.  A timer whose interrupt never comes (seen on a
// laptop after a warm restart: the hardware may keep what the system before had set) would stop the start at the
// first such wait without a word.  So it is checked once, before anybody waits for it, without `hlt`.

/// Interrupts that must come, and how long to look for them.
const BEATS: u64 = 3;
const BEATS_US: u64 = 200_000;

/// Waits for BEATS interrupts of the PIT: how long it took (µs), None – they did not come.
fn beats() -> Option<u64> {
    #[cfg(selftest)]
    if crate::selftest::install() == Some("timer dead") {
        irq::mask(TIMER_IRQ);
    }
    let first = PIT_IRQS.load(Ordering::Relaxed);
    let mut limit = crate::arch::x86_64::clock::Limit::us(BEATS_US);
    loop {
        if PIT_IRQS.load(Ordering::Relaxed).wrapping_sub(first) >= BEATS {
            return Some(limit.passed());
        }
        if limit.over() {
            return None;
        }
    }
}

/// Right after interrupts are enabled: the timer ticks, or is repaired, or the start ends here with a message.
/// No disk was touched yet.
pub fn check_start() {
    use crate::arch::x86_64::{clock, ioapic, lapic, port};
    #[cfg(install_mutant = "notickcheck")]
    return;
    #[allow(unreachable_code)]
    if let Some(us) = beats() {
        serial_println!("[TIME] timer ticks ({} interrupts in {} us)", BEATS, us);
    } else {
        serial_println!("[TIME] WARNING: no interrupts from the timer - trying to repair it");
        let steps: [(&str, fn()); 3] = [
            ("unfinished interrupts ended", || {
                let n = lapic::end_leftovers();
                serial_println!("[TIME]   {} unfinished interrupt(s) in the local APIC", n);
            }),
            ("its interrupt line set again", || {
                irq::mask(TIMER_IRQ);
                irq::unmask(TIMER_IRQ);
            }),
            ("the PIT programmed again", || {
                pit::init(HZ);
            }),
        ];
        let repaired = if cfg!(install_mutant = "hpetlegacy") {
            None
        } else {
            steps.iter().find_map(|(what, step)| {
                step();
                beats().map(|us| (*what, us))
            })
        };
        match repaired {
            Some((what, us)) => serial_println!("[TIME] timer repaired: {} ({} interrupts in {} us)", what, BEATS, us),
            None => {
                let count = pit::read_counter();
                for _ in 0..20 {
                    port::io_wait();
                }
                serial_println!(
                    "[TIME]   HPET config {:x?}, PIT counter {}, IRQ0 entry {:x?}, local APIC (TPR, in service, requested) {:x?}, {} interrupt(s) so far",
                    clock::hpet_config(),
                    if pit::read_counter() != count { "runs" } else { "stands still" },
                    ioapic::raw_entry(TIMER_IRQ),
                    lapic::vector_state(crate::arch::x86_64::idt::IRQ_BASE as u8 + TIMER_IRQ),
                    PIT_IRQS.load(Ordering::Relaxed)
                );
                serial_println!("[TIME] The timer does not tick - DeSo OS cannot start this way.");
                serial_println!("[TIME] Switch the computer off, wait a few seconds and switch it on again.");
                loop {
                    unsafe { core::arch::asm!("cli", "hlt") };
                }
            }
        }
    }
    #[cfg(selftest)]
    if crate::selftest::install() == Some("timer late") {
        irq::mask(TIMER_IRQ);
    }
}

/// Number of ticks since the timer started.
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

/// Time since the timer started in ms, computed from the actual PIT frequency.
#[allow(dead_code)]
pub fn uptime_ms() -> u64 {
    let mhz = pit::actual_frequency_millihz();
    if mhz == 0 {
        return 0;
    }
    // ticks / (mhz/1000) s = ticks * 1_000_000 / mhz ms
    (ticks() as u128 * 1_000_000 / mhz as u128) as u64
}

/// Sets (Some) or removes (None) the function called on every tick,
/// from interrupt context.
#[allow(dead_code)]
pub fn set_tick_hook(hook: Option<TickHook>) {
    TICK_HOOK.store(hook.map_or(0, |h| h as usize), Ordering::Release);
}

/// Waits at least `n` ticks, halting the CPU (hlt) between interrupts.
/// Requires interrupts to be enabled – otherwise it would wait forever.
#[allow(dead_code)]
pub fn sleep_ticks(n: u64) {
    assert!(interrupts::are_enabled(), "sleep with interrupts disabled");
    let target = ticks() + n;
    // Once the scheduler has started the task goes to sleep and the CPU goes to others.
    if crate::sched::can_block() {
        crate::sched::sleep_until(target);
        return;
    }
    while ticks() < target {
        // sti+hlt atomically: a tick cannot slip in between the check and hlt.
        interrupts::disable();
        if ticks() >= target {
            interrupts::enable();
            break;
        }
        interrupts::enable_and_hlt();
    }
}

/// Milliseconds -> ticks (rounded up).
pub fn ms_to_ticks(ms: u64) -> u64 {
    (ms * HZ as u64).div_ceil(1000)
}

/// Waits at least `ms` milliseconds (rounded up to ticks).
#[allow(dead_code)]
pub fn sleep_ms(ms: u64) {
    let n = (ms * HZ as u64).div_ceil(1000);
    // +1: the current tick has already partly elapsed.
    sleep_ticks(n + 1);
}

// --- TEST (only in builds with --cfg selftest) ---

#[cfg(selftest)]
macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            serial_println!("[TIME TEST] FAIL: {}", format_args!($($msg)*));
            return;
        }
    };
}

/// Counts `n` reloads of the PIT counter, looking only at the counter itself
/// (independently of the IRQ).  Each reload = 1 period = ~1 ms.
///
/// There is a short pause between reads: in QEMU (TCG) every port access
/// takes the emulator's global lock, and a tight `in/out` loop can
/// starve the thread that raises the PIT IRQ – the counter runs, but ticks
/// do not arrive (especially visible in an unoptimized build).
#[cfg(selftest)]
fn wait_pit_periods(n: u32) {
    let mut last = pit::read_counter();
    let mut wraps = 0;
    while wraps < n {
        for _ in 0..POLL_GAP_SPINS {
            core::hint::spin_loop();
        }
        let now = pit::read_counter();
        if now > last {
            wraps += 1;
        }
        last = now;
    }
}

// Pause between port reads in the test loops (see above).
#[cfg(selftest)]
const POLL_GAP_SPINS: u32 = 2000;

// CMOS RTC: seconds (register 0x00), UIP bit in register 0x0A.
#[cfg(selftest)]
fn cmos_read(reg: u8) -> u8 {
    use crate::arch::x86_64::port::{inb, outb};
    interrupts::without_interrupts(|| unsafe {
        outb(0x70, reg | 0x80); // bit 7 = NMI disabled during the read
        let v = inb(0x71);
        outb(0x70, 0x00);
        v
    })
}

#[cfg(selftest)]
fn rtc_seconds() -> u8 {
    loop {
        while cmos_read(0x0A) & 0x80 != 0 {
            for _ in 0..POLL_GAP_SPINS {
                core::hint::spin_loop();
            }
        }
        let s = cmos_read(0x00);
        if cmos_read(0x0A) & 0x80 == 0 && cmos_read(0x00) == s {
            return s;
        }
    }
}

/// Waits for the RTC second to change; between reads the CPU sleeps until the next
/// tick (hlt), so CMOS is read once per ~1 ms rather than in a tight loop.
#[cfg(selftest)]
fn wait_rtc_edge() {
    let start = rtc_seconds();
    while rtc_seconds() == start {
        interrupts::enable_and_hlt();
    }
}

#[cfg(selftest)]
static HOOK_CALLS: AtomicU64 = AtomicU64::new(0);
#[cfg(selftest)]
static HOOK_ERRORS: AtomicU64 = AtomicU64::new(0);

#[cfg(selftest)]
fn heap_hook(tick: u64) {
    use alloc::boxed::Box;
    use alloc::vec::Vec;

    let b = Box::new(tick);
    let mut v: Vec<u64> = Vec::with_capacity(8);
    for i in 0..8 {
        v.push(tick ^ i);
    }
    let ok = *b == tick && v.iter().enumerate().all(|(i, &x)| x == tick ^ i as u64);
    if !ok {
        HOOK_ERRORS.fetch_add(1, Ordering::Relaxed);
    }
    HOOK_CALLS.fetch_add(1, Ordering::Relaxed);
}

#[cfg(selftest)]
pub fn self_test() {
    use crate::arch::x86_64::idt::{gate_ist, gate_present, IRQ_BASE, IRQ_VECTORS};
    use alloc::vec::Vec;

    serial_println!("[TIME TEST] Starting timer + IRQ tests...");
    crate::selftest::begin();

    // 1. PIC remapped, IMR: only IRQ0 unmasked; IRQ gates in the IDT.
    //    With an I/O APIC – the PIC is fully masked, IRQ0 unmasked in the I/O APIC.
    let imr = crate::arch::x86_64::pic::masks();
    if irq::ioapic_mode() {
        check!(imr == 0xFFFF, "IMR = {:#06x}, expected 0xffff (PIC disabled)", imr);
        check!(!irq::is_masked(0), "IRQ0 masked in the I/O APIC");
    } else {
        check!(imr == 0xFFFE, "IMR = {:#06x}, expected 0xfffe", imr);
    }
    for v in IRQ_BASE..IRQ_BASE + IRQ_VECTORS {
        check!(gate_present(v), "IRQ gate {:#x} not present", v);
        check!(gate_ist(v) == 0, "IRQ gate {:#x} uses IST {}", v, gate_ist(v));
    }
    // Right after the IRQs come the MSI vectors (0x30..0x3F); then the LAPIC
    // timer and IPIs (0x40..0x43), without IST; nothing beyond that.
    use crate::arch::x86_64::lapic;
    for v in [lapic::TIMER_VECTOR, lapic::RESCHED_VECTOR, lapic::HALT_VECTOR, crate::arch::x86_64::tlb::TLB_VECTOR] {
        check!(gate_present(v as usize), "LAPIC gate {:#x} not present", v);
        check!(gate_ist(v as usize) == 0, "LAPIC gate {:#x} uses IST", v);
    }
    let after = crate::arch::x86_64::tlb::TLB_VECTOR as usize + 1;
    check!(!gate_present(after), "gate {:#x} present", after);
    serial_println!(
        "[TIME TEST] 1/8 {}, IRQ gates 0x20-0x2f PASS",
        if irq::ioapic_mode() { "I/O APIC: IRQ0 routed, PIC disabled" } else { "PIC remapped, IMR = 0xfffe" }
    );

    // 2. PIT: divisor and a counter that actually counts down.
    let div = pit::divisor();
    check!(div == 1193, "PIT divisor = {}", div);
    let first = pit::read_counter();
    check!(first >= 1 && first <= div, "PIT counter {} outside 1..={}", first, div);
    let mut moved = false;
    for _ in 0..10_000 {
        if pit::read_counter() != first {
            moved = true;
            break;
        }
    }
    check!(moved, "PIT counter stuck at {}", first);
    serial_println!("[TIME TEST] 2/8 PIT channel 0 counting (divisor {}) PASS", div);

    // 3. After sti (kernel_main) ticks flow; >1 tick proves that EOI works.
    //    We wait with hlt (the CPU sleeps until an interrupt) – there is no tight loop
    //    on ports, so the result does not depend on host / emulator speed.
    //    The only unmasked IRQ is IRQ0, so every wakeup = a tick.
    //    If IRQ0 does not work at all, the system will stop here.
    check!(interrupts::are_enabled(), "interrupts not enabled (IF = 0)");
    let t0 = ticks();
    let pit_start = pit::read_counter();
    for _ in 0..20 {
        interrupts::enable_and_hlt();
    }
    let t1 = ticks();
    check!(t1 - t0 >= 20, "only {} ticks after 20 wake-ups", t1 - t0);
    // Ticks = interrupts + those added for lost ones (HPET).
    check!(irq::count(0) + caught_up_ticks() >= t1, "IRQ0 count {} + caught up {} < ticks {}", irq::count(0), caught_up_ticks(), t1);
    check!(pit_start >= 1 && pit_start <= div, "PIT counter {}", pit_start);
    serial_println!("[TIME TEST] 3/8 IRQ0 delivered, {} ticks (EOI ok) PASS", t1 - t0);

    // 4. mask/unmask: a masked IRQ0 is not delivered, after unmasking
    //    the pending interrupt gets delivered.
    irq::mask(0);
    let before = ticks();
    wait_pit_periods(10);
    let masked = ticks() - before;
    irq::unmask(0);
    check!(masked == 0, "{} ticks arrived while IRQ0 masked", masked);
    sleep_ticks(2);
    check!(ticks() > before, "no ticks after unmask");
    serial_println!("[TIME TEST] 4/8 IRQ0 mask/unmask PASS");

    // 5. without_interrupts: nesting restores IF, silence inside.
    // The "before" read already with interrupts disabled – otherwise a tick between
    // the read and cli would count as "inside" (a race in the test itself).
    let outer_before = ticks();
    let inside = interrupts::without_interrupts(|| {
        let before = ticks();
        let nested_if = interrupts::without_interrupts(|| interrupts::are_enabled());
        let still_off = !interrupts::are_enabled();
        wait_pit_periods(5);
        (nested_if, still_off, ticks() - before)
    });
    check!(!inside.0 && inside.1, "IF leaked inside without_interrupts");
    check!(inside.2 == 0, "{} ticks inside without_interrupts", inside.2);
    check!(interrupts::are_enabled(), "IF not restored");
    sleep_ticks(1);
    check!(ticks() > outer_before, "pending tick lost after without_interrupts");
    serial_println!("[TIME TEST] 5/8 without_interrupts (nested, IF restored) PASS");

    // 6. sleep_ms: not shorter than requested and not much longer.
    let before = ticks();
    sleep_ms(100);
    let slept = ticks() - before;
    check!(slept >= 100 && slept <= 110, "sleep_ms(100) took {} ticks", slept);
    serial_println!("[TIME TEST] 6/8 sleep_ms(100) = {} ticks PASS", slept);

    // 7. Frequency against an independent clock (CMOS RTC, 1 s).
    wait_rtc_edge();
    let before = ticks();
    wait_rtc_edge();
    let per_second = ticks() - before;
    let lo = HZ as u64 * 8 / 10;
    let hi = HZ as u64 * 12 / 10;
    check!(per_second >= lo && per_second <= hi, "{} ticks per RTC second (expected ~{})", per_second, HZ);
    // Wall clock from uptime – conversions and agreement with the RTC.
    {
        use crate::drivers::rtc::{self, DateTime};
        for (secs, y, mo, d, h, mi, se) in [
            (0u64, 1970u16, 1u8, 1u8, 0u8, 0u8, 0u8),
            (951_782_400, 2000, 2, 29, 0, 0, 0),
            (1_791_417_599, 2026, 10, 7, 23, 59, 59),
            (4_107_542_400, 2100, 3, 1, 0, 0, 0),
        ] {
            let dt = DateTime { year: y, month: mo, day: d, hour: h, minute: mi, second: se };
            check!(dt.to_unix() == secs && DateTime::from_unix(secs) == dt, "date {} <-> {} s", dt, secs);
        }
        let hw = rtc::read_hw().to_unix() as i64;
        let now = rtc::now().to_unix() as i64;
        check!((now - hw).abs() <= 2, "wall clock {} s from RTC", now - hw);
    }
    serial_println!("[TIME TEST] 7/8 {} ticks per RTC second (target {}), wall clock = RTC PASS", per_second, HZ);

    // 8. Heap with interrupts: the tick hook allocates in the IRQ, so does the main loop.
    let hook_start = HOOK_CALLS.load(Ordering::Relaxed);
    let used_start = crate::memory::heap_used_bytes();
    set_tick_hook(Some(heap_hook));
    // 50 INTERRUPTS (the hook runs once per interrupt; ticks may
    // jump when PIT interrupts are lost – HPET catch-up).
    //
    // The heap is under an IrqSpinLock – in a tight allocation loop IF = 1 only
    // for a few instructions between `sti` and the next `cli`, and QEMU (TCG)
    // checks interrupts at code-block boundaries: on some hosts the interrupt never
    // hit that window and the test hung (interrupt counter, ticks – everything
    // depends on interrupts).  Each round has a short loop with IF = 1 (branches = block
    // boundaries), plus an HPET time limit just in case.
    let irq_end = irq::count(0) + 50;
    let end = ticks() + 5_000;
    let start = crate::arch::x86_64::clock::stamp();
    let mut rounds = 0u64;
    while irq::count(0) < irq_end && ticks() < end {
        let mut v: Vec<u64> = Vec::new();
        for i in 0..64 {
            v.push(i * 3);
        }
        if v.iter().enumerate().any(|(i, &x)| x != i as u64 * 3) {
            set_tick_hook(None);
            serial_println!("[TIME TEST] FAIL: main-loop Vec corrupted");
            return;
        }
        drop(v);
        rounds += 1;
        for _ in 0..64 {
            core::hint::spin_loop();
            core::hint::black_box(rounds);
        }
        if rounds % 1024 == 0 && crate::arch::x86_64::clock::elapsed_us(start) > 10_000_000 {
            break;
        }
    }
    set_tick_hook(None);
    let calls = HOOK_CALLS.load(Ordering::Relaxed) - hook_start;
    check!(calls >= 45, "tick hook ran only {} times", calls);
    check!(HOOK_ERRORS.load(Ordering::Relaxed) == 0, "tick hook saw corrupted data");
    check!(
        crate::memory::heap_used_bytes() == used_start,
        "heap leak: {} -> {}",
        used_start,
        crate::memory::heap_used_bytes()
    );
    serial_println!(
        "[TIME TEST] 8/8 heap under IRQ load ({} IRQ allocs, {} main rounds) PASS",
        calls,
        rounds
    );

    serial_println!("[TIME TEST] =================================");
    crate::selftest::pass();
    serial_println!("[TIME TEST] TIMER + IRQ TESTS PASSED (uptime {} ms)", uptime_ms());
    serial_println!("[TIME TEST] =================================");
}
