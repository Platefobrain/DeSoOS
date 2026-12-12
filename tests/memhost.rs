// MEM HOST TEST: the kernel heap measurement's arithmetic (kernel/memory/heapacct_math.rs –
// the same file the kernel includes, no copy) compiled for this computer and checked at its
// edges: u64::MAX − 1 / u64::MAX, i64::MIN / i64::MAX, LIVE at zero and past u64::MAX, a peak
// above the heap and at u64::MAX, the overflow counters, and LIVE from several threads at once;
// part 5 also checks a model of the heap reservation (every interleaving – see below).
// tests/memhost.sh builds it twice: with the real file (5/6 must pass) and with a broken copy
// (wrapping additions, an i64 margin – it must fail: 6/6).
//
//   HEAPACCT_MATH=<file> rustc --edition=2024 tests/memhost.rs     (tests/memhost.sh does it)

#![allow(dead_code)]

include!(env!("HEAPACCT_MATH"));

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

const HEAP_MAX: u64 = 64 << 20;
const RESERVE: u64 = 8 << 20;

fn line(k: u32, what: &str, ok: bool, fails: &mut u32) {
    if ok {
        println!("[MEM HOST TEST] {}/6 {} PASS", k, what);
    } else {
        println!("[MEM HOST TEST] {}/6 {} FAIL", k, what);
        *fails += 1;
    }
}

fn arithmetic() -> bool {
    let mut a2 = Acc::default();
    a2.on_free(40960);
    a2.on_alloc(32768);
    let mut a8 = Acc::default();
    for (alloc, size) in [(true, 65536), (true, 32768), (true, 16384), (false, 32768), (true, 8192)] {
        if alloc {
            a8.on_alloc(size);
        } else {
            a8.on_free(size);
        }
    }
    let mut sat = Acc { alloc: u64::MAX, run: i64::MAX, rise: 0 };
    let sat_n = sat.on_alloc(16);
    let mut low = Acc { alloc: 0, run: i64::MIN, rise: 0 };
    let low_n = low.on_free(1);
    // Control C's need, per call (KiB): a call with a big clean window and a small rise, then a
    // call with a big rise and no clean window – the second must decide (the smaller of the two
    // maxima, 250, would hide it); a woken receiver's allocations in a clean window (452 held, 8
    // rise) count as 8 (the next call, 2 held / 4 rise, as 2); the review's example – 250/1 clean, 5 rise noisy – is 5.
    const K: u64 = 1024;
    let mut need = 0;
    for (held, rise) in [(Some(250 * K), K), (None, 500 * K)] {
        need = need_after(need, held, rise);
    }
    let mut need_cs = 0;
    for (held, rise) in [(Some(452 * K), 8 * K), (Some(2 * K), 4 * K)] {
        need_cs = need_after(need_cs, held, rise);
    }
    let mut need_review = 0;
    for (held, rise) in [(Some(250 * K), K), (None, 5 * K)] {
        need_review = need_after(need_review, held, rise);
    }
    sat_add(u64::MAX - 1, 1) == (u64::MAX, false)
        && sat_add(u64::MAX, 1) == (u64::MAX, true)
        && sat_add(u64::MAX, u64::MAX) == (u64::MAX, true)
        && sat_add(1, 2) == (3, false)
        && run_add(i64::MAX - 1, 1) == (i64::MAX, false)
        && run_add(i64::MAX, 1) == (i64::MAX, true)
        && run_add(0, u64::MAX) == (i64::MAX, true)
        && run_add(i64::MIN, u64::MAX) == (i64::MAX, true)
        && run_sub(i64::MIN + 1, 1) == (i64::MIN, false)
        && run_sub(i64::MIN, 1) == (i64::MIN, true)
        && run_sub(5, u64::MAX) == (i64::MIN, true)
        && rise_after(5, -3) == 5
        && rise_after(5, 9) == 9
        && rise_after(0, i64::MAX) == i64::MAX as u64
        // ALLOC TEST 6/6 cases 2 and 8, in block_size bytes
        && a2 == Acc { alloc: 32768, run: -8192, rise: 0 }
        && a8 == Acc { alloc: 122880, run: 90112, rise: 114688 }
        && sat_n == 2
        && sat == Acc { alloc: u64::MAX, run: i64::MAX, rise: i64::MAX as u64 }
        && low_n == 1
        && low.run == i64::MIN
        && need == 500 * K
        && need_cs == 8 * K
        && need_review == 5 * K
        && call_need(None, 7) == 7
        && call_need(Some(3), 7) == 3
        && call_need(Some(9), 7) == 7
}

