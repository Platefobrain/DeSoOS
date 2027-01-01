// Spinlocks – locks for short critical sections on multiple CPUs.
//
// Two kinds:
//   * SpinLock<T>    – interrupts stay enabled, but preemption of this
//                      CPU is suspended (preempt counter in cpu.rs), so that
//                      the owner does not give the CPU to a task waiting for the
//                      same lock.  It MUST NOT be taken in an interrupt.
//   * IrqSpinLock<T> – additionally disables interrupts (IF state restored
//                      on release).  For data also touched by an
//                      interrupt handler (on the same CPU a plain SpinLock
//                      would deadlock with itself).
//
// Rule for interrupts: a lock taken in an interrupt handler (IrqSpinLock)
// must have a level HIGHER than every SpinLock held with interrupts
// enabled – the handler can jump into the middle of such a section.  The order
// checker catches this (the interrupt adds itself to this CPU's locks).
//
// Diagnostics (a mini lockdep):
//   * ordering: every lock has a level (`level`); on one CPU you may only take
//     locks with a level HIGHER than all those already held – the order is
//     documented in docs/ARCHITECTURE.md, constants in `level`.  A violation = panic with
//     the names of both locks and their code locations,
//   * recursion: the same CPU takes a lock it already holds -> panic (otherwise
//     it would spin forever),
//   * deadlock: waiting longer than DEADLOCK_REPORT_US (2 s, clock.rs
//     time – HPET, not TSC) -> report (who waits and where; who holds it, since
//     when and from where; whether the holder's CPU did any work in the last window – half
//     the time to the report, 50 ms … 1 s), after DEADLOCK_PANIC_US (10 s) -> panic – or
//     after HOLDER_STOPPED_PANIC_US (60 s) when the holder's CPU did nothing in the last
//     window (no timer tick, no spin: a virtual CPU the host stopped looks like a deadlock
//     otherwise) or the lock just changed hands; a change of that verdict after the report
//     gets one "holder now" line,
//   * sleeping with a spinlock (schedule() with a lock held) -> panic
//     (sched::schedule checks `held_count`).
//
// Order relative to the Big Kernel Lock: the BKL is "outside" – while holding
// a spinlock you must not wait for the BKL.  That is why releasing the BKL in the timer tick
// and in `hlt` is skipped when the CPU holds any spinlock.

use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::panic::Location;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use crate::arch::x86_64::cpu::{self, MAX_CPUS};
use crate::arch::x86_64::{clock, interrupts};

/// Lock levels (acquisition order: ascending).  List and rationale:
/// docs/ARCHITECTURE.md, "Lock ordering".
#[allow(dead_code)]
pub mod level {
    /// VFS (outer – calls block, heap, the allocator).
    pub const VFS: u8 = 20;
    /// Block layer and disk drivers.
    pub const BLOCK: u8 = 30;
    /// Processes: zombie table, family, descriptors.
    /// Passing channel ends in messages (the "no cycles" rule);
    /// the channel queue lock (PROCESS) is below it.
    pub const CHAN_XFER: u8 = 35;
    pub const PROCESS: u8 = 40;
    /// `wait_many` observer lists (channels, pipes, interrupts) –
    /// above the channel / pipe queues (PROCESS), below the scheduler (wakeup after
    /// releasing the list).  IrqSpinLock: an interrupt handler reads it too.
    pub const WAITERS: u8 = 45;
    /// Self-test builds: the table of messages waiting in channel queues (channel.rs `watch`) –
    /// taken only inside a queue lock (PROCESS), nothing taken under it.
    pub const CHAN_WATCH: u8 = 47;
    /// Scheduler (task list, per-CPU queues).
    pub const SCHED: u8 = 50;
    /// Address spaces / page tables.
    pub const PAGING: u8 = 55;
    /// Process output state – captured stdout (tests), the line
    /// being edited by the shell (background messages).  Allocation is allowed under it.
    pub const OUTPUT: u8 = 100;
    /// Tests.
    pub const TEST_OUTER: u8 = 200;
    pub const TEST_INNER: u8 = 210;
    /// Tests: a lock also taken in an interrupt handler – higher than any
    /// lock held with interrupts enabled (an interrupt nests at
    /// any point in code with IF = 1).
    pub const TEST_IRQ: u8 = 220;
    /// Heap measurement (memory/heapacct.rs, selftest build only): the ended kernel
    /// tasks with the highest heap use – taken by reap and the report, a leaf without
    /// allocation, never in an interrupt.
    #[cfg(selftest)]
    pub const HEAPACCT: u8 = 224;
    /// Process exit log – written from interrupts (killing a
    /// ring-3 process) and from syscalls without the BKL; a leaf, no allocation.
    pub const EXIT_LOG: u8 = 225;
    /// IOMMU units (iommu/amdvi.rs) – commands, tables, the event log; a leaf (MMIO and
    /// memory only, allocation allowed above it), never in an interrupt.
    pub const IOMMU: u8 = 226;
    /// The random number generator (random.rs) – a leaf without allocation; taken by
    /// `getrandom`, the kernel (DeSoFS format under VFS / BLOCK) – never in an interrupt
    /// (interrupts write per-CPU counters instead).
    pub const RANDOM: u8 = 227;
    /// IOMMU DomainID allocator – taken under the IOMMU units' lock (226); a leaf.
    pub const IOMMU_IDS: u8 = 228;
    /// The GUI input queue (guiinput.rs) – taken in the PS/2 interrupt and in input_inject;
    /// a leaf without allocation (wait_many's waiters are woken after it is released).
    pub const GUI_INPUT: u8 = 229;
    /// Kernel heap.  Allocation is allowed from anywhere – including from an
    /// interrupt handler that jumped into a section under any SpinLock
    /// (IF = 1) – so the heap and the frame allocator are nearly innermost
    /// (higher than anything someone holds while allocating).  The heap calls the frame
    /// allocator and TLB shootdown (when shrinking).
    pub const HEAP: u8 = 230;
    /// Frame allocator (called by the heap and page tables).
    pub const FRAMES: u8 = 240;
    /// TLB shootdown – its own request lock (tlb.rs, outside lockdep).
    pub const TLB: u8 = 250;
    /// Console / serial – its own lock (console.rs, outside lockdep):
    /// logging is always allowed.
    /// The large-block area (memory/large.rs): nothing is taken while it is held (it is let go
    /// before mapping, unmapping and the shootdown), and a large block may be freed with any
    /// other lock held – so it sits just below the console.
    pub const LARGE: u8 = 254;
    pub const CONSOLE: u8 = 255;
}

/// Waiting for a spinlock longer than this = report (critical sections take
/// microseconds), and longer than DEADLOCK_PANIC_US = panic.  Measured with the
/// clock.rs clock (HPET), because core TSCs can disagree.
pub const DEADLOCK_REPORT_US: u64 = 2_000_000;
pub const DEADLOCK_PANIC_US: u64 = 10_000_000;

/// A holder whose CPU did nothing in the last window of our wait – no timer interrupt and
/// no spin-wait round – is most likely not running (the host stopped that virtual CPU; the
/// clock we measure with kept going): the panic then waits this long instead.  A holder
/// that ran and kept the lock is a real deadlock – the panic after DEADLOCK_PANIC_US.
pub const HOLDER_STOPPED_PANIC_US: u64 = 60_000_000;

/// Per CPU: spin-wait rounds (one per 1024 spins).  A CPU that waits for a lock works even
/// with interrupts off – a holder caught in a lock cycle itself counts as running.
static SPIN_BEATS: crate::arch::x86_64::percpu::PerCpu<AtomicU64> = crate::per_cpu!(AtomicU64::new(0));

/// Work done by CPU `c` so far: its timer interrupts (the PIT on CPU 0, the LAPIC timer on
/// the others) plus its spin-wait rounds.
fn activity(c: usize) -> u64 {
    let (ticks, spins) = activity_parts(c);
    ticks.wrapping_add(spins)
}

/// The two parts of `activity`: (timer ticks, spin-wait rounds).
fn activity_parts(c: usize) -> (u64, u64) {
    let ticks = if c == 0 { crate::time::ticks() } else { crate::arch::x86_64::smp::counters(c).0 };
    (ticks, SPIN_BEATS[c % MAX_CPUS].load(Ordering::Relaxed))
}

// ---- Self-test diagnostics of the holder verdict (LOCK TEST 7): nothing here changes a verdict.

/// Per waiting CPU, the last 8 windows of its last long wait: from/to (ms of the wait),
/// the first holder's tick and spin-round increase, the verdict after the window.
#[cfg(selftest)]
static WIN: [[[AtomicU64; 3]; 8]; MAX_CPUS] = [const { [const { [const { AtomicU64::new(0) }; 3] }; 8] }; MAX_CPUS];
#[cfg(selftest)]
static WIN_N: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

