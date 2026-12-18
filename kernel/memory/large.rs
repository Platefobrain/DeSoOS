// Large blocks: allocations of LARGE_MIN (256 KiB) and more, outside the heap.
//
// The heap is one address-ordered free list; a few long-lived blocks can split its free room
// so that no large block fits (v0.92.6: 44 MiB free, the largest piece 3 MiB – a kernel panic on
// a 4 MiB block).  A large block here takes no piece of the heap: it gets its own range of
// addresses in the area at `LARGE_START` (PML4[400], 256 MiB of addresses) and one frame per 4 KiB
// page, mapped side by side – contiguous in addresses only (as Linux's vmalloc).  So how broken
// into pieces the heap or physical memory is does not matter to it.
//
// * No recursion into the allocator: the area's state (a bitmap of its 65536 pages, a table of
//   512 live blocks) is static; frames come from the frame allocator and page tables from
//   `paging::map_page` – neither uses the heap.
// * One budget: the bytes of live large blocks (pages × 4 KiB) are counted with the heap's
//   `used` – the gate, the reserve, `LIVE` / `PEAK` of the measurement – against the same 64 MiB.
// * Guard pages: one unmapped page before and one after every block.  Running past either end
//   is a page fault, not a quiet write into another block.  A block that does not end on a page
//   boundary still has unchecked bytes in its last page; and a freed range is used again only
//   after the cursor has gone round the area – a diagnostic, not a guarantee against use after
//   free.  Freeing at the right time stays the owner's job (`Box` / `Vec` / `Arc`), as on the heap.
// * Freeing, in this order: the block is marked "freeing" under the area lock and the lock is
//   let go; its page table entries are cleared, every CPU's TLB is invalidated and acknowledged
//   (`paging::unmap_kernel_range`, shootdown); only then the frames go back to the frame
//   allocator; last the range goes back to the bitmap.  The shootdown never runs with the area
//   lock held, so a CPU answering it never waits for that lock.
// * Not here: allocations in an interrupt, with interrupts off or with a spinlock held (they stay
//   on the heap – no page mapping there), and memory a device reads or writes (DMA comes only
//   from frames: `dma_alloc`, `alloc_frames`).
// * When the area cannot give a block (the table full, no range, alignment above 2 MiB, no
//   frames, the budget) – after a full rollback the heap is tried, as before the area existed;
//   `FALLBACKS` counts those, and one counter per reason (`[MEM] large path`, `large_fallbacks`).

use core::alloc::Layout;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

use super::layout::{LARGE_SIZE, LARGE_START};
use crate::sched::spin::{level, IrqSpinLock};

/// From this size a block comes from the area (v0.92.9's measurement: ~440 blocks of 256 KiB
/// or more per self-test run; the frequent 64–128 KiB ones stay on the heap).
pub const LARGE_MIN: usize = 256 * 1024;
const PAGE: u64 = 4096;
const PAGES: usize = (LARGE_SIZE / PAGE) as usize;
const WORDS: usize = PAGES / 64;
/// Live large blocks at most.  Not a real limit: 512 × 256 KiB is twice the whole budget.
const SLOTS: usize = 512;
/// Alignment above this is refused (nobody asks: v0.92.9 saw 16 B at most).
const MAX_ALIGN: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy)]
struct Slot {
    /// The block's first byte (0 = free slot).
    addr: u64,
    pages: u32,
    size: usize,
    align: usize,
    /// The range in the bitmap: guard + block + guard (+ the guard's offset for alignment).
    run_start: u32,
    run_len: u32,
    freeing: bool,
}

const EMPTY: Slot = Slot { addr: 0, pages: 0, size: 0, align: 0, run_start: 0, run_len: 0, freeing: false };

struct Area {
    bits: [u64; WORDS],
    cursor: usize,
    slots: [Slot; SLOTS],
    free_pages: usize,
}

static AREA: IrqSpinLock<Area> = IrqSpinLock::new("large", level::LARGE, Area { bits: [0; WORDS], cursor: 0, slots: [EMPTY; SLOTS], free_pages: PAGES });

static READY: AtomicBool = AtomicBool::new(false);
/// Bytes of live large blocks (pages × 4 KiB) – part of the heap budget (heap.rs).
static USED: AtomicUsize = AtomicUsize::new(0);
/// Frames the area holds now.
static FRAMES: AtomicU64 = AtomicU64::new(0);
/// Blocks given out, the most bytes at once (`[MEM] large path:`).
static GIVEN: AtomicU64 = AtomicU64::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// Frames handed back before their shootdown was over (must stay 0).
static EARLY: AtomicU64 = AtomicU64::new(0);
/// Unmaps started with the area lock held by this CPU (must stay 0).
static LOCKED: AtomicU64 = AtomicU64::new(0);
/// The CPU holding the area lock + 1 (0 = nobody).
static LOCK_CPU: AtomicU32 = AtomicU32::new(0);
/// Large allocations the area did not give, so the heap was tried (heap.rs, once per allocation).
static FALLBACKS: AtomicU64 = AtomicU64::new(0);
/// Fallbacks by reason (`Why` as index): each allocation's own reason, returned by `try_alloc`
/// – no shared "last reason" two CPUs could overwrite.
static FALLBACKS_BY: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Why the area gave no block.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Why {
    Budget = 0,
    Alignment = 1,
    Frames = 2,
    Table = 3,
    Range = 4,
}
/// Tests: mapping fails after this many pages (0 = never) – the rollback; only in the task
/// `FAIL_TASK` (another task working on the area meanwhile is not touched).
#[cfg(selftest)]
static FAIL_AFTER: AtomicU32 = AtomicU32::new(0);
#[cfg(selftest)]
static FAIL_TASK: AtomicU64 = AtomicU64::new(0);
/// Tests: only the first this many table entries are used (0 = all) – a full table.
#[cfg(selftest)]
static SLOT_LIMIT: AtomicUsize = AtomicUsize::new(0);

