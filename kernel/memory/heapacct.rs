// Kernel heap measurement – only in the `selftest` build (`--cfg selftest`); the normal
// image has none of this (`nm build/kernel.elf | grep -ci heapacct` = 0).
//
// It measures, it changes nothing: no lock, no allocation and no decision of the
// allocator depends on it.  The numbers are the input for the kernel heap limits.
//
// What is counted (all in `block_size` bytes – the size after class rounding, the
// same unit as the heap's `used`):
//
// * per task, `call_*` for the current syscall (zeroed on entry) and `life_*` since
//   the task started: `alloc` – bytes the task allocated itself (frees do not count,
//   exact); `run` – allocated minus freed by the task (signed: freeing a block someone
//   else allocated makes it negative); `rise` – the highest positive `run` (approximate:
//   too low when the task frees others' blocks, too high when others free the task's
//   blocks – a producer whose blocks a consumer frees).  The counters live in the task, so a
//   syscall that sleeps and wakes on another CPU is still counted whole.
// * per CPU, `irq_*` – the same for allocations inside hardware interrupt handlers
//   (never charged to the interrupted task).
// * `LIVE` – bytes handed to callers (all CPUs), `PEAK_LIVE` – its highest value,
//   `PEAK_USED` – the highest heap `used` (blocks in the CPU lists included).
// * a table per syscall number: calls, sum of `alloc`, highest `alloc`, highest `rise`.
// * calibration (clean windows, below): `held` – the most one call held at once – and `kept` –
//   what the call's own allocations still held when it returned (its `run` at the end, not
//   below 0: a cache or object that stays, not a buffer of the call).  From the task's own
//   counters, so other tasks cannot add to it.
// * the switch-out check: what a call held (its `run`) when its task left the CPU in the
//   middle of the call – blocked (it waits for something) or preempted (an interrupt took
//   the CPU).  Either way another task can start the same call meanwhile, so a call that
//   holds heap across a switch is not bounded by the number of CPUs.
//
// The one rule that keeps the numbers right: the counters are updated ONLY at the two
// entries of the allocator, `GlobalAlloc::alloc` and `GlobalAlloc::dealloc` – once per
// call, whatever path the allocator takes.  Refilling and draining the per-CPU block
// lists move blocks inside the allocator; they are not allocations for a caller.
// `PEAK_USED` is the exception – it follows `used`, next to the two `USED.store`.
//
// Order: `on_alloc` runs after the allocator returned a non-null pointer (nobody else
// has it yet, so nobody can free it first); `on_free` runs before the block goes back.
// A block is in `LIVE` only while a caller holds it – never twice – so `LIVE` is a
// logical state at these accounting points: while operations are in flight it is a
// little lower than `used − cached` (a block already taken but not yet counted, or
// already uncounted but not yet given back).
//
// Overflow: no counter wraps silently.  Additions saturate and every saturation adds
// one to an overflow counter, and the overflow counters saturate too (they stay at
// u64::MAX).  A result with any overflow is marked `reliable=no`.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

use crate::arch::x86_64::percpu::PerCpu;

// ------------------------------------------------------------
// Arithmetic and saturating counters – heapacct_math.rs (one source, also compiled for the
// build host by MEM HOST TEST)
// ------------------------------------------------------------

include!("heapacct_math.rs");

// ------------------------------------------------------------
// Counters of a task and of a CPU's interrupts
// ------------------------------------------------------------

/// Three counters in atomics: written only by the CPU the owner runs on (IF = 0, plain
/// load + store, no read-modify-write), read by reports at any time.
struct AccCell {
    alloc: AtomicU64,
    run: AtomicI64,
    rise: AtomicU64,
}

impl AccCell {
    const fn new() -> Self {
        AccCell { alloc: AtomicU64::new(0), run: AtomicI64::new(0), rise: AtomicU64::new(0) }
    }

    fn get(&self) -> Acc {
        Acc { alloc: self.alloc.load(Relaxed), run: self.run.load(Relaxed), rise: self.rise.load(Relaxed) }
    }

    fn set(&self, a: Acc) {
        self.alloc.store(a.alloc, Relaxed);
        self.run.store(a.run, Relaxed);
        self.rise.store(a.rise, Relaxed);
    }
}

/// The counters a task carries (a field of the scheduler's Task).
pub struct TaskCounters {
    call: AccCell,
    life: AccCell,
    overflow: AtomicU64,
    /// Inside syscall_dispatch – a test scope must not be opened then.
    in_call: AtomicBool,
    /// Inside a part of the kernel that allocates for itself, not for the call (the DeSoFS
    /// cache index growing – it has its own heap reservation): `Detach` sets it.
    detached: AtomicBool,
    /// The current syscall's number and its sub-row (0 = none): `sysctl:<action>`,
    /// `unlink:<file system>`.
    nr: AtomicU32,
    sub: AtomicU32,
    /// The current call: the most it held when its task left the CPU – blocked / preempted –
    /// and how many times it left.
    sw_block: AtomicU64,
    sw_preempt: AtomicU64,
    sw_n: AtomicU32,
}

impl TaskCounters {
    pub const fn new() -> Self {
        TaskCounters {
            call: AccCell::new(),
            life: AccCell::new(),
            overflow: AtomicU64::new(0),
            in_call: AtomicBool::new(false),
            detached: AtomicBool::new(false),
            nr: AtomicU32::new(0),
            sub: AtomicU32::new(0),
            sw_block: AtomicU64::new(0),
            sw_preempt: AtomicU64::new(0),
            sw_n: AtomicU32::new(0),
        }
    }

    fn add_overflow(&self, n: u64) {
        for _ in 0..n {
            sat_inc_local(&self.overflow);
        }
    }

    fn on_alloc(&self, size: u64) {
        let (mut c, mut l) = (self.call.get(), self.life.get());
        let n = c.on_alloc(size) + l.on_alloc(size);
        self.call.set(c);
        self.life.set(l);
        self.add_overflow(n);
    }

    fn on_free(&self, size: u64) {
        let (mut c, mut l) = (self.call.get(), self.life.get());
        let n = c.on_free(size) + l.on_free(size);
        self.call.set(c);
        self.life.set(l);
        self.add_overflow(n);
    }

    pub fn life(&self) -> Acc {
        self.life.get()
    }

    pub fn overflow(&self) -> u64 {
        self.overflow.load(Relaxed)
    }
}

struct IrqCounters {
    acc: AccCell,
    overflow: AtomicU64,
}

static IRQ: PerCpu<IrqCounters> = crate::per_cpu!(IrqCounters { acc: AccCell::new(), overflow: AtomicU64::new(0) });

// ------------------------------------------------------------
// Whole heap
// ------------------------------------------------------------

static LIVE: AtomicU64 = AtomicU64::new(0);
static PEAK_LIVE: AtomicU64 = AtomicU64::new(0);
static PEAK_USED: AtomicU64 = AtomicU64::new(0);
static LIVE_OVERFLOW: AtomicU64 = AtomicU64::new(0);
/// Overflow counters of tasks that ended (added at reap).
static DEAD_OVERFLOW: AtomicU64 = AtomicU64::new(0);
static TABLE_OVERFLOW: AtomicU64 = AtomicU64::new(0);

/// The allocator gave a caller a block of `size` (`block_size`) bytes.  From
/// `GlobalAlloc::alloc` only, after a non-null pointer, before returning it.
#[inline]
pub fn on_alloc(size: usize) {
    let size = size as u64;
    crate::arch::x86_64::interrupts::without_interrupts(|| {
        let now = live_on_alloc(&LIVE, &PEAK_LIVE, &LIVE_OVERFLOW, size, crate::memory::heap::HEAP_MAX_SIZE as u64);
        if detached_now() {
            detached_charge(size, true);
            return;
        }
        charge(size, true);
        cal_note(size, now);
        if let Some(now) = now {
            WINDOW_PEAK.fetch_max(now, Relaxed);
            if now > GATE_LINE {
                reserve_note(size, now);
            }
        }
    });
}

// ------------------------------------------------------------
// Who goes into the kernel reserve
// ------------------------------------------------------------
//
// Programs are stopped at the gate (HEAP_MAX − KERNEL_RESERVE); the kernel itself may go past
// it – bounded calls, kernel tasks, interrupts – that is what the reserve is for.  A gated call
// may go past it only within its ticket (what it holds in this call, `run`, at most its quota):
// more is a broken quota.  Every allocation that lands above the line is counted by who made
// it, and the deepest one is remembered (`[MEM] reserve entered:` in the report).

