// The heap measurement's arithmetic – no state of its own, no kernel dependency.
// One source for both users: memory/heapacct.rs includes it (`include!`), and MEM HOST TEST
// (tests/memhost.sh) compiles it for the build host with tests/memhost.rs – plus a broken copy
// that must fail.  No `use` here (the including file has its own); full paths instead.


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
// Saturating counters (the overflow counters: a task's and a CPU's interrupt counter
// with `sat_inc_local`; LIVE_OVERFLOW, DEAD_OVERFLOW and TABLE_OVERFLOW with
// `sat_inc_shared` / `sat_add_shared`)
// ------------------------------------------------------------

/// +1 on a counter only this CPU writes (with IF = 0): stays at u64::MAX.
pub fn sat_inc_local(c: &core::sync::atomic::AtomicU64) {
    use core::sync::atomic::Ordering::Relaxed;
    c.store(c.load(Relaxed).saturating_add(1), Relaxed);
}

/// +n on a counter several CPUs write: a `fetch_update` loop, never `fetch_add`;
/// stays at u64::MAX.  `true` when it saturated.
pub fn sat_add_shared(c: &core::sync::atomic::AtomicU64, n: u64) -> bool {
    use core::sync::atomic::Ordering::Relaxed;
    let mut hit = false;
    let _ = c.fetch_update(Relaxed, Relaxed, |v| {
        let (s, sat) = sat_add(v, n);
        hit = sat;
        Some(s)
    });
    hit
}

pub fn sat_inc_shared(c: &core::sync::atomic::AtomicU64) {
    sat_add_shared(c, 1);
}

// ------------------------------------------------------------
// LIVE and its peak
// ------------------------------------------------------------

/// An allocation of `size` given to a caller: `live` += size with `checked_add` (never a second
/// read: the peak comes from the value the atomic operation returned), `peak` = the highest
/// value; a failed add (LIVE unchanged) or a value above `heap_max` adds one to `overflow`.
/// Returns LIVE after the allocation (None – the add failed).
pub fn live_on_alloc(
    live: &core::sync::atomic::AtomicU64,
    peak: &core::sync::atomic::AtomicU64,
    overflow: &core::sync::atomic::AtomicU64,
    size: u64,
    heap_max: u64,
) -> Option<u64> {
    use core::sync::atomic::Ordering::Relaxed;
    match live.fetch_update(Relaxed, Relaxed, |v| live_add(v, size)) {
        Ok(prev) => {
            let now = prev + size; // checked_add above succeeded
            peak.fetch_max(now, Relaxed);
            if now > heap_max {
                sat_inc_shared(overflow);
            }
            Some(now)
        }
        Err(_) => {
            sat_inc_shared(overflow);
            None
        }
    }
}

/// A block of `size` given back: `live` −= size with `checked_sub`; going below zero (LIVE
/// unchanged) adds one to `overflow`.
pub fn live_on_free(live: &core::sync::atomic::AtomicU64, overflow: &core::sync::atomic::AtomicU64, size: u64) {
    use core::sync::atomic::Ordering::Relaxed;
    if live.fetch_update(Relaxed, Relaxed, |v| live_sub(v, size)).is_err() {
        sat_inc_shared(overflow);
    }
}

/// What one call needed (bytes), from two estimates of the SAME call: the heap's growth in its
/// clean window (`clean_held`, None when the window was noisy or not its own) and its rise (its
/// own allocations less its own frees).  Each is high in its own way – the window also sees a
/// kernel task allocating, the rise also counts the call's blocks another task freed – so the
/// smaller one is taken; without a clean window the rise alone.
pub fn call_need(clean_held: Option<u64>, rise: u64) -> u64 {
    match clean_held {
        Some(h) => h.min(rise),
        None => rise,
    }
}

/// A row's need after one more call: the largest per-call need.  Never the smaller of the
/// row's largest window and its largest rise – those two can come from different calls (a call
/// with a big window and a small rise, another with a big rise and no clean window: the
/// smaller maximum hides the second call).
pub fn need_after(row_need: u64, clean_held: Option<u64>, rise: u64) -> u64 {
    row_need.max(call_need(clean_held, rise))
}
