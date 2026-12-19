// Kernel heap.
//
// * Virtual area: HEAP_START .. HEAP_START + HEAP_MAX_SIZE
//   (PML4[384], away from the direct map in PML4[256..384) and the recursive slot).
// * Pages come from the frame allocator and are mapped with map_page.
// * The heap grows on demand (alloc without room -> we map more pages).
// * It also shrinks – when more than SHRINK_AT of free space accumulates
//   at the end of the heap, pages above (end of the last used block +
//   SHRINK_KEEP) are unmapped and the frames go back to the frame allocator.
//   Never below INITIAL_SIZE.  The SHRINK_KEEP margin prevents constant
//   mapping/unmapping for allocations right at the boundary.
// * Algorithm: free-block list sorted by address, first-fit,
//   neighbours coalesced on free.  List nodes live inside the free
//   blocks themselves, so allocations have no headers.
//
// Concurrency: alloc/dealloc run with interrupts disabled (an IRQ handler
// may allocate), under a dedicated IrqSpinLock (level HEAP): the heap works
// without the Big Kernel Lock, on many CPUs at once.  Inside: the frame allocator
// (its own lock), map_page in the heap area (PML4[384] – the tables of this
// area are changed only by the heap, under its lock) and TLB shootdown when
// shrinking (CPUs waiting for the heap lock acknowledge shootdowns in their spin loop).

use core::alloc::{GlobalAlloc, Layout};
use core::ptr;

use crate::sched::spin::{level, IrqSpinLock};
use crate::serial_println;

use super::{alloc_frame, free_frame, map_page, unmap_page};

const PAGE_SIZE: usize = 4096;

pub const HEAP_START: usize = 0xffff_c000_0000_0000;
pub const HEAP_MAX_SIZE: usize = 64 * 1024 * 1024;

const INITIAL_SIZE: usize = 128 * 1024;
const GROW_MIN: usize = 128 * 1024;
const SHRINK_AT: usize = 512 * 1024;
const SHRINK_KEEP: usize = 128 * 1024;

// Every block (free or used) has a size divisible by 16 and an address divisible
// by 16; a free block can hold a Node.
const MIN_BLOCK: usize = 16;

#[repr(C)]
struct Node {
    size: usize,
    next: *mut Node,
}

struct Heap {
    ready: bool,
    head: *mut Node,
    mapped_end: usize, // exclusive
    used: usize,       // bytes in used blocks (after rounding)
}

fn align_up(value: usize, align: usize) -> usize {
    (value + align - 1) & !(align - 1)
}

/// Block size for a Layout – ONE rule regardless of the CPU lists:
/// small blocks (<= MAX_CLASS, alignment <= 16) are always rounded up to a class
/// (power of 2), so a block taken from the heap before `enable_cpu_caches` and returned
/// to a CPU list afterwards (or the other way round) has the same size.  Otherwise 80 B
/// taken as 80 and returned as class 128 would overwrite its neighbour.
fn block_size(layout: Layout) -> usize {
    match class_of(layout) {
        Some((_, size)) => size,
        None => align_up(layout.size().max(MIN_BLOCK), MIN_BLOCK),
    }
}

fn block_align(layout: Layout) -> usize {
    layout.align().max(MIN_BLOCK)
}

impl Heap {
    const fn empty() -> Self {
        Heap {
            ready: false,
            head: ptr::null_mut(),
            mapped_end: HEAP_START,
            used: 0,
        }
    }

    /// Returns the node in which the freed block lies after coalescing.
    unsafe fn insert_free(&mut self, addr: usize, size: usize) -> *mut Node {
        unsafe {
            let mut prev: *mut Node = ptr::null_mut();
            let mut cur = self.head;
            while !cur.is_null() && (cur as usize) < addr {
                prev = cur;
                cur = (*cur).next;
            }

            // Double-free / corruption detection: the block must not overlap
            // its neighbours.
            if !prev.is_null() && prev as usize + (*prev).size > addr {
                panic!("heap: overlapping free (double free?) at {:#x}", addr);
            }
            if !cur.is_null() && addr + size > cur as usize {
                panic!("heap: overlapping free (double free?) at {:#x}", addr);
            }

            let node = addr as *mut Node;
            (*node).size = size;
            (*node).next = cur;
            if prev.is_null() {
                self.head = node;
            } else {
                (*prev).next = node;
            }

            // merge with the next one
            if !cur.is_null() && addr + (*node).size == cur as usize {
                (*node).size += (*cur).size;
                (*node).next = (*cur).next;
            }

            // merge with the previous one
            if !prev.is_null() && prev as usize + (*prev).size == addr {
                (*prev).size += (*node).size;
                (*prev).next = (*node).next;
                return prev;
            }
            node
        }
    }

    unsafe fn alloc_from_list(&mut self, size: usize, align: usize) -> *mut u8 {
        unsafe {
            let mut prev: *mut Node = ptr::null_mut();
            let mut cur = self.head;

            while !cur.is_null() {
                let region_start = cur as usize;
                let region_end = region_start + (*cur).size;
                let next = (*cur).next;

                let alloc_start = align_up(region_start, align);
                let fits = match alloc_start.checked_add(size) {
                    Some(alloc_end) => alloc_end <= region_end,
                    None => false,
                };

                if fits {
                    let alloc_end = alloc_start + size;
                    // Both pieces are multiples of 16, so if they exist
                    // they can hold a Node.
                    let front = alloc_start - region_start;
                    let back = region_end - alloc_end;

                    let mut link = next;
                    if back > 0 {
                        let n = alloc_end as *mut Node;
                        (*n).size = back;
                        (*n).next = link;
                        link = n;
                    }
                    if front > 0 {
                        let n = region_start as *mut Node;
                        (*n).size = front;
                        (*n).next = link;
                        link = n;
                    }
                    if prev.is_null() {
                        self.head = link;
                    } else {
                        (*prev).next = link;
                    }

                    self.used += size;
                    USED.store(self.used, core::sync::atomic::Ordering::Release);
                    #[cfg(selftest)]
                    super::heapacct::on_used(self.used + super::large::used());
                    return alloc_start as *mut u8;
                }

                prev = cur;
                cur = next;
            }

            ptr::null_mut()
        }
    }

    /// Maps `bytes` (rounded up to pages) at the end of the heap and adds them to
    /// the free-block list.  All or nothing.
    unsafe fn grow(&mut self, bytes: usize) -> bool {
        let want = align_up(bytes.max(GROW_MIN), PAGE_SIZE);
        let min = align_up(bytes, PAGE_SIZE);
        let limit = HEAP_START + HEAP_MAX_SIZE;

        let grow_by = if self.mapped_end + want <= limit {
            want
        } else if self.mapped_end + min <= limit {
            min
        } else {
            return false;
        };

        let start = self.mapped_end;
        let pages = grow_by / PAGE_SIZE;

        for i in 0..pages {
            let va = (start + i * PAGE_SIZE) as u64;
            let ok = match alloc_frame() {
                Some(frame) => {
                    if map_page(va, frame, super::kernel_data_flags()) {
                        true
                    } else {
                        free_frame(frame);
                        false
                    }
                }
                None => false,
            };

            if !ok {
                // Roll back the pages mapped so far.
                for j in 0..i {
                    let va = (start + j * PAGE_SIZE) as u64;
                    if let Some(frame) = unmap_page(va) {
                        free_frame(frame);
                    }
                }
                return false;
            }
        }

        self.mapped_end = start + grow_by;
        unsafe {
            self.insert_free(start, grow_by);
        }
        true
    }