const GATE_LINE: u64 = (crate::memory::heap::HEAP_MAX_SIZE - crate::memory::heap::KERNEL_RESERVE) as u64;
/// MEM TEST: the highest LIVE since the last reset (`window_peak_reset`).
static WINDOW_PEAK: AtomicU64 = AtomicU64::new(0);

/// MEM TEST: starts a window; returns the peak of the previous one.
pub fn window_peak_reset() -> u64 {
    WINDOW_PEAK.swap(LIVE.load(Relaxed), Relaxed)
}
/// Bytes allocated above the line: by gated calls, other calls, kernel tasks, interrupts.
static RES_GATED: AtomicU64 = AtomicU64::new(0);
static RES_CALL: AtomicU64 = AtomicU64::new(0);
static RES_TASK: AtomicU64 = AtomicU64::new(0);
static RES_IRQ: AtomicU64 = AtomicU64::new(0);
/// Gated calls above the line holding more than their ticket, and the last one's number.
static RES_GATED_OVER: AtomicU64 = AtomicU64::new(0);
static RES_GATED_OVER_NR: AtomicU64 = AtomicU64::new(0);
/// The deepest allocation: LIVE after it, who (0 irq, 1 kernel task, 2 call), the call's number.
static RES_DEEP_LIVE: AtomicU64 = AtomicU64::new(0);
static RES_DEEP_WHO: AtomicU64 = AtomicU64::new(0);
static RES_DEEP_NR: AtomicU64 = AtomicU64::new(0);

/// IF = 0 (inside on_alloc).
fn reserve_note(size: u64, now: u64) {
    let (who, nr) = if crate::arch::x86_64::cpu::in_interrupt() {
        RES_IRQ.fetch_add(size, Relaxed);
        (0u64, 0u64)
    } else if let Some(t) = crate::sched::heapacct_current() {
        if t.in_call.load(Relaxed) {
            let nr = t.nr.load(Relaxed) as u64;
            let (class, quota) = crate::userspace::syscalls::heapacct_class(nr);
            if class == crate::userspace::abi_generated::HEAP_GATED {
                RES_GATED.fetch_add(size, Relaxed);
                if t.call.get().run.max(0) as u64 > quota {
                    RES_GATED_OVER.fetch_add(1, Relaxed);
                    RES_GATED_OVER_NR.store(nr, Relaxed);
                }
            } else {
                RES_CALL.fetch_add(size, Relaxed);
            }
            (2, nr)
        } else {
            RES_TASK.fetch_add(size, Relaxed);
            (1, 0)
        }
    } else {
        RES_TASK.fetch_add(size, Relaxed);
        (1, 0)
    };
    if RES_DEEP_LIVE.fetch_max(now, Relaxed) < now {
        RES_DEEP_WHO.store(who, Relaxed);
        RES_DEEP_NR.store(nr, Relaxed);
    }
}

/// A caller gives back a block of `size` bytes.  From `GlobalAlloc::dealloc` only,
/// before the block goes back to a list or the heap.
#[inline]
pub fn on_free(size: usize) {
    let size = size as u64;
    crate::arch::x86_64::interrupts::without_interrupts(|| {
        live_on_free(&LIVE, &LIVE_OVERFLOW, size);
        if detached_now() {
            detached_charge(size, false);
            return;
        }
        charge(size, false);
        cal_note(size, None);
    });
}

// ------------------------------------------------------------
// Detached: what the kernel allocates for itself inside a call
// ------------------------------------------------------------
//
// The DeSoFS cache index grows inside whatever call inserts a block (write, open, read…), but
// it belongs to the cache: it takes its own heap reservation (BlockCache::grow) and stays after
// the call.  Inside `Detach` the allocations and frees of the current task go to these counters,
// not to the task's `call_*` / `life_*` and not to the calibration window (neither its peak nor
// its noise) – so a call's `held` and `kept` are its own work.

static DET_ALLOC: AtomicU64 = AtomicU64::new(0);
static DET_SCOPES: AtomicU64 = AtomicU64::new(0);
static GROW_REFUSED: AtomicU64 = AtomicU64::new(0);

fn detached_now() -> bool {
    !crate::arch::x86_64::cpu::in_interrupt() && crate::sched::heapacct_current().is_some_and(|t| t.detached.load(Relaxed))
}

fn detached_charge(size: u64, alloc: bool) {
    // The calibration window's owner: its detached bytes are taken off the window's peak.
    let owner = CAL_OWNER.load(Relaxed);
    if owner != 0 && crate::sched::heapacct_current().map(me) == Some(owner) {
        if alloc {
            CAL_DET.fetch_add(size as i64, Relaxed);
        } else {
            CAL_DET.fetch_sub(size as i64, Relaxed);
        }
    }
    if alloc {
        if sat_add_shared(&DET_ALLOC, size) {
            sat_inc_shared(&TABLE_OVERFLOW);
        }
    }
}

/// While it lives, the current task's allocations are the kernel's own (see above).  Nested
/// guards keep the outer state.  The flag is in the task, so it follows the task across a
/// switch or onto another CPU; interrupt handlers never see it (they are counted per CPU before
/// this is looked at); two volumes growing at once are two tasks with their own flags.
pub struct Detach {
    was: bool,
}

impl Detach {
    pub fn new() -> Detach {
        crate::arch::x86_64::interrupts::without_interrupts(|| match crate::sched::heapacct_current() {
            Some(t) => {
                sat_inc_shared(&DET_SCOPES);
                Detach { was: t.detached.swap(true, Relaxed) }
            }
            None => Detach { was: false },
        })
    }
}

impl Drop for Detach {
    fn drop(&mut self) {
        crate::arch::x86_64::interrupts::without_interrupts(|| {
            if let Some(t) = crate::sched::heapacct_current() {
                t.detached.store(self.was, Relaxed);
            }
        });
    }
}

/// BlockCache::grow found no room in the heap gate (the index did not grow).
pub fn note_grow_refused() {
    sat_inc_shared(&GROW_REFUSED);
}

/// (grows, refused) – tests.
pub fn grow_counts() -> (u64, u64) {
    (DET_SCOPES.load(Relaxed), GROW_REFUSED.load(Relaxed))
}

/// The scheduler is switching task `t` out (schedule(), scheduler lock held, IF = 0):
/// `blocked` – it waits (block_current), otherwise it was preempted or yielded.  Inside a
/// syscall: what the call holds now (its `run`, not below 0) goes to its switch maxima.
/// Atomics only – no lock, no allocation.
pub fn on_switch_out(t: &TaskCounters, blocked: bool) {
    if !t.in_call.load(Relaxed) {
        return;
    }
    let held = t.call.get().run.max(0) as u64;
    if blocked {
        t.sw_block.fetch_max(held, Relaxed);
    } else {
        t.sw_preempt.fetch_max(held, Relaxed);
    }
    if held > SWITCH_MAX {
        // Only bounded calls (the rule of control C); a gated call may hold its ticket's worth.
        let row = call_row(t);
        if matches!(row_quota(row), Some((Class::Bounded, _))) {
            switch_log::note(row, held, blocked);
        }
    }
    let n = t.sw_n.load(Relaxed);
    t.sw_n.store(n.saturating_add(1), Relaxed);
}

/// The first SWITCH_LOG switches of a bounded call holding more than SWITCH_MAX: which row, how much,
/// waiting or preempted, which task, 6 kernel return addresses from its stack (the same scan as
/// the clock's gap probe).  Written in the scheduler (IF = 0): atomics only, no lock, no
/// allocation.  `[MEM] switch over:` lines (quota_check).  A place is read only once its
/// READY is set (Release after the fields, Acquire in the report): never half an entry.
mod switch_log {
    use core::sync::atomic::{AtomicU64, Ordering::{Acquire, Relaxed, Release}};

