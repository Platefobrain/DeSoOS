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
// interleaving of 3 tasks, each one atomic step at a time – reserve (add to RESERVED, then read
// `used` and check, or roll back), allocate the ticket in chunks while holding it, drop the
// ticket, free the blocks.  After EVERY step: the heap in use plus what accepted tasks may still
// allocate never passes the limit (not used + RESERVED: a holder's blocks count in both until it
// drops its ticket, on purpose).  The kernel's order must hold; two broken orders must not –
// read `used` first and add afterwards (the order before v0.90.11), and drop the ticket before
// allocating.  The numbers are small so that tickets are refused.
// ------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum RmVariant { Kernel, ReadFirst, DropBeforeAlloc }

const RM_LIMIT: u64 = 9;
const RM_USED0: u64 = 1;
const RM_TICKET: u64 = 4;
const RM_CHUNK: u64 = 2;
const RM_TASKS: usize = 3;

#[derive(Clone, Copy, Default, Hash, PartialEq, Eq)]
struct RmTask { pc: u8, before: u64, used_seen: u64, allocated: u64, accepted: bool }

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct RmState { used: u64, reserved: u64, t: [RmTask; RM_TASKS] }

// One atomic step of task i; None = the task is done.
fn rm_step(v: RmVariant, s: &RmState, i: usize) -> Option<RmState> {
    let mut n = *s;
    let t = &mut n.t[i];
    match (v, t.pc) {
        // Kernel: 0 add, 1 read used + check (accept or 2 rollback), 3.. alloc chunks, drop, free.
        (RmVariant::Kernel, 0) => { t.before = n.reserved; n.reserved += RM_TICKET; t.pc = 1; }
        (RmVariant::Kernel, 1) => {
            if n.used + t.before + RM_TICKET <= RM_LIMIT { t.accepted = true; t.pc = 3; } else { t.pc = 2; }
        }
        (RmVariant::Kernel, 2) => { n.reserved -= RM_TICKET; t.pc = 9; }
        // ReadFirst (the old order): 0 read used, 1 check against it and add in one CAS.
        (RmVariant::ReadFirst, 0) => { t.used_seen = n.used; t.pc = 1; }
        (RmVariant::ReadFirst, 1) => {
            if t.used_seen + n.reserved + RM_TICKET <= RM_LIMIT { n.reserved += RM_TICKET; t.accepted = true; t.pc = 3; } else { t.pc = 9; }
        }
        (RmVariant::DropBeforeAlloc, 0) => { t.before = n.reserved; n.reserved += RM_TICKET; t.pc = 1; }
        (RmVariant::DropBeforeAlloc, 1) => {
            if n.used + t.before + RM_TICKET <= RM_LIMIT { t.accepted = true; t.pc = 3; } else { t.pc = 2; }
        }
        (RmVariant::DropBeforeAlloc, 2) => { n.reserved -= RM_TICKET; t.pc = 9; }
        // Accepted: allocate the ticket in chunks while holding it, then drop it, then free.
        (_, 3) => {
            if v == RmVariant::DropBeforeAlloc { n.reserved -= RM_TICKET; t.pc = 4; }
            else { n.used += RM_CHUNK; t.allocated += RM_CHUNK; if t.allocated == RM_TICKET { t.pc = 5; } }
        }
        (_, 4) => { n.used += RM_CHUNK; t.allocated += RM_CHUNK; if t.allocated == RM_TICKET { t.pc = 6; } }
        (_, 5) => { n.reserved -= RM_TICKET; t.pc = 6; }
        (_, 6) => { n.used -= t.allocated; t.allocated = 0; t.accepted = false; t.pc = 9; }
        _ => return None,
    }
    Some(n)
}

// The heap in use plus what accepted tasks may still allocate never passes the limit.
fn rm_holds(s: &RmState) -> bool {
    let owed: u64 = s.t.iter().filter(|t| t.accepted).map(|t| RM_TICKET - t.allocated).sum();
    s.used + owed <= RM_LIMIT
}

fn rm_explore(v: RmVariant) -> (bool, usize, bool, bool) {
    use std::collections::HashSet;
    let start = RmState { used: RM_USED0, reserved: 0, t: [RmTask::default(); RM_TASKS] };
    let mut seen = HashSet::new();
    let mut stack = vec![start];
    let (mut ok, mut refused, mut ends_clean) = (true, false, true);
    while let Some(s) = stack.pop() {
        if !seen.insert(s) { continue; }
        if !rm_holds(&s) { ok = false; }
        let mut any = false;
        for i in 0..RM_TASKS {
            if let Some(n) = rm_step(v, &s, i) {
                any = true;
                if n.t[i].pc == 9 && !n.t[i].accepted && s.t[i].pc <= 2 { refused = true; }
                stack.push(n);
            }
        }
        if !any && (s.reserved != 0 || s.used != RM_USED0) { ends_clean = false; }
    }
    (ok, seen.len(), refused, ends_clean)
}

/// The model: the kernel's order holds in every state, with refusals, and ends with nothing
/// promised; both broken orders are caught (a state over the limit).
fn reservation_model() -> bool {
    let (k_ok, k_states, k_refused, k_clean) = rm_explore(RmVariant::Kernel);
    let (r_ok, _, _, _) = rm_explore(RmVariant::ReadFirst);
    let (d_ok, _, _, _) = rm_explore(RmVariant::DropBeforeAlloc);
    k_ok && k_states > 1000 && k_refused && k_clean && !r_ok && !d_ok
}

fn main() {
    let mut fails = 0;
    line(1, "saturating arithmetic at u64::MAX - 1 / u64::MAX / i64::MIN / i64::MAX, ALLOC TEST's sequences", arithmetic(), &mut fails);
    line(2, "LIVE: a free below zero and an add past u64::MAX refused (one overflow each), above the heap marked", live(), &mut fails);
    line(3, "least free heap and the margin above the reserve: peak above the heap and at u64::MAX, no wrap", margins(), &mut fails);
    line(4, "overflow counters (task / interrupt, LIVE, table, dead tasks) stop at u64::MAX", error_counters(), &mut fails);
    line(5, "LIVE, its peak and an overflow counter from 4 threads at once; the heap reservation model: every interleaving of 3 tasks within the limit, the old order and an early ticket drop caught", threads() && reservation_model(), &mut fails);
    std::process::exit(if fails == 0 { 0 } else { 1 });
}