    /// Unmaps the free tail of the heap when it is larger than SHRINK_AT.
    /// `last` – the free node ending at the end of the heap (passed in so the
    /// whole list does not have to be walked on EVERY free).
    unsafe fn shrink(&mut self, last: *mut Node) {
        // With multiple CPUs pages are returned too – unmap_range_free does a
        // TLB shootdown before the frames go back to the allocator (previously
        // the heap only grew under SMP).
        unsafe {
            let start = last as usize;
            let end = start + (*last).size;
            if end != self.mapped_end || (*last).size < SHRINK_AT {
                return;
            }

            let new_end = (align_up(start, PAGE_SIZE) + SHRINK_KEEP).max(HEAP_START + INITIAL_SIZE);
            if new_end >= self.mapped_end {
                return;
            }
            // First shorten the block (the node sits at the start of the block, below
            // new_end), then release the pages.
            (*last).size = new_end - start;
            let pages = (self.mapped_end - new_end) / PAGE_SIZE;
            let n = super::unmap_range_free(new_end as u64, self.mapped_end as u64);
            if n != pages {
                panic!("heap: {} of {} pages at {:#x} were mapped", n, pages, new_end);
            }
            self.mapped_end = new_end;
        }
    }

    unsafe fn allocate(&mut self, layout: Layout) -> *mut u8 {
        if !self.ready {
            return ptr::null_mut();
        }

        let size = block_size(layout);
        let align = block_align(layout);
        #[cfg(selftest)]
        if size >= watch::LARGE {
            note_large_look(self);
        }
        // One budget with the large blocks (memory/large.rs): taken before the block is looked
        // for, given back if none is found – never above the maximum, not even for a moment.
        if !budget_take(size) {
            self.report_failure(size);
            return ptr::null_mut();
        }
        let p = unsafe { self.allocate_room(size, align) };
        if p.is_null() {
            budget_give(size);
        }
        p
    }

    /// The block for `allocate` once its budget is taken: from the free list, or after the
    /// heap grows; null if neither (the caller gives the budget back).
    unsafe fn allocate_room(&mut self, size: usize, align: usize) -> *mut u8 {
        unsafe {
            let p = self.alloc_from_list(size, align);
            if !p.is_null() {
                return p;
            }

            let need = if align > MIN_BLOCK { size + align } else { size };
            // A free block at the very end joins the new pages (insert_free merges them), so
            // only the rest has to be mapped – otherwise a large block could be refused with
            // its room half free at the top of the heap.
            let tail = self.free_tail();
            if !self.grow(need.saturating_sub(tail).max(PAGE_SIZE)) {
                self.report_failure(size);
                return ptr::null_mut();
            }
            let mut p = self.alloc_from_list(size, align);
            // A stricter alignment may not fit the merged block: map the whole size once more.
            if p.is_null() && self.grow(need) {
                p = self.alloc_from_list(size, align);
            }
            if p.is_null() {
                self.report_failure(size);
            }
            p
        }
    }

    /// The size of the free block that ends at `mapped_end` (0 – none).
    fn free_tail(&self) -> usize {
        let mut n = self.head;
        let mut tail = 0;
        // SAFETY: the list is ours (under HEAP_LOCK), nodes live in mapped free blocks.
        unsafe {
            while !n.is_null() {
                if n as usize + (*n).size == self.mapped_end {
                    tail = (*n).size;
                }
                n = (*n).next;
            }
        }
        tail
    }

    /// A refused allocation (an infallible one panics next – no fallible Box / Arc): what the
    /// heap looked like, so the log says whether it was full or only broken into pieces.
    fn report_failure(&self, size: usize) {
        // Fallible callers (try_reserve) end here too: a size that could never fit is not
        // reported, of the rest the first 16.
        static SHOWN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
        if size > HEAP_MAX_SIZE - self.used || SHOWN.fetch_add(1, core::sync::atomic::Ordering::Relaxed) >= 16 {
            return;
        }
        let (mut count, mut free, mut largest) = (0usize, 0usize, 0usize);
        let mut n = self.head;
        // SAFETY: as in free_tail.
        unsafe {
            while !n.is_null() {
                count += 1;
                free += (*n).size;
                largest = largest.max((*n).size);
                n = (*n).next;
            }
        }
        serial_println!(
            "[HEAP] allocation of {} bytes failed: used {} KiB (+ {} KiB of large blocks), mapped {} of {} KiB, {} free blocks ({} KiB, the largest {} KiB, at the end {} KiB)",
            size,
            self.used / 1024,
            super::large::used() / 1024,
            (self.mapped_end - HEAP_START) / 1024,
            HEAP_MAX_SIZE / 1024,
            count,
            free / 1024,
            largest / 1024,
            self.free_tail() / 1024
        );
    }

    unsafe fn deallocate(&mut self, p: *mut u8, layout: Layout) {
        let size = block_size(layout);
        let addr = p as usize;

        if addr < HEAP_START || addr + size > self.mapped_end || addr % MIN_BLOCK != 0 {
            panic!("heap: dealloc of foreign pointer {:#x}", addr);
        }

        self.used -= size;
        USED.store(self.used, core::sync::atomic::Ordering::Release);
        #[cfg(selftest)]
        super::heapacct::on_used(self.used + super::large::used());
        unsafe {
            let node = self.insert_free(addr, size);
            if node as usize + (*node).size == self.mapped_end && (*node).size >= SHRINK_AT {
                self.shrink(node);
            }
        }
        // The block is back on the free list (or unmapped): only now its budget.
        budget_give(size);
    }
}

// Free-list nodes are raw pointers into heap memory – the whole thing is
// protected by HEAP_LOCK.
unsafe impl Send for Heap {}

pub struct KernelHeap;

/// `Heap.used`, readable without the heap lock (`reserve` on syscall paths).
static USED: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

// ------------------------------------------------------------
// The one budget: the heap's blocks plus the large blocks (memory/large.rs)
// ------------------------------------------------------------
//
// Bytes the heap's blocks (the same `size` as `Heap.used`, blocks in the CPU lists included) and
// the large blocks (their pages) take, within HEAP_MAX_SIZE.  Both take before they place a
// block and give back only after the block's resources are free again.  The take is one
// compare-exchange loop, so two CPUs can never both get the last bytes and the count is never
// above the maximum, not even for a moment.  `Heap.used` and `large::USED` stay for the
// measurement; at a quiet moment BUDGET = heap USED + large USED (MEM TEST, LARGE TEST).

static BUDGET: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
/// The most the budget ever held (tests: never above HEAP_MAX_SIZE).
static BUDGET_PEAK: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
/// Gives back of more than was taken (a double give-back): restored and counted.
static BUDGET_UNDERFLOW: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Takes `bytes` of the budget, or false when that would pass HEAP_MAX_SIZE.
pub fn budget_take(bytes: usize) -> bool {
    use core::sync::atomic::Ordering::{AcqRel, Acquire, Relaxed};
    let mut cur = BUDGET.load(Acquire);
    loop {
        // No overflow: cur never exceeds the maximum.
        if bytes > HEAP_MAX_SIZE - cur.min(HEAP_MAX_SIZE) {
            return false;
        }
        match BUDGET.compare_exchange_weak(cur, cur + bytes, AcqRel, Acquire) {
            Ok(_) => {
                BUDGET_PEAK.fetch_max(cur + bytes, Relaxed);
                return true;
            }
            Err(now) => cur = now,
        }
    }
}

/// Gives `bytes` back – after the block's resources are free.  More than is taken (a double
/// give-back) is restored and counted; a self-test kernel stops with its name.
pub fn budget_give(bytes: usize) {
    use core::sync::atomic::Ordering::{AcqRel, Relaxed};
    let prev = BUDGET.fetch_sub(bytes, AcqRel);
    if prev < bytes {
        BUDGET.fetch_add(bytes, AcqRel);
        BUDGET_UNDERFLOW.fetch_add(1, Relaxed);
        #[cfg(selftest)]
        panic!("heap: budget given back below zero ({} B back, {} B taken)", bytes, prev);
    }
}