/// Self-tests (LOCK TEST 7/7, mode 4): "stopped" verdicts of one wait – the lock and the waiting
/// task the test arms it with.  All SeqCst.  Arm: the task, the count := 0, last the lock's
/// address (publishing: whoever sees the address sees the rest).  A Watch of that lock in that
/// task, judging "stopped", adds 1.  Disarm (address := 0) after the wait is over – no Watch
/// of it runs any more.  Changes no verdict and no wait.
#[cfg(selftest)]
pub mod verdict_probe {
    use core::sync::atomic::{AtomicU64, Ordering::SeqCst};

    static TASK: AtomicU64 = AtomicU64::new(0);
    static STOPPED: AtomicU64 = AtomicU64::new(0);
    static LOCK: AtomicU64 = AtomicU64::new(0);

    pub fn arm(lock: u64, task: u64) {
        TASK.store(task, SeqCst);
        STOPPED.store(0, SeqCst);
        LOCK.store(lock, SeqCst);
    }

    pub fn disarm() {
        LOCK.store(0, SeqCst);
    }

    /// "Stopped" verdicts since the arming.
    pub fn stopped() -> u64 {
        STOPPED.load(SeqCst)
    }

    pub(super) fn note(lock: u64) {
        if lock != 0 && LOCK.load(SeqCst) == lock && TASK.load(SeqCst) == crate::sched::current_id() {
            STOPPED.fetch_add(1, SeqCst);
        }
    }
}

/// Per CPU, its last spin-wait round: the name of the lock it waits FOR (not one it holds) and
/// when (clock stamp), written with a sequence number (odd while writing) so a reader can tell
/// a record that changed while it read – the protocol in spinrec.rs (also checked under loom
/// by tests/clockhost).
#[cfg(selftest)]
mod spinrec {
    type A64 = core::sync::atomic::AtomicU64;
    use core::sync::atomic::Ordering::SeqCst;
    include!("spinrec.rs");
}
#[cfg(selftest)]
static SPIN_REC: [spinrec::SpinRec; MAX_CPUS] =
    [const { spinrec::SpinRec { seq: AtomicU64::new(0), f: [const { AtomicU64::new(0) }; spinrec::FIELDS] } }; MAX_CPUS];

/// The current LOCK TEST case (self-test): a record of an older generation is not reported –
/// no need to clear every CPU's record in time.
#[cfg(selftest)]
static ROUND_GEN: AtomicU64 = AtomicU64::new(0);

/// Tests: a new LOCK TEST case begins (`time::jump_arm`).
#[cfg(selftest)]
pub fn next_round_gen() {
    ROUND_GEN.fetch_add(1, Ordering::Relaxed);
}

#[cfg(selftest)]
#[inline]
fn note_spin_round(name: &'static str) {
    // Interrupts off for the whole write: an interrupt handler that spins on a lock itself
    // would write the same record in the middle and leave fields of two writes under an even
    // sequence number.  NMIs take no locks, so they never write here.  No lock is taken.
    crate::arch::x86_64::interrupts::without_interrupts(|| {
        let r = &SPIN_REC[cpu::id() % MAX_CPUS];
        r.write([name.as_ptr() as u64, name.len() as u64, clock::stamp(), ROUND_GEN.load(Ordering::Relaxed)]);
    });
}

/// Tests: CPU `c`'s last spin-wait round of the current case – (the lock it waited for, clock
/// stamp, consistent); None when it did not spin in this case.  Up to 3 reads; a record that kept changing is returned as it was
/// last read, marked not consistent.
#[cfg(selftest)]
pub fn last_spin_round(c: usize) -> Option<(&'static str, u64, bool)> {
    let r = &SPIN_REC[c % MAX_CPUS];
    let mut last = None;
    for _ in 0..3 {
        let ([p, n, t, g], ok) = r.read();
        // Nothing, or a round of an earlier case (read whole): none in this case.
        if p == 0 || (ok && g != ROUND_GEN.load(Ordering::Relaxed)) {
            return None;
        }
        // SAFETY: a consistent record's (p, n) come from one &'static str (a lock's name);
        // a torn pair is never dereferenced.
        let name = if ok { unsafe { core::str::from_utf8(core::slice::from_raw_parts(p as *const u8, n as usize)) }.unwrap_or("?") } else { "?" };
        last = Some((name, t, ok));
        if ok {
            break;
        }
    }
    last
}

/// Tests: this CPU's last long wait, window by window – (from ms, to ms, ticks +, spins +,
/// verdict: 1 ran, 2 did nothing, 0 other), oldest first.
#[cfg(selftest)]
pub fn wait_windows() -> alloc::vec::Vec<(u64, u64, u64, u64, u8)> {
    let me = cpu::id() % MAX_CPUS;
    let n = WIN_N[me].load(Ordering::Relaxed) as usize;
    let first = n.saturating_sub(8);
    (first..n)
        .map(|i| {
            let w = &WIN[me][i % 8];
            let a = w[0].load(Ordering::Relaxed);
            let b = w[1].load(Ordering::Relaxed);
            let v = w[2].load(Ordering::Relaxed);
            (a >> 32, a & 0xFFFF_FFFF, b >> 32, b & 0xFFFF_FFFF, v as u8)
        })
        .collect()
}

/// What the holders of a lock did in the last full window of a long wait.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// Nobody known holds it (no owner recorded).
    NoHolder,
    /// A new holder (or the first look): its first window is not over yet.
    Pending,
    /// A holder did some work in the last window.
    Ran,
    /// No holder did any work in the last window.
    Stopped,
}

/// Watching the holders of a lock during a long wait, one window at a time: a holder that
/// ran at first and stopped later (a virtual CPU the host froze meanwhile) is seen as
/// stopped from the next window on, and a lock that changed hands is judged by its new
/// holder.  Times are µs of the wait (`now` = how long we have waited).
struct Watch {
    /// Self-test diagnostics: the first holder's (ticks, spins) at the window's start.
    #[cfg(selftest)]
    parts: (u64, u64),
    window: u64,
    mask: u64,
    base: [u64; MAX_CPUS],
    since: u64,
    /// A snapshot (mask + base) is taken and consistent.
    fresh: bool,
    verdict: Verdict,
    /// The real length of the window the verdict is about (the check runs every 1024
    /// spins, so a window ends a little after `window`).
    measured: u64,
    /// The last look (µs of the wait), the longest pause between two looks, windows left
    /// unjudged because the waiter itself looked too late (diagnostics, `wait_looks`).
    last: u64,
    max_gap: u64,
    stretched: u32,
    /// Self-tests (LOCK TEST 7/7): the address of the lock this wait is for – a "stopped"
    /// verdict counts in VERDICT_PROBE only for the lock and task the test armed it with.
    #[cfg(selftest)]
    probe_lock: u64,
}

/// A window that ended more than this many window lengths after it began is not judged: the
/// waiter itself did not look in time (it printed a report – slow on an emulated machine – or
/// its own CPU stood still), and such a window mixes what the holder did before and after.
const STRETCHED: u64 = 2;

/// Per CPU, its last wait of at least one window (tests): the longest pause between two
/// looks (µs) and how many windows were too long to judge.
static WAIT_LOOKS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

/// Per CPU: how long its last deadlock report took to print (µs) – the waiter prints it
/// itself and does not look at the lock meanwhile.
static REPORT_PRINT_US: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

/// Tests: (the longest pause between two looks in µs, windows not judged, how long the
/// report took to print in µs) of this CPU's last wait of at least one window.
#[allow(dead_code)]
pub fn wait_looks() -> (u64, u32, u64) {
    let v = WAIT_LOOKS[cpu::id() % MAX_CPUS].load(Ordering::Relaxed);
    (v >> 16, (v & 0xFFFF) as u32, REPORT_PRINT_US[cpu::id() % MAX_CPUS].load(Ordering::Relaxed))
}

impl Watch {
    /// Window = half the time to the report, 50 ms … 1 s.
    fn new(report_after: u64) -> Self {
        Watch {
            #[cfg(selftest)]
            parts: (0, 0),
            window: (report_after / 2).clamp(50_000, 1_000_000),
            mask: 0,
            base: [0; MAX_CPUS],
            since: 0,
            fresh: false,
            verdict: Verdict::Pending,
            measured: 0,
            last: 0,
            max_gap: 0,
            stretched: 0,
            #[cfg(selftest)]
            probe_lock: 0,
        }
    }

    /// A snapshot of the holders: mask, their work, the mask again – taken only when both
    /// masks agree (the holder did not change while its work was read).
    fn snap(&mut self, now: u64, mask: &impl Fn() -> u64, act: &impl Fn(usize) -> u64) -> bool {
        let m1 = mask();
        let mut base = [0u64; MAX_CPUS];
        for (c, b) in base.iter_mut().enumerate() {
            if m1 & (1 << c) != 0 {
                *b = act(c);
            }
        }
        if mask() != m1 {
            self.fresh = false;
            return false;
        }
        self.mask = m1;
        self.base = base;
        self.since = now;
        self.fresh = true;
        true
    }