fn live() -> bool {
    let ok_edges = live_add(u64::MAX, 1).is_none()
        && live_add(u64::MAX - 16, 16) == Some(u64::MAX)
        && live_sub(0, 16).is_none()
        && live_sub(16, 16) == Some(0);
    let (lv, pk, ov) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    // A free below zero: LIVE unchanged, one overflow.
    live_on_free(&lv, &ov, 16);
    let free0 = (lv.load(SeqCst), ov.load(SeqCst)) == (0, 1);
    // An allocation past u64::MAX: LIVE unchanged, one more overflow, the peak untouched.
    lv.store(u64::MAX - 8, SeqCst);
    live_on_alloc(&lv, &pk, &ov, 16, HEAP_MAX);
    let wrap = (lv.load(SeqCst), pk.load(SeqCst), ov.load(SeqCst)) == (u64::MAX - 8, 0, 2);
    // Above the heap: counted, and marked by one more overflow.
    lv.store(HEAP_MAX - 8, SeqCst);
    live_on_alloc(&lv, &pk, &ov, 16, HEAP_MAX);
    let above = (lv.load(SeqCst), pk.load(SeqCst), ov.load(SeqCst)) == (HEAP_MAX + 8, HEAP_MAX + 8, 3);
    // Normal: up and down, the peak stays.
    let (lv, pk, ov) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    live_on_alloc(&lv, &pk, &ov, 4096, HEAP_MAX);
    live_on_alloc(&lv, &pk, &ov, 2048, HEAP_MAX);
    live_on_free(&lv, &ov, 4096);
    let normal = (lv.load(SeqCst), pk.load(SeqCst), ov.load(SeqCst)) == (2048, 6144, 0);
    ok_edges && free0 && wrap && above && normal
}

fn margins() -> bool {
    free_min_kib(HEAP_MAX, HEAP_MAX + (1 << 20)) == 0
        && free_min_kib(HEAP_MAX, u64::MAX) == 0
        && free_min_kib(HEAP_MAX, 0) == 64 * 1024
        && margin_kib(HEAP_MAX, 0, RESERVE) == 56 * 1024
        && margin_kib(HEAP_MAX, 60 << 20, RESERVE) == -4 * 1024
        && margin_kib(HEAP_MAX, u64::MAX, RESERVE) == (HEAP_MAX as i128 - u64::MAX as i128 - RESERVE as i128) / 1024
        && margin_kib(HEAP_MAX, u64::MAX, RESERVE) < 0
        // `as i64` would turn this one positive
        && margin_kib(HEAP_MAX, i64::MAX as u64 + 5, RESERVE) < 0
        && drift(10, 30, 20) == 0
        && drift(0, u64::MAX, 0) == -(u64::MAX as i128)
}

fn error_counters() -> bool {
    // a task's / an interrupt's overflow counter
    let local = AtomicU64::new(u64::MAX - 1);
    sat_inc_local(&local);
    let l1 = local.load(SeqCst);
    sat_inc_local(&local);
    // LIVE_OVERFLOW / TABLE_OVERFLOW
    let shared = AtomicU64::new(u64::MAX - 1);
    sat_inc_shared(&shared);
    let s1 = shared.load(SeqCst);
    sat_inc_shared(&shared);
    // DEAD_OVERFLOW (a dead task's count added)
    let dead = AtomicU64::new(u64::MAX - 5);
    let hit = sat_add_shared(&dead, 10);
    let small = AtomicU64::new(1);
    let no_hit = !sat_add_shared(&small, 2) && small.load(SeqCst) == 3;
    l1 == u64::MAX
        && local.load(SeqCst) == u64::MAX
        && s1 == u64::MAX
        && shared.load(SeqCst) == u64::MAX
        && hit
        && dead.load(SeqCst) == u64::MAX
        && no_hit
}

