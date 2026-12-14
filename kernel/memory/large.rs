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
// * Not here: allocations in an interrupt or with a spinlock held (they stay on the heap – no
//   page mapping there), alignment above 2 MiB, and memory a device reads or writes (DMA comes
//   only from frames: `dma_alloc`, `alloc_frames`).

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
/// Tests: mapping fails after this many pages (0 = never) – the rollback.
#[cfg(selftest)]
static FAIL_AFTER: AtomicU32 = AtomicU32::new(0);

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
    layout.size() >= LARGE_MIN
        && READY.load(Relaxed)
        && !crate::arch::x86_64::cpu::in_interrupt()
        && crate::arch::x86_64::cpu::preempt_count() == 0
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
pub fn alloc(layout: Layout) -> *mut u8 {
    let size = layout.size();
    let align = layout.align();
    if size == 0 || align > MAX_ALIGN {
        return core::ptr::null_mut();
    }
    let pages = pages_of(size);
    let bytes = pages * PAGE as usize;
    // The one budget: the heap's blocks plus the large ones within the heap's maximum.
    let before = USED.fetch_add(bytes, Relaxed);
    if super::heap::heap_used().saturating_add(before).saturating_add(bytes) > super::heap::HEAP_MAX_SIZE {
        USED.fetch_sub(bytes, Relaxed);
        return core::ptr::null_mut();
    }
    let guard = if cfg!(mem_mutant = "noguard") { 0 } else { 1 };
    let align_pages = if cfg!(mem_mutant = "noalign") { 1 } else { (align / PAGE as usize).max(1) };
    let run_len = pages + 2 * guard;
    let placed = {
        let mut a = AREA.lock();
        LOCK_CPU.store(crate::arch::x86_64::cpu::id() as u32 + 1, Relaxed);
        let found = find_run(&a, run_len, guard, align_pages).and_then(|start| a.slots.iter().position(|s| s.addr == 0).map(|i| (start, i)));
        let r = found.map(|(start, i)| {
            set_run(&mut a, start, run_len, true);
            a.free_pages -= run_len;
            a.cursor = (start + run_len) % PAGES;
            let addr = LARGE_START + ((start + guard) as u64) * PAGE;
            a.slots[i] = Slot { addr, pages: pages as u32, size, align, run_start: start as u32, run_len: run_len as u32, freeing: false };
            (i, addr)
        });
        LOCK_CPU.store(0, Relaxed);
        r
    };
    let Some((slot, addr)) = placed else {
        USED.fetch_sub(bytes, Relaxed);
        return core::ptr::null_mut();
    };
    // Frames and page table entries without the area lock (map_page takes the frame allocator
    // for a new page table, interrupts off for a moment).
    let flags = super::paging::kernel_data_flags();
    for k in 0..pages {
        #[cfg(selftest)]
        let fail = FAIL_AFTER.load(Relaxed) != 0 && k as u32 >= FAIL_AFTER.load(Relaxed);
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
            return core::ptr::null_mut();
        }
    }
    GIVEN.fetch_add(1, Relaxed);
    PEAK.fetch_max(USED.load(Relaxed), Relaxed);
    addr as *mut u8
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
            check!(!p.is_null(), "1/9 8 MiB: refused");
            check!(contains(p as usize), "1/9 8 MiB: at {:#x}, not in the large-block area (taken from the heap)", p as usize);
            let pages = (8 << 20) / PAGE as usize;
            check!((0..pages).all(|k| mapped(p as u64 + k as u64 * PAGE)), "1/9 8 MiB: a page not mapped");
            fill(p, 8 << 20, 0x41);
            check!(intact(p, 8 << 20, 0x41), "1/9 8 MiB: the pattern did not come back");
            unsafe { gdealloc(p, l) };
            serial_println!("[LARGE TEST] 1/9 8 MiB from the large-block area at {:#x}: {} pages mapped one by one, written and read in full PASS", p as usize, pages);
        }

        // 2. Cleanup: frames, range and budget back exactly; the pages unmapped.  A block stays
        //    alive meanwhile, so the budget is not 0 (a double give-back shows).
        {
            let keep_l = layout(LARGE_MIN, 16);
            let keep = unsafe { galloc(keep_l) };
            check!(!keep.is_null() && contains(keep as usize), "2/9 the block kept alive: not from the area");
            let before = state();
            let l = layout(1 << 20, 16);
            let p = unsafe { galloc(l) };
            check!(!p.is_null() && contains(p as usize), "2/9 1 MiB: not from the area");
            let during = state();
            check!(during.0 == before.0 + 256 && during.2 == before.2 + (1 << 20), "2/9 1 MiB taken: frames {} -> {}, budget {} -> {}", before.0, during.0, before.2, during.2);
            unsafe { gdealloc(p, l) };
            let after = state();
            check!(after.0 == before.0, "2/9 frames not back: {} before, {} after (a frame kept)", before.0, after.0);
            check!(after.1 == before.1, "2/9 pages of the area not back: {} before, {} after", before.1, after.1);
            check!(after.2 == before.2, "2/9 the budget not back: {} B before, {} B after (counted off twice?)", before.2, after.2);
            check!((0..256).all(|k| !mapped(p as u64 + k * PAGE)), "2/9 a page still mapped after free");
            unsafe { gdealloc(keep, keep_l) };
            serial_println!("[LARGE TEST] 2/9 1 MiB freed: 256 frames, the range and the budget back exactly, every page unmapped PASS");
        }

        // 3. Guard pages before and after two blocks taken one after the other.
        {
            let l = layout(LARGE_MIN, 16);
            let a = unsafe { galloc(l) };
            let b = unsafe { galloc(l) };
            check!(!a.is_null() && !b.is_null() && contains(a as usize) && contains(b as usize), "3/9 two blocks: not from the area");
            let (a, b) = (a as u64, b as u64);
            let pages = (LARGE_MIN as u64) / PAGE;
            check!(
                !mapped(a - PAGE) && !mapped(a + pages * PAGE) && !mapped(b - PAGE) && !mapped(b + pages * PAGE),
                "3/9 guard pages: before A {}, after A {}, before B {}, after B {} (true = mapped)",
                mapped(a - PAGE),
                mapped(a + pages * PAGE),
                mapped(b - PAGE),
                mapped(b + pages * PAGE)
            );
            unsafe {
                gdealloc(a as *mut u8, l);
                gdealloc(b as *mut u8, l);
            }
            serial_println!("[LARGE TEST] 3/9 guard pages: the page before and after each of two neighbouring blocks unmapped PASS");
        }

        // 4. Written on another CPU, freed here: that CPU answers the shootdown, no frame back early.
        if n > 1 {
            let l = layout(LARGE_MIN, 16);
            let mut ok = false;
            let mut tries = 0;
            while !ok && tries < 5 {
                tries += 1;
                let p = unsafe { galloc(l) };
                check!(!p.is_null() && contains(p as usize), "4/9 block: not from the area");
                W_ADDR.store(p as u64, SeqCst);
                W_DONE.store(false, SeqCst);
                W_STOP.store(false, SeqCst);
                W_EXITED.store(false, SeqCst);
                check!(crate::sched::spawn("t-largew", writer_task, 0).is_ok(), "4/9 spawn");
                if !wait(5_000, || W_DONE.load(SeqCst)) {
                    W_STOP.store(true, SeqCst);
                    check!(false, "4/9 the writer did not finish");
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
                check!(wait(12_000, || W_EXITED.load(SeqCst)), "4/9 the writer did not end");
                let (_, _, _, early1, locked1) = stats();
                check!(P_BAD.load(SeqCst) != 9999, "4/9 CPU {} wrote the block, but answered no shootdown when it was freed", w);
                check!(early1 == early0 && locked1 == locked0, "4/9 frames handed back before the shootdown: {}, shootdowns with the area lock held: {}", early1 - early0, locked1 - locked0);
            }
            check!(ok, "4/9 the writer ran on this CPU in {} tries", tries);
            serial_println!("[LARGE TEST] 4/9 written on CPU {}, freed on another: that CPU answered the shootdown, every frame back after it PASS", W_CPU.load(SeqCst));
        } else {
            serial_println!("[LARGE TEST] 4/9 shootdown skipped (1 CPU) PASS");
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
                check!(crate::sched::spawn("t-largep", parallel_task, k).is_ok(), "5/9 spawn");
            }
            check!(wait(30_000, || P_DONE.load(SeqCst) == 4), "5/9 the tasks did not finish");
            let after = state();
            check!(P_BAD.load(SeqCst) == 0, "5/9 {} blocks with another's pattern or outside the area", P_BAD.load(SeqCst));
            check!(P_OPS.load(SeqCst) > 0, "5/9 no block taken");
            check!(after.0 == before.0 && after.1 == before.1 && after.2 == before.2, "5/9 not back after the tasks: frames {} -> {}, pages {} -> {}, budget {} -> {}", before.0, after.0, before.1, after.1, before.2, after.2);
            check!(after.3 == before.3, "5/9 {} frames handed back before their shootdown was over", after.3 - before.3);
            check!(after.4 == before.4, "5/9 {} shootdowns with the area lock held", after.4 - before.4);
            serial_println!(
                "[LARGE TEST] 5/9 4 tasks, 2 s: {} blocks of 256 KiB - 2 MiB taken and given back on CPUs {:#b}, every pattern intact, frames, range and budget back, no frame before its shootdown PASS",
                P_OPS.load(SeqCst),
                P_CPUS.load(SeqCst)
            );
        }

        // 6. Mapping fails in the middle: everything taken so far goes back.
        {
            let before = state();
            FAIL_AFTER.store(5, SeqCst);
            let p = alloc(layout(1 << 20, 16));
            FAIL_AFTER.store(0, SeqCst);
            let after = state();
            check!(p.is_null(), "6/9 a block given although its mapping failed");
            check!(after.0 == before.0 && after.1 == before.1 && after.2 == before.2, "6/9 not rolled back after a failed mapping: frames {} -> {}, pages {} -> {}, budget {} -> {}", before.0, after.0, before.1, after.1, before.2, after.2);
            serial_println!("[LARGE TEST] 6/9 mapping failed after 5 of 256 pages: refused, the 5 frames, the range and the budget back PASS");
        }

        // 7. With a spinlock held the block comes from the heap (no page mapping there).
        {
            static HOLD: crate::sched::spin::SpinLock<u32> = crate::sched::spin::SpinLock::new("t-large", crate::sched::spin::level::TEST_OUTER, 0);
            let l = layout(512 * 1024, 16);
            let p = {
                let _g = HOLD.lock();
                unsafe { galloc(l) }
            };
            check!(!p.is_null(), "7/9 512 KiB with a spinlock held: refused");
            let from_area = contains(p as usize);
            unsafe { gdealloc(p, l) };
            check!(!from_area, "7/9 512 KiB with a spinlock held came from the area (pages mapped with a lock held)");
            serial_println!("[LARGE TEST] 7/9 with a spinlock held a 512 KiB block comes from the heap PASS");
        }

        // 8. Sizes off the page and alignments: 16 B, 4 KiB, 2 MiB; above 2 MiB refused.
        {
            for (size, align) in [(300 * 1024 + 1, 16), (1 << 20, 4096), (3 * (1 << 20) + 100, 2 << 20), (LARGE_MIN, 2 << 20)] {
                let l = layout(size, align);
                let p = unsafe { galloc(l) };
                check!(!p.is_null() && contains(p as usize), "8/9 {} B align {}: not from the area", size, align);
                let a = p as u64;
                let end = a + (size as u64).div_ceil(PAGE) * PAGE;
                check!(a % align as u64 == 0, "8/9 {} B align {}: at {:#x}", size, align, a);
                check!(!mapped(a - PAGE) && !mapped(end), "8/9 {} B align {}: a guard page mapped", size, align);
                fill(p, size, 0x66);
                check!(intact(p, size, 0x66), "8/9 {} B align {}: the pattern", size, align);
                unsafe { gdealloc(p, l) };
            }
            check!(alloc(layout(LARGE_MIN, 4 << 20)).is_null(), "8/9 align 4 MiB given");
            serial_println!("[LARGE TEST] 8/9 300 KiB + 1 B, 1 MiB at 4 KiB, 3 MiB + 100 B and 256 KiB at 2 MiB: aligned, guard pages unmapped; align 4 MiB refused PASS");
        }

        // 9. The area's page tables: kernel only (no user bit at any level), data not executable,
        //    the same PML4 entry in a new process address space.
        {
            let l = layout(LARGE_MIN, 16);
            let p = unsafe { galloc(l) };
            check!(!p.is_null() && contains(p as usize), "9/9 block: not from the area");
            let f = crate::memory::paging_entry_flags(p as u64);
            let nx = crate::memory::nx_flag();
            unsafe { gdealloc(p, l) };
            let Some(f) = f else {
                serial_println!("[LARGE TEST] FAIL: 9/9 a level of the page tables missing");
                return false;
            };
            let user = crate::memory::USER;
            let rw = crate::memory::PRESENT | crate::memory::WRITABLE;
            check!(f.iter().all(|e| e & user == 0 && e & rw == rw), "9/9 flags PML4 {:#x} PDPT {:#x} PD {:#x} PT {:#x}: user bit or not present / writable", f[0], f[1], f[2], f[3]);
            check!(f[3] & nx == nx, "9/9 the page is executable (PT {:#x})", f[3]);
            let i4 = ((LARGE_START >> 39) & 511) as usize;
            let space = crate::user::AddressSpace::new();
            check!(space.is_some(), "9/9 a new address space");
            let shared = space.as_ref().map(|s| s.pml4_entry(i4)) == Some(crate::memory::paging_pml4_entry(i4));
            drop(space);
            check!(shared && crate::memory::paging_pml4_entry(i4) != 0, "9/9 PML4[{}] not the same in a new process address space", i4);
            serial_println!("[LARGE TEST] 9/9 PML4[{}] shared with a new process; every level present, writable, no user bit; the page not executable PASS", i4);
        }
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