/// Bytes of live large blocks (the heap adds them to its `used` everywhere the budget counts).
pub fn used() -> usize {
    USED.load(Relaxed)
}

/// From `memory` init, after the heap's own self-test (MM TEST checks the heap's growth with
/// blocks of 4 MiB).
/// Makes the area's page tables once (128 PTs + 1 PD, 516 KiB) and opens the area.  They are
/// never freed: the area maps on several CPUs at once and the page tables have no lock of their
/// own (the heap maps only under its own lock).  Without them the area stays shut.
pub fn enable() {
    match super::paging::prepare_kernel_tables(LARGE_START, LARGE_START + LARGE_SIZE) {
        Some(n) => {
            crate::serial_println!("[MM] large-block area: {} MiB at {:#x}, {} page tables made", LARGE_SIZE >> 20, LARGE_START, n);
            READY.store(true, Relaxed);
        }
        None => crate::serial_println!("[MM] WARNING: large-block area: page tables not made - large blocks stay on the heap"),
    }
}

pub fn contains(p: usize) -> bool {
    (p as u64) >= LARGE_START && (p as u64) < LARGE_START + LARGE_SIZE
}

fn pages_of(size: usize) -> usize {
    size.div_ceil(PAGE as usize)
}

/// The bytes a large block counts (whole pages, guards not counted) – the same at alloc and free.
#[cfg_attr(not(selftest), allow(dead_code))]
pub fn counted(layout: Layout) -> usize {
    pages_of(layout.size()) * PAGE as usize
}

/// Whether this allocation goes to the area: large, and a context that may map pages.
pub fn wants(layout: Layout) -> bool {
    if cfg!(mem_mutant = "nolargepath") {
        return false;
    }
    // Lock-free (also called from the PIT in LARGE TEST): atomics and the CPU's flags only.
    layout.size() >= LARGE_MIN
        && READY.load(Relaxed)
        && !crate::arch::x86_64::cpu::in_interrupt()
        && crate::arch::x86_64::interrupts::are_enabled()
        && crate::arch::x86_64::cpu::preempt_count() == 0
}

/// The heap was tried because the area gave nothing (heap.rs: `wants` yes, `try_alloc` Err) –
/// once per allocation: the total and its reason's counter.
pub fn note_fallback(why: Why) {
    FALLBACKS.fetch_add(1, Relaxed);
    FALLBACKS_BY[why as usize].fetch_add(1, Relaxed);
}

/// (fallbacks to the heap, by reason: budget, alignment, frames, table, range) –
/// `[MEM] large path`, `[RESULT-MEM]`, LARGE TEST.
#[cfg_attr(not(selftest), allow(dead_code))]
pub fn fallbacks() -> (u64, [u64; 5]) {
    (FALLBACKS.load(Relaxed), core::array::from_fn(|i| FALLBACKS_BY[i].load(Relaxed)))
}

fn bit(a: &Area, i: usize) -> bool {
    a.bits[i / 64] & (1 << (i % 64)) != 0
}

fn set_run(a: &mut Area, start: usize, len: usize, on: bool) {
    for i in start..start + len {
        if on {
            a.bits[i / 64] |= 1 << (i % 64);
        } else {
            a.bits[i / 64] &= !(1 << (i % 64));
        }
    }
}

/// A free run of `len` pages whose page `start + guard` is a multiple of `align_pages`,
/// looked for from the cursor round the area (a freed range comes back last).
fn find_run(a: &Area, len: usize, guard: usize, align_pages: usize) -> Option<usize> {
    if len > PAGES {
        return None;
    }
    let mut tried = 0;
    let mut s = a.cursor % PAGES;
    while tried < PAGES {
        // The first start at or after `s` that aligns the block.
        let data = (s + guard).next_multiple_of(align_pages);
        let start = data - guard;
        if start + len > PAGES {
            tried += PAGES - s;
            s = 0;
            continue;
        }
        match (start..start + len).find(|&i| bit(a, i)) {
            None => return Some(start),
            Some(used) => {
                tried += used + 1 - s;
                s = used + 1;
                if s >= PAGES {
                    s = 0;
                }
            }
        }
    }
    None
}

/// A large block, or null (no room in the budget or the area, no frames, alignment > 2 MiB).
#[cfg_attr(not(selftest), allow(dead_code))]
pub fn alloc(layout: Layout) -> *mut u8 {
    try_alloc(layout).unwrap_or(core::ptr::null_mut())
}

