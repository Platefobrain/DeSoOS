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
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed};

use crate::arch::x86_64::percpu::PerCpu;

// ------------------------------------------------------------
// Pure arithmetic (no state – also checked on the host and in ALLOC TEST 6/6)
// ------------------------------------------------------------

/// `a + b`, saturating; `true` when it saturated.
pub fn sat_add(a: u64, b: u64) -> (u64, bool) {
    match a.checked_add(b) {
        Some(v) => (v, false),
        None => (u64::MAX, true),
    }
}

/// `run + size`, saturating at i64::MAX; `true` when it saturated.
pub fn run_add(run: i64, size: u64) -> (i64, bool) {
    match i64::try_from(size).ok().and_then(|s| run.checked_add(s)) {
        Some(v) => (v, false),
        None => (i64::MAX, true),
    }
}

/// `run − size`, saturating at i64::MIN; `true` when it saturated.
pub fn run_sub(run: i64, size: u64) -> (i64, bool) {
    match i64::try_from(size).ok().and_then(|s| run.checked_sub(s)) {
        Some(v) => (v, false),
        None => (i64::MIN, true),
    }
}

/// The new `rise`: the highest positive `run` so far (never above `run` when it moves).
pub fn rise_after(rise: u64, run: i64) -> u64 {
    if run > 0 {
        rise.max(run as u64)
    } else {
        rise
    }
}

/// One set of counters: `alloc`, `run`, `rise`.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Acc {
    pub alloc: u64,
    pub run: i64,
    pub rise: u64,
}

impl Acc {
    /// An allocation of `size`; returns how many counters saturated (0, 1 or 2).
    pub fn on_alloc(&mut self, size: u64) -> u64 {
        let (a, sa) = sat_add(self.alloc, size);
        let (r, sr) = run_add(self.run, size);
        self.alloc = a;
        self.run = r;
        self.rise = rise_after(self.rise, r);
        sa as u64 + sr as u64
    }

    /// A free of `size`; returns how many counters saturated (0 or 1).
    pub fn on_free(&mut self, size: u64) -> u64 {
        let (r, s) = run_sub(self.run, size);
        self.run = r;
        s as u64
    }
}

/// `LIVE` after an allocation: None = it would pass u64::MAX (a measurement error).
pub fn live_add(live: u64, size: u64) -> Option<u64> {
    live.checked_add(size)
}

/// `LIVE` after a free: None = it would go below zero (a measurement error).
pub fn live_sub(live: u64, size: u64) -> Option<u64> {
    live.checked_sub(size)
}

/// The least free heap by the logical `LIVE` state, in KiB (never wraps).
pub fn free_min_kib(heap_max: u64, peak_live: u64) -> u64 {
    heap_max.saturating_sub(peak_live) / 1024
}

/// How much was left above the kernel reserve at the peak, in KiB; negative = the kernel
/// went into the reserve.  In i128: every u64 fits, so nothing wraps (`as i64` would).
pub fn margin_kib(heap_max: u64, peak_live: u64, reserve: u64) -> i128 {
    (heap_max as i128 - peak_live as i128 - reserve as i128) / 1024
}

/// `LIVE − (used − cached)` in bytes, in i128.
pub fn drift(live: u64, used: u64, cached: u64) -> i128 {
    live as i128 - (used as i128 - cached as i128)
}

// ------------------------------------------------------------
// Saturating counters
// ------------------------------------------------------------

/// +1 on a counter only this CPU writes (with IF = 0): stays at u64::MAX.
fn sat_inc_local(c: &AtomicU64) {
    c.store(c.load(Relaxed).saturating_add(1), Relaxed);
}

/// +n on a counter several CPUs write: a `fetch_update` loop, never `fetch_add`;
/// stays at u64::MAX.  `true` when it saturated.
fn sat_add_shared(c: &AtomicU64, n: u64) -> bool {
    let mut hit = false;
    let _ = c.fetch_update(Relaxed, Relaxed, |v| {
        let (s, sat) = sat_add(v, n);
        hit = sat;
        Some(s)
    });
    hit
}

fn sat_inc_shared(c: &AtomicU64) {
    sat_add_shared(c, 1);
}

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
}

impl TaskCounters {
    pub const fn new() -> Self {
        TaskCounters { call: AccCell::new(), life: AccCell::new(), overflow: AtomicU64::new(0), in_call: AtomicBool::new(false) }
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
        // `now` from the value the atomic operation returned – never a second read of LIVE.
        match LIVE.fetch_update(Relaxed, Relaxed, |v| live_add(v, size)) {
            Ok(prev) => {
                let now = prev + size; // checked_add above succeeded
                PEAK_LIVE.fetch_max(now, Relaxed);
                if now > crate::memory::heap::HEAP_MAX_SIZE as u64 {
                    sat_inc_shared(&LIVE_OVERFLOW);
                }
            }
            Err(_) => sat_inc_shared(&LIVE_OVERFLOW), // LIVE unchanged
        }
        charge(size, true);
    });
}