/// (the budget now, its peak, give-backs below zero) – tests and `[MEM]`.
#[cfg_attr(not(selftest), allow(dead_code))]
pub fn budget() -> (usize, usize, u64) {
    use core::sync::atomic::Ordering::{Acquire, Relaxed};
    (BUDGET.load(Acquire), BUDGET_PEAK.load(Relaxed), BUDGET_UNDERFLOW.load(Relaxed))
}

/// Tests: BUDGET = heap USED + large USED, read as BUDGET → heap → large → BUDGET (stable when
/// both BUDGET reads agree), up to 10 tries 1 ms apart.  Ok on a stable equal read; Err with the
/// numbers when every stable read differed; Err "no stable read" when none was stable.
#[cfg(selftest)]
pub fn budget_matches() -> Result<(), alloc::string::String> {
    use core::sync::atomic::Ordering::Acquire;
    let mut differ = None;
    for k in 0..10 {
        let b1 = BUDGET.load(Acquire);
        let h = USED.load(Acquire);
        let l = super::large::used();
        let b2 = BUDGET.load(Acquire);
        if b1 == b2 {
            if b1 == h + l {
                return Ok(());
            }
            differ = Some((b1, h, l));
        }
        if k < 9 {
            crate::time::sleep_ms(1);
        }
    }
    Err(match differ {
        Some((b, h, l)) => alloc::format!("budget {} B ≠ heap {} B + large {} B", b, h, l),
        None => alloc::string::String::from("no stable read of the budget in 10 tries"),
    })
}

/// The part of the heap only the kernel itself may fill: programs are refused
/// (ERROR_OUT_OF_MEMORY) before the heap gets this close to its maximum, so the
/// kernel's own allocations – the scheduler, waking tasks, process exit, interrupt
/// handling – always find room.  An empty heap is a kernel panic (a stable Rust
/// toolchain has no fallible `Box` / `Arc`), so this margin is what keeps a program
/// from crashing the system by filling the heap.
pub const KERNEL_RESERVE: usize = 8 * 1024 * 1024;

// ------------------------------------------------------------
// Reservations: room promised before the work starts
// ------------------------------------------------------------
//
// A look at `used` alone sees only this moment: many callers may each see "there is room" and
// then all allocate.  A reservation counts the bytes as taken until its ticket is dropped: the check
// and the addition are one compare-exchange loop on RESERVED, so two callers can never both get
// the same last bytes.  A reservation allocates nothing – the allocator works as before; while
// the holder allocates, its blocks are in `used` AND still in RESERVED (counted twice, on the
// safe side) until the ticket goes.  Users: every gated syscall (user/heapgate.rs – its quota
// from abi/abi.toml) and the DeSoFS cache index growing (BlockCache::grow).

/// Bytes promised by live tickets.
static RESERVED: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
/// Tickets given back more than taken (a bug; selftest checks it stays 0).
static RESERVE_UNDERFLOW: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// `bytes` of heap promised; given back exactly once, when the ticket is dropped.
#[must_use = "dropping the ticket gives the reservation back at once"]
pub struct HeapTicket {
    bytes: usize,
}