/// A large block, or why the area gave none (everything it took already rolled back).
pub fn try_alloc(layout: Layout) -> Result<*mut u8, Why> {
    let size = layout.size();
    let align = layout.align();
    if size == 0 || align > MAX_ALIGN {
        return Err(Why::Alignment);
    }
    let pages = pages_of(size);
    let bytes = pages * PAGE as usize;
    // The one budget (heap.rs `budget_take`): taken before anything is placed, given back by
    // every way out – the refusals below, and `release` after the frames are back.
    if !cfg!(mem_mutant = "budgetskip") && !super::heap::budget_take(bytes) {
        return Err(Why::Budget);
    }
    USED.fetch_add(bytes, Relaxed);
    let guard = if cfg!(mem_mutant = "noguard") { 0 } else { 1 };
    let align_pages = if cfg!(mem_mutant = "noalign") { 1 } else { (align / PAGE as usize).max(1) };
    let run_len = pages + 2 * guard;
    let placed = {
        let mut a = AREA.lock();
        LOCK_CPU.store(crate::arch::x86_64::cpu::id() as u32 + 1, Relaxed);
        #[cfg(selftest)]
        let limit = match SLOT_LIMIT.load(Relaxed) {
            0 => SLOTS,
            n => n.min(SLOTS),
        };
        #[cfg(not(selftest))]
        let limit = SLOTS;
        let run = find_run(&a, run_len, guard, align_pages);
        let free_slot = a.slots[..limit].iter().position(|s| s.addr == 0);
        let why = if run.is_none() { Why::Range } else { Why::Table };
        let found = run.zip(free_slot);
        let r = found.map(|(start, i)| {
            set_run(&mut a, start, run_len, true);
            a.free_pages -= run_len;
            a.cursor = (start + run_len) % PAGES;
            let addr = LARGE_START + ((start + guard) as u64) * PAGE;
            a.slots[i] = Slot { addr, pages: pages as u32, size, align, run_start: start as u32, run_len: run_len as u32, freeing: false };
            (i, addr)
        });
        LOCK_CPU.store(0, Relaxed);
        r.ok_or(why)
    };
    let (slot, addr) = match placed {
        Ok(x) => x,
        Err(why) => {
            USED.fetch_sub(bytes, Relaxed);
            if !cfg!(mem_mutant = "budgetskip") {
                super::heap::budget_give(bytes);
            }
            return Err(why);
        }
    };
    // Frames and page table entries without the area lock (map_page takes the frame allocator
    // for a new page table, interrupts off for a moment).
    let flags = super::paging::kernel_data_flags();
    for k in 0..pages {
        #[cfg(selftest)]
        let fail = FAIL_AFTER.load(Relaxed) != 0 && k as u32 >= FAIL_AFTER.load(Relaxed) && FAIL_TASK.load(Relaxed) == crate::sched::current_id();
        #[cfg(not(selftest))]
        let fail = false;
        let mapped = !fail
            && super::alloc_frame().is_some_and(|f| {
                if super::map_page(addr + k as u64 * PAGE, f, flags) {
                    FRAMES.fetch_add(1, Relaxed);
                    true
                } else {
                    super::free_frame(f);
                    false
                }
            });
        if !mapped {
            // Everything back: the pages mapped so far, the range, the budget – as if the block
            // had never been.
            if !cfg!(mem_mutant = "norollback") {
                release(slot, addr, k, bytes);
            }
            return Err(Why::Frames);
        }
    }
    GIVEN.fetch_add(1, Relaxed);
    PEAK.fetch_max(USED.load(Relaxed), Relaxed);
    Ok(addr as *mut u8)
}

/// A large block back.  Its size and alignment must be the ones it was given with.
pub fn free(p: *mut u8, layout: Layout) {
    let addr = p as u64;
    let (slot, pages) = {
        let mut a = AREA.lock();
        let Some(i) = a.slots.iter().position(|s| s.addr == addr) else {
            drop(a);
            panic!("large block: free of {:#x}, not a block of the area", addr);
        };
        let s = a.slots[i];
        if s.freeing {
            drop(a);
            panic!("large block: {:#x} freed twice", addr);
        }
        if s.size != layout.size() || s.align != layout.align() {
            drop(a);
            panic!("large block: {:#x} freed as {} B / align {} (given as {} B / align {})", addr, layout.size(), layout.align(), s.size, s.align);
        }
        a.slots[i].freeing = true;
        (i, s.pages as usize)
    };
    release(slot, addr, pages, pages * PAGE as usize);
}

/// Unmaps `mapped` pages of the block in `slot`, hands their frames back after the shootdown,
/// frees the range and the budget.
fn release(slot: usize, addr: u64, mapped: usize, bytes: usize) {
    let me = crate::arch::x86_64::cpu::id() as u32 + 1;
    // The area lock is never held here – the shootdown waits for every CPU.  The mutant
    // `flushlocked` marks it held over the shootdown (really holding it is caught by the
    // lock-order checker as well: the frame allocator's level is below the area's).
    let held = cfg!(mem_mutant = "flushlocked");
    if held {
        LOCK_CPU.store(me, Relaxed);
    }
    if LOCK_CPU.load(Relaxed) == me {
        LOCKED.fetch_add(1, Relaxed);
    }
    // The real lock, by the lock-order list: never a shootdown with the area lock held (other
    // locks are allowed – the heap shrinks under HEAP_LOCK, a driver may free under its own).
    #[cfg(selftest)]
    if crate::sched::spin::holds_level(level::LARGE) {
        panic!("large: shootdown with the area lock held (block {:#x})", addr);
    }
    let flush = !cfg!(mem_mutant = "noflush");
    let frames_first = cfg!(mem_mutant = "freebeforeflush");
    super::paging::unmap_kernel_range(addr, addr + mapped as u64 * PAGE, flush, frames_first, |f, flushed| {
        if !flushed {
            EARLY.fetch_add(1, Relaxed);
        }
        if !cfg!(mem_mutant = "leaklarge") && super::free_frame(f) {
            FRAMES.fetch_sub(1, Relaxed);
        }
    });
    if held {
        LOCK_CPU.store(0, Relaxed);
    }
    {
        let mut a = AREA.lock();
        let s = a.slots[slot];
        set_run(&mut a, s.run_start as usize, s.run_len as usize, false);
        a.free_pages += s.run_len as usize;
        a.slots[slot] = EMPTY;
    }
    let sub = |b: usize| {
        let _ = USED.fetch_update(Relaxed, Relaxed, |u| Some(u.saturating_sub(b)));
    };
    sub(bytes);
    if cfg!(mem_mutant = "doublecount") {
        sub(bytes);
    }
    // Frames back, range free: only now the budget (once – the success and the rollback both
    // come here exactly once per block).
    if !cfg!(mem_mutant = "budgetskip") {
        super::heap::budget_give(bytes);
    }
}