    /// A new holder (or the first look): a new snapshot, not judged yet.
    fn restart(&mut self, now: u64, mask: &impl Fn() -> u64, act: &impl Fn(usize) -> u64) {
        self.measured = 0;
        self.verdict = if self.snap(now, mask, act) && self.mask == 0 { Verdict::NoHolder } else { Verdict::Pending };
    }

    /// One check of a wait: a new holder starts over; a window that is over gets its verdict
    /// (only when the holder stayed the same to its end) and the next window starts.
    fn step(&mut self, now: u64, mask: impl Fn() -> u64, act: impl Fn(usize) -> u64) -> bool {
        let gap = now.saturating_sub(self.last);
        self.last = now;
        if gap > self.max_gap {
            self.max_gap = gap;
        }
        if !self.fresh {
            self.restart(now, &mask, &act);
            return false;
        }
        let m = mask();
        if m != self.mask {
            self.restart(now, &mask, &act);
            return false;
        }
        let len = now.saturating_sub(self.since);
        if len < self.window {
            return false;
        }
        if len > STRETCHED * self.window {
            // Too long to say what the holder did at its end: the verdict stays, a new window
            // starts now.
            self.stretched = self.stretched.saturating_add(1);
            if !self.snap(now, &mask, &act) || self.mask != m {
                self.verdict = Verdict::Pending;
                self.measured = 0;
            }
            return false;
        }
        if m == 0 {
            self.verdict = Verdict::NoHolder;
        } else {
            let ran = (0..MAX_CPUS).any(|c| m & (1 << c) != 0 && act(c) != self.base[c]);
            if mask() != m {
                self.restart(now, &mask, &act);
                return false;
            }
            // The mutant (tests/lock-mutants.sh): a holder never judged stopped.
            #[cfg(lock_mutant = "lockstopnever")]
            let ran = ran || true;
            self.verdict = if ran { Verdict::Ran } else { Verdict::Stopped };
        }
        self.measured = len;
        // The next window's snapshot reads the holders again: a lock that changed hands just
        // now (to or from nobody too) has a new holder the verdict is not about.
        if !self.snap(now, &mask, &act) || self.mask != m {
            self.verdict = Verdict::Pending;
            self.measured = 0;
            return false;
        }
        true
    }

    /// One look of a real wait: the HPET wait time, the CPUs' real work.
    fn step_live(&mut self, now: u64, mask: impl Fn() -> u64) {
        #[cfg(selftest)]
        let (first_look, since0) = (self.last == 0 && !self.fresh, self.since);
        #[cfg(selftest)]
        let (start_mask, start_parts) = (self.mask, self.parts);
        #[cfg(selftest)]
        let judged = self.step(now, mask, activity);
        #[cfg(not(selftest))]
        let _ = self.step(now, mask, activity);
        // Record only a window for which `step` actually made a verdict. Restarts, holder
        // changes, and stretched windows are deliberately absent from this history.
        #[cfg(selftest)]
        {
            let me = cpu::id() % MAX_CPUS;
            if first_look {
                WIN_N[me].store(0, Ordering::Relaxed);
            }
            if judged && start_mask != 0 && start_mask == self.mask {
                let c = start_mask.trailing_zeros() as usize;
                let end_parts = activity_parts(c);
                let i = WIN_N[me].fetch_add(1, Ordering::Relaxed) as usize % 8;
                let v = match self.verdict {
                    Verdict::Ran => 1,
                    Verdict::Stopped => 2,
                    _ => 0,
                };
                let (dt, ds) = (
                    end_parts.0.wrapping_sub(start_parts.0).min(0xFFFF_FFFF),
                    end_parts.1.wrapping_sub(start_parts.1).min(0xFFFF_FFFF),
                );
                WIN[me][i][0].store((since0 / 1000) << 32 | (now / 1000).min(0xFFFF_FFFF), Ordering::Relaxed);
                WIN[me][i][1].store(dt << 32 | ds, Ordering::Relaxed);
                WIN[me][i][2].store(v, Ordering::Relaxed);
            }
            if judged && self.verdict == Verdict::Stopped {
                verdict_probe::note(self.probe_lock);
            }
            if self.since != since0 && self.fresh {
                let c = if self.mask == 0 { 0 } else { self.mask.trailing_zeros() as usize };
                self.parts = activity_parts(c);
            }
        }
        if now >= self.window {
            WAIT_LOOKS[cpu::id() % MAX_CPUS].store(self.max_gap.min(u64::MAX >> 16) << 16 | self.stretched.min(0xFFFF) as u64, Ordering::Relaxed);
        }
    }

    fn text(&self) -> VerdictText {
        VerdictText(self.verdict, self.measured)
    }
}

/// A verdict in a report.
struct VerdictText(Verdict, u64);

impl core::fmt::Display for VerdictText {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let ms = self.1 / 1000;
        match self.0 {
            Verdict::Ran => write!(f, "the holder ran in the last {} ms", ms),
            Verdict::Stopped => write!(
                f,
                "the holder did nothing in the last {} ms (no timer tick, no spin) - its CPU is not running (host?)",
                ms
            ),
            Verdict::Pending => f.write_str("the holder changed - not judged yet"),
            Verdict::NoHolder => f.write_str("holder unknown"),
        }
    }
}

/// The CPUs in a mask, for reports: "2", "1,3", "none".
struct CpuList(u64);

impl core::fmt::Display for CpuList {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        if self.0 == 0 {
            return f.write_str("none");
        }
        let mut first = true;
        for c in 0..64 {
            if self.0 & (1 << c) != 0 {
                if !first {
                    f.write_str(",")?;
                }
                write!(f, "{}", c)?;
                first = false;
            }
        }
        Ok(())
    }
}

/// The last verdict about a lock's holder – the report, or a later "holder now" line
/// (tests): its first holder CPU + 1 (0 = none) in bits 8.., the verdict in bits 0..8
/// (0 none, 1 ran, 2 did nothing).
static LAST_HOLDER: AtomicU64 = AtomicU64::new(0);
/// "holder now" lines written (tests).
static HOLDER_NOW_LINES: AtomicU64 = AtomicU64::new(0);
/// At most this many "holder now" lines per wait (a CPU the host starts and stops in turn).
const HOLDER_NOW_MAX: u32 = 8;

fn note_verdict(mask: u64, v: Verdict) {
    let cpu = if mask == 0 { 0 } else { mask.trailing_zeros() as u64 + 1 };
    let r = match v {
        Verdict::Ran => 1,
        Verdict::Stopped => 2,
        _ => 0,
    };
    LAST_HOLDER.store(cpu << 8 | r, Ordering::Relaxed);
}

/// Tests: (the first holder CPU of the last verdict, -1 = none; whether a holder ran – None
/// when not judged).
#[allow(dead_code)]
pub fn last_holder_report() -> (i64, Option<bool>) {
    let v = LAST_HOLDER.load(Ordering::Relaxed);
    let ran = match v & 0xFF {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    };
    ((v >> 8) as i64 - 1, ran)
}

/// Tests: how many "holder now" lines were written.
#[allow(dead_code)]
pub fn holder_now_lines() -> u64 {
    HOLDER_NOW_LINES.load(Ordering::Relaxed)
}

/// After the report: the verdict changed (the holder stopped, or ran again) – one line, so
/// the log shows when.  `holder` describes the current holder.
#[cold]
fn holder_now(lock: impl core::fmt::Display, waited: u64, holder: impl core::fmt::Display, w: &Watch) {
    HOLDER_NOW_LINES.fetch_add(1, Ordering::Relaxed);
    note_verdict(w.mask, w.verdict);
    crate::serial_println!(
        "[LOCK] CPU {} still waits {} ms for {}: holder now {}; {}",
        cpu::id(),
        waited / 1000,
        lock,
        holder,
        w.text()
    );
}

/// Self-test: the panic rule (every verdict) – Ok(cases checked).
#[cfg(selftest)]
pub fn panic_rule_check() -> Result<usize, &'static str> {
    use Verdict::*;
    let s = 1_000_000;
    let cases = [
        (must_panic(9 * s, 10 * s, Ran), false, "before the limit"),
        (must_panic(11 * s, 10 * s, Ran), true, "a holder that ran: 10 s"),
        (must_panic(11 * s, 10 * s, NoHolder), true, "no holder known: 10 s"),
        (must_panic(11 * s, 10 * s, Stopped), false, "a holder that did nothing: not yet at 11 s"),
        (must_panic(61 * s, 10 * s, Stopped), true, "a holder that did nothing: 60 s"),
        (must_panic(11 * s, 10 * s, Pending), false, "a new holder: not yet at 11 s"),
        (must_panic(61 * s, 10 * s, Pending), true, "a new holder: 60 s"),
    ];
    for (got, want, what) in cases {
        if got != want {
            return Err(what);
        }
    }
    Ok(cases.len())
}