    pub const N: usize = 8;
    pub const STACK: usize = 6;
    /// Places taken (may pass N – the rest is not kept).
    pub static TAKEN: AtomicU64 = AtomicU64::new(0);
    /// [row, held, blocked, task] per place.
    pub static ENTRY: [[AtomicU64; 4]; N] = [const { [const { AtomicU64::new(0) }; 4] }; N];
    pub static STK: [[AtomicU64; STACK]; N] = [const { [const { AtomicU64::new(0) }; STACK] }; N];
    pub static READY: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];

    pub fn note(row: usize, held: u64, blocked: bool) {
        let i = TAKEN.fetch_add(1, Relaxed) as usize;
        if i >= N {
            return;
        }
        ENTRY[i][0].store(row as u64, Relaxed);
        ENTRY[i][1].store(held, Relaxed);
        ENTRY[i][2].store(blocked as u64, Relaxed);
        ENTRY[i][3].store(crate::sched::current_id(), Relaxed);
        super::scan_stack(&STK[i]);
        READY[i].store(1, Release);
    }

    pub fn ready(i: usize) -> bool {
        READY[i].load(Acquire) == 1
    }
}

/// The first allocation that takes a bounded call above SWITCH_MAX, once per row (at most N
/// rows): row, what the call held after it, its size, the task, 12 kernel addresses from the
/// stack (the allocator's own frames first).  Every run shows which allocation makes a bounded
/// call hold more than 1 KiB – not only when it happens to be switched out then.  Information,
/// not a failure: a bounded call may hold up to its quota while it runs.  In the allocator
/// (IF = 0): atomics only.  `[MEM] bounded over 1 KiB:` lines.
mod cross_log {
    use core::sync::atomic::{AtomicU64, Ordering::{Acquire, Relaxed, Release}};

    pub const N: usize = 16;
    pub const STACK: usize = 12;
    pub static TAKEN: AtomicU64 = AtomicU64::new(0);
    /// [row, held after, size, task] per place.
    pub static ENTRY: [[AtomicU64; 4]; N] = [const { [const { AtomicU64::new(0) }; 4] }; N];
    pub static STK: [[AtomicU64; STACK]; N] = [const { [const { AtomicU64::new(0) }; STACK] }; N];
    pub static READY: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];

    pub fn note(row: usize, held: u64, size: u64) {
        // One place per row: a row already there (or being written – its row is stored first)
        // is skipped; two CPUs on a new row at once may both keep it (harmless).
        let taken = (TAKEN.load(Relaxed) as usize).min(N);
        if (0..taken).any(|i| ENTRY[i][0].load(Relaxed) == row as u64 + 1) {
            return;
        }
        let i = TAKEN.fetch_add(1, Relaxed) as usize;
        if i >= N {
            return;
        }
        ENTRY[i][0].store(row as u64 + 1, Relaxed);
        ENTRY[i][1].store(held, Relaxed);
        ENTRY[i][2].store(size, Relaxed);
        ENTRY[i][3].store(crate::sched::current_id(), Relaxed);
        super::scan_stack(&STK[i]);
        READY[i].store(1, Release);
    }

    pub fn ready(i: usize) -> bool {
        READY[i].load(Acquire) == 1
    }
}

/// Kernel-code addresses on this task's stack, from RSP up to its top (at most 16 KiB), into
/// `out` (zeros after the last).  IF = 0, no allocation.
fn scan_stack(out: &[AtomicU64]) {
    let rsp: u64;
    unsafe { core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)) };
    let top = crate::arch::x86_64::gdt::rsp0();
    let size = if top >= crate::sched::stack::TASK_STACKS_BASE { crate::sched::stack::STACK_SIZE } else { 256 * 1024 };
    let mut found = 0;
    if rsp < top && top - rsp <= size {
        unsafe extern "C" {
            static __kernel_start: u8;
            static __text_end: u8;
        }
        let (lo, hi) = (core::ptr::addr_of!(__kernel_start) as u64, core::ptr::addr_of!(__text_end) as u64);
        let mut p = rsp & !7;
        let end = top.min(p + 16 * 1024);
        while p < end && found < out.len() {
            let v = unsafe { core::ptr::read_volatile(p as *const u64) };
            if v >= lo && v < hi {
                out[found].store(v, Relaxed);
                found += 1;
            }
            p += 8;
        }
    }
    for slot in &out[found..] {
        slot.store(0, Relaxed);
    }
}

/// To the interrupt counters of this CPU, or to the current task.  IF = 0.
fn charge(size: u64, alloc: bool) {
    let cpu = crate::arch::x86_64::cpu::id();
    if crate::arch::x86_64::cpu::in_interrupt() {
        let q = &IRQ[cpu];
        let mut a = q.acc.get();
        let n = if alloc { a.on_alloc(size) } else { a.on_free(size) };
        q.acc.set(a);
        for _ in 0..n {
            sat_inc_local(&q.overflow);
        }
    } else if let Some(t) = crate::sched::heapacct_current() {
        if alloc {
            let before = t.call.get().run;
            t.on_alloc(size);
            let after = t.call.get().run;
            if t.in_call.load(Relaxed) && before <= SWITCH_MAX as i64 && after > SWITCH_MAX as i64 {
                let row = call_row(t);
                if matches!(row_quota(row), Some((Class::Bounded, _))) {
                    cross_log::note(row, after as u64, size);
                }
            }
        } else {
            t.on_free(size)
        }
    }
}

/// The table row of the call `t` is in: its sub-row (`sysctl:<action>`, `unlink:<fs>`) or its
/// syscall number (the last row for others).
fn call_row(t: &TaskCounters) -> usize {
    let sub = t.sub.load(Relaxed) as usize;
    if sub != 0 { sub } else { (t.nr.load(Relaxed) as usize).min(ROWS - 1) }
}

// ------------------------------------------------------------
// Calibration: how much heap one syscall holds at once
// ------------------------------------------------------------
//
// Neither `alloc` (too high for "allocate, copy, free" loops) nor `rise` (too low when a call
// first frees others' blocks) says how much heap a call holds at once.  This does, without an
// owner per block: one call at a time "owns the window" – LIVE at its entry, the highest LIVE
// while it allocates – and every allocation or free by anyone else (other tasks, interrupts)
// during the window is noise.  A window with at most CAL_NOISE_MAX of noise is a clean sample:
// its peak minus its entry is what the call held.  Every run collects samples (self-tests,
// soak); the fw_cfg phase `memcal` (tests/memcal.sh, /bin/memcal) runs the heavy cases on a
// quiet system.  A window held longer than CAL_STEAL_MS (a call asleep for a long time) is
// taken over by the next call and its own sample dropped.

static CAL_OWNER: AtomicUsize = AtomicUsize::new(0);
static CAL_SINCE: AtomicU64 = AtomicU64::new(0);
static CAL_ENTRY: AtomicU64 = AtomicU64::new(0);
static CAL_PEAK: AtomicU64 = AtomicU64::new(0);
static CAL_NOISE: AtomicU64 = AtomicU64::new(0);
/// Bytes the window's owner allocated (minus freed) inside `Detach` during the window: in LIVE,
/// but not the call's – taken off its peak.
static CAL_DET: AtomicI64 = AtomicI64::new(0);
const CAL_STEAL_MS: u64 = 2000;
const CAL_NOISE_MAX: u64 = 16 * 1024;

fn me(t: &TaskCounters) -> usize {
    t as *const TaskCounters as usize
}

/// After every allocation (`now` = LIVE after it) and free (None).  IF = 0.
fn cal_note(size: u64, now: Option<u64>) {
    let owner = CAL_OWNER.load(Relaxed);
    if owner == 0 {
        return;
    }
    let mine = !crate::arch::x86_64::cpu::in_interrupt() && crate::sched::heapacct_current().map(me) == Some(owner);
    if mine {
        if let Some(n) = now {
            // Minus what the owner holds for the kernel itself (Detach) – LIVE includes it.
            // (Signed: a detached free of an older block – the old index – lowered LIVE too.)
            let det = CAL_DET.load(Relaxed);
            let own = if det >= 0 { n.saturating_sub(det as u64) } else { n.saturating_add(det.unsigned_abs()) };
            CAL_PEAK.fetch_max(own, Relaxed);
        }
    } else {
        sat_add_shared(&CAL_NOISE, size);
    }
}

/// Calls that do not take the window: they never return (exit) or mostly wait – holding it they
/// would only keep others from being measured.
fn cal_skips(nr: u64) -> bool {
    use crate::userspace::syscalls::*;
    matches!(nr, SYS_EXIT | SYS_WAIT | SYS_SLEEP | SYS_YIELD | SYS_READKEY | SYS_WAIT_MANY | SYS_IRQ_READ)
}