fn threads() -> bool {
    // LIVE and its peak from 4 threads at once: back to 0, nothing lost, no false overflow;
    // a shared overflow counter near u64::MAX hit from 4 threads stays at u64::MAX.
    let lv = Arc::new(AtomicU64::new(0));
    let pk = Arc::new(AtomicU64::new(0));
    let ov = Arc::new(AtomicU64::new(0));
    let near = Arc::new(AtomicU64::new(u64::MAX - 1000));
    let mut hs = Vec::new();
    for _ in 0..4 {
        let (lv, pk, ov, near) = (lv.clone(), pk.clone(), ov.clone(), near.clone());
        hs.push(std::thread::spawn(move || {
            for _ in 0..100_000 {
                live_on_alloc(&lv, &pk, &ov, 64, HEAP_MAX);
                live_on_free(&lv, &ov, 64);
                sat_inc_shared(&near);
            }
        }));
    }
    for h in hs {
        let _ = h.join();
    }
    lv.load(SeqCst) == 0 && ov.load(SeqCst) == 0 && (64..=256).contains(&pk.load(SeqCst)) && near.load(SeqCst) == u64::MAX
}

// ------------------------------------------------------------
// The heap reservation (kernel/memory/heap.rs, `reserve` / `HeapTicket`) as a model: every
// interleaving of 3 tasks, each one atomic step at a time, in the kernel's order – add to
// RESERVED, read `used`, read the CPU lists' bytes, check (or roll back) – then allocate the
// ticket in chunks while holding it, drop the ticket, free the blocks.  A chunk comes from a
// CPU list (the list shrinks, `used` stays – its blocks were counted already) or from the heap
// (`used` grows); a free goes to a CPU list (up to its limit) or back to the heap – both ways
// are explored.  After EVERY step, also between the two reads: the heap really in use (`used`
// minus the CPU lists) plus what accepted tasks may still allocate never passes the limit.  The
// kernel's order must hold; two broken orders must not – read first and add afterwards (the
// order before v0.90.11), and drop the ticket before allocating.  The numbers are small so that
// tickets are refused.  heap.rs says the same: change the order there, change it here.
// ------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum RmVariant { Kernel, ReadFirst, DropBeforeAlloc }

const RM_LIMIT: u64 = 9;
const RM_USED0: u64 = 1;
const RM_TICKET: u64 = 4;
const RM_CHUNK: u64 = 2;
const RM_TASKS: usize = 3;
// The CPU lists' limit in the model (blocks parked as free, still in `used`).
const RM_CACHE_MAX: u64 = 2;

#[derive(Clone, Copy, Default, Hash, PartialEq, Eq)]
struct RmTask { pc: u8, before: u64, used_seen: u64, cached_seen: u64, allocated: u64, accepted: bool }

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct RmState { used: u64, cached: u64, reserved: u64, t: [RmTask; RM_TASKS] }

// The states one atomic step of task i can lead to (more than one: a chunk from a CPU list or
// the heap, a free to a list or the heap); empty = the task is done.
fn rm_step(v: RmVariant, s: &RmState, i: usize) -> Vec<RmState> {
    let mut out = Vec::new();
    let mut n = *s;
    let t = &mut n.t[i];
    let fits = |t: &RmTask, before: u64| t.used_seen.saturating_sub(t.cached_seen) + before + RM_TICKET <= RM_LIMIT;
    match (v, t.pc) {
        // Kernel / DropBeforeAlloc: 0 add, 1 read used, 2 read the CPU lists, 3 check (accept
        // or 8 roll back).
        (RmVariant::Kernel | RmVariant::DropBeforeAlloc, 0) => { t.before = n.reserved; n.reserved += RM_TICKET; t.pc = 1; }
        (RmVariant::Kernel | RmVariant::DropBeforeAlloc, 1) => { t.used_seen = n.used; t.pc = 2; }
        (RmVariant::Kernel | RmVariant::DropBeforeAlloc, 2) => { t.cached_seen = n.cached; t.pc = 3; }
        (RmVariant::Kernel | RmVariant::DropBeforeAlloc, 3) => {
            if !fits(t, t.before) { t.pc = 8; }
            else { t.accepted = true; t.pc = if v == RmVariant::DropBeforeAlloc { 7 } else { 4 }; }
        }
        // DropBeforeAlloc: the ticket goes before the first chunk.
        (RmVariant::DropBeforeAlloc, 7) => { n.reserved -= RM_TICKET; t.pc = 4; }
        (_, 8) => { n.reserved -= RM_TICKET; t.pc = 9; }
        // ReadFirst (the old order): 0 read used, 1 read the CPU lists, 2 check against them and
        // add in one CAS.
        (RmVariant::ReadFirst, 0) => { t.used_seen = n.used; t.pc = 1; }
        (RmVariant::ReadFirst, 1) => { t.cached_seen = n.cached; t.pc = 2; }
        (RmVariant::ReadFirst, 2) => {
            if fits(t, n.reserved) { n.reserved += RM_TICKET; t.accepted = true; t.pc = 4; } else { t.pc = 9; }
        }
        // Accepted: allocate the ticket in chunks while holding it, then drop it (5; already
        // dropped in DropBeforeAlloc), then free (6).
        (_, 4) => {
            let done = t.allocated + RM_CHUNK == RM_TICKET;
            let next = if done { if v == RmVariant::DropBeforeAlloc { 6 } else { 5 } } else { 4 };
            t.allocated += RM_CHUNK;
            t.pc = next;
            if s.cached >= RM_CHUNK {
                let mut a = n;
                a.cached -= RM_CHUNK;
                out.push(a);
            }
            n.used += RM_CHUNK;
        }
        (_, 5) => { n.reserved -= RM_TICKET; t.pc = 6; }
        (_, 6) => {
            let a = t.allocated;
            t.allocated = 0;
            t.accepted = false;
            t.pc = 9;
            if s.cached + a <= RM_CACHE_MAX {
                let mut c = n;
                c.cached += a;
                out.push(c);
            }
            n.used -= a;
        }
        _ => return out,
    }
    out.push(n);
    out
}