/// Self-test: the window on made-up work and masks – Ok(cases checked).
#[cfg(selftest)]
pub fn window_check() -> Result<usize, &'static str> {
    use core::cell::Cell;
    let work = [const { Cell::new(0u64) }; MAX_CPUS];
    let act = |c: usize| work[c].get();
    let ms = 1000;
    let mut n = 0;
    let mut check = |ok: bool, what: &'static str| -> Result<(), &'static str> {
        n += 1;
        if ok { Ok(()) } else { Err(what) }
    };
    // Ran in the first window, nothing in the second: stopped (judged by the last window).
    let mut w = Watch::new(2_000_000);
    w.step(0, || 1 << 1, act);
    check(w.verdict == Verdict::Pending, "first look: not judged")?;
    work[1].set(5);
    w.step(500 * ms, || 1 << 1, act);
    check(w.verdict == Verdict::Pending, "half a window: not judged")?;
    w.step(1003 * ms, || 1 << 1, act);
    check(w.verdict == Verdict::Ran && w.measured == 1003 * ms, "work in the window: ran, 1003 ms")?;
    w.step(2010 * ms, || 1 << 1, act);
    check(w.verdict == Verdict::Stopped, "work only before the window: did nothing")?;
    // Nothing, then work: ran again.
    work[1].set(6);
    w.step(3020 * ms, || 1 << 1, act);
    check(w.verdict == Verdict::Ran, "work again: ran")?;
    // The lock changed hands: not judged until the new holder's first window is over.
    w.step(3100 * ms, || 1 << 2, act);
    check(w.verdict == Verdict::Pending && w.mask == 1 << 2, "new holder: not judged")?;
    w.step(4100 * ms, || 1 << 2, act);
    check(w.verdict == Verdict::Stopped, "new holder idle: did nothing")?;
    // Nobody recorded.
    let mut z = Watch::new(2_000_000);
    z.step(0, || 0, act);
    check(z.verdict == Verdict::NoHolder, "no holder: unknown")?;
    // The holder changes while its work is read: no snapshot, not judged.
    let flip = Cell::new(0u32);
    let mask = || {
        flip.set(flip.get() + 1);
        if flip.get() % 2 == 1 { 1 << 1 } else { 1 << 3 }
    };
    let mut x = Watch::new(2_000_000);
    x.step(0, mask, act);
    check(x.verdict == Verdict::Pending && !x.fresh, "mask changed during the snapshot: not taken")?;
    // The holder is the same to the window's end, and changes just before the next snapshot:
    // the verdict about the old holder is dropped (the new one is not judged yet).
    let reads = Cell::new(0u32);
    let late = || {
        reads.set(reads.get() + 1);
        if reads.get() <= 4 { 1 << 1 } else { 1 << 2 }
    };
    let mut y = Watch::new(2_000_000);
    y.step(0, &late, act); // snapshot: reads 1, 2
    work[1].set(9);
    y.step(1005 * ms, &late, act); // window end: reads 3, 4 (same holder) – snapshot: 5, 6 (new)
    check(y.verdict == Verdict::Pending && y.mask == 1 << 2 && y.measured == 0, "holder changed right after the window: not judged")?;
    // A window over twice its length (the waiter looked too late): not judged, the verdict
    // stays; the next window of the right length is.
    let mut v = Watch::new(2_000_000);
    work[1].set(20);
    v.step(0, || 1 << 1, act);
    work[1].set(21);
    v.step(1002 * ms, || 1 << 1, act);
    check(v.verdict == Verdict::Ran, "stretched: the first window ran")?;
    v.step(3500 * ms, || 1 << 1, act);
    check(v.verdict == Verdict::Ran && v.stretched == 1 && v.max_gap == 2498 * ms, "a window of 2498 ms (window 1000 ms) not judged, the verdict kept")?;
    v.step(4510 * ms, || 1 << 1, act);
    check(v.verdict == Verdict::Stopped && v.measured == 1010 * ms, "the next window judged: did nothing")?;
    // The window is half the time to the report, 50 ms … 1 s.
    check(
        Watch::new(150_000).window == 75_000 && Watch::new(20_000).window == 50_000 && Watch::new(10_000_000).window == 1_000_000,
        "window length",
    )?;
    Ok(n)
}

/// Whether a wait of `waited` µs ends in a panic: past `panic_after` when the holder ran in
/// the last window (or none is known); past HOLDER_STOPPED_PANIC_US when it did nothing or
/// is new and not judged yet.
fn must_panic(waited: u64, panic_after: u64, v: Verdict) -> bool {
    if waited <= panic_after {
        return false;
    }
    match v {
        Verdict::Ran | Verdict::NoHolder => true,
        Verdict::Stopped | Verdict::Pending => waited > panic_after.max(HOLDER_STOPPED_PANIC_US),
    }
}

/// Maximum number of locks held at once by one CPU.
const MAX_HELD: usize = 8;
const HELD_IN_IRQ: usize = 1;

/// Locks held by each CPU (`RawSpin` address, 0 = empty slot).
/// Bit 0 of the address (RawSpin is 64 B aligned) = lock taken in an
/// interrupt handler.  Level order is checked only within a single
/// context: an interrupt handler (IrqSpinLock) does not violate the order relative to a
/// lock held by the interrupted code – that code cannot hold it with IF = 0 and
/// wait for the handler.  Previously a usbd MSI interrupt (wait_many wakeup,
/// 'waiters' level 45) on a CPU whose interrupted code held 'stress-counter'
/// (210) caused a false lockdep PANIC when typing on a USB keyboard
/// during the stress test.  Recursion (the same lock) – still always checked.
static HELD: crate::arch::x86_64::percpu::PerCpu<[AtomicUsize; MAX_HELD]> = crate::per_cpu!([const { AtomicUsize::new(0) }; MAX_HELD]);
static HELD_COUNT: crate::arch::x86_64::percpu::PerCpu<AtomicUsize> = crate::per_cpu!(AtomicUsize::new(0));

/// Statistics (`cpus` command, tests).
static ACQUIRES: crate::arch::x86_64::percpu::PerCpuCounter = crate::arch::x86_64::percpu::PerCpuCounter::new();
static CONTENDED: crate::arch::x86_64::percpu::PerCpuCounter = crate::arch::x86_64::percpu::PerCpuCounter::new();
static DEADLOCK_REPORTS: AtomicU64 = AtomicU64::new(0);

/// Number of spinlocks held by CPU `c` (watchdog report).
pub fn held_count_of(c: usize) -> usize {
    HELD_COUNT[c % MAX_CPUS].load(Ordering::Relaxed)
}

/// Number of spinlocks held by the current CPU.
#[inline]
pub fn held_count() -> usize {
    HELD_COUNT[cpu::id()].load(Ordering::Relaxed)
}

/// The first lock held by this CPU: (name, acquisition site) – reports.
pub fn first_held() -> Option<(&'static str, &'static str, u32)> {
    for slot in HELD[cpu::id()].iter() {
        let a = slot.load(Ordering::Relaxed) & !HELD_IN_IRQ;
        if a != 0 {
            let l = unsafe { &*(a as *const RawSpin) };
            let (f, line) = site_str(l.site.load(Ordering::Relaxed));
            return Some((l.name, f, line));
        }
    }
    None
}

/// Whether this CPU holds a lock of `level` now (the same per-CPU list the lock-order check
/// uses).  The large-block area: no shootdown with its lock held.
#[cfg_attr(not(selftest), allow(dead_code))]
pub fn holds_level(lvl: u8) -> bool {
    HELD[cpu::id()].iter().any(|slot| {
        let a = slot.load(Ordering::Relaxed) & !HELD_IN_IRQ;
        a != 0 && unsafe { &*(a as *const RawSpin) }.level == lvl
    })
}

/// (acquisitions, acquisitions with waiting, deadlock reports) – diagnostics.
pub fn stats() -> (u64, u64, u64) {
    (ACQUIRES.get(), CONTENDED.get(), DEADLOCK_REPORTS.load(Ordering::Relaxed))
}

// --- Wait (spin) time per lock name ---

/// Table entry: name pointer and length, number of waits, TSC cycles.
struct SpinSlot {
    name: AtomicUsize,
    len: AtomicUsize,
    n: AtomicU64,
    cyc: AtomicU64,
}

const SPIN_SLOTS: usize = 24;

/// Per-CPU table (only this CPU writes; an interrupt may come in the middle –
/// entries are claimed with CAS).
static SPIN_WAIT: crate::arch::x86_64::percpu::PerCpu<[SpinSlot; SPIN_SLOTS]> = crate::per_cpu!(
    [const { SpinSlot { name: AtomicUsize::new(0), len: AtomicUsize::new(0), n: AtomicU64::new(0), cyc: AtomicU64::new(0) } };
        SPIN_SLOTS]
);

fn spin_wait_record(name: &'static str, cycles: u64) {
    let key = name.as_ptr() as usize;
    for s in SPIN_WAIT[cpu::id()].iter() {
        let cur = s.name.load(Ordering::Relaxed);
        if cur == key || (cur == 0 && s.name.compare_exchange(0, key, Ordering::Relaxed, Ordering::Relaxed).is_ok()) {
            s.len.store(name.len(), Ordering::Relaxed);
            s.n.fetch_add(1, Ordering::Relaxed);
            s.cyc.fetch_add(cycles, Ordering::Relaxed);
            return;
        }
    }
}