/// call_begin: take the window if it is free or held too long.  IF = 0.
fn cal_try_own(t: &TaskCounters, nr: u64) {
    if cal_skips(nr) {
        return;
    }
    let now_ms = crate::time::uptime_ms();
    let cur = CAL_OWNER.load(Relaxed);
    if cur != 0 && now_ms.saturating_sub(CAL_SINCE.load(Relaxed)) <= CAL_STEAL_MS {
        return;
    }
    if CAL_OWNER.compare_exchange(cur, me(t), Relaxed, Relaxed).is_ok() {
        CAL_SINCE.store(now_ms, Relaxed);
        CAL_NOISE.store(0, Relaxed);
        let l = LIVE.load(Relaxed);
        CAL_ENTRY.store(l, Relaxed);
        CAL_PEAK.store(l, Relaxed);
        CAL_DET.store(0, Relaxed);
    }
}

/// One clean-window sample: held at once, noise, kept at the end (the call's `run`).
#[derive(Clone, Copy)]
struct CalSample {
    held: u64,
    noise: u64,
    kept: u64,
}

/// call_end: the sample if this call still owns the window.  IF = 0.
fn cal_release(t: &TaskCounters) -> Option<CalSample> {
    if CAL_OWNER.load(Relaxed) != me(t) {
        return None;
    }
    // `kept` from the task's own `run`, not from LIVE: another CPU may have counted an
    // allocation in LIVE and not yet as noise when this window closes.
    let sample = CalSample {
        held: CAL_PEAK.load(Relaxed).saturating_sub(CAL_ENTRY.load(Relaxed)),
        noise: CAL_NOISE.load(Relaxed),
        kept: t.call.get().run.max(0) as u64,
    };
    CAL_OWNER.compare_exchange(me(t), 0, Relaxed, Relaxed).ok().map(|_| sample)
}

/// The switch-out numbers of one call (call_end).
#[derive(Clone, Copy, Default)]
struct SwSample {
    block: u64,
    preempt: u64,
    n: u32,
}

/// Next to `USED.store` in the heap (under the heap lock): the highest `used`.
#[inline]
pub fn on_used(used: usize) {
    PEAK_USED.fetch_max(used as u64, Relaxed);
}

pub fn live() -> u64 {
    LIVE.load(Relaxed)
}

pub fn peak_live() -> u64 {
    PEAK_LIVE.load(Relaxed)
}

pub fn irq_acc(cpu: usize) -> Acc {
    IRQ[cpu].acc.get()
}

// ------------------------------------------------------------
// Measuring scope – one mechanism for syscall_dispatch and the tests
// ------------------------------------------------------------

/// What a scope measured.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Scope {
    pub alloc: u64,
    pub run: i64,
    pub rise: u64,
}

/// Opens a scope for the current task: zeroes its `call_*`.  syscall_dispatch on
/// entry, and the tests in kernel tasks (which never enter syscall_dispatch).
pub fn scope_begin() {
    crate::arch::x86_64::interrupts::without_interrupts(|| {
        if let Some(t) = crate::sched::heapacct_current() {
            debug_assert!(!t.in_call.load(Relaxed), "heapacct: a scope opened inside a syscall");
            t.call.set(Acc::default());
        }
    });
}

/// Reads the current task's scope (writes nothing).
pub fn scope_read() -> Scope {
    crate::arch::x86_64::interrupts::without_interrupts(|| match crate::sched::heapacct_current() {
        Some(t) => {
            let a = t.call.get();
            Scope { alloc: a.alloc, run: a.run, rise: a.rise }
        }
        None => Scope::default(),
    })
}

/// The current task's `life_*` and its overflow counter.
pub fn life_read() -> (Acc, u64) {
    crate::arch::x86_64::interrupts::without_interrupts(|| match crate::sched::heapacct_current() {
        Some(t) => (t.life.get(), t.overflow.load(Relaxed)),
        None => (Acc::default(), 0),
    })
}

// ------------------------------------------------------------
// Per-syscall table
// ------------------------------------------------------------

/// Syscall numbers 0..ROWS-1, the last row is "other".
const ROWS: usize = crate::userspace::prof::SYSCALLS + 1;
/// Sub-rows after them: `sysctl:<action>` for actions 1..=SYSCTL_LAST, then `unlink:<file system>`.
const SYSCTL_ACTIONS: [&str; crate::shell::SYSCTL_LAST as usize] = [
    "reboot",
    "halt",
    "sync",
    "stress",
    "desofs_info",
    "desofs_format",
    "desofs_mount",
    "desofs_unmount",
    "desofs_check",
    "desofs_repair",
    "snapshot_create",
    "snapshot_list",
    "snapshot_mount",
    "snapshot_delete",
    "snapshot_restore",
    "ramdisk",
    "boot_ok",
    "boot_update_begin",
    "boot_update_end",
    "install_check",
    "install_begin",
    "install_end",
    "install_repair_check",
];
const UNLINK_FS: [&str; 4] = ["desofs", "ramfs", "fat32", "other"];
const SUB_SYSCTL: usize = ROWS;
const SUB_UNLINK: usize = SUB_SYSCTL + SYSCTL_ACTIONS.len();
const ALL_ROWS: usize = SUB_UNLINK + UNLINK_FS.len();

struct Row {
    calls: AtomicU64,
    sum_alloc: AtomicU64,
    alloc_max: AtomicU64,
    rise_max: AtomicU64,
    /// Control C: the largest per-call need (`call_need` – both estimates of the same call).
    need_max: AtomicU64,
    /// Calibration: the most held in a clean window, clean windows, noisy windows.
    cal_max: AtomicU64,
    cal_n: AtomicU64,
    cal_noisy: AtomicU64,
    /// The most still there at the end of a clean window.
    kept_max: AtomicU64,
    /// Switch-out: calls that left the CPU in the middle, the most held then (blocked /
    /// preempted).
    sw_calls: AtomicU64,
    sw_block_max: AtomicU64,
    sw_preempt_max: AtomicU64,
}

static TABLE: [Row; ALL_ROWS] = [const {
    Row {
        calls: AtomicU64::new(0),
        sum_alloc: AtomicU64::new(0),
        alloc_max: AtomicU64::new(0),
        rise_max: AtomicU64::new(0),
        need_max: AtomicU64::new(0),
        cal_max: AtomicU64::new(0),
        cal_n: AtomicU64::new(0),
        cal_noisy: AtomicU64::new(0),
        kept_max: AtomicU64::new(0),
        sw_calls: AtomicU64::new(0),
        sw_block_max: AtomicU64::new(0),
        sw_preempt_max: AtomicU64::new(0),
    }
}; ALL_ROWS];

fn table_record(i: usize, s: &Scope, cal: Option<CalSample>, sw: SwSample) -> u64 {
    let row = &TABLE[i.min(ALL_ROWS - 1)];
    let c = sat_add_shared(&row.calls, 1);
    let a = sat_add_shared(&row.sum_alloc, s.alloc);
    if c || a {
        sat_inc_shared(&TABLE_OVERFLOW);
    }
    row.alloc_max.fetch_max(s.alloc, Relaxed);
    row.rise_max.fetch_max(s.rise, Relaxed);
    let clean_held = match &cal {
        Some(c) if c.noise <= CAL_NOISE_MAX => Some(c.held),
        _ => None,
    };
    // The tested rule itself (heapacct_math.rs, MEM HOST TEST 1/6): the largest per-call need.
    let _ = row.need_max.fetch_update(Relaxed, Relaxed, |n| Some(need_after(n, clean_held, s.rise)));
    let need = call_need(clean_held, s.rise);
    if sw.n > 0 {
        if sat_add_shared(&row.sw_calls, 1) {
            sat_inc_shared(&TABLE_OVERFLOW);
        }
        row.sw_block_max.fetch_max(sw.block, Relaxed);
        row.sw_preempt_max.fetch_max(sw.preempt, Relaxed);
    }
    match cal {
        Some(c) if c.noise <= CAL_NOISE_MAX => {
            row.cal_max.fetch_max(c.held, Relaxed);
            row.kept_max.fetch_max(c.kept, Relaxed);
            if sat_add_shared(&row.cal_n, 1) {
                sat_inc_shared(&TABLE_OVERFLOW);
            }
        }
        Some(_) => {
            if sat_add_shared(&row.cal_noisy, 1) {
                sat_inc_shared(&TABLE_OVERFLOW);
            }
        }
        None => {}
    }
    need
}