// The heap really in use plus what accepted tasks may still allocate never passes the limit.
fn rm_holds(s: &RmState) -> bool {
    let owed: u64 = s.t.iter().filter(|t| t.accepted).map(|t| RM_TICKET - t.allocated).sum();
    s.used - s.cached + owed <= RM_LIMIT
}

fn rm_explore(v: RmVariant) -> (bool, usize, bool, bool) {
    use std::collections::HashSet;
    let start = RmState { used: RM_USED0, cached: 0, reserved: 0, t: [RmTask::default(); RM_TASKS] };
    let mut seen = HashSet::new();
    let mut stack = vec![start];
    let (mut ok, mut refused, mut ends_clean) = (true, false, true);
    while let Some(s) = stack.pop() {
        if !seen.insert(s) { continue; }
        if !rm_holds(&s) { ok = false; }
        let mut any = false;
        for i in 0..RM_TASKS {
            for n in rm_step(v, &s, i) {
                any = true;
                // A refusal: the roll-back step, or the old order's check that adds nothing.
                if n.t[i].pc == 9 && (s.t[i].pc == 8 || (v == RmVariant::ReadFirst && s.t[i].pc == 2 && !n.t[i].accepted)) { refused = true; }
                stack.push(n);
            }
        }
        // At the end nothing is promised and the heap is back (blocks may sit in a CPU list).
        if !any && (s.reserved != 0 || s.used - s.cached != RM_USED0) { ends_clean = false; }
    }
    (ok, seen.len(), refused, ends_clean)
}

/// The model: the kernel's order holds in every state, with refusals, and ends with nothing
/// promised; both broken orders are caught (a state over the limit).
fn reservation_model() -> bool {
    let (k_ok, k_states, k_refused, k_clean) = rm_explore(RmVariant::Kernel);
    let (r_ok, _, _, _) = rm_explore(RmVariant::ReadFirst);
    let (d_ok, _, _, _) = rm_explore(RmVariant::DropBeforeAlloc);
    if std::env::var("MEMHOST_VERBOSE").is_ok() {
        eprintln!("model: kernel ok={} states={} refused={} clean={}; read-first ok={}; drop-before-alloc ok={}", k_ok, k_states, k_refused, k_clean, r_ok, d_ok);
    }
    k_ok && k_states > 1000 && k_refused && k_clean && !r_ok && !d_ok
}

fn main() {
    let mut fails = 0;
    line(1, "saturating arithmetic at u64::MAX - 1 / u64::MAX / i64::MIN / i64::MAX, ALLOC TEST's sequences, control C's need per call (a big rise without a clean window not hidden by another call's small one)", arithmetic(), &mut fails);
    line(2, "LIVE: a free below zero and an add past u64::MAX refused (one overflow each), above the heap marked", live(), &mut fails);
    line(3, "least free heap and the margin above the reserve: peak above the heap and at u64::MAX, no wrap", margins(), &mut fails);
    line(4, "overflow counters (task / interrupt, LIVE, table, dead tasks) stop at u64::MAX", error_counters(), &mut fails);
    line(5, "LIVE, its peak and an overflow counter from 4 threads at once; the heap reservation model: every interleaving of 3 tasks (add, read used, read the CPU lists, check - separate steps) within the limit after every step, the old order and an early ticket drop caught", threads() && reservation_model(), &mut fails);
    std::process::exit(if fails == 0 { 0 } else { 1 });
}
