// MEM HOST TEST: the kernel heap measurement's arithmetic (kernel/memory/heapacct_math.rs –
// the same file the kernel includes, no copy) compiled for this computer and checked at its
// edges: u64::MAX − 1 / u64::MAX, i64::MIN / i64::MAX, LIVE at zero and past u64::MAX, a peak
// above the heap and at u64::MAX, the overflow counters, and LIVE from several threads at once.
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

fn main() {
    let mut fails = 0;
    line(1, "saturating arithmetic at u64::MAX - 1 / u64::MAX / i64::MIN / i64::MAX, ALLOC TEST's sequences", arithmetic(), &mut fails);
    line(2, "LIVE: a free below zero and an add past u64::MAX refused (one overflow each), above the heap marked", live(), &mut fails);
    line(3, "least free heap and the margin above the reserve: peak above the heap and at u64::MAX, no wrap", margins(), &mut fails);
    line(4, "overflow counters (task / interrupt, LIVE, table, dead tasks) stop at u64::MAX", error_counters(), &mut fails);
    line(5, "LIVE, its peak and an overflow counter from 4 threads at once", threads(), &mut fails);
    std::process::exit(if fails == 0 { 0 } else { 1 });
}