pub fn spin_wait_reset() {
    for t in SPIN_WAIT.iter() {
        for s in t.iter() {
            s.n.store(0, Ordering::Relaxed);
            s.cyc.store(0, Ordering::Relaxed);
        }
    }
}

/// (name, waits, cycles) – summed over all CPUs, sorted by cycles descending.
pub fn spin_wait_stats() -> alloc::vec::Vec<(&'static str, u64, u64)> {
    let mut v: alloc::vec::Vec<(&'static str, u64, u64)> = alloc::vec::Vec::new();
    for t in SPIN_WAIT.iter() {
        for s in t.iter() {
            let p = s.name.load(Ordering::Relaxed);
            let len = s.len.load(Ordering::Relaxed);
            let n = s.n.load(Ordering::Relaxed);
            if p == 0 || len == 0 || n == 0 {
                continue;
            }
            let name: &'static str =
                unsafe { core::str::from_utf8_unchecked(core::slice::from_raw_parts(p as *const u8, len)) };
            match v.iter_mut().find(|e| e.0 == name) {
                Some(e) => {
                    e.1 += n;
                    e.2 = e.2.saturating_add(s.cyc.load(Ordering::Relaxed));
                }
                None => v.push((name, n, s.cyc.load(Ordering::Relaxed))),
            }
        }
    }
    v.sort_by(|a, b| b.2.cmp(&a.2));
    v
}

/// The part common to both kinds: lock state + diagnostics.  Kept in its
/// own cache line – a neighbouring hot lock does not slow this one down.
#[repr(align(64))]
pub struct RawSpin {
    locked: AtomicBool,
    /// Owner CPU number + 1 (0 = free).
    owner: AtomicU32,
    /// `&'static Location` of the acquisition site (diagnostics).
    site: AtomicUsize,
    /// System clock tick (ms) at acquisition time – cheap and shared by all CPUs.
    since: AtomicU64,
    name: &'static str,
    level: u8,
    /// Self-test builds: how a plain `SpinLock` has been taken (`MIX_*` bits) and where first
    /// with the BKL / without it with IF = 1 – the rule "taken with and without the BKL ⇒
    /// IrqSpinLock" (`note_bkl_mix`).
    #[cfg(selftest)]
    mix: core::sync::atomic::AtomicU8,
    #[cfg(selftest)]
    mix_site: [AtomicUsize; 2],
}

/// `RawSpin::mix` bits (self-test builds).
#[cfg(selftest)]
const MIX_WITH: u8 = 1;
#[cfg(selftest)]
const MIX_WITHOUT: u8 = 2;
#[cfg(selftest)]
const MIX_REPORTED: u8 = 4;
/// Plain `SpinLock`s reported as taken with and without the BKL.  Kernel locks: one report
/// per name (each channel, pipe and device has its own lock of the same name, made at one
/// place – the same name pointer): the reported names in `MIXED_PTR` / `MIXED_LEN`; known,
/// not fixed ones (`KNOWN_MIXED`) counted apart and not failing the run.  Test locks (levels
/// TEST_OUTER..=TEST_IRQ): every instance (LOCK TEST 8/8 makes new ones each run).
#[cfg(selftest)]
static MIXED_PTR: [AtomicUsize; 64] = [const { AtomicUsize::new(0) }; 64];
#[cfg(selftest)]
static MIXED_LEN: [AtomicUsize; 64] = [const { AtomicUsize::new(0) }; 64];
/// Reported when the table was full (reported anyway – better too many than silent).
#[cfg(selftest)]
static MIXED_FULL: AtomicU64 = AtomicU64::new(0);
#[cfg(selftest)]
static MIXED_TEST: AtomicU64 = AtomicU64::new(0);
/// Locks known to break the rule, left for a decision of their own (docs/RELEASE.md, "Current
/// limitations"): reported as known, not failing the run.  None now (`pipe` fixed in v0.92.16).
#[cfg(selftest)]
const KNOWN_MIXED: &[&str] = &[];

/// Self-test builds: records `name` as reported; false – already there (another instance of
/// the same lock).  A free slot is taken by compare-exchange, so two CPUs never take the same
/// one; two CPUs with the same name at the same moment may both take a slot – then the name
/// is listed twice (one extra line at most; the end counts distinct names).
#[cfg(selftest)]
fn mixed_name_first(name: &'static str) -> bool {
    let key = name.as_ptr() as usize;
    for (k, slot) in MIXED_PTR.iter().enumerate() {
        match slot.compare_exchange(0, key, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                MIXED_LEN[k].store(name.len(), Ordering::Release);
                return true;
            }
            Err(v) if v == key => return false,
            Err(_) => {}
        }
    }
    MIXED_FULL.fetch_add(1, Ordering::Relaxed);
    true
}

/// The reported kernel lock names (distinct, in report order).
#[cfg(selftest)]
fn mixed_names() -> alloc::vec::Vec<&'static str> {
    let mut v: alloc::vec::Vec<&'static str> = alloc::vec::Vec::new();
    for (p, l) in MIXED_PTR.iter().zip(MIXED_LEN.iter()) {
        let (p, l) = (p.load(Ordering::Acquire), l.load(Ordering::Acquire));
        if p == 0 || l == 0 {
            continue;
        }
        // SAFETY: (pointer, length) of a lock's `&'static str` name, stored together above.
        let n = unsafe { core::str::from_utf8_unchecked(core::slice::from_raw_parts(p as *const u8, l)) };
        if !v.contains(&n) {
            v.push(n);
        }
    }
    v
}

/// Self-test builds: (kernel lock names, known names, test locks) taken with and without the
/// BKL – distinct names; a full table adds its extra reports to the first number.
#[cfg(selftest)]
pub fn bkl_mixed() -> (u64, u64, u64) {
    let names = mixed_names();
    let known = names.iter().filter(|n| KNOWN_MIXED.contains(n)).count() as u64;
    let kernel = names.len() as u64 - known + MIXED_FULL.load(Ordering::Relaxed);
    (kernel, known, MIXED_TEST.load(Ordering::Relaxed))
}

/// Self-test builds: the kernel lock names reported (not the known ones), for the FAIL line.
#[cfg(selftest)]
pub fn bkl_mixed_names() -> alloc::vec::Vec<&'static str> {
    mixed_names().into_iter().filter(|n| !KNOWN_MIXED.contains(n)).collect()
}