/// The current task's allocations in its current call so far (bytes; 0 outside a task) –
/// MEM TEST (W1: nothing allocated after a wait_many woke up).
/// Who allocates now (heap watch): an interrupt, a syscall's row (its sub-row when it has
/// one), or a kernel task outside a syscall.  Atomics only – the allocator calls it.
pub const WHO_IRQ: u32 = u32::MAX;
pub const WHO_KERNEL: u32 = u32::MAX - 1;

pub fn who_now() -> u32 {
    if crate::arch::x86_64::cpu::in_interrupt() {
        return WHO_IRQ;
    }
    crate::arch::x86_64::interrupts::without_interrupts(|| match crate::sched::heapacct_current() {
        Some(t) if t.in_call.load(Relaxed) => {
            let sub = t.sub.load(Relaxed);
            if sub != 0 { sub } else { t.nr.load(Relaxed) }
        }
        _ => WHO_KERNEL,
    })
}

/// The name of `who_now`'s value.
pub fn who_name(w: u32) -> alloc::borrow::Cow<'static, str> {
    match w {
        WHO_IRQ => alloc::borrow::Cow::Borrowed("irq"),
        WHO_KERNEL => alloc::borrow::Cow::Borrowed("kernel-task"),
        i if (i as usize) < ALL_ROWS => match name(i as usize) {
            alloc::borrow::Cow::Borrowed(n) if (i as usize) < SUB_SYSCTL => alloc::borrow::Cow::Owned(alloc::format!("SYS_{}", n)),
            other => other,
        },
        _ => alloc::borrow::Cow::Borrowed("?"),
    }
}

pub fn call_alloc_now() -> u64 {
    crate::arch::x86_64::interrupts::without_interrupts(|| crate::sched::heapacct_current().map(|t| t.call.get().alloc).unwrap_or(0))
}

/// syscall_dispatch, on entry; `a1` – the second argument (sysctl's action).
pub fn call_begin(nr: usize, a1: u64) {
    crate::arch::x86_64::interrupts::without_interrupts(|| {
        if let Some(t) = crate::sched::heapacct_current() {
            t.call.set(Acc::default());
            t.in_call.store(true, Relaxed);
            t.nr.store(nr as u32, Relaxed);
            let sub = if nr as u64 == crate::userspace::syscalls::SYS_SYSCTL && (1..=SYSCTL_ACTIONS.len() as u64).contains(&a1) {
                SUB_SYSCTL + a1 as usize - 1
            } else {
                0
            };
            t.sub.store(sub as u32, Relaxed);
            t.sw_block.store(0, Relaxed);
            t.sw_preempt.store(0, Relaxed);
            t.sw_n.store(0, Relaxed);
            cal_try_own(t, nr as u64);
        }
    });
}

/// fs::remove: which file system an `unlink` / `unlinkat` lands on (its sub-row).
pub fn note_fs(kind: &str) {
    crate::arch::x86_64::interrupts::without_interrupts(|| {
        if let Some(t) = crate::sched::heapacct_current() {
            let nr = t.nr.load(Relaxed) as u64;
            if t.in_call.load(Relaxed) && (nr == crate::userspace::syscalls::SYS_UNLINK || nr == crate::userspace::syscalls::SYS_UNLINKAT) {
                let k = UNLINK_FS.iter().position(|&f| f == kind).unwrap_or(UNLINK_FS.len() - 1);
                t.sub.store((SUB_UNLINK + k) as u32, Relaxed);
            }
        }
    });
}

/// syscall_dispatch, after the call: the scope (and a calibration sample) goes to the
/// table row of `nr` and to its sub-row.
/// Ends the call's scope; returns the main row's need of this call (control C's rule).
pub fn call_end(nr: usize) -> u64 {
    let s = scope_read();
    let (sub, cal, sw) = crate::arch::x86_64::interrupts::without_interrupts(|| match crate::sched::heapacct_current() {
        Some(t) => {
            t.in_call.store(false, Relaxed);
            let sw = SwSample { block: t.sw_block.load(Relaxed), preempt: t.sw_preempt.load(Relaxed), n: t.sw_n.load(Relaxed) };
            (t.sub.load(Relaxed) as usize, cal_release(t), sw)
        }
        None => (0, None, SwSample::default()),
    });
    let need = table_record(nr.min(ROWS - 1), &s, cal, sw);
    if sub != 0 {
        table_record(sub, &s, cal, sw);
    }
    need
}

/// A gated or bounded call whose own need was above its quota (control C would fail the run).
pub fn over_quota(nr: usize, need: u64) -> bool {
    matches!(row_quota(nr.min(ROWS - 1)), Some((Class::Gated | Class::Bounded, q)) if need > q)
}

/// The first calls above their quota, described by the syscall layer (process, handle, file):
/// control C names the row, these lines name the call.
const OVER_CALLS: usize = 8;
const OVER_LEN: usize = 200;
/// Irq: noted from calls with and without the BKL.
static OVER: crate::sched::spin::IrqSpinLock<([[u8; OVER_LEN]; OVER_CALLS], [u8; OVER_CALLS], usize)> =
    crate::sched::spin::IrqSpinLock::new("heapacct over", crate::sched::spin::level::HEAPACCT, ([[0; OVER_LEN]; OVER_CALLS], [0; OVER_CALLS], 0));

pub fn over_room() -> bool {
    OVER.lock().2 < OVER_CALLS
}

pub fn note_over(nr: usize, need: u64, what: &str) {
    let text = alloc::format!("SYS_{} need_b={} {}", name(nr.min(ROWS - 1)), need, what);
    let mut o = OVER.lock();
    let k = o.2;
    if k >= OVER_CALLS {
        return;
    }
    let b = text.as_bytes();
    let mut n = b.len().min(OVER_LEN);
    while n > 0 && !text.is_char_boundary(n) {
        n -= 1;
    }
    o.0[k][..n].copy_from_slice(&b[..n]);
    o.1[k] = n as u8;
    o.2 = k + 1;
}

/// One table row: (calls, sum of alloc, highest alloc, highest rise).
pub fn row(nr: usize) -> (u64, u64, u64, u64) {
    let r = &TABLE[nr.min(ROWS - 1)];
    (r.calls.load(Relaxed), r.sum_alloc.load(Relaxed), r.alloc_max.load(Relaxed), r.rise_max.load(Relaxed))
}

/// Calibration of a row (main or sub): (most held in a clean window, clean, noisy).
fn row_cal(i: usize) -> (u64, u64, u64) {
    let r = &TABLE[i.min(ALL_ROWS - 1)];
    (r.cal_max.load(Relaxed), r.cal_n.load(Relaxed), r.cal_noisy.load(Relaxed))
}

// ------------------------------------------------------------
// Tasks that ended
// ------------------------------------------------------------

/// The kernel tasks with the highest `life_rise` among those that ended.
const TOP: usize = 5;

#[derive(Clone, Copy)]
struct TopEntry {
    name: [u8; 24],
    len: u8,
    rise: u64,
    alloc: u64,
}

const EMPTY: TopEntry = TopEntry { name: [0; 24], len: 0, rise: 0, alloc: 0 };

static DEAD_TOP: crate::sched::spin::SpinLock<[TopEntry; TOP]> =
    crate::sched::spin::SpinLock::new("heapacct", crate::sched::spin::level::HEAPACCT, [EMPTY; TOP]);

fn top_insert(top: &mut [TopEntry; TOP], name: &str, a: Acc) {
    let Some(min) = (0..TOP).min_by_key(|&i| top[i].rise) else { return };
    if a.rise <= top[min].rise && top[min].len != 0 {
        return;
    }
    let mut e = EMPTY;
    let n = name.len().min(e.name.len());
    e.name[..n].copy_from_slice(&name.as_bytes()[..n]);
    e.len = n as u8;
    e.rise = a.rise;
    e.alloc = a.alloc;
    top[min] = e;
}