impl HeapTicket {
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

impl Drop for HeapTicket {
    fn drop(&mut self) {
        use core::sync::atomic::Ordering;
        let b = self.bytes;
        // Never below 0: a ticket given back that was not counted is a bug, counted (and
        // RESERVED left as it is – the other holders' bytes stay promised).
        if RESERVED.fetch_update(Ordering::AcqRel, Ordering::Acquire, |r| r.checked_sub(b)).is_err() {
            RESERVE_UNDERFLOW.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Promises `bytes` if the heap (blocks in use, the CPU lists counted as free) plus everything
/// already promised plus `bytes` stays below its maximum minus the kernel reserve.
///
/// The order matters: first the bytes go into RESERVED, then `used` is read and checked, and
/// on failure the bytes come out again.  Reading `used` first and adding afterwards had a hole:
/// a caller preempted between the two could check against an old `used` – meanwhile another
/// holder allocated its bytes and dropped its ticket (RESERVED down, its blocks still in use) –
/// and get room that was gone.  Now a holder always allocates before it drops its ticket, and
/// the drop is a release on RESERVED; whoever adds to RESERVED after it (acquire) and only
/// then reads `used` sees those allocations.  Two callers at the edge may both see each other's
/// bytes and both be refused – on the safe side, only next to the limit.
/// The same steps, one load at a time (add to RESERVED, read `used`, read the CPU lists,
/// check, roll back), are the model in tests/memhost.rs (part 6, `reservation_model`): every
/// interleaving of three callers and an allocating holder keeps used + promised within the
/// limit, and the two broken orders are caught – change one, change the other.
/// Known approximation: the CPU lists' bytes are summed without a lock (a few loads); they
/// are bounded by the lists' size limits, far below the 8 MiB reserve.
pub fn reserve(bytes: usize) -> Option<HeapTicket> {
    use core::sync::atomic::Ordering;
    let before = RESERVED.fetch_update(Ordering::AcqRel, Ordering::Acquire, |r| r.checked_add(bytes)).ok()?;
    #[cfg(selftest)]
    let promised_before = before;
    // Mutant (MEM TEST 4/5 must catch it): the check forgets what is already promised.
    #[cfg(mem_mutant = "noreserve")]
    let before = 0;
    let used = USED.load(Ordering::Acquire).saturating_sub(cached_bytes()) + super::large::used();
    let fits = used
        .checked_add(before)
        .and_then(|t| t.checked_add(bytes))
        .and_then(|t| t.checked_add(KERNEL_RESERVE))
        .is_some_and(|t| t <= HEAP_MAX_SIZE);
    if fits {
        RESERVED_MAX.fetch_max(before + bytes, Ordering::Relaxed);
        // MEM TEST 4/5: the heap in use plus everything promised at a grant – never above the
        // line, unless the check is broken (mutant `noreserve`).
        #[cfg(selftest)]
        COMMIT_MAX.fetch_max(used + promised_before + bytes, Ordering::Relaxed);
        Some(HeapTicket { bytes })
    } else {
        // Out again (never below 0: these bytes were added just above).
        let _ = RESERVED.fetch_update(Ordering::AcqRel, Ordering::Acquire, |r| r.checked_sub(bytes));
        None
    }
}

/// MEM TEST: the highest `used + promised` at a grant since the last reset.
#[cfg(selftest)]
static COMMIT_MAX: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

#[cfg(selftest)]
pub fn commit_max_reset() -> usize {
    COMMIT_MAX.swap(0, core::sync::atomic::Ordering::Relaxed)
}

/// The line every grant must stay under: the heap's maximum minus the kernel reserve.
#[cfg_attr(not(selftest), allow(dead_code))]
pub const GATE_LINE: usize = HEAP_MAX_SIZE - KERNEL_RESERVE;

/// The most promised at once (tests, `[RESULT-MEM]` `reserved_max_kib`).
static RESERVED_MAX: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

#[cfg_attr(not(selftest), allow(dead_code))]
pub fn reserved_max() -> usize {
    RESERVED_MAX.load(core::sync::atomic::Ordering::Relaxed)
}

/// Mutant `doublerelease` (MEM TEST 5/5 must catch it): the bytes of a ticket given back once
/// more – never below 0, a give-back that does not fit is counted as `underflow`.
#[cfg(mem_mutant = "doublerelease")]
pub fn release_again(bytes: usize) {
    use core::sync::atomic::Ordering;
    if RESERVED.fetch_update(Ordering::AcqRel, Ordering::Acquire, |r| r.checked_sub(bytes)).is_err() {
        RESERVE_UNDERFLOW.fetch_add(1, Ordering::Relaxed);
    }
}

/// Heap blocks in use, the CPU lists counted as free – tests.
#[cfg_attr(not(selftest), allow(dead_code))]
pub fn in_use() -> usize {
    USED.load(core::sync::atomic::Ordering::Acquire).saturating_sub(cached_bytes()) + super::large::used()
}

/// Heap blocks in use (the CPU lists counted as free) plus everything promised – tests.
#[cfg_attr(not(selftest), allow(dead_code))]
pub fn committed() -> usize {
    use core::sync::atomic::Ordering;
    USED.load(Ordering::Acquire)
        .saturating_sub(cached_bytes())
        .saturating_add(super::large::used())
        .saturating_add(RESERVED.load(Ordering::Acquire))
}

/// (bytes promised now, tickets given back too often) – tests and reports.
#[cfg_attr(not(selftest), allow(dead_code))]
pub fn reserved() -> (usize, usize) {
    use core::sync::atomic::Ordering;
    (RESERVED.load(Ordering::Relaxed), RESERVE_UNDERFLOW.load(Ordering::Relaxed))
}

static HEAP_LOCK: IrqSpinLock<Heap> = IrqSpinLock::new("heap", level::HEAP, Heap::empty());

// ------------------------------------------------------------
// Per-CPU free-block lists
// ------------------------------------------------------------
//
// On a 16-CPU machine under stress: ~70 million waits on the `heap` lock,
// 11 µs on average – 83% of all CPU time spent spinning.  The free-block
// list is walked under the lock on every alloc and (twice then)
// on every dealloc, and the kernel allocates in every syscall (paths, buffers).
//
// Small blocks (up to 32 KiB, alignment <= 16) have classes 16, 32, ..., 2048, ..., 32768.
// Each CPU keeps a free-block list per class (the node lives in the
// block itself); alloc / dealloc is a pop / push on this CPU's list with
// interrupts disabled (interrupts allocate too) – no lock.  An empty list
// = one visit under the heap lock for a batch of blocks; a too-long one = half goes back
// to the heap at once.  A block may go back to a different CPU's list than the one it
// came from – the class follows from the Layout, so the size matches.
// Blocks on the lists count as used in the heap (`used`).

// Classes include 4, 8, 16, 32 KiB too.  Measurement (stress):
// 89% of slow-path allocations (global list under the `heap` lock) were blocks of
// 2–8 KiB, another 7% – 16–32 KiB (tasks, buffers, ELF on spawn).
const CLASSES: usize = 12; // 16, 32, ..., 2048, 4096, ..., 32768
const MAX_CLASS: usize = 32768;

struct CpuCache {
    head: [usize; CLASSES],
    count: [u32; CLASSES],
}

struct CpuCacheCell(core::cell::UnsafeCell<CpuCache>);
// Accessed only from the owning CPU with IF = 0.
unsafe impl Sync for CpuCacheCell {}

static CACHES: crate::arch::x86_64::percpu::PerCpu<CpuCacheCell> = crate::per_cpu!(CpuCacheCell(
    core::cell::UnsafeCell::new(CpuCache { head: [0; CLASSES], count: [0; CLASSES] })
));

/// Bytes in blocks on the lists (per CPU; the value may be temporarily negative on
/// one CPU – a block freed on a different CPU than the one that took it from the heap).
static CACHED_BYTES: crate::arch::x86_64::percpu::PerCpu<core::sync::atomic::AtomicI64> =
    crate::per_cpu!(core::sync::atomic::AtomicI64::new(0));

fn cached_bytes() -> usize {
    CACHED_BYTES.iter().map(|c| c.load(core::sync::atomic::Ordering::Relaxed)).sum::<i64>().max(0) as usize
}

#[inline]
fn cached_add(cpu: usize, d: i64) {
    CACHED_BYTES[cpu].fetch_add(d, core::sync::atomic::Ordering::Relaxed);
}

/// Enabled after the heap self-test (it checks exact counters and coalescing).
static CACHE_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

pub fn enable_cpu_caches() {
    CACHE_ON.store(true, core::sync::atomic::Ordering::SeqCst);
}

/// Block class: (index, size) or None (large / stricter alignment).
#[inline]
fn class_of(layout: Layout) -> Option<(usize, usize)> {
    if layout.align() > MIN_BLOCK || layout.size() > MAX_CLASS {
        return None;
    }
    let size = layout.size().max(MIN_BLOCK).next_power_of_two();
    Some((size.trailing_zeros() as usize - 4, size))
}

/// How many blocks of a class one CPU's list holds (small: ~16 KiB per class, 8..64).
#[inline]
fn class_limit(size: usize) -> u32 {
    if size <= 2048 {
        ((16 * 1024 / size) as u32).clamp(8, 64)
    } else {
        // Large classes – fewer blocks per CPU (4 KiB: 8, 8 KiB: 8, 16 KiB: 4,
        // 32 KiB: 2; ≤ 224 KiB per CPU in total).
        ((64 * 1024 / size) as u32).clamp(2, 8)
    }
}

#[inline]
fn irq_save() -> bool {
    let on = crate::arch::x86_64::interrupts::are_enabled();
    crate::arch::x86_64::interrupts::disable();
    on
}

#[inline]
fn irq_restore(on: bool) {
    if on {
        crate::arch::x86_64::interrupts::enable();
    }
}

unsafe fn cached_alloc(c: usize, size: usize) -> *mut u8 {
    debug_assert!(size == 1 << (c + 4));
    let irq = irq_save();
    let me = crate::arch::x86_64::cpu::id();
    let cache = unsafe { &mut *CACHES[me].0.get() };
    let head = cache.head[c];
    if head != 0 {
        cache.head[c] = unsafe { *(head as *const usize) };
        cache.count[c] -= 1;
        cached_add(me, -(size as i64));
        irq_restore(irq);
        return head as *mut u8;
    }
    // Empty: a batch of blocks from under the heap lock (half the limit), one for us.
    let batch = (class_limit(size) / 2).max(1) as usize;
    let layout = unsafe { Layout::from_size_align_unchecked(size, MIN_BLOCK) };
    let mut first: *mut u8 = ptr::null_mut();
    {
        let mut h = HEAP_LOCK.lock();
        for _ in 0..batch {
            let p = unsafe { h.allocate(layout) };
            if p.is_null() {
                break;
            }
            if first.is_null() {
                first = p;
            } else {
                unsafe { *(p as *mut usize) = cache.head[c] };
                cache.head[c] = p as usize;
                cache.count[c] += 1;
                cached_add(me, size as i64);
            }
        }
    }
    irq_restore(irq);
    first
}

unsafe fn cached_dealloc(p: *mut u8, c: usize, size: usize) {
    let irq = irq_save();
    let me = crate::arch::x86_64::cpu::id();
    let cache = unsafe { &mut *CACHES[me].0.get() };
    unsafe { *(p as *mut usize) = cache.head[c] };
    cache.head[c] = p as usize;
    cache.count[c] += 1;
    cached_add(me, size as i64);
    let limit = class_limit(size);
    if cache.count[c] > limit {
        // Half goes back to the heap in one visit under the lock.
        let layout = unsafe { Layout::from_size_align_unchecked(size, MIN_BLOCK) };
        let mut h = HEAP_LOCK.lock();
        while cache.count[c] > limit / 2 {
            let b = cache.head[c];
            cache.head[c] = unsafe { *(b as *const usize) };
            cache.count[c] -= 1;
            cached_add(me, -(size as i64));
            unsafe { h.deallocate(b as *mut u8, layout) };
        }
    }
    irq_restore(irq);
}

unsafe impl GlobalAlloc for KernelHeap {
    // The heap measurement (selftest build, memory/heapacct.rs) counts here and only
    // here – once per call, whatever path the allocator takes: refilling and draining
    // the CPU lists (cached_alloc / cached_dealloc -> Heap::allocate / deallocate) move
    // blocks inside the allocator and are not allocations for a caller.
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        #[cfg(selftest)]
        LARGEST.fetch_max(layout.size(), core::sync::atomic::Ordering::Relaxed);
        // Large blocks (≥ 256 KiB, a context that may map pages) from their own area – no piece
        // of the heap needed; if the area cannot give one, the heap is asked as before.
        let mut p = core::ptr::null_mut();
        if super::large::wants(layout) {
            match super::large::try_alloc(layout) {
                Ok(b) => p = b,
                // The area gave nothing (already rolled back): the heap, as before the area –
                // counted once, under this allocation's own reason.
                Err(why) => super::large::note_fallback(why),
            }
        }
        let large = !p.is_null();
        if !large {
            p = unsafe { self.alloc_inner(layout) };
        }
        // Counted after the block exists, before anyone else can have it.
        #[cfg(selftest)]
        if !p.is_null() {
            super::heapacct::on_alloc(if large { super::large::counted(layout) } else { block_size(layout) });
            if large {
                super::heapacct::on_used(USED.load(core::sync::atomic::Ordering::Relaxed) + super::large::used());
            }
            if layout.size() >= watch::LARGE {
                note_large_alloc(layout);
            }
        }
        #[cfg(not(selftest))]
        let _ = large;
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        let large = super::large::contains(p as usize);
        // Uncounted before the block goes back – once back, another CPU may take it.
        #[cfg(selftest)]
        {
            super::heapacct::on_free(if large { super::large::counted(layout) } else { block_size(layout) });
            if layout.size() >= watch::LARGE {
                note_large_free(layout);
            }
        }
        if large {
            super::large::free(p, layout);
            return;
        }
        if CACHE_ON.load(core::sync::atomic::Ordering::Relaxed) {
            if let Some((c, size)) = class_of(layout) {
                return unsafe { cached_dealloc(p, c, size) };
            }
        }
        unsafe { HEAP_LOCK.lock().deallocate(p, layout) }
    }
}

impl KernelHeap {
    #[inline(always)]
    unsafe fn alloc_inner(&self, layout: Layout) -> *mut u8 {
        if CACHE_ON.load(core::sync::atomic::Ordering::Relaxed) {
            if let Some((c, size)) = class_of(layout) {
                return unsafe { cached_alloc(c, size) };
            }
        }
        unsafe { HEAP_LOCK.lock().allocate(layout) }
    }
}

#[global_allocator]
static ALLOCATOR: KernelHeap = KernelHeap;

// ------------------------------------------------------------
// PUBLIC API
// ------------------------------------------------------------

pub fn init() {
    serial_println!("[MM] Initializing kernel heap...");

    let mapped_end = {
        let mut h = HEAP_LOCK.lock();
        h.ready = true;
        if !unsafe { h.grow(INITIAL_SIZE) } {
            drop(h);
            panic!("heap: cannot map initial heap");
        }
        h.mapped_end
    };

    serial_println!(
        "[MM] Heap: {:#x}..{:#x} ({} KiB mapped, max {} MiB)",
        HEAP_START,
        mapped_end,
        (mapped_end - HEAP_START) / 1024,
        HEAP_MAX_SIZE / (1024 * 1024)
    );
}

/// Self-tests: the largest single allocation since the last `largest_reset` (STARTUP TEST –
/// exec must not need one big block for a program file).
#[cfg(selftest)]
static LARGEST: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

#[cfg(selftest)]
pub fn largest_reset() {
    LARGEST.store(0, core::sync::atomic::Ordering::SeqCst);
}

#[cfg(selftest)]
pub fn largest() -> usize {
    LARGEST.load(core::sync::atomic::Ordering::SeqCst)
}

/// Heap measurement: (`used`, bytes in the CPU lists) – `live_drift_b`.
#[cfg(selftest)]
pub fn heapacct_used_cached() -> (usize, usize) {
    let used = HEAP_LOCK.lock().used + super::large::used();
    (used, cached_bytes())
}

/// Heap measurement tests: straight through `GlobalAlloc` (like `raw_alloc` in
/// `self_test` – the compiler must not remove an unused alloc + dealloc pair).
#[cfg(selftest)]
pub unsafe fn heapacct_raw_alloc(layout: Layout) -> *mut u8 {
    unsafe { core::hint::black_box(GlobalAlloc::alloc(&ALLOCATOR, layout)) }
}

#[cfg(selftest)]
pub unsafe fn heapacct_raw_dealloc(p: *mut u8, layout: Layout) {
    unsafe { GlobalAlloc::dealloc(&ALLOCATOR, core::hint::black_box(p), layout) }
}

/// Heap measurement tests: the counted size of a block, how many blocks of its class one
/// CPU list holds (None – not a class block) and whether the CPU lists are on.
#[cfg(selftest)]
pub fn heapacct_block(layout: Layout) -> (usize, Option<u32>) {
    (block_size(layout), class_of(layout).map(|(_, size)| class_limit(size)))
}

#[cfg(selftest)]
pub fn heapacct_cache_on() -> bool {
    CACHE_ON.load(core::sync::atomic::Ordering::Relaxed)
}

#[allow(dead_code)]
pub fn used_bytes() -> usize {
    // Excluding blocks waiting on the CPU lists (those are free for the kernel).
    HEAP_LOCK.lock().used.saturating_sub(cached_bytes()) + super::large::used()
}

/// Heap bytes a block of `size` / `align` really takes (the class rounding) – for
/// counting what a cache holds (`counters`).
pub fn block_bytes(size: usize, align: usize) -> usize {
    match Layout::from_size_align(size, align) {
        Ok(l) if size > 0 => block_size(l),
        _ => 0,
    }
}

#[allow(dead_code)]
pub fn mapped_bytes() -> usize {
    HEAP_LOCK.lock().mapped_end - HEAP_START
}

/// Tests: the free block at the end of the heap (a large block grows the heap only by
/// what this lacks).
#[cfg(selftest)]
pub fn free_tail_bytes() -> usize {
    HEAP_LOCK.lock().free_tail()
}

// ------------------------------------------------------------
// The heap watch (self-test builds): how broken into pieces the free heap gets, and who asks
// for large blocks – the numbers for the large-block path (claude plan V092-ALOKATOR).
// Everything here is atomics: nothing allocates, so the allocator may call it.
// ------------------------------------------------------------

#[cfg(selftest)]
pub(crate) mod watch {
    use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

    /// A block from this size on is "large" (counted, and looked at the heap for).
    pub const LARGE: usize = 64 * 1024;
    /// Size buckets of large blocks: 64 K, 128 K, … 8 M, more.
    pub const BUCKETS: usize = 9;
    pub const SITES: usize = 64;

    pub fn pack(s: &str) -> [u64; 2] {
        let mut b = [0u8; 16];
        let k = s.len().min(16);
        b[..k].copy_from_slice(&s.as_bytes()[..k]);
        [u64::from_le_bytes(b[..8].try_into().unwrap_or([0; 8])), u64::from_le_bytes(b[8..].try_into().unwrap_or([0; 8]))]
    }

    pub fn unpack(v: [u64; 2]) -> alloc::string::String {
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&v[0].to_le_bytes());
        b[8..].copy_from_slice(&v[1].to_le_bytes());
        let len = b.iter().position(|&c| c == 0).unwrap_or(16);
        let s = core::str::from_utf8(&b[..len]).unwrap_or("?");
        alloc::string::String::from(if s.is_empty() { "boot" } else { s })
    }

    pub struct Name(pub [AtomicU64; 2]);
    impl Name {
        pub const fn new() -> Self {
            Name([AtomicU64::new(0), AtomicU64::new(0)])
        }
        pub fn set(&self, v: [u64; 2]) {
            self.0[0].store(v[0], Relaxed);
            self.0[1].store(v[1], Relaxed);
        }
        pub fn get(&self) -> [u64; 2] {
            [self.0[0].load(Relaxed), self.0[1].load(Relaxed)]
        }
    }

    /// The self-test suite running now ("after:<name>" between suites) and its start (ms).
    pub static SUITE: Name = Name::new();
    pub static SUITE_START_MS: AtomicU64 = AtomicU64::new(0);

    /// Looks (between suites and every 100 ms from the PIT tick).
    pub static SAMPLES: AtomicU64 = AtomicU64::new(0);
    pub static LAST_MS: AtomicU64 = AtomicU64::new(0);
    pub static GAP_MAX_MS: AtomicU64 = AtomicU64::new(0);
    pub static MIN_KIB: AtomicU64 = AtomicU64::new(u64::MAX);
    pub static MIN_AT: Name = Name::new();
    pub static MIN_AT_MS: AtomicU64 = AtomicU64::new(0);
    pub static PIECES_MAX: AtomicU64 = AtomicU64::new(0);

    /// What a large allocation found: the smallest largest-block (KiB) and where.
    pub static AT_LARGE_MIN_KIB: AtomicU64 = AtomicU64::new(u64::MAX);
    pub static AT_LARGE_AT: Name = Name::new();

    /// Large blocks: per bucket allocations and frees; live now and at most.
    pub static B_ALLOC: [AtomicU64; BUCKETS] = [const { AtomicU64::new(0) }; BUCKETS];
    pub static B_FREE: [AtomicU64; BUCKETS] = [const { AtomicU64::new(0) }; BUCKETS];
    pub static LIVE_N: AtomicU64 = AtomicU64::new(0);
    pub static LIVE_B: AtomicU64 = AtomicU64::new(0);
    pub static PEAK_N: AtomicU64 = AtomicU64::new(0);
    pub static PEAK_B: AtomicU64 = AtomicU64::new(0);

    /// Who asked (heapacct's row: a syscall, `irq`, `kernel`): the first SITES.
    pub static SITE_WHO: [AtomicU64; SITES] = [const { AtomicU64::new(0) }; SITES];
    pub static SITE_N: [AtomicU64; SITES] = [const { AtomicU64::new(0) }; SITES];
    pub static SITE_REQ_MAX: [AtomicU64; SITES] = [const { AtomicU64::new(0) }; SITES];
    pub static SITE_BLOCK_MAX: [AtomicU64; SITES] = [const { AtomicU64::new(0) }; SITES];
    pub static SITE_ALIGN_MAX: [AtomicU64; SITES] = [const { AtomicU64::new(0) }; SITES];
    pub static SITES_FULL: AtomicU64 = AtomicU64::new(0);

    pub fn bucket(size: usize) -> usize {
        let mut b = 0;
        let mut lim = 2 * LARGE;
        while b < BUCKETS - 1 && size >= lim {
            b += 1;
            lim *= 2;
        }
        b
    }

    pub fn now_ms() -> u64 {
        crate::time::uptime_ms()
    }

    /// One look's result: the largest block one allocation could get, the free blocks.
    pub fn note(largest: usize, n: usize) {
        SAMPLES.fetch_add(1, Relaxed);
        let now = now_ms();
        let last = LAST_MS.swap(now, Relaxed);
        if last != 0 {
            GAP_MAX_MS.fetch_max(now.saturating_sub(last), Relaxed);
        }
        PIECES_MAX.fetch_max(n as u64, Relaxed);
        let kib = (largest / 1024) as u64;
        if kib < MIN_KIB.fetch_min(kib, Relaxed) {
            MIN_AT.set(SUITE.get());
            MIN_AT_MS.store(now.saturating_sub(SUITE_START_MS.load(Relaxed)), Relaxed);
        }
    }
}

/// The largest block one allocation could get now, and the free blocks (under the lock).
#[cfg(selftest)]
fn largest_now(h: &Heap) -> (usize, usize) {
    let (mut count, mut largest) = (0usize, 0usize);
    let mut n = h.head;
    // SAFETY: as in free_tail – the list is ours under HEAP_LOCK.
    unsafe {
        while !n.is_null() {
            count += 1;
            largest = largest.max((*n).size);
            n = (*n).next;
        }
    }
    let grow = h.free_tail() + (HEAP_START + HEAP_MAX_SIZE).saturating_sub(h.mapped_end);
    (largest.max(grow), count)
}

/// selftest::suite: a suite starts (its name goes with every look until it ends).
#[cfg(selftest)]
pub fn suite_begin(name: &str) {
    watch::SUITE_START_MS.store(watch::now_ms(), core::sync::atomic::Ordering::Relaxed);
    watch::SUITE.set(watch::pack(name));
}

/// selftest::suite: a suite ended – one look, then "after:<name>" until the next one.
#[cfg(selftest)]
pub fn suite_end(name: &str) {
    sample_now();
    let mut b = [0u8; 16];
    let tag = b"after:";
    b[..tag.len()].copy_from_slice(tag);
    let k = name.len().min(16 - tag.len());
    b[tag.len()..tag.len() + k].copy_from_slice(&name.as_bytes()[..k]);
    watch::SUITE_START_MS.store(watch::now_ms(), core::sync::atomic::Ordering::Relaxed);
    watch::SUITE.set([u64::from_le_bytes(b[..8].try_into().unwrap_or([0; 8])), u64::from_le_bytes(b[8..].try_into().unwrap_or([0; 8]))]);
}

/// One look at the free list now (a task, or the PIT tick on CPU 0: HEAP_LOCK is an
/// interrupt lock, nobody on this CPU holds it while interrupts are on).
#[cfg(selftest)]
pub fn sample_now() {
    let (largest, n) = {
        let h = HEAP_LOCK.lock();
        if !h.ready {
            return;
        }
        largest_now(&h)
    };
    watch::note(largest, n);
}

/// time::pit_tick_early: a look every 100 ms (CPU 0's PIT interrupt).
#[cfg(selftest)]
pub fn tick_sample(old_ticks: u64, new_ticks: u64) {
    if old_ticks / 100 != new_ticks / 100 {
        sample_now();
    }
}

/// Heap::allocate (under the lock): a large block – how big a block the heap had for it.
#[cfg(selftest)]
fn note_large_look(h: &Heap) {
    let (largest, _) = largest_now(h);
    let kib = (largest / 1024) as u64;
    if kib < watch::AT_LARGE_MIN_KIB.fetch_min(kib, core::sync::atomic::Ordering::Relaxed) {
        watch::AT_LARGE_AT.set(watch::SUITE.get());
    }
}

/// GlobalAlloc::alloc: a large block given out – counted by size and by who asked.
#[cfg(selftest)]
fn note_large_alloc(layout: Layout) {
    use core::sync::atomic::Ordering::Relaxed;
    use watch::*;
    let block = block_size(layout) as u64;
    B_ALLOC[bucket(layout.size())].fetch_add(1, Relaxed);
    let n = LIVE_N.fetch_add(1, Relaxed) + 1;
    let b = LIVE_B.fetch_add(block, Relaxed) + block;
    PEAK_N.fetch_max(n, Relaxed);
    PEAK_B.fetch_max(b, Relaxed);
    let who = super::heapacct::who_now() as u64 + 1;
    for i in 0..SITES {
        let w = SITE_WHO[i].load(Relaxed);
        let mine = w == who || (w == 0 && SITE_WHO[i].compare_exchange(0, who, Relaxed, Relaxed).is_ok());
        if mine {
            SITE_N[i].fetch_add(1, Relaxed);
            SITE_REQ_MAX[i].fetch_max(layout.size() as u64, Relaxed);
            SITE_BLOCK_MAX[i].fetch_max(block, Relaxed);
            SITE_ALIGN_MAX[i].fetch_max(layout.align() as u64, Relaxed);
            return;
        }
    }
    SITES_FULL.fetch_add(1, Relaxed);
}

/// GlobalAlloc::dealloc: a large block back.
#[cfg(selftest)]
fn note_large_free(layout: Layout) {
    use core::sync::atomic::Ordering::Relaxed;
    use watch::*;
    B_FREE[bucket(layout.size())].fetch_add(1, Relaxed);
    let _ = LIVE_N.fetch_update(Relaxed, Relaxed, |v| Some(v.saturating_sub(1)));
    let block = block_size(layout) as u64;
    let _ = LIVE_B.fetch_update(Relaxed, Relaxed, |v| Some(v.saturating_sub(block)));
}

/// The watch for [RESULT-MEM] and MEM TEST.
#[cfg(selftest)]
pub struct WatchReport {
    pub samples: u64,
    pub gap_max_ms: u64,
    pub sampled_min_kib: u64,
    pub sampled_min_at: alloc::string::String,
    pub pieces_max: u64,
    pub at_large_min_kib: u64,
    pub at_large_at: alloc::string::String,
    pub large_allocs: u64,
    pub large_frees: u64,
    pub live_max: u64,
    pub live_max_kib: u64,
    /// (bucket label, allocations, frees)
    pub buckets: alloc::vec::Vec<(&'static str, u64, u64)>,
    /// (who as heapacct's row + 1 – 0 unused, suite, count, request max, block max, align max)
    pub sites: alloc::vec::Vec<(u64, alloc::string::String, u64, u64, u64, u64)>,
    pub sites_full: u64,
}

#[cfg(selftest)]
pub fn watch_report() -> WatchReport {
    use core::sync::atomic::Ordering::Relaxed;
    use watch::*;
    const LABELS: [&str; BUCKETS] = ["64K", "128K", "256K", "512K", "1M", "2M", "4M", "8M", "16M+"];
    let min = MIN_KIB.load(Relaxed);
    let at_large = AT_LARGE_MIN_KIB.load(Relaxed);
    let mut buckets = alloc::vec::Vec::new();
    let (mut a, mut f) = (0, 0);
    for i in 0..BUCKETS {
        let (x, y) = (B_ALLOC[i].load(Relaxed), B_FREE[i].load(Relaxed));
        a += x;
        f += y;
        buckets.push((LABELS[i], x, y));
    }
    let mut sites = alloc::vec::Vec::new();
    for i in 0..SITES {
        let w = SITE_WHO[i].load(Relaxed);
        if w != 0 {
            sites.push((w, alloc::string::String::new(), SITE_N[i].load(Relaxed), SITE_REQ_MAX[i].load(Relaxed), SITE_BLOCK_MAX[i].load(Relaxed), SITE_ALIGN_MAX[i].load(Relaxed)));
        }
    }
    WatchReport {
        samples: SAMPLES.load(Relaxed),
        gap_max_ms: GAP_MAX_MS.load(Relaxed),
        sampled_min_kib: if min == u64::MAX { 0 } else { min },
        sampled_min_at: alloc::format!("{}+{}ms", unpack(MIN_AT.get()), MIN_AT_MS.load(Relaxed)),
        pieces_max: PIECES_MAX.load(Relaxed),
        at_large_min_kib: if at_large == u64::MAX { 0 } else { at_large },
        at_large_at: unpack(AT_LARGE_AT.get()),
        large_allocs: a,
        large_frees: f,
        live_max: PEAK_N.load(Relaxed),
        live_max_kib: PEAK_B.load(Relaxed) / 1024,
        buckets,
        sites,
        sites_full: SITES_FULL.load(Relaxed),
    }
}

#[allow(dead_code)]
pub fn free_region_count() -> usize {
    let h = HEAP_LOCK.lock();
    let mut n = 0;
    let mut cur = h.head;
    while !cur.is_null() {
        n += 1;
        cur = unsafe { (*cur).next };
    }
    n
}

// ------------------------------------------------------------
// TEST (only in builds with --cfg selftest)
// ------------------------------------------------------------

#[cfg(selftest)]
macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            serial_println!("[MM TEST] FAIL: {}", format_args!($($msg)*));
            return;
        }
    };
}