/// A lock rule violation: description (used by tests to avoid panicking).
#[derive(Debug, PartialEq, Eq)]
pub enum LockError {
    /// This CPU already holds this lock.
    Recursive,
    /// Ordering: a held lock (name, level) has a level >= the new one.
    Order { held: &'static str, held_level: u8 },
    /// Too many locks at once.
    TooMany,
}

/// The writer of an rwlock in a report: "CPU 2 at file:line", or "none".
struct WriterText(u32, &'static str, u32);

impl core::fmt::Display for WriterText {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.0 == 0 {
            f.write_str("none")
        } else {
            write!(f, "CPU {} at {}:{}", self.0 - 1, self.1, self.2)
        }
    }
}

fn site_str(site: usize) -> (&'static str, u32) {
    if site == 0 {
        return ("?", 0);
    }
    let l: &'static Location<'static> = unsafe { &*(site as *const Location<'static>) };
    (l.file(), l.line())
}

impl RawSpin {
    pub const fn new(name: &'static str, level: u8) -> Self {
        RawSpin {
            locked: AtomicBool::new(false),
            owner: AtomicU32::new(0),
            site: AtomicUsize::new(0),
            since: AtomicU64::new(0),
            name,
            level,
            #[cfg(selftest)]
            mix: core::sync::atomic::AtomicU8::new(0),
            #[cfg(selftest)]
            mix_site: [AtomicUsize::new(0), AtomicUsize::new(0)],
        }
    }

    /// Self-test builds: a plain `SpinLock` taken here – records with the BKL / without it with
    /// IF = 1, and reports once when both happened (ARCHITECTURE: such a lock must be an
    /// `IrqSpinLock` – an interrupt that takes the BKL could come while it is held without the
    /// BKL, and the BKL holder may be waiting for it).  Without the BKL with IF = 0 is safe and
    /// not recorded.  Atomics only, no lock.
    ///
    /// Memory order: the site is stored (compare-exchange, AcqRel) before the kind's bit, in
    /// this CPU's program order; the bit is set with `fetch_or(AcqRel)` on the one `mix` word.
    /// The CPU whose `fetch_or` returns the OTHER bit already set read the other CPU's
    /// `fetch_or` (one modification order per atomic), so its Acquire synchronizes with that
    /// Release and the other site is visible to the `load(Acquire)` below.  Two CPUs at once:
    /// the modification order puts one first – only the second sees both bits, and it sees the
    /// first one's site.  A CPU that lost the site's compare-exchange read the winner's site
    /// with Acquire, so its own Release passes it on (happens-before is transitive).
    #[cfg(selftest)]
    fn note_bkl_mix(&self, caller: &'static Location<'static>) {
        let kind = if super::bkl::held() {
            0
        } else if interrupts::are_enabled() {
            1
        } else {
            return;
        };
        let bit = 1u8 << kind;
        if self.mix.load(Ordering::Relaxed) & bit != 0 {
            return;
        }
        let _ = self.mix_site[kind].compare_exchange(0, caller as *const Location as usize, Ordering::AcqRel, Ordering::Acquire);
        let prev = self.mix.fetch_or(bit, Ordering::AcqRel);
        let other = (MIX_WITH | MIX_WITHOUT) & !bit;
        if prev & bit != 0 || prev & other == 0 {
            return;
        }
        if self.mix.fetch_or(MIX_REPORTED, Ordering::AcqRel) & MIX_REPORTED != 0 {
            return;
        }
        let (wf, wl) = site_str(self.mix_site[0].load(Ordering::Acquire));
        let (nf, nl) = site_str(self.mix_site[1].load(Ordering::Acquire));
        let test = (level::TEST_OUTER..=level::TEST_IRQ).contains(&self.level);
        if test {
            MIXED_TEST.fetch_add(1, Ordering::Relaxed);
        } else if !mixed_name_first(self.name) {
            // Another instance of the same lock was reported already.
            return;
        }
        if KNOWN_MIXED.contains(&self.name) {
            crate::serial_println!(
                "[LOCK] known, not fixed: '{}' taken with and without the BKL (with at {}:{}, without at {}:{}) - see docs/RELEASE.md",
                self.name,
                wf,
                wl,
                nf,
                nl
            );
            return;
        }
        crate::serial_println!(
            "[LOCK] taken with and without the BKL: '{}' (with at {}:{}, without at {}:{}) - must be an IrqSpinLock{}",
            self.name,
            wf,
            wl,
            nf,
            nl,
            if test { " (test lock)" } else { "" }
        );
    }

    /// Self-test builds: whether this lock was reported as taken with and without the BKL.
    #[cfg(selftest)]
    pub fn bkl_mix_reported(&self) -> bool {
        self.mix.load(Ordering::Acquire) & MIX_REPORTED != 0
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Whether taking this lock now, on this CPU, breaks the rules.
    pub fn check(&self) -> Result<(), LockError> {
        let me = cpu::id();
        if self.owner.load(Ordering::Relaxed) == me as u32 + 1 {
            return Err(LockError::Recursive);
        }
        let n = HELD_COUNT[me].load(Ordering::Relaxed);
        if n >= MAX_HELD {
            return Err(LockError::TooMany);
        }
        let in_irq = cpu::in_interrupt();
        for slot in HELD[me].iter() {
            let a = slot.load(Ordering::Relaxed);
            // In an interrupt we compare only with locks taken in an interrupt.
            if a != 0 && (!in_irq || a & HELD_IN_IRQ != 0) {
                let other = unsafe { &*((a & !HELD_IN_IRQ) as *const RawSpin) };
                if other.level >= self.level {
                    return Err(LockError::Order { held: other.name, held_level: other.level });
                }
            }
        }
        Ok(())
    }

    #[track_caller]
    fn acquire(&self) {
        self.acquire_with(Location::caller(), DEADLOCK_REPORT_US, DEADLOCK_PANIC_US);
    }

    fn acquire_with(&self, caller: &'static Location<'static>, report_after: u64, panic_after: u64) {
        if let Err(e) = self.check() {
            let (f, l) = (caller.file(), caller.line());
            match e {
                LockError::Recursive => {
                    panic!("spinlock '{}': CPU {} takes it again at {}:{} (deadlock with itself)", self.name, cpu::id(), f, l)
                }
                LockError::Order { held, held_level } => panic!(
                    "spinlock order: '{}' (level {}) taken at {}:{} while holding '{}' (level {}) - see docs/ARCHITECTURE.md",
                    self.name, self.level, f, l, held, held_level
                ),
                LockError::TooMany => panic!("spinlock '{}': more than {} locks held at {}:{}", self.name, MAX_HELD, f, l),
            }
        }
        ACQUIRES.add(1);
        if !self.try_take() {
            CONTENDED.add(1);
            // Spin time per lock name (same CPU – preemption
            // disabled before acquire).
            let spin_t0 = super::bkl::rdtsc();
            // Deadlock detection – HPET (TSC can be unreliable:
            // TCG, differing core TSCs), read only at a check
            // (every 1024 spins), never under a lock.
            let mut start = 0u64;
            let mut watch = Watch::new(report_after);
            let mut said = Verdict::Pending;
            let mut lines = 0u32;
            let mut reported = false;
            let mut n: u32 = 0;
            loop {
                while self.locked.load(Ordering::Relaxed) {
                    core::hint::spin_loop();
                    n = n.wrapping_add(1);
                    // IrqSpinLock waits with IF = 0 – handle TLB shootdown here.
                    if n % 64 == 0 {
                        crate::arch::x86_64::tlb::poll_from_wait();
                    }
                    if n % 1024 != 0 {
                        continue;
                    }
                    SPIN_BEATS[cpu::id()].fetch_add(1, Ordering::Relaxed);
                    #[cfg(selftest)]
                    note_spin_round(self.name);
                    crate::arch::x86_64::smp::watchdog_poll();
                    if start == 0 {
                        start = clock::stamp().max(1);
                    }
                    let waited = clock::elapsed_us(start);
                    watch.step_live(waited, || self.owner_mask());
                    if waited > report_after && !reported {
                        reported = true;
                        said = watch.verdict;
                        self.report_deadlock(caller, waited, &watch);
                    } else if reported && watch.verdict != said && matches!(watch.verdict, Verdict::Ran | Verdict::Stopped) && lines < HOLDER_NOW_MAX {
                        said = watch.verdict;
                        lines += 1;
                        let (hf, hl) = site_str(self.site.load(Ordering::Relaxed));
                        holder_now(
                            format_args!("'{}'", self.name),
                            waited,
                            format_args!("CPU {} (taken at {}:{})", self.owner.load(Ordering::Relaxed) as i64 - 1, hf, hl),
                            &watch,
                        );
                    }
                    if must_panic(waited, panic_after, watch.verdict) {
                        panic!(
                            "spinlock '{}': deadlock (CPU {} waited {} ms; {})",
                            self.name,
                            cpu::id(),
                            waited / 1000,
                            watch.text()
                        );
                    }
                }
                if self.try_take() {
                    break;
                }
            }
            spin_wait_record(self.name, super::bkl::rdtsc().saturating_sub(spin_t0));
        }
        self.taken(caller);
    }

    fn taken(&self, caller: &'static Location<'static>) {
        self.owner.store(cpu::id() as u32 + 1, Ordering::Relaxed);
        self.site.store(caller as *const Location as usize, Ordering::Relaxed);
        self.since.store(crate::time::ticks(), Ordering::Relaxed);
        self.push_held();
    }

    /// Takes the lock if that is allowed here and nobody has it – never waits, never panics.
    #[track_caller]
    fn try_acquire(&self) -> bool {
        let ok = self.check().is_ok() && self.try_take();
        if ok {
            self.taken(Location::caller());
        }
        ok
    }

    /// The owner as a CPU mask (0 = none known).
    fn owner_mask(&self) -> u64 {
        match self.owner.load(Ordering::Relaxed) {
            0 => 0,
            o => 1 << ((o - 1) as usize % MAX_CPUS),
        }
    }

    #[inline]
    fn try_take(&self) -> bool {
        !self.locked.load(Ordering::Relaxed)
            && self.locked.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_ok()
    }

    fn release(&self) {
        self.pop_held();
        self.owner.store(0, Ordering::Relaxed);
        self.site.store(0, Ordering::Relaxed);
        self.locked.store(false, Ordering::Release);
    }

    fn push_held(&self) {
        let me = cpu::id();
        for slot in HELD[me].iter() {
            if slot.load(Ordering::Relaxed) == 0 {
                let tag = if cpu::in_interrupt() { HELD_IN_IRQ } else { 0 };
                slot.store(self as *const RawSpin as usize | tag, Ordering::Relaxed);
                HELD_COUNT[me].fetch_add(1, Ordering::Relaxed);
                return;
            }
        }
    }

    fn pop_held(&self) {
        let me = cpu::id();
        let addr = self as *const RawSpin as usize;
        for slot in HELD[me].iter() {
            if slot.load(Ordering::Relaxed) & !HELD_IN_IRQ == addr {
                slot.store(0, Ordering::Relaxed);
                HELD_COUNT[me].fetch_sub(1, Ordering::Relaxed);
                return;
            }
        }
    }

    #[cold]
    fn report_deadlock(&self, caller: &Location, waited: u64, watch: &Watch) {
        DEADLOCK_REPORTS.fetch_add(1, Ordering::Relaxed);
        let owner = self.owner.load(Ordering::Relaxed);
        let (hf, hl) = site_str(self.site.load(Ordering::Relaxed));
        let held_for = crate::time::ticks().saturating_sub(self.since.load(Ordering::Relaxed));
        note_verdict(watch.mask, watch.verdict);
        let t0 = clock::stamp();
        crate::serial_println!(
            "[LOCK] possible deadlock: CPU {} waits {} ms for '{}' at {}:{}; held by CPU {} for {} ms, taken at {}:{}; {}",
            cpu::id(),
            waited / 1000,
            self.name,
            caller.file(),
            caller.line(),
            owner as i64 - 1,
            held_for,
            hf,
            hl,
            watch.text()
        );
        REPORT_PRINT_US[cpu::id() % MAX_CPUS].store(clock::elapsed_us(t0), Ordering::Relaxed);
    }

    /// Tests: waits at most `us` microseconds; Err = (owner CPU, site).
    #[allow(dead_code)]
    pub fn try_lock_for(&self, us: u64) -> Result<(), (i64, &'static str, u32)> {
        let start = clock::stamp();
        while !self.try_take() {
            if clock::elapsed_us(start) > us {
                let (f, l) = site_str(self.site.load(Ordering::Relaxed));
                return Err((self.owner.load(Ordering::Relaxed) as i64 - 1, f, l));
            }
            crate::arch::x86_64::tlb::poll_from_wait();
            core::hint::spin_loop();
        }
        self.locked.store(false, Ordering::Release);
        Ok(())
    }

    pub fn is_locked(&self) -> bool {
        self.locked.load(Ordering::Relaxed)
    }
}

// --- SpinLock<T> ---

pub struct SpinLock<T> {
    raw: RawSpin,
    data: UnsafeCell<T>,
}

unsafe impl<T: Send> Sync for SpinLock<T> {}
unsafe impl<T: Send> Send for SpinLock<T> {}

pub struct SpinGuard<'a, T> {
    lock: &'a SpinLock<T>,
}

impl<T> SpinLock<T> {
    pub const fn new(name: &'static str, level: u8, value: T) -> Self {
        SpinLock { raw: RawSpin::new(name, level), data: UnsafeCell::new(value) }
    }

    /// Takes the lock.  Suspends preemption of this CPU until release.
    #[track_caller]
    pub fn lock(&self) -> SpinGuard<'_, T> {
        debug_assert!(!cpu::in_interrupt(), "SpinLock '{}' in an interrupt - use IrqSpinLock", self.raw.name);
        #[cfg(selftest)]
        self.raw.note_bkl_mix(Location::caller());
        cpu::preempt_disable();
        self.raw.acquire();
        SpinGuard { lock: self }
    }

    pub fn raw(&self) -> &RawSpin {
        &self.raw
    }

    /// Tests: like `lock`, but the deadlock report comes after `report_after`
    /// microseconds (no panic).
    #[allow(dead_code)]
    #[track_caller]
    pub fn lock_reporting_after(&self, report_after: u64) -> SpinGuard<'_, T> {
        #[cfg(selftest)]
        self.raw.note_bkl_mix(Location::caller());
        cpu::preempt_disable();
        self.raw.acquire_with(Location::caller(), report_after, u64::MAX);
        SpinGuard { lock: self }
    }
}

impl<T> Deref for SpinGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.lock.data.get() }
    }
}