/// reap, for every task it frees (interrupts on, no other lock held).
pub fn task_dead(name: &str, kernel: bool, t: &TaskCounters) {
    sat_add_shared(&DEAD_OVERFLOW, t.overflow());
    // A task killed inside a call that held the calibration window: the window is free again.
    let _ = CAL_OWNER.compare_exchange(me(t), 0, Relaxed, Relaxed);
    if kernel {
        top_insert(&mut DEAD_TOP.lock(), name, t.life());
    }
}

// ------------------------------------------------------------
// Report
// ------------------------------------------------------------

/// (task, irq, live, table) overflow counts, each saturating.
pub fn overflows() -> (u64, u64, u64, u64) {
    let mut task = DEAD_OVERFLOW.load(Relaxed);
    for (_, _, _, o) in crate::sched::heapacct_tasks() {
        task = task.saturating_add(o);
    }
    let irq = IRQ.iter().fold(0u64, |s, q| s.saturating_add(q.overflow.load(Relaxed)));
    (task, irq, LIVE_OVERFLOW.load(Relaxed), TABLE_OVERFLOW.load(Relaxed))
}

fn kib(b: u64) -> u64 {
    b / 1024
}

// ------------------------------------------------------------
// Quota check (control C of the plan): measured against the classes and quotas
// ------------------------------------------------------------

/// Kernel tasks that are part of the system (not of a test): each may hold at most
/// TASK_RISE_MAX over its life.
const SYSTEM_TASKS: [&str; 5] = ["input-repeat", "screen-switch", "iommu-events", "usb-disks", "statusbar"];
const TASK_RISE_MAX: u64 = 256 * 1024;
/// Interrupts: at most this much held per CPU.
const IRQ_RISE_MAX: u64 = 64 * 1024;
/// A bounded call off the CPU: at most this much held.
const SWITCH_MAX: u64 = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Gated,
    Bounded,
    None,
}

/// The class and quota (bytes) of a table row as the kernel applies them; None – not checked
/// (a split call's main row – its branches have their own rows; `sysctl:ramdisk` – its quota
/// depends on the size; the row for numbers past the table).
fn row_quota(i: usize) -> Option<(Class, u64)> {
    use crate::userspace::abi_generated::{HEAP_BOUNDED, HEAP_CLASS, HEAP_GATED, HEAP_NONE};
    use crate::userspace::heapgate::{self as g, Need};
    if i < ROWS - 1 {
        let q = g::quota_kib(i as u64) as u64 * 1024;
        return match HEAP_CLASS.get(i).copied() {
            Some(HEAP_GATED) => Some((Class::Gated, q)),
            Some(HEAP_BOUNDED) => Some((Class::Bounded, q)),
            Some(HEAP_NONE) => Some((Class::None, 0)),
            _ => None,
        };
    }
    let bounded = Some((Class::Bounded, g::SPLIT_BOUNDED_KIB as u64 * 1024));
    if (SUB_SYSCTL..SUB_UNLINK).contains(&i) {
        let k = i - SUB_SYSCTL;
        if SYSCTL_ACTIONS[k] == "ramdisk" {
            return None;
        }
        return match g::sysctl_need(k as u64 + 1, 0) {
            Need::Gated(b) => Some((Class::Gated, b as u64)),
            Need::Free => bounded,
        };
    }
    if (SUB_UNLINK..ALL_ROWS).contains(&i) {
        return match g::unlink_kib(UNLINK_FS[i - SUB_UNLINK]) {
            Some(k) => Some((Class::Gated, k as u64 * 1024)),
            None => bounded,
        };
    }
    None
}

/// The result of the check: every violation as a line, and the counts.
pub struct QuotaCheck {
    pub lines: Vec<String>,
    /// gated / bounded rows whose need is above their quota: the largest per-call need
    /// (`call_need`), each from the two estimates of the same call – the clean-window peak (too
    /// high when a kernel task or a woken receiver allocated in the window) and the rise (too
    /// high when another task freed the call's blocks, e.g. a pipe write's buffers taken by the
    /// reader); without a clean window the rise alone.  A measurement of the calls that ran,
    /// not a proof: both estimates can also be low (a window in which another task freed, a
    /// call that freed other tasks' blocks before it allocated).  What protects the heap is the
    /// reservation before the call and the reserve; this check finds quotas set too low.
    pub quota_over: u32,
    /// Rows whose largest window or largest rise was above the quota while every call's own
    /// need was within it (a note).
    pub rise_note: u32,
    /// `none` rows that allocated.
    pub none_alloc: u32,
    /// bounded rows that held more than 1 KiB off the CPU.
    pub switch_over: u32,
    /// The bounded sum from the measurement: CPUs × the most a bounded call held + processes ×
    /// the most one held off the CPU (KiB, rounded up).
    pub bounded_sum_kib: u64,
    /// System kernel tasks / CPUs' interrupts over their limit.
    pub task_over: u32,
    pub irq_over: u32,
    /// Gated calls that went into the kernel reserve holding more than their ticket.
    pub reserve_over: u64,
}

impl QuotaCheck {
    pub fn ok(&self) -> bool {
        self.quota_over == 0
            && self.none_alloc == 0
            && self.switch_over == 0
            && self.bounded_sum_kib <= crate::userspace::abi_generated::HEAP_SUM.4 as u64
            && self.task_over == 0
            && self.irq_over == 0
            && self.reserve_over == 0
    }
}