/// A caller gives back a block of `size` bytes.  From `GlobalAlloc::dealloc` only,
/// before the block goes back to a list or the heap.
#[inline]
pub fn on_free(size: usize) {
    let size = size as u64;
    crate::arch::x86_64::interrupts::without_interrupts(|| {
        if LIVE.fetch_update(Relaxed, Relaxed, |v| live_sub(v, size)).is_err() {
            sat_inc_shared(&LIVE_OVERFLOW); // LIVE unchanged
        }
        charge(size, false);
    });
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
            t.on_alloc(size)
        } else {
            t.on_free(size)
        }
    }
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
const ROWS: usize = crate::user::prof::SYSCALLS + 1;

struct Row {
    calls: AtomicU64,
    sum_alloc: AtomicU64,
    alloc_max: AtomicU64,
    rise_max: AtomicU64,
}

static TABLE: [Row; ROWS] = [const {
    Row { calls: AtomicU64::new(0), sum_alloc: AtomicU64::new(0), alloc_max: AtomicU64::new(0), rise_max: AtomicU64::new(0) }
}; ROWS];

fn table_record(nr: usize, s: &Scope) {
    let row = &TABLE[nr.min(ROWS - 1)];
    let c = sat_add_shared(&row.calls, 1);
    let a = sat_add_shared(&row.sum_alloc, s.alloc);
    if c || a {
        sat_inc_shared(&TABLE_OVERFLOW);
    }
    row.alloc_max.fetch_max(s.alloc, Relaxed);
    row.rise_max.fetch_max(s.rise, Relaxed);
}

/// syscall_dispatch, on entry.
pub fn call_begin() {
    crate::arch::x86_64::interrupts::without_interrupts(|| {
        if let Some(t) = crate::sched::heapacct_current() {
            t.call.set(Acc::default());
            t.in_call.store(true, Relaxed);
        }
    });
}

/// syscall_dispatch, after the call: the scope goes to the table row of `nr`.
pub fn call_end(nr: usize) {
    let s = scope_read();
    table_record(nr, &s);
    crate::arch::x86_64::interrupts::without_interrupts(|| {
        if let Some(t) = crate::sched::heapacct_current() {
            t.in_call.store(false, Relaxed);
        }
    });
}

/// One table row: (calls, sum of alloc, highest alloc, highest rise).
pub fn row(nr: usize) -> (u64, u64, u64, u64) {
    let r = &TABLE[nr.min(ROWS - 1)];
    (r.calls.load(Relaxed), r.sum_alloc.load(Relaxed), r.alloc_max.load(Relaxed), r.rise_max.load(Relaxed))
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

/// The `[MEM]` lines and the `[RESULT-MEM]` line – at the end of the self-tests and of
/// the soak.
pub fn report() {
    use crate::serial_println;
    let heap_max = crate::memory::heap::HEAP_MAX_SIZE as u64;
    let reserve = crate::memory::heap::KERNEL_RESERVE as u64;
    let admit = crate::user::syscalls::heapacct_admit_bytes() as u64;

    // Per syscall.
    let (mut best_nr, mut best) = (usize::MAX, 0u64);
    let (mut over_admit, mut ungated) = (0u32, 0u32);
    for nr in 0..ROWS {
        let (calls, sum, amax, rmax) = row(nr);
        if calls == 0 {
            continue;
        }
        let gated = nr < ROWS - 1 && crate::user::syscalls::heapacct_gated(nr as u64);
        if gated && amax > admit {
            over_admit = over_admit.saturating_add(1);
        }
        if !gated && amax > 0 {
            ungated = ungated.saturating_add(1);
        }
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
            if gated { "yes" } else { "no" }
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
    serial_println!(
        "[RESULT-MEM] ver={} heap_peak_kib={}/{} heap_free_min_kib={} reserve_margin_min_kib={} refused={} call_alloc_max=SYS_{}:{}_kib over_admit={} ungated_alloc={} irq_rise_kib={} live_drift_b={} overflow={} reliable={}",
        crate::shell::VERSION,
        kib(peak),
        kib(PEAK_USED.load(Relaxed)),
        free_min_kib(heap_max, peak),
        margin_kib(heap_max, peak, reserve),
        crate::user::syscalls::heapacct_refused(),
        if best_nr == usize::MAX { "none" } else { name(best_nr) },
        kib(best),
        over_admit,
        ungated,
        kib(irq_max),
        d,
        overflow,
        reliable
    );
}

fn name(nr: usize) -> &'static str {
    if nr >= ROWS - 1 {
        "other"
    } else {
        crate::user::prof::label(nr)
    }
}