impl<T> DerefMut for SpinGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T> Drop for SpinGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.raw.release();
        cpu::preempt_enable();
    }
}

// --- IrqSpinLock<T> ---

pub struct IrqSpinLock<T> {
    raw: RawSpin,
    data: UnsafeCell<T>,
}

unsafe impl<T: Send> Sync for IrqSpinLock<T> {}
unsafe impl<T: Send> Send for IrqSpinLock<T> {}

pub struct IrqSpinGuard<'a, T> {
    lock: &'a IrqSpinLock<T>,
    irq_was_enabled: bool,
}

impl<T> IrqSpinLock<T> {
    pub const fn new(name: &'static str, level: u8, value: T) -> Self {
        IrqSpinLock { raw: RawSpin::new(name, level), data: UnsafeCell::new(value) }
    }

    /// Takes the lock with interrupts disabled (also from an interrupt handler).
    #[track_caller]
    pub fn lock(&self) -> IrqSpinGuard<'_, T> {
        let irq_was_enabled = interrupts::are_enabled();
        interrupts::disable();
        cpu::preempt_disable();
        self.raw.acquire();
        IrqSpinGuard { lock: self, irq_was_enabled }
    }

    /// The lock if it is free and may be taken here (any context, a panic and an NMI too); None – go on without.
    #[track_caller]
    pub fn try_lock(&self) -> Option<IrqSpinGuard<'_, T>> {
        let irq_was_enabled = interrupts::are_enabled();
        interrupts::disable();
        cpu::preempt_disable();
        if self.raw.try_acquire() {
            return Some(IrqSpinGuard { lock: self, irq_was_enabled });
        }
        cpu::preempt_enable();
        if irq_was_enabled {
            interrupts::enable();
        }
        None
    }

    pub fn raw(&self) -> &RawSpin {
        &self.raw
    }
}

impl<T> Deref for IrqSpinGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.lock.data.get() }
    }
}

impl<T> DerefMut for IrqSpinGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T> Drop for IrqSpinGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.raw.release();
        cpu::preempt_enable();
        if self.irq_was_enabled {
            interrupts::enable();
        }
    }
}

// --- RwSpinLock – a spinning readers–writer lock ---
//
// For structures read very often, changed less often, with sections
// on the order of µs (the ramfs directory tree).  A sleeping KRwLock paid for every
// wait with a sleep and a wakeup through the scheduler (on real hardware: hundreds of
// thousands of read waits).  Rules as for SpinLock: preemption suspended
// (preempt counter), you must not sleep or take a KMutex under it (schedule()
// checks held_count), not in an interrupt.  Writer priority: a waiting
// writer stops NEW readers (no read recursion!).  No
// lockdep (it has no level) – heap / frames may be taken under it.  Who holds it is kept
// for the deadlock report: the writer's CPU and site, the readers' CPUs (one bit each – a
// CPU holds it at most once, preemption is off and there is no read recursion).

const RW_WRITER: u32 = 1 << 31;

pub struct RwSpinLock {
    name: &'static str,
    /// RW_WRITER | number of readers.
    state: AtomicU32,
    writers_waiting: AtomicU32,
    /// The writer: CPU + 1 (0 = none) and its site (`&'static Location`).
    writer: AtomicU32,
    writer_site: AtomicUsize,
    /// The readers' CPUs (bit = CPU).
    readers: AtomicU64,
    registered: AtomicBool,
    // Statistics (`cpus`): acquisitions, acquisitions with waiting, µs of waiting (TSC,
    // same CPU – we wait without preemption), µs of holding (TSC).
    reads: AtomicU64,
    writes: AtomicU64,
    read_waited: AtomicU64,
    write_waited: AtomicU64,
    wait_us: AtomicU64,
    hold_tsc: AtomicU64,
}

/// Registry of named RwSpinLocks (statistics) – registered on first acquisition,
/// unregistered in Drop (the lock is sometimes part of a heap object).
static NAMED_RWSPIN: [AtomicUsize; 8] = [const { AtomicUsize::new(0) }; 8];

pub struct RwSpinStats {
    pub name: &'static str,
    pub reads: u64,
    pub writes: u64,
    pub read_waited: u64,
    pub write_waited: u64,
    pub wait_us: u64,
    pub held_us: u64,
}

pub fn rwspin_stats() -> alloc::vec::Vec<RwSpinStats> {
    let tsc_ms = crate::arch::x86_64::lapic::tsc_per_ms();
    NAMED_RWSPIN
        .iter()
        .filter_map(|a| {
            let p = a.load(Ordering::Acquire);
            if p == 0 {
                return None;
            }
            let l = unsafe { &*(p as *const RwSpinLock) };
            Some(RwSpinStats {
                name: l.name,
                reads: l.reads.load(Ordering::Relaxed),
                writes: l.writes.load(Ordering::Relaxed),
                read_waited: l.read_waited.load(Ordering::Relaxed),
                write_waited: l.write_waited.load(Ordering::Relaxed),
                wait_us: l.wait_us.load(Ordering::Relaxed),
                held_us: if tsc_ms == 0 { 0 } else { l.hold_tsc.load(Ordering::Relaxed).saturating_mul(1000) / tsc_ms },
            })
        })
        .collect()
}

pub struct RwSpinReadGuard<'a> {
    lock: &'a RwSpinLock,
    t0: u64,
}

pub struct RwSpinWriteGuard<'a> {
    lock: &'a RwSpinLock,
    t0: u64,
}