/// Control C: the measurement of this run against the classes and quotas.
pub fn quota_check() -> QuotaCheck {
    let mut c = QuotaCheck { lines: Vec::new(), quota_over: 0, rise_note: 0, none_alloc: 0, switch_over: 0, bounded_sum_kib: 0, task_over: 0, irq_over: 0, reserve_over: 0 };
    let (mut b_held, mut b_switch) = (0u64, 0u64);
    for i in 0..ALL_ROWS {
        let r = &TABLE[i];
        if r.calls.load(Relaxed) == 0 {
            continue;
        }
        let Some((class, quota)) = row_quota(i) else { continue };
        let (held, clean) = (row_cal(i).0, row_cal(i).1);
        let (amax, rmax, need) = (r.alloc_max.load(Relaxed), r.rise_max.load(Relaxed), r.need_max.load(Relaxed));
        let sw = r.sw_block_max.load(Relaxed).max(r.sw_preempt_max.load(Relaxed));
        match class {
            Class::Gated | Class::Bounded => {
                if need > quota {
                    c.quota_over += 1;
                    c.lines.push(alloc::format!("[MEM] over quota: SYS_{} need_max_b={} held_max_b={} clean={} rise_max_b={} quota_b={}", name(i), need, held, clean, rmax, quota));
                } else if held.max(rmax) > quota {
                    c.rise_note += 1;
                    c.lines.push(alloc::format!("[MEM] one bound over quota (not a failure, every call's own need within it): SYS_{} need_max_b={} held_max_b={} clean={} rise_max_b={} quota_b={}", name(i), need, held, clean, rmax, quota));
                }
                if class == Class::Bounded {
                    b_held = b_held.max(need);
                    b_switch = b_switch.max(sw);
                    if sw > SWITCH_MAX {
                        c.switch_over += 1;
                        c.lines.push(alloc::format!("[MEM] bounded held off the CPU: SYS_{} switch_held_max_b={} limit_b={}", name(i), sw, SWITCH_MAX));
                    }
                }
            }
            Class::None => {
                if amax > 0 {
                    c.none_alloc += 1;
                    c.lines.push(alloc::format!("[MEM] none allocated: SYS_{} alloc_max_b={} calls={}", name(i), amax, r.calls.load(Relaxed)));
                }
            }
        }
    }
    let task_name = |id: u64| match crate::sched::task_info(id) {
        Some(t) => alloc::format!("{} {}", id, t.name),
        None => alloc::format!("{} (gone)", id),
    };
    let stack_of = |stk: &[AtomicU64]| {
        let mut out = String::new();
        for a in stk.iter().map(|a| a.load(Relaxed)).filter(|&a| a != 0) {
            out.push_str(&alloc::format!(" {:#x}", a));
        }
        out
    };
    let taken = (cross_log::TAKEN.load(Relaxed) as usize).min(cross_log::N);
    let mut not_ready = 0;
    for i in 0..taken {
        if !cross_log::ready(i) {
            not_ready += 1;
            continue;
        }
        let e: [u64; 4] = core::array::from_fn(|k| cross_log::ENTRY[i][k].load(Relaxed));
        c.lines.push(alloc::format!(
            "[MEM] bounded over 1 KiB: SYS_{} held_b={} alloc_b={} task={} stack:{}",
            name(e[0] as usize - 1),
            e[1],
            e[2],
            task_name(e[3]),
            stack_of(&cross_log::STK[i])
        ));
    }
    let taken = (switch_log::TAKEN.load(Relaxed) as usize).min(switch_log::N);
    for i in 0..taken {
        if !switch_log::ready(i) {
            not_ready += 1;
            continue;
        }
        let e: [u64; 4] = core::array::from_fn(|k| switch_log::ENTRY[i][k].load(Relaxed));
        let task = match crate::sched::task_info(e[3]) {
            Some(t) => alloc::format!("{} {}", e[3], t.name),
            None => alloc::format!("{} (gone)", e[3]),
        };
        let mut stack = String::new();
        for k in 0..switch_log::STACK {
            let a = switch_log::STK[i][k].load(Relaxed);
            if a != 0 {
                stack.push_str(&alloc::format!(" {:#x}", a));
            }
        }
        c.lines.push(alloc::format!(
            "[MEM] switch over: SYS_{} held_b={} {} task={} stack:{}",
            name(e[0] as usize),
            e[1],
            if e[2] != 0 { "blocked" } else { "preempted" },
            task,
            stack
        ));
    }
    if not_ready > 0 {
        c.lines.push(alloc::format!("[MEM] switch / bounded log: {} entries not complete yet (skipped)", not_ready));
    }
    let (cpus, procs, ..) = crate::userspace::abi_generated::HEAP_SUM;
    c.bounded_sum_kib = (cpus as u64 * b_held + procs as u64 * b_switch).div_ceil(1024);
    if c.bounded_sum_kib > crate::userspace::abi_generated::HEAP_SUM.4 as u64 {
        c.lines.push(alloc::format!("[MEM] bounded sum: {} KiB measured ({} CPUs x {} B + {} processes x {} B) - over {} KiB", c.bounded_sum_kib, cpus, b_held, procs, b_switch, crate::userspace::abi_generated::HEAP_SUM.4));
    }
    let mut tasks: Vec<(String, u64)> = crate::sched::heapacct_tasks().into_iter().filter(|t| t.1).map(|t| (t.0, t.2.rise)).collect();
    for e in DEAD_TOP.lock().iter().filter(|e| e.len != 0) {
        tasks.push((String::from(core::str::from_utf8(&e.name[..e.len as usize]).unwrap_or("?")), e.rise));
    }
    for (n, rise) in tasks {
        if SYSTEM_TASKS.contains(&n.as_str()) && rise > TASK_RISE_MAX {
            c.task_over += 1;
            c.lines.push(alloc::format!("[MEM] kernel task over its limit: {} life_rise_b={} limit_b={}", n, rise, TASK_RISE_MAX));
        }
    }
    let online = crate::arch::x86_64::smp::online_count().clamp(1, crate::arch::x86_64::cpu::MAX_CPUS);
    for cpu in 0..online {
        let a = irq_acc(cpu);
        if a.rise > IRQ_RISE_MAX {
            c.irq_over += 1;
            c.lines.push(alloc::format!("[MEM] interrupts over their limit: cpu{} rise_b={} limit_b={}", cpu, a.rise, IRQ_RISE_MAX));
        }
    }
    c.reserve_over = RES_GATED_OVER.load(Relaxed);
    if c.reserve_over > 0 {
        c.lines.push(alloc::format!("[MEM] a gated call went into the kernel reserve over its ticket: {} times, the last SYS_{}", c.reserve_over, name(RES_GATED_OVER_NR.load(Relaxed) as usize)));
    }
    c
}

