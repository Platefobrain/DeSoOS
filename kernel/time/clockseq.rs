// The tick count against the HPET: the pure arithmetic and the seqlock of the comparison state.
//
// No `use` and no dependencies: kernel/time/mod.rs includes this file with `include!` and so do
// the host tests (tests/clockhost – the arithmetic at its edges and the seqlock under `loom`).
// The including file supplies `A64` (an atomic u64 with `load`, `store` and `fetch_add` taking
// an ordering) and `SeqCst` (the sequentially consistent ordering).
//
// The seqlock has one writer – CPU 0's PIT handler, with IF = 0, so it never interrupts itself.
// Every operation of the protocol is SeqCst, the number and the fields, for the writer and the
// reader: all of them lie in one total order, each read sees the last earlier write of its
// variable, so a reader whose two reads of the number are equal and even read every field
// between the end of one window and the start of the next – all from that one window.

/// The most ticks one PIT interrupt adds; the rest follows in the next interrupts (the target is
/// computed from the start every time, so nothing is lost).
pub const STEP_MAX: u64 = 10_000;

/// HPET ticks between two raw reads: a 64-bit counter – plain wrapping subtraction (a read
/// "from the future", above 2^63, counts as 0); a 32-bit counter – modulo 2^32 on the low bits.
pub fn hpet_delta(last: u64, now: u64, wide: bool) -> u64 {
    if wide {
        let d = now.wrapping_sub(last);
        if d > u64::MAX / 2 { 0 } else { d }
    } else {
        (now as u32).wrapping_sub(last as u32) as u64
    }
}

/// The ticks the clock should show: TICKS_FIRST + HPET_TOTAL × period (fs) × PIT frequency (mHz)
/// / 10^18, rounded down from the exact value (never a sum of rounded steps, so the error stays
/// below one tick).  2^64 × 10^8 × 1.2·10^6 < 2^114 – fits in u128.
pub fn target_ticks(ticks_first: u64, hpet_total: u64, period_fs: u64, pit_mhz: u64) -> u64 {
    let t = hpet_total as u128 * period_fs as u128 * pit_mhz as u128 / 1_000_000_000_000_000_000u128;
    ticks_first.saturating_add(if t > u64::MAX as u128 { u64::MAX } else { t as u64 })
}

/// (ticks to add, the gap before the limit): n = min(max(0, target − ticks), STEP_MAX).
pub fn step(target: u64, ticks: u64) -> (u64, u64) {
    let want = target.saturating_sub(ticks);
    (if want > STEP_MAX { STEP_MAX } else { want }, want)
}

/// One update by a PIT interrupt: (ticks to add, ticks due before the limit, the new HPET_TOTAL).
#[allow(clippy::too_many_arguments)]
pub fn update(ticks_first: u64, hpet_total: u64, hpet_last: u64, now: u64, wide: bool, ticks: u64, period_fs: u64, pit_mhz: u64) -> (u64, u64, u64) {
    let total = hpet_total.saturating_add(hpet_delta(hpet_last, now, wide));
    let (n, want) = step(target_ticks(ticks_first, total, period_fs, pit_mhz), ticks);
    (n, want, total)
}

/// What one update adds to the counters: (an interrupt without a tick, ticks beyond 1, an
/// interrupt the limit cut – only when strictly more than STEP_MAX was due, the rest left).
pub fn tally(n: u64, want: u64) -> (u64, u64, u64, u64) {
    (
        if n == 0 { 1 } else { 0 },
        n.saturating_sub(1),
        if want > STEP_MAX { 1 } else { 0 },
        want.saturating_sub(STEP_MAX),
    )
}

/// Half the wrap period of a 32-bit HPET counter in ms (2^31 ticks).
pub fn half_wrap_ms(period_fs: u64) -> u64 {
    ((1u128 << 31) * period_fs as u128 / 1_000_000_000_000) as u64
}

/// A 32-bit counter: a gap of at least half a wrap period (measured by a coarse second clock)
/// may have lost whole periods – a risk, not a measurement.
pub fn wrap_risk(gap_ms: u64, period_fs: u64) -> bool {
    gap_ms >= half_wrap_ms(period_fs)
}

/// HPET ticks in µs.
pub fn hpet_us(ticks: u64, period_fs: u64) -> u64 {
    (ticks as u128 * period_fs as u128 / 1_000_000_000) as u64
}

/// PIT ticks in µs.
pub fn ticks_us(ticks: u64, pit_mhz: u64) -> u64 {
    if pit_mhz == 0 {
        return 0;
    }
    (ticks as u128 * 1_000_000_000 / pit_mhz as u128) as u64
}

/// The comparison state published by one PIT interrupt.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Snapshot {
    /// 1 once the comparison has started (the first window), 0 before.
    pub started: u64,
    /// The tick count and the raw HPET at the start – never change afterwards.
    pub ticks_first: u64,
    pub hpet_first: u64,
    /// HPET ticks since the start (the counter widened to 64 bits).
    pub hpet_total: u64,
    /// The raw HPET read by the last update.
    pub hpet_last: u64,
    /// The tick count right after the last update.
    pub ticks_at_update: u64,
}

pub struct ClockSeq {
    /// Odd while the writer is inside a window.
    pub seq: A64,
    pub started: A64,
    pub ticks_first: A64,
    pub hpet_first: A64,
    pub hpet_total: A64,
    pub hpet_last: A64,
    pub ticks_at_update: A64,
}

impl ClockSeq {
    /// One window of the only writer: opens it (odd number), lets `f` compute the new state
    /// (it may read the fields – nobody else writes them), stores it, closes it (even number).
    pub fn write(&self, f: impl FnOnce(&Self) -> Snapshot) {
        self.seq.fetch_add(1, SeqCst);
        let v = f(self);
        self.store_fields(&v);
        self.seq.fetch_add(1, SeqCst);
    }

    fn store_fields(&self, v: &Snapshot) {
        self.started.store(v.started, SeqCst);
        self.ticks_first.store(v.ticks_first, SeqCst);
        self.hpet_first.store(v.hpet_first, SeqCst);
        self.hpet_total.store(v.hpet_total, SeqCst);
        self.hpet_last.store(v.hpet_last, SeqCst);
        self.ticks_at_update.store(v.ticks_at_update, SeqCst);
    }

    /// One try of a reader: Some(state of one window), or None – the writer was inside a window
    /// or finished one meanwhile (try again).
    pub fn try_read(&self) -> Option<Snapshot> {
        let s1 = self.seq.load(SeqCst);
        if s1 & 1 != 0 {
            return None;
        }
        let v = Snapshot {
            started: self.started.load(SeqCst),
            ticks_first: self.ticks_first.load(SeqCst),
            hpet_first: self.hpet_first.load(SeqCst),
            hpet_total: self.hpet_total.load(SeqCst),
            hpet_last: self.hpet_last.load(SeqCst),
            ticks_at_update: self.ticks_at_update.load(SeqCst),
        };
        let s2 = self.seq.load(SeqCst);
        if s1 != s2 {
            return None;
        }
        Some(v)
    }
}