impl RwSpinLock {
    pub const fn new(name: &'static str) -> Self {
        RwSpinLock {
            name,
            state: AtomicU32::new(0),
            writers_waiting: AtomicU32::new(0),
            writer: AtomicU32::new(0),
            writer_site: AtomicUsize::new(0),
            readers: AtomicU64::new(0),
            registered: AtomicBool::new(false),
            reads: AtomicU64::new(0),
            writes: AtomicU64::new(0),
            read_waited: AtomicU64::new(0),
            write_waited: AtomicU64::new(0),
            wait_us: AtomicU64::new(0),
            hold_tsc: AtomicU64::new(0),
        }
    }

    fn register(&self) {
        if self.registered.load(Ordering::Relaxed) || self.registered.swap(true, Ordering::AcqRel) {
            return;
        }
        let me = self as *const RwSpinLock as usize;
        for slot in NAMED_RWSPIN.iter() {
            if slot.compare_exchange(0, me, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
                return;
            }
        }
    }

    /// The holders as a CPU mask: the writer and the readers.
    fn holder_mask(&self) -> u64 {
        let w = match self.writer.load(Ordering::Relaxed) {
            0 => 0,
            o => 1u64 << ((o - 1) as usize % MAX_CPUS),
        };
        w | self.readers.load(Ordering::Relaxed)
    }

    /// Spinning with deadlock detection (HPET every 1024 spins, like RawSpin).
    fn spin_wait(&self, report_after: u64, panic_after: u64, mut ready: impl FnMut() -> bool) -> u64 {
        let (tsc0, cpu0) = clock::tsc_cpu();
        let mut start = 0u64;
        let mut watch = Watch::new(report_after);
        #[cfg(selftest)]
        {
            watch.probe_lock = self as *const Self as *const u8 as u64;
        }
        let mut said = Verdict::Pending;
        let mut lines = 0u32;
        let mut reported = false;
        let mut n: u32 = 0;
        while !ready() {
            core::hint::spin_loop();
            n = n.wrapping_add(1);
            // A waiter with IF = 0 (task table) acknowledges TLB shootdown.
            if n % 64 == 0 {
                crate::arch::x86_64::tlb::poll_from_wait();
            }
            if n % 1024 != 0 {
                continue;
            }
            SPIN_BEATS[cpu::id()].fetch_add(1, Ordering::Relaxed);
            #[cfg(selftest)]
            note_spin_round(self.name);
            crate::arch::x86_64::smp::watchdog_poll();
            if start == 0 {
                start = clock::stamp().max(1);
            }
            let waited = clock::elapsed_us(start);
            watch.step_live(waited, || self.holder_mask());
            let w = self.writer.load(Ordering::Relaxed);
            let (wf, wl) = site_str(self.writer_site.load(Ordering::Relaxed));
            if waited > report_after && !reported {
                reported = true;
                said = watch.verdict;
                DEADLOCK_REPORTS.fetch_add(1, Ordering::Relaxed);
                note_verdict(watch.mask, watch.verdict);
                let t0 = clock::stamp();
                crate::serial_println!(
                    "[LOCK] possible deadlock: CPU {} waits {} ms for rwlock '{}' (writer {}; readers on CPU {}; writers waiting {}); {}",
                    cpu::id(),
                    waited / 1000,
                    self.name,
                    WriterText(w, wf, wl),
                    CpuList(self.readers.load(Ordering::Relaxed)),
                    self.writers_waiting.load(Ordering::Relaxed),
                    watch.text()
                );
                REPORT_PRINT_US[cpu::id() % MAX_CPUS].store(clock::elapsed_us(t0), Ordering::Relaxed);
            } else if reported && watch.verdict != said && matches!(watch.verdict, Verdict::Ran | Verdict::Stopped) && lines < HOLDER_NOW_MAX {
                said = watch.verdict;
                lines += 1;
                holder_now(
                    format_args!("rwlock '{}'", self.name),
                    waited,
                    format_args!("writer {}; readers on CPU {}", WriterText(w, wf, wl), CpuList(self.readers.load(Ordering::Relaxed))),
                    &watch,
                );
            }
            if must_panic(waited, panic_after, watch.verdict) {
                panic!(
                    "rwlock '{}': deadlock (CPU {} waited {} ms; {})",
                    self.name,
                    cpu::id(),
                    waited / 1000,
                    watch.text()
                );
            }
        }
        clock::tsc_wait_us(tsc0, cpu0)
    }

    fn try_read(&self) -> bool {
        let s = self.state.load(Ordering::Relaxed);
        s & RW_WRITER == 0
            && self.writers_waiting.load(Ordering::Relaxed) == 0
            && self.state.compare_exchange_weak(s, s + 1, Ordering::Acquire, Ordering::Relaxed).is_ok()
    }

    fn try_write(&self) -> bool {
        self.state.compare_exchange_weak(0, RW_WRITER, Ordering::Acquire, Ordering::Relaxed).is_ok()
    }

    fn enter(&self) {
        debug_assert!(!cpu::in_interrupt(), "RwSpinLock '{}' in an interrupt", self.name);
        self.register();
        cpu::preempt_disable();
        // Counts as a held spinlock: schedule() with it held = panic.
        HELD_COUNT[cpu::id()].fetch_add(1, Ordering::Relaxed);
        ACQUIRES.add(1);
    }

    fn leave(&self, t0: u64) {
        self.hold_tsc.fetch_add(crate::sched::bkl::rdtsc().wrapping_sub(t0) & ((1 << 48) - 1), Ordering::Relaxed);
        HELD_COUNT[cpu::id()].fetch_sub(1, Ordering::Relaxed);
        cpu::preempt_enable();
    }

    pub fn read(&self) -> RwSpinReadGuard<'_> {
        self.read_with(DEADLOCK_REPORT_US, DEADLOCK_PANIC_US)
    }

    fn read_with(&self, report_after: u64, panic_after: u64) -> RwSpinReadGuard<'_> {
        self.enter();
        if !self.try_read() {
            CONTENDED.add(1);
            let us = self.spin_wait(report_after, panic_after, || self.try_read());
            self.read_waited.fetch_add(1, Ordering::Relaxed);
            self.wait_us.fetch_add(us, Ordering::Relaxed);
        }
        self.readers.fetch_or(1 << cpu::id(), Ordering::Relaxed);
        self.reads.fetch_add(1, Ordering::Relaxed);
        RwSpinReadGuard { lock: self, t0: crate::sched::bkl::rdtsc() }
    }

    #[track_caller]
    pub fn write(&self) -> RwSpinWriteGuard<'_> {
        self.write_with(Location::caller(), DEADLOCK_REPORT_US, DEADLOCK_PANIC_US)
    }

    /// Tests: like `write`, but the deadlock report comes after `report_after` µs (no panic).
    #[allow(dead_code)]
    #[track_caller]
    pub fn write_reporting_after(&self, report_after: u64) -> RwSpinWriteGuard<'_> {
        self.write_with(Location::caller(), report_after, u64::MAX)
    }

    fn write_with(&self, caller: &'static Location<'static>, report_after: u64, panic_after: u64) -> RwSpinWriteGuard<'_> {
        self.enter();
        if !self.try_write() {
            CONTENDED.add(1);
            // Priority: new readers wait until we get in.
            self.writers_waiting.fetch_add(1, Ordering::Relaxed);
            let us = self.spin_wait(report_after, panic_after, || self.try_write());
            self.writers_waiting.fetch_sub(1, Ordering::Relaxed);
            self.write_waited.fetch_add(1, Ordering::Relaxed);
            self.wait_us.fetch_add(us, Ordering::Relaxed);
        }
        self.writer.store(cpu::id() as u32 + 1, Ordering::Relaxed);
        self.writer_site.store(caller as *const Location as usize, Ordering::Relaxed);
        self.writes.fetch_add(1, Ordering::Relaxed);
        RwSpinWriteGuard { lock: self, t0: crate::sched::bkl::rdtsc() }
    }

    /// Diagnostics / tests: (writer, readers).
    #[allow(dead_code)]
    pub fn state(&self) -> (bool, u32) {
        let s = self.state.load(Ordering::Relaxed);
        (s & RW_WRITER != 0, s & !RW_WRITER)
    }
}

impl Drop for RwSpinReadGuard<'_> {
    fn drop(&mut self) {
        self.lock.readers.fetch_and(!(1 << cpu::id()), Ordering::Relaxed);
        self.lock.state.fetch_sub(1, Ordering::Release);
        self.lock.leave(self.t0);
    }
}

impl Drop for RwSpinWriteGuard<'_> {
    fn drop(&mut self) {
        self.lock.writer.store(0, Ordering::Relaxed);
        self.lock.writer_site.store(0, Ordering::Relaxed);
        self.lock.state.fetch_and(!RW_WRITER, Ordering::Release);
        self.lock.leave(self.t0);
    }
}

impl Drop for RwSpinLock {
    fn drop(&mut self) {
        let me = self as *const RwSpinLock as usize;
        for slot in NAMED_RWSPIN.iter() {
            let _ = slot.compare_exchange(me, 0, Ordering::AcqRel, Ordering::Relaxed);
        }
    }
}