/// (blocks given, the most bytes at once, frames now, frames handed back early, unmaps with
/// the lock held) – `[MEM] large path:` and LARGE TEST.
#[cfg_attr(not(selftest), allow(dead_code))]
pub fn stats() -> (u64, usize, u64, u64, u64) {
    (GIVEN.load(Relaxed), PEAK.load(Relaxed), FRAMES.load(Relaxed), EARLY.load(Relaxed), LOCKED.load(Relaxed))
}

/// Free pages of the area (guards and alignment gaps of live blocks counted as used).
#[cfg(selftest)]
pub fn free_pages() -> usize {
    AREA.lock().free_pages
}

/// LARGE TEST 10: armed by the test, run once from the PIT tick – only the decision, no
/// allocation in an interrupt (the heap allows 64 KiB of rise there, `IRQ_RISE_MAX`).
#[cfg(selftest)]
static HOOK_ARMED: AtomicBool = AtomicBool::new(false);
/// 0 = not run, 1 = no, 2 = yes; bit 4 = the hook saw itself in an interrupt.
#[cfg(selftest)]
static HOOK_RESULT: AtomicU32 = AtomicU32::new(0);

#[cfg(selftest)]
pub fn pit_hook() {
    if HOOK_ARMED.load(Relaxed) && HOOK_ARMED.swap(false, Relaxed) {
        let l = Layout::from_size_align(512 * 1024, 16).unwrap_or(Layout::new::<u8>());
        let r = if wants(l) { 2 } else { 1 } | if crate::arch::x86_64::cpu::in_interrupt() { 16 } else { 0 };
        HOOK_RESULT.store(r, Relaxed);
    }
}

// ------------------------------------------------------------
// LARGE TEST
// ------------------------------------------------------------

#[cfg(selftest)]
mod test {
    use super::*;
    use crate::serial_println;
    use alloc::alloc::{alloc as galloc, dealloc as gdealloc};
    use core::sync::atomic::Ordering::SeqCst;

    macro_rules! check {
        ($cond:expr, $($msg:tt)*) => {
            if !$cond {
                serial_println!("[LARGE TEST] FAIL: {}", format_args!($($msg)*));
                return false;
            }
        };
    }

    fn layout(size: usize, align: usize) -> Layout {
        Layout::from_size_align(size, align).unwrap_or(Layout::new::<u8>())
    }

    fn fill(p: *mut u8, n: usize, seed: u8) {
        for i in (0..n).step_by(512) {
            unsafe { p.add(i).write_volatile(seed.wrapping_add((i / 512) as u8)) };
        }
        unsafe { p.add(n - 1).write_volatile(seed ^ 0x5A) };
    }

    fn intact(p: *const u8, n: usize, seed: u8) -> bool {
        // The last byte has its own value (written after the steps) – when n - 1 is a multiple of
        // 512 it is also a step, so it is checked only as the last byte.
        (0..n).step_by(512).filter(|&i| i != n - 1).all(|i| unsafe { p.add(i).read_volatile() } == seed.wrapping_add((i / 512) as u8))
            && unsafe { p.add(n - 1).read_volatile() } == seed ^ 0x5A
    }

    fn mapped(va: u64) -> bool {
        crate::memory::translate(va).is_some()
    }

    /// (frames, free pages, budget bytes, early, locked)
    fn state() -> (u64, usize, usize, u64, u64) {
        let (_, _, frames, early, locked) = stats();
        (frames, free_pages(), used(), early, locked)
    }

    // 5: the parallel tasks.
    static P_DONE: AtomicU32 = AtomicU32::new(0);
    static P_BAD: AtomicU32 = AtomicU32::new(0);
    static P_NULL: AtomicU32 = AtomicU32::new(0);
    static P_OPS: AtomicU64 = AtomicU64::new(0);
    static P_CPUS: AtomicU64 = AtomicU64::new(0);
    // 4: the writer on another CPU.
    static W_CPU: AtomicU64 = AtomicU64::new(u64::MAX);
    static W_ADDR: AtomicU64 = AtomicU64::new(0);
    static W_DONE: AtomicBool = AtomicBool::new(false);
    static W_STOP: AtomicBool = AtomicBool::new(false);
    static W_EXITED: AtomicBool = AtomicBool::new(false);

    fn parallel_task(k: usize) {
        crate::sched::bkl::unlocked(|| {
            let end = crate::time::ticks() + 2_000;
            let mut x = 0x9E37_79B9u32 ^ (k as u32 * 7919);
            while crate::time::ticks() < end {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                let size = LARGE_MIN + (x as usize % (2 * 1024 * 1024 - LARGE_MIN)) / 16 * 16;
                let l = layout(size, 16);
                let p = unsafe { galloc(l) };
                if p.is_null() {
                    P_NULL.fetch_add(1, SeqCst);
                    continue;
                }
                P_CPUS.fetch_or(1 << crate::arch::x86_64::cpu::id(), SeqCst);
                let seed = (k as u8) << 5 | (x as u8 & 0x1F);
                fill(p, size, seed);
                crate::sched::yield_now();
                if !contains(p as usize) || !intact(p, size, seed) {
                    P_BAD.fetch_add(1, SeqCst);
                }
                unsafe { gdealloc(p, l) };
                P_OPS.fetch_add(1, SeqCst);
            }
        });
        P_DONE.fetch_add(1, SeqCst);
    }