#[cfg(selftest)]
pub fn self_test() {
    // Calls go directly through GlobalAlloc, not alloc::alloc::alloc: with
    // optimization (-O) the compiler may remove an alloc+dealloc pair
    // of unused memory, and then the heap layout tests would check nothing.
    unsafe fn raw_alloc(layout: Layout) -> *mut u8 {
        unsafe { core::hint::black_box(GlobalAlloc::alloc(&ALLOCATOR, layout)) }
    }
    unsafe fn raw_dealloc(p: *mut u8, layout: Layout) {
        unsafe { GlobalAlloc::dealloc(&ALLOCATOR, core::hint::black_box(p), layout) }
    }
    use alloc::boxed::Box;
    use alloc::string::String;
    use alloc::vec::Vec;

    serial_println!("[MM TEST] Starting heap tests...");
    crate::selftest::begin();

    check!(used_bytes() == 0, "heap not empty at start ({})", used_bytes());
    check!(free_region_count() == 1, "expected 1 free region at start");

    // 1. Box.
    {
        let b = Box::new(0xDE5_0511_CAFE_F00Du64);
        check!(*b == 0xDE5_0511_CAFE_F00D, "Box value");
        check!(used_bytes() > 0, "Box not accounted");
        check!(
            (&*b as *const u64 as usize) >= HEAP_START,
            "Box not in heap region"
        );
    }
    check!(used_bytes() == 0, "Box leaked");
    serial_println!("[MM TEST] 1/10 Box PASS");

    // 2. Vec growing beyond the initial heap size.
    let mapped_before = mapped_bytes();
    let peak;
    {
        let mut v: Vec<u64> = Vec::new();
        for i in 0..100_000u64 {
            v.push(i * 3);
        }
        let mut sum = 0u64;
        for x in v.iter() {
            sum = sum.wrapping_add(*x);
        }
        check!(sum == 3 * (99_999u64 * 100_000 / 2), "Vec sum {}", sum);
        check!(mapped_bytes() > mapped_before, "heap did not grow");
        peak = mapped_bytes();
    }
    check!(used_bytes() == 0, "Vec leaked");
    check!(free_region_count() == 1, "heap fragmented after Vec");
    serial_println!(
        "[MM TEST] 2/10 Vec growth PASS (heap grew to {} KiB, back to {} KiB)",
        peak / 1024,
        mapped_bytes() / 1024
    );

    // 3. Alignments.
    for align in [16usize, 64, 256, 4096] {
        let layout = match Layout::from_size_align(100, align) {
            Ok(l) => l,
            Err(_) => {
                serial_println!("[MM TEST] FAIL: bad layout");
                return;
            }
        };
        let p = unsafe { raw_alloc(layout) };
        check!(!p.is_null(), "alloc align {} returned null", align);
        check!(p as usize % align == 0, "align {} violated: {:p}", align, p);
        unsafe {
            ptr::write_bytes(p, 0xAB, 100);
            raw_dealloc(p, layout);
        }
    }
    check!(used_bytes() == 0, "aligned allocs leaked");
    check!(free_region_count() == 1, "heap fragmented after aligned allocs");
    serial_println!("[MM TEST] 3/10 alignment PASS");

    // 4. Coalescing: free a, c, b -> one free region.
    {
        let layout = Layout::from_size_align(512, 16).unwrap();
        let a = unsafe { raw_alloc(layout) };
        let b = unsafe { raw_alloc(layout) };
        let c = unsafe { raw_alloc(layout) };
        check!(!a.is_null() && !b.is_null() && !c.is_null(), "alloc a/b/c");
        check!(a != b && b != c && a != c, "overlapping allocations");
        unsafe {
            raw_dealloc(a, layout);
            raw_dealloc(c, layout);
        }
        check!(free_region_count() >= 2, "expected a hole while b is live");
        unsafe {
            raw_dealloc(b, layout);
        }
        check!(used_bytes() == 0, "a/b/c leaked");
        check!(free_region_count() == 1, "free blocks not coalesced");
    }
    serial_println!("[MM TEST] 4/10 coalescing PASS");

    // 5. Address reuse.
    {
        let layout = Layout::from_size_align(64, 16).unwrap();
        let p = unsafe { raw_alloc(layout) };
        unsafe { raw_dealloc(p, layout) };
        let q = unsafe { raw_alloc(layout) };
        check!(p == q, "freed block not reused ({:p} vs {:p})", p, q);
        unsafe { raw_dealloc(q, layout) };
    }
    serial_println!("[MM TEST] 5/10 reuse PASS");

    // 6. String / format! / Vec<String>.
    {
        let s = alloc::format!("DeSo OS {} {}", 3, "heap");
        check!(s == "DeSo OS 3 heap", "format!");
        let mut names: Vec<String> = Vec::new();
        for i in 0..200 {
            names.push(alloc::format!("entry-{}", i));
        }
        check!(names[199] == "entry-199", "Vec<String>");
    }
    check!(used_bytes() == 0, "String/Vec<String> leaked");
    serial_println!("[MM TEST] 6/10 String + Vec<String> PASS");

    // 7. Stress: random alloc/free with content verification.
    {
        const SLOTS: usize = 256;
        let mut slots: [(*mut u8, usize, usize, u8); SLOTS] =
            [(ptr::null_mut(), 0, 0, 0); SLOTS];
        let mut rng: u64 = 0x1234_5678_9abc_def1;

        for _ in 0..20_000 {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let idx = ((rng >> 33) as usize) % SLOTS;
            let (p, size, align, tag) = slots[idx];

            if !p.is_null() {
                let bytes = unsafe { core::slice::from_raw_parts(p, size) };
                check!(bytes.iter().all(|&b| b == tag), "corruption in slot {}", idx);
                let layout = Layout::from_size_align(size, align).unwrap();
                unsafe { raw_dealloc(p, layout) };
                slots[idx] = (ptr::null_mut(), 0, 0, 0);
            } else {
                let size = if (rng >> 20) % 64 == 0 {
                    1 + ((rng >> 24) as usize) % 40_000
                } else {
                    1 + ((rng >> 24) as usize) % 3000
                };
                let align = 1usize << (((rng >> 50) as usize) % 7);
                let tag = (rng >> 40) as u8;
                let layout = Layout::from_size_align(size, align).unwrap();
                let p = unsafe { raw_alloc(layout) };
                check!(!p.is_null(), "stress alloc null (size {})", size);
                check!(p as usize % align == 0, "stress align");
                unsafe { ptr::write_bytes(p, tag, size) };
                slots[idx] = (p, size, align, tag);
            }
        }

        for idx in 0..SLOTS {
            let (p, size, align, tag) = slots[idx];
            if p.is_null() {
                continue;
            }
            let bytes = unsafe { core::slice::from_raw_parts(p, size) };
            check!(bytes.iter().all(|&b| b == tag), "corruption at cleanup {}", idx);
            let layout = Layout::from_size_align(size, align).unwrap();
            unsafe { raw_dealloc(p, layout) };
        }
    }
    check!(used_bytes() == 0, "stress leaked ({} bytes)", used_bytes());
    check!(free_region_count() == 1, "heap fragmented after stress");
    serial_println!("[MM TEST] 7/10 stress PASS");

    // 8. Allocation beyond the heap limit -> null, and the heap stays consistent.
    {
        let layout = Layout::from_size_align(HEAP_MAX_SIZE * 2, 16).unwrap();
        let p = unsafe { raw_alloc(layout) };
        check!(p.is_null(), "oversized alloc succeeded");
    }
    check!(used_bytes() == 0, "used changed after failed alloc");
    check!(free_region_count() == 1, "heap damaged by failed alloc");
    serial_println!("[MM TEST] 8/10 out-of-limit alloc PASS");

    // 9. Shrinking: a large block maps pages, after freeing the frames come back.
    {
        let frames_before = super::free_frame_count();
        let mapped_start = mapped_bytes();
        // The free block at the end becomes part of the 4 MiB block: only the rest is mapped.
        let grow = 4 * 1024 * 1024 - free_tail_bytes();
        let layout = Layout::from_size_align(4 * 1024 * 1024, 16).unwrap();
        let p = unsafe { raw_alloc(layout) };
        check!(!p.is_null(), "4 MiB alloc");
        unsafe { ptr::write_bytes(p, 0x77, 4 * 1024 * 1024) };
        let mapped_peak = mapped_bytes();
        check!(mapped_peak >= mapped_start + grow, "heap did not grow by {} KiB", grow / 1024);
        check!(
            super::free_frame_count() + (grow / PAGE_SIZE) as u64 <= frames_before,
            "frames not taken"
        );
        unsafe { raw_dealloc(p, layout) };
        check!(mapped_bytes() == mapped_start, "heap not shrunk ({} KiB mapped)", mapped_bytes() / 1024);
        check!(
            super::free_frame_count() == frames_before,
            "frames not returned (before {}, now {})",
            frames_before,
            super::free_frame_count()
        );
        check!(free_region_count() == 1, "heap damaged by shrinking");

        // A small block at the end does not trigger unmapping (SHRINK_AT threshold).
        let small = Layout::from_size_align(200 * 1024, 16).unwrap();
        let q = unsafe { raw_alloc(small) };
        check!(!q.is_null(), "200 KiB alloc");
        let mapped_q = mapped_bytes();
        unsafe { raw_dealloc(q, small) };
        check!(mapped_bytes() == mapped_q, "shrunk below the SHRINK_AT threshold");
        serial_println!(
            "[MM TEST] 9/10 shrink PASS ({} KiB -> {} KiB, frames returned)",
            mapped_peak / 1024,
            mapped_start / 1024
        );
    }

    // 10. CPU-list enable boundary.  Blocks with non-power-of-2 sizes
    // taken from the heap BEFORE enabling, returned AFTER (to a CPU list) –
    // neighbouring guard blocks must not change, and re-taken blocks
    // of this class written in FULL (class size) must not touch the guards either.
    {
        const SIZES: [usize; 6] = [24, 80, 200, 520, 1100, 2000];
        let mut odd: [(*mut u8, Layout); 6] = [(ptr::null_mut(), Layout::new::<u8>()); 6];
        let mut guards: [(*mut u8, Layout); 6] = [(ptr::null_mut(), Layout::new::<u8>()); 6];
        for (i, &sz) in SIZES.iter().enumerate() {
            let l = Layout::from_size_align(sz, 8).unwrap();
            let p = unsafe { raw_alloc(l) };
            let g = unsafe { raw_alloc(l) };
            check!(!p.is_null() && !g.is_null(), "boundary alloc {}", sz);
            unsafe {
                ptr::write_bytes(p, 0x11, sz);
                ptr::write_bytes(g, 0xC0 + i as u8, sz);
            }
            odd[i] = (p, l);
            guards[i] = (g, l);
        }
        enable_cpu_caches();
        for &(p, l) in odd.iter() {
            unsafe { raw_dealloc(p, l) };
        }
        // Again: same class, writing the whole class block (worst case).
        let mut again: [(*mut u8, Layout); 6] = [(ptr::null_mut(), Layout::new::<u8>()); 6];
        for (i, &sz) in SIZES.iter().enumerate() {
            let l = Layout::from_size_align(sz, 8).unwrap();
            let p = unsafe { raw_alloc(l) };
            check!(!p.is_null(), "boundary re-alloc {}", sz);
            unsafe { ptr::write_bytes(p, 0x22, block_size(l)) };
            again[i] = (p, l);
        }
        for (i, &(g, l)) in guards.iter().enumerate() {
            let ok = (0..l.size()).all(|k| unsafe { *g.add(k) } == 0xC0 + i as u8);
            check!(ok, "guard block {} ({} B) overwritten across the cache boundary", i, l.size());
        }
        for &(p, l) in again.iter().chain(guards.iter()) {
            unsafe { raw_dealloc(p, l) };
        }
        check!(used_bytes() == 0, "boundary blocks leaked ({} B)", used_bytes());
        serial_println!("[MM TEST] 10/10 per-CPU lists: blocks freed across enable keep neighbours intact PASS");
    }

    serial_println!("[MM TEST] =================================");
    crate::selftest::pass();
    serial_println!("[MM TEST] HEAP TESTS PASSED");
    serial_println!("[MM TEST] =================================");
}