/// The `[MEM]` lines and the `[RESULT-MEM]` line – at the end of the self-tests and of
/// the soak.
pub fn report() {
    use crate::serial_println;
    let heap_max = crate::memory::heap::HEAP_MAX_SIZE as u64;
    let reserve = crate::memory::heap::KERNEL_RESERVE as u64;

    // Per syscall.
    let (mut best_nr, mut best) = (usize::MAX, 0u64);
    for nr in 0..ROWS {
        let (calls, sum, amax, rmax) = row(nr);
        if calls == 0 {
            continue;
        }
        let class = if nr < ROWS - 1 { crate::userspace::syscalls::heapacct_class(nr as u64).0 } else { 0 };
        if amax > best || best_nr == usize::MAX {
            (best_nr, best) = (nr, amax);
        }
        serial_println!(
            "[MEM] SYS_{} calls={} alloc_max_kib={} rise_max_kib={} alloc_avg_b={} gated={}",
            name(nr),
            calls,
            kib(amax),
            kib(rmax),
            sum / calls.max(1),
            match class {
                crate::userspace::abi_generated::HEAP_GATED => "yes",
                crate::userspace::abi_generated::HEAP_BOUNDED => "bounded",
                crate::userspace::abi_generated::HEAP_SPLIT => "split",
                _ => "no",
            }
        );
    }

    // Sub-rows (sysctl actions, unlink by file system) – the same numbers per branch.
    for i in SUB_SYSCTL..ALL_ROWS {
        let r = &TABLE[i];
        let calls = r.calls.load(Relaxed);
        if calls == 0 {
            continue;
        }
        serial_println!(
            "[MEM] SYS_{} calls={} alloc_max_kib={} rise_max_kib={} alloc_avg_b={} gated=sub",
            name(i),
            calls,
            kib(r.alloc_max.load(Relaxed)),
            kib(r.rise_max.load(Relaxed)),
            r.sum_alloc.load(Relaxed) / calls.max(1)
        );
    }
    // Calibration: the most one call held at once, in clean windows (every row that has one).
    for i in 0..ALL_ROWS {
        let (held, n, noisy) = row_cal(i);
        if n == 0 && noisy == 0 {
            continue;
        }
        let r = &TABLE[i];
        let kept = r.kept_max.load(Relaxed);
        serial_println!(
            "[MEM-CAL] SYS_{} held_max_b={} held_max_kib={} clean={} noisy={} alloc_max_kib={} rise_max_kib={} kept_max_b={} kept_max_kib={}",
            name(i),
            held,
            kib(held),
            n,
            noisy,
            kib(r.alloc_max.load(Relaxed)),
            kib(r.rise_max.load(Relaxed)),
            kept,
            kib(kept)
        );
    }
    // Switch-out: calls whose task left the CPU in the middle while holding heap (every row
    // where it happened; a row with 0 held at every switch is not printed).
    for i in 0..ALL_ROWS {
        let r = &TABLE[i];
        let (b, p) = (r.sw_block_max.load(Relaxed), r.sw_preempt_max.load(Relaxed));
        if b == 0 && p == 0 {
            continue;
        }
        serial_println!(
            "[MEM-SWITCH] SYS_{} switched_calls={} held_blocked_max_b={} held_preempted_max_b={} held_blocked_max_kib={} held_preempted_max_kib={}",
            name(i),
            r.sw_calls.load(Relaxed),
            b,
            p,
            kib(b),
            kib(p)
        );
    }

    // Kernel tasks: the ones still running and the ones that ended.
    let mut top = *DEAD_TOP.lock();
    for (n, kernel, life, _) in crate::sched::heapacct_tasks() {
        if kernel {
            top_insert(&mut top, &n, life);
        }
    }
    let mut order: Vec<usize> = (0..TOP).filter(|&i| top[i].len != 0).collect();
    order.sort_by(|&a, &b| top[b].rise.cmp(&top[a].rise));
    for i in order {
        let e = &top[i];
        serial_println!(
            "[MEM] kernel task {} life_rise_kib={} life_alloc_kib={}",
            core::str::from_utf8(&e.name[..e.len as usize]).unwrap_or("?"),
            kib(e.rise),
            kib(e.alloc)
        );
    }

    serial_println!(
        "[MEM] detached (DeSoFS cache index): grows={} refused={} alloc_kib={}",
        DET_SCOPES.load(Relaxed),
        GROW_REFUSED.load(Relaxed),
        kib(DET_ALLOC.load(Relaxed))
    );

    let (res_now, res_under) = crate::memory::heap::reserved();
    serial_println!("[MEM] reserve: now_kib={} underflow={}", kib(res_now as u64), res_under);
    {
        use crate::userspace::heapgate as g;
        serial_println!(
            "[MEM] gate: refused={} wait_nosleep={} wait_last={} wait_given={} wait_again={} wait_refused={} cleaned={}",
            g::REFUSED.load(Relaxed),
            g::WAIT_NOSLEEP.load(Relaxed),
            g::WAIT_LAST.load(Relaxed),
            g::WAIT_GIVEN.load(Relaxed),
            g::WAIT_AGAIN.load(Relaxed),
            g::WAIT_REFUSED.load(Relaxed),
            g::CLEANED.load(Relaxed)
        );
    }

    // Interrupts: the highest per-CPU peak (peaks of different CPUs are not added up).
    let online = crate::arch::x86_64::smp::online_count().clamp(1, crate::arch::x86_64::cpu::MAX_CPUS);
    let mut irq_line = String::from("[MEM] irq per CPU:");
    let mut irq_max = 0u64;
    for c in 0..online {
        let a = irq_acc(c);
        irq_max = irq_max.max(a.rise);
        irq_line.push_str(&alloc::format!(" cpu{}={}/{}KiB", c, kib(a.rise), kib(a.alloc)));
    }
    serial_println!("{} (rise/alloc)", irq_line);

    // Who went into the kernel reserve (programs are stopped at its edge; the kernel may not).
    serial_println!(
        "[MEM] reserve entered: gated_kib={} other_calls_kib={} kernel_tasks_kib={} irq_kib={} deepest_kib={} by={}",
        kib(RES_GATED.load(Relaxed)),
        kib(RES_CALL.load(Relaxed)),
        kib(RES_TASK.load(Relaxed)),
        kib(RES_IRQ.load(Relaxed)),
        kib(RES_DEEP_LIVE.load(Relaxed).saturating_sub(GATE_LINE)),
        match (RES_DEEP_LIVE.load(Relaxed), RES_DEEP_WHO.load(Relaxed)) {
            (0, _) => alloc::borrow::Cow::Borrowed("none"),
            (_, 0) => alloc::borrow::Cow::Borrowed("irq"),
            (_, 1) => alloc::borrow::Cow::Borrowed("kernel-task"),
            _ => alloc::borrow::Cow::Owned(alloc::format!("SYS_{}", name(RES_DEEP_NR.load(Relaxed) as usize))),
        }
    );

    // Control C: the measurement against the classes and quotas (FAIL in MEM TEST 3/5 and in
    // tests/test.sh / tests/soak.sh when quota_ok=no).
    let q = quota_check();
    for l in &q.lines {
        serial_println!("{}", l);
    }
    {
        let o = OVER.lock();
        for k in 0..o.2 {
            serial_println!("[MEM] over quota call: {}", core::str::from_utf8(&o.0[k][..o.1[k] as usize]).unwrap_or("?"));
        }
    }

    let peak = PEAK_LIVE.load(Relaxed);
    let (used, cached) = crate::memory::heap::heapacct_used_cached();
    let d = drift(LIVE.load(Relaxed), used as u64, cached as u64);
    let (o_task, o_irq, o_live, o_table) = overflows();
    let parts = [o_task, o_irq, o_live, o_table];
    let total = parts.iter().fold(0u64, |s, &v| s.saturating_add(v));
    let overflow = if parts.contains(&u64::MAX) || total == u64::MAX { String::from("sat") } else { alloc::format!("{}", total) };
    let mut why: Vec<&str> = Vec::new();
    if total > 0 {
        why.push("overflow");
    }
    if peak > heap_max {
        why.push("peak_over_max");
    }
    let reliable = if why.is_empty() { String::from("yes") } else { alloc::format!("no reason={}", why.join(",")) };
    serial_println!("[MEM] overflow task={} irq={} live={} table={}", o_task, o_irq, o_live, o_table);
    // The heap watch: how broken into pieces the free heap got (looks every 100 ms and between
    // suites – the smallest "largest block one allocation could get" seen, where), what large
    // allocations found, and who asked for large blocks.
    crate::memory::heap::sample_now();
    let w = crate::memory::heap::watch_report();
    {
        let mut line = String::from("[MEM] large: sizes");
        for (label, a, f) in &w.buckets {
            if *a > 0 || *f > 0 {
                line.push_str(&alloc::format!(" {}={}/{}", label, a, f));
            }
        }
        serial_println!("{} (allocations/frees); live at most {} blocks, {} KiB", line, w.live_max, w.live_max_kib);
        for (who, suite, n, req, block, align) in &w.sites {
            let _ = suite;
            serial_println!(
                "[MEM] large: {}: {} blocks, request max {} B, block max {} B, align max {}",
                who_name((who - 1) as u32),
                n,
                req,
                block,
                align
            );
        }
        if w.sites_full > 0 {
            serial_println!("[MEM] large: {} more not in the table (64 places)", w.sites_full);
        }
        let (given, peak, frames, early, locked) = crate::memory::large::stats();
        let (fb, by) = crate::memory::large::fallbacks();
        serial_println!(
            "[MEM] large path: {} blocks of 256 KiB or more from the large-block area, at most {} KiB at once, {} frames held at the end, {} frames handed back before their shootdown, {} shootdowns with the area lock held, {} fallbacks to the heap (budget {}, alignment {}, frames {}, table {}, range {})",
            given,
            peak / 1024,
            frames,
            early,
            locked,
            fb,
            by[0],
            by[1],
            by[2],
            by[3],
            by[4]
        );
    }
    {
        let (now, peak, under) = crate::memory::heap::budget();
        serial_println!(
            "[MEM] budget: {} KiB now (heap blocks + large-block pages), peak {} KiB of {} KiB, {} given back below zero",
            now / 1024,
            peak / 1024,
            crate::memory::heap::HEAP_MAX_SIZE / 1024,
            under
        );
    }
    serial_println!(
        "[RESULT-MEM] ver={} heap_peak_kib={}/{} heap_free_min_kib={} reserve_margin_min_kib={} refused={} call_alloc_max=SYS_{}:{}_kib quota_over={} rise_note={} ungated_alloc={} switch_over={} bounded_sum_kib={} task_over={} irq_over={} reserve_over={} reserved_max_kib={} quota_ok={} irq_rise_kib={} live_drift_b={} overflow={} heap_largest_sampled_min_kib={} heap_largest_sampled_min_at={} heap_pieces_max={} heap_samples={} heap_sample_gap_max_ms={} heap_largest_at_large_min_kib={} heap_largest_at_large_at={} large_allocs={} large_live_max={} large_live_max_kib={} large_fallbacks={} reliable={}",
        crate::shell::VERSION,
        kib(peak),
        kib(PEAK_USED.load(Relaxed)),
        free_min_kib(heap_max, peak),
        margin_kib(heap_max, peak, reserve),
        crate::userspace::syscalls::heapacct_refused(),
        if best_nr == usize::MAX { alloc::borrow::Cow::Borrowed("none") } else { name(best_nr) },
        kib(best),
        q.quota_over,
        q.rise_note,
        q.none_alloc,
        q.switch_over,
        q.bounded_sum_kib,
        q.task_over,
        q.irq_over,
        q.reserve_over,
        kib(crate::memory::heap::reserved_max() as u64),
        if q.ok() { "yes" } else { "no" },
        kib(irq_max),
        d,
        overflow,
        w.sampled_min_kib,
        w.sampled_min_at,
        w.pieces_max,
        w.samples,
        w.gap_max_ms,
        w.at_large_min_kib,
        w.at_large_at,
        w.large_allocs,
        w.live_max,
        w.live_max_kib,
        crate::memory::large::fallbacks().0,
        reliable
    );
}

fn name(i: usize) -> alloc::borrow::Cow<'static, str> {
    use alloc::borrow::Cow;
    if i >= SUB_UNLINK {
        Cow::Owned(alloc::format!("unlink:{}", UNLINK_FS[(i - SUB_UNLINK).min(UNLINK_FS.len() - 1)]))
    } else if i >= SUB_SYSCTL {
        Cow::Owned(alloc::format!("sysctl:{}", SYSCTL_ACTIONS[i - SUB_SYSCTL]))
    } else if i >= ROWS - 1 {
        Cow::Borrowed("other")
    } else {
        Cow::Borrowed(crate::userspace::prof::label(i))
    }
}