    fn writer_task(_: usize) {
        crate::sched::bkl::unlocked(|| {
            let p = W_ADDR.load(SeqCst) as *mut u8;
            W_CPU.store(crate::arch::x86_64::cpu::id() as u64, SeqCst);
            fill(p, LARGE_MIN, 0x33);
            W_DONE.store(true, SeqCst);
            // Keeps its CPU without touching the block, so the freeing task
            // runs on another CPU.
            let end = crate::time::ticks() + 10_000;
            while !W_STOP.load(SeqCst) && crate::time::ticks() < end {
                core::hint::spin_loop();
            }
        });
        W_EXITED.store(true, SeqCst);
    }

    fn wait(ms: u64, cond: impl Fn() -> bool) -> bool {
        let end = crate::time::ticks() + ms;
        while !cond() {
            if crate::time::ticks() > end {
                return false;
            }
            crate::time::sleep_ms(1);
        }
        true
    }

    pub fn run() -> bool {
        let n = crate::arch::x86_64::smp::online_count();

        // 1. A block of 8 MiB from the area: its pages mapped one by one, written and read in full.
        {
            let l = layout(8 << 20, 16);
            let p = unsafe { galloc(l) };
            check!(!p.is_null(), "1/11 8 MiB: refused");
            check!(contains(p as usize), "1/11 8 MiB: at {:#x}, not in the large-block area (taken from the heap)", p as usize);
            let pages = (8 << 20) / PAGE as usize;
            check!((0..pages).all(|k| mapped(p as u64 + k as u64 * PAGE)), "1/11 8 MiB: a page not mapped");
            fill(p, 8 << 20, 0x41);
            check!(intact(p, 8 << 20, 0x41), "1/11 8 MiB: the pattern did not come back");
            unsafe { gdealloc(p, l) };
            serial_println!("[LARGE TEST] 1/11 8 MiB from the large-block area at {:#x}: {} pages mapped one by one, written and read in full PASS", p as usize, pages);
        }

        // 2. Cleanup: frames, range and budget back exactly; the pages unmapped.  A block stays
        //    alive meanwhile, so the budget is not 0 (a double give-back shows).
        {
            let keep_l = layout(LARGE_MIN, 16);
            let keep = unsafe { galloc(keep_l) };
            check!(!keep.is_null() && contains(keep as usize), "2/11 the block kept alive: not from the area");
            let before = state();
            let l = layout(1 << 20, 16);
            let p = unsafe { galloc(l) };
            check!(!p.is_null() && contains(p as usize), "2/11 1 MiB: not from the area");
            let during = state();
            check!(during.0 == before.0 + 256 && during.2 == before.2 + (1 << 20), "2/11 1 MiB taken: frames {} -> {}, budget {} -> {}", before.0, during.0, before.2, during.2);
            unsafe { gdealloc(p, l) };
            let after = state();
            check!(after.0 == before.0, "2/11 frames not back: {} before, {} after (a frame kept)", before.0, after.0);
            check!(after.1 == before.1, "2/11 pages of the area not back: {} before, {} after", before.1, after.1);
            check!(after.2 == before.2, "2/11 the budget not back: {} B before, {} B after (counted off twice?)", before.2, after.2);
            check!((0..256).all(|k| !mapped(p as u64 + k * PAGE)), "2/11 a page still mapped after free");
            unsafe { gdealloc(keep, keep_l) };
            serial_println!("[LARGE TEST] 2/11 1 MiB freed: 256 frames, the range and the budget back exactly, every page unmapped PASS");
        }

        // 3. Guard pages before and after two blocks taken one after the other.
        {
            let l = layout(LARGE_MIN, 16);
            let a = unsafe { galloc(l) };
            let b = unsafe { galloc(l) };
            check!(!a.is_null() && !b.is_null() && contains(a as usize) && contains(b as usize), "3/11 two blocks: not from the area");
            let (a, b) = (a as u64, b as u64);
            let pages = (LARGE_MIN as u64) / PAGE;
            check!(
                !mapped(a - PAGE) && !mapped(a + pages * PAGE) && !mapped(b - PAGE) && !mapped(b + pages * PAGE),
                "3/11 guard pages: before A {}, after A {}, before B {}, after B {} (true = mapped)",
                mapped(a - PAGE),
                mapped(a + pages * PAGE),
                mapped(b - PAGE),
                mapped(b + pages * PAGE)
            );
            unsafe {
                gdealloc(a as *mut u8, l);
                gdealloc(b as *mut u8, l);
            }
            serial_println!("[LARGE TEST] 3/11 guard pages: the page before and after each of two neighbouring blocks unmapped PASS");
        }

        // 4. Written on another CPU, freed here: that CPU answers the shootdown, no frame back early.
        if n > 1 {
            let l = layout(LARGE_MIN, 16);
            let mut ok = false;
            let mut tries = 0;
            while !ok && tries < 5 {
                tries += 1;
                let p = unsafe { galloc(l) };
                check!(!p.is_null() && contains(p as usize), "4/11 block: not from the area");
                W_ADDR.store(p as u64, SeqCst);
                W_DONE.store(false, SeqCst);
                W_STOP.store(false, SeqCst);
                W_EXITED.store(false, SeqCst);
                check!(crate::sched::spawn("t-largew", writer_task, 0).is_ok(), "4/11 spawn");
                if !wait(5_000, || W_DONE.load(SeqCst)) {
                    W_STOP.store(true, SeqCst);
                    check!(false, "4/11 the writer did not finish");
                }
                let w = W_CPU.load(SeqCst) as usize;
                let (_, _, _, early0, locked0) = stats();
                crate::arch::x86_64::interrupts::without_interrupts(|| {
                    let me = crate::arch::x86_64::cpu::id();
                    let h0 = crate::arch::x86_64::tlb::handled_by(w);
                    check_intact_and_free(p, l);
                    let h1 = crate::arch::x86_64::tlb::handled_by(w);
                    if w != me {
                        ok = h1 > h0;
                        if !ok {
                            P_BAD.store(9999, SeqCst);
                        }
                    }
                });
                W_STOP.store(true, SeqCst);
                check!(wait(12_000, || W_EXITED.load(SeqCst)), "4/11 the writer did not end");
                let (_, _, _, early1, locked1) = stats();
                check!(P_BAD.load(SeqCst) != 9999, "4/11 CPU {} wrote the block, but answered no shootdown when it was freed", w);
                check!(early1 == early0 && locked1 == locked0, "4/11 frames handed back before the shootdown: {}, shootdowns with the area lock held: {}", early1 - early0, locked1 - locked0);
            }
            check!(ok, "4/11 the writer ran on this CPU in {} tries", tries);
            serial_println!("[LARGE TEST] 4/11 written on CPU {}, freed on another: that CPU answered the shootdown, every frame back after it PASS", W_CPU.load(SeqCst));
        } else {
            serial_println!("[LARGE TEST] 4/11 shootdown skipped (1 CPU) PASS");
        }

        // 5. Four tasks take and give back blocks of 256 KiB – 2 MiB for 2 s, each its own pattern.
        {
            let before = state();
            P_DONE.store(0, SeqCst);
            P_BAD.store(0, SeqCst);
            P_NULL.store(0, SeqCst);
            P_OPS.store(0, SeqCst);
            P_CPUS.store(0, SeqCst);
            for k in 0..4 {
                check!(crate::sched::spawn("t-largep", parallel_task, k).is_ok(), "5/11 spawn");
            }
            check!(wait(30_000, || P_DONE.load(SeqCst) == 4), "5/11 the tasks did not finish");
            let after = state();
            check!(P_BAD.load(SeqCst) == 0, "5/11 {} blocks with another's pattern or outside the area", P_BAD.load(SeqCst));
            check!(P_OPS.load(SeqCst) > 0, "5/11 no block taken");
            check!(after.0 == before.0 && after.1 == before.1 && after.2 == before.2, "5/11 not back after the tasks: frames {} -> {}, pages {} -> {}, budget {} -> {}", before.0, after.0, before.1, after.1, before.2, after.2);
            check!(after.3 == before.3, "5/11 {} frames handed back before their shootdown was over", after.3 - before.3);
            check!(after.4 == before.4, "5/11 {} shootdowns with the area lock held", after.4 - before.4);
            serial_println!(
                "[LARGE TEST] 5/11 4 tasks, 2 s: {} blocks of 256 KiB - 2 MiB taken and given back on CPUs {:#b}, every pattern intact, frames, range and budget back, no frame before its shootdown PASS",
                P_OPS.load(SeqCst),
                P_CPUS.load(SeqCst)
            );
        }

        // 6. Mapping fails in the middle: everything taken so far goes back, and only then the
        //    heap (`galloc`, one fallback).  Meanwhile a task on another CPU works on the area,
        //    and a block K of this task stays alive: K's frames, bits and table entry unchanged.
        {
            let kl = layout(LARGE_MIN, 16);
            let k = unsafe { galloc(kl) };
            check!(!k.is_null() && contains(k as usize), "6/11 block K: not from the area");
            let k_frames: alloc::vec::Vec<Option<u64>> = (0..LARGE_MIN as u64 / PAGE).map(|i| crate::memory::translate(k as u64 + i * PAGE)).collect();
            let k_entry = |a: &Area| a.slots.iter().find(|s| s.addr == k as u64).map(|s| (s.pages, s.size, s.align, s.run_start, s.run_len, s.freeing));
            let k_bits = |a: &Area, e: Option<(u32, usize, usize, u32, u32, bool)>| e.is_some_and(|(_, _, _, rs, rl, _)| (rs..rs + rl).all(|i| bit(a, i as usize)));
            let k_before = k_entry(&*AREA.lock());
            let before = state();
            let fb0 = fallbacks();
            P_DONE.store(0, SeqCst);
            P_BAD.store(0, SeqCst);
            P_NULL.store(0, SeqCst);
            P_OPS.store(0, SeqCst);
            if n > 1 {
                check!(crate::sched::spawn("t-largep", parallel_task, 7).is_ok(), "6/11 spawn");
            }
            FAIL_TASK.store(crate::sched::current_id(), SeqCst);
            FAIL_AFTER.store(5, SeqCst);
            let direct = alloc(layout(1 << 20, 16));
            let l = layout(1 << 20, 16);
            let via = unsafe { galloc(l) };
            FAIL_AFTER.store(0, SeqCst);
            FAIL_TASK.store(0, SeqCst);
            let via_heap = !via.is_null() && !contains(via as usize);
            if !via.is_null() {
                unsafe { gdealloc(via, l) };
            }
            let fb1 = fallbacks();
            if n > 1 {
                check!(wait(30_000, || P_DONE.load(SeqCst) == 1), "6/11 the other task did not finish");
            }
            let after = state();
            let (k_after, k_bits_ok) = {
                let a = AREA.lock();
                let e = k_entry(&*a);
                (e, k_bits(&*a, e))
            };
            let k_frames_after: alloc::vec::Vec<Option<u64>> = (0..LARGE_MIN as u64 / PAGE).map(|i| crate::memory::translate(k as u64 + i * PAGE)).collect();
            unsafe { gdealloc(k, kl) };
            check!(direct.is_null(), "6/11 a block given although its mapping failed");
            check!(via_heap, "6/11 after the rollback the block did not come from the heap ({:#x})", via as usize);
            check!(fb1.0 == fb0.0 + 1 && fb1.1[Why::Frames as usize] == fb0.1[Why::Frames as usize] + 1, "6/11 fallbacks {} -> {}, by reason {:?} -> {:?}: one expected (frames)", fb0.0, fb1.0, fb0.1, fb1.1);
            check!(after.0 == before.0 && after.1 == before.1 && after.2 == before.2, "6/11 not rolled back after a failed mapping: frames {} -> {}, pages {} -> {}, budget {} -> {}", before.0, after.0, before.1, after.1, before.2, after.2);
            check!(P_BAD.load(SeqCst) == 0, "6/11 the other task: {} blocks with a broken pattern", P_BAD.load(SeqCst));
            check!(k_after == k_before && k_bits_ok, "6/11 block K: its table entry or bits changed");
            check!(k_frames_after == k_frames && k_frames.iter().all(|f| f.is_some()), "6/11 block K: a page's frame changed");
            serial_println!(
                "[LARGE TEST] 6/11 mapping failed after 5 of 256 pages: rolled back (frames, range, budget), then the heap (1 fallback); another task meanwhile {} blocks on the area, its patterns intact; block K unchanged PASS",
                P_OPS.load(SeqCst)
            );
        }

        // 7. With a spinlock held the block comes from the heap (no page mapping there).
        {
            static HOLD: crate::sched::spin::SpinLock<u32> = crate::sched::spin::SpinLock::new("t-large", crate::sched::spin::level::TEST_OUTER, 0);
            let l = layout(512 * 1024, 16);
            let p = {
                let _g = HOLD.lock();
                unsafe { galloc(l) }
            };
            check!(!p.is_null(), "7/11 512 KiB with a spinlock held: refused");
            let from_area = contains(p as usize);
            unsafe { gdealloc(p, l) };
            check!(!from_area, "7/11 512 KiB with a spinlock held came from the area (pages mapped with a lock held)");
            let p = crate::arch::x86_64::interrupts::without_interrupts(|| unsafe { galloc(l) });
            check!(!p.is_null(), "7/11 512 KiB with interrupts off: refused");
            let from_area = contains(p as usize);
            unsafe { gdealloc(p, l) };
            check!(!from_area, "7/11 512 KiB with interrupts off (no lock) came from the area");
            serial_println!("[LARGE TEST] 7/11 with a spinlock held, and with interrupts off without a lock, a 512 KiB block comes from the heap PASS");
        }

        // 8. Sizes off the page and alignments: 16 B, 4 KiB, 2 MiB; above 2 MiB refused.
        {
            for (size, align) in [(300 * 1024 + 1, 16), (1 << 20, 4096), (3 * (1 << 20) + 100, 2 << 20), (LARGE_MIN, 2 << 20)] {
                let l = layout(size, align);
                let p = unsafe { galloc(l) };
                check!(!p.is_null() && contains(p as usize), "8/11 {} B align {}: not from the area", size, align);
                let a = p as u64;
                let end = a + (size as u64).div_ceil(PAGE) * PAGE;
                check!(a % align as u64 == 0, "8/11 {} B align {}: at {:#x}", size, align, a);
                check!(!mapped(a - PAGE) && !mapped(end), "8/11 {} B align {}: a guard page mapped", size, align);
                fill(p, size, 0x66);
                check!(intact(p, size, 0x66), "8/11 {} B align {}: the pattern", size, align);
                unsafe { gdealloc(p, l) };
            }
            check!(alloc(layout(LARGE_MIN, 4 << 20)).is_null(), "8/11 align 4 MiB given by the area");
            let fb0 = fallbacks();
            let l4 = layout(LARGE_MIN, 4 << 20);
            let p = unsafe { galloc(l4) };
            let fb1 = fallbacks();
            if !p.is_null() {
                check!(!contains(p as usize) && p as usize % (4 << 20) == 0, "8/11 align 4 MiB: at {:#x}", p as usize);
                unsafe { gdealloc(p, l4) };
            }
            check!(fb1.0 == fb0.0 + 1 && fb1.1[Why::Alignment as usize] == fb0.1[Why::Alignment as usize] + 1, "8/11 align 4 MiB: fallbacks {} -> {}, by reason {:?} -> {:?}: one expected (alignment)", fb0.0, fb1.0, fb0.1, fb1.1);
            serial_println!("[LARGE TEST] 8/11 300 KiB + 1 B, 1 MiB at 4 KiB, 3 MiB + 100 B and 256 KiB at 2 MiB: aligned, guard pages unmapped; align 4 MiB not from the area, the heap tried once PASS");
        }

        // 9. The area's page tables: kernel only (no user bit at any level), data not executable,
        //    the same PML4 entry in a new process address space.
        {
            let l = layout(LARGE_MIN, 16);
            let p = unsafe { galloc(l) };
            check!(!p.is_null() && contains(p as usize), "9/11 block: not from the area");
            let f = crate::memory::paging_entry_flags(p as u64);
            let nx = crate::memory::nx_flag();
            unsafe { gdealloc(p, l) };
            let Some(f) = f else {
                serial_println!("[LARGE TEST] FAIL: 9/11 a level of the page tables missing");
                return false;
            };
            let user = crate::memory::USER;
            let rw = crate::memory::PRESENT | crate::memory::WRITABLE;
            check!(f.iter().all(|e| e & user == 0 && e & rw == rw), "9/11 flags PML4 {:#x} PDPT {:#x} PD {:#x} PT {:#x}: user bit or not present / writable", f[0], f[1], f[2], f[3]);
            check!(f[3] & nx == nx, "9/11 the page is executable (PT {:#x})", f[3]);
            let i4 = ((LARGE_START >> 39) & 511) as usize;
            let space = crate::userspace::AddressSpace::new();
            check!(space.is_some(), "9/11 a new address space");
            let shared = space.as_ref().map(|s| s.pml4_entry(i4)) == Some(crate::memory::paging_pml4_entry(i4));
            drop(space);
            check!(shared && crate::memory::paging_pml4_entry(i4) != 0, "9/11 PML4[{}] not the same in a new process address space", i4);
            serial_println!("[LARGE TEST] 9/11 PML4[{}] shared with a new process; every level present, writable, no user bit; the page not executable PASS", i4);
        }

        // 10. In an interrupt the area says no: the PIT tick asks `wants` (no allocation there).
        {
            let l = layout(512 * 1024, 16);
            check!(wants(l), "10/11 in a task: 512 KiB would not go to the area");
            HOOK_RESULT.store(0, SeqCst);
            HOOK_ARMED.store(true, SeqCst);
            let ran = wait(1_000, || HOOK_RESULT.load(SeqCst) != 0);
            HOOK_ARMED.store(false, SeqCst);
            check!(ran, "10/11 the PIT hook did not run within 1 s");
            let r = HOOK_RESULT.load(SeqCst);
            check!(r & 16 != 0, "10/11 the hook did not run in an interrupt");
            check!(r & 15 == 1, "10/11 in the PIT interrupt 512 KiB would go to the area");
            serial_println!("[LARGE TEST] 10/11 the same 512 KiB: to the area in a task, not in the PIT interrupt (decision only, nothing allocated there) PASS");
        }

        // 11. A full table (limited so that 4 entries are free): the fifth block from the heap, one fallback;
        //     all back after; the limit off, the next block from the area again.
        {
            let l = layout(LARGE_MIN, 16);
            let before = state();
            let fb0 = fallbacks();
            // The limit ends at the 4th free entry (blocks someone else holds may sit before it).
            let limit = {
                let a = AREA.lock();
                a.slots.iter().enumerate().filter(|(_, s)| s.addr == 0).nth(3).map(|(i, _)| i + 1)
            };
            check!(limit.is_some(), "11/11 not 4 free table entries");
            SLOT_LIMIT.store(limit.unwrap_or(4), SeqCst);
            let mut ps = [core::ptr::null_mut::<u8>(); 5];
            for p in ps.iter_mut() {
                *p = unsafe { galloc(l) };
            }
            let fb1 = fallbacks();
            SLOT_LIMIT.store(0, SeqCst);
            let in_area = ps[..4].iter().all(|&p| !p.is_null() && contains(p as usize));
            let fifth_heap = !ps[4].is_null() && !contains(ps[4] as usize);
            for p in ps.iter().filter(|p| !p.is_null()) {
                unsafe { gdealloc(*p, l) };
            }
            let after = state();
            let next = unsafe { galloc(l) };
            let next_area = !next.is_null() && contains(next as usize);
            if !next.is_null() {
                unsafe { gdealloc(next, l) };
            }
            check!(in_area, "11/11 4 entries: not all four blocks from the area");
            check!(fifth_heap, "11/11 the fifth block not from the heap ({:#x})", ps[4] as usize);
            check!(fb1.0 == fb0.0 + 1 && fb1.1[Why::Table as usize] == fb0.1[Why::Table as usize] + 1, "11/11 fallbacks {} -> {}, by reason {:?} -> {:?}: one expected (table)", fb0.0, fb1.0, fb0.1, fb1.1);
            check!(after.0 == before.0 && after.1 == before.1 && after.2 == before.2, "11/11 not back: frames {} -> {}, pages {} -> {}, budget {} -> {}", before.0, after.0, before.1, after.1, before.2, after.2);
            check!(AREA.lock().slots.iter().all(|s| s.addr == 0 || !ps.contains(&(s.addr as *mut u8))), "11/11 a table entry of the four blocks left");
            check!(next_area, "11/11 the limit off: the next block not from the area ({:#x})", next as usize);
            serial_println!("[LARGE TEST] 11/11 a table of 4: four blocks from the area, the fifth from the heap (1 fallback, table); all back; the limit off, the next from the area PASS");
        }

        // After every case: the one budget equals the heap plus the area – a give-back lost or
        // doubled on any path of the area (2, 6, 8, 11) leaves a lasting difference.
        let matches = super::super::heap::budget_matches();
        check!(matches.is_ok(), "the budget at the end: {}", matches.err().unwrap_or_default());
        true
    }

    fn check_intact_and_free(p: *mut u8, l: Layout) {
        if !intact(p, LARGE_MIN, 0x33) {
            P_BAD.store(9999, SeqCst);
        }
        unsafe { gdealloc(p, l) };
    }
}

/// LARGE TEST – the large-block area (a self-test suite; also in the MEM phase,
/// tests/mem-mutants.sh).
#[cfg(selftest)]
pub fn self_test() {
    crate::serial_println!("[LARGE TEST] Starting the large-block area tests (blocks of 256 KiB and more)...");
    crate::selftest::begin();
    if test::run() {
        crate::selftest::pass();
    }
}
