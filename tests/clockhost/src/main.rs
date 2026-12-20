// CLOCK HOST TEST – kernel/time/clockseq.rs (the file the kernel includes) on the host.
//
//   1/7 the arithmetic: regular PIT interrupts, a 10 s gap followed by 10 000 late interrupts
//       (as KVM delivers them), a 60 s gap made up in at most 7 interrupts with the counters
//       of the limit equal to what this test counts itself, the extreme values
//   2/7 a 32-bit HPET: minutes of interrupts across wraps, a 10 s gap across a wrap, the wrap
//       risk at half a period, and the loss it warns about (a gap longer than a period)
//   3/7 the seqlock under loom: a writer with 2 windows, a reader with one snapshot – the
//       interleavings with at most 3 preemptions (CLOCKHOST_FULL=1: every interleaving, about
//       10 million executions) and every ordering the memory model allows; each snapshot from
//       one window
//   4/7 broken versions (tests/clockhost.sh makes them from the same file): no second read of
//       the number, no odd check, Relaxed instead of SeqCst, the closing number before the
//       fields – loom must find a snapshot from two windows in every one
//   5/7 the record of a CPU's last spin round (kernel/sched/spinrec.rs – spin.rs's SPIN_REC)
//       under loom: a writer with 2 writes, a reader with one read – a read marked consistent
//       has the fields of one write
//   6/7 the protocol that record had before (Release / Acquire on the number, Relaxed fields –
//       made by the script from the same file): loom must find a consistent-looking read with
//       fields of two writes
//   7/7 the disk claim (kernel/block/claimseq.rs – `desofs check`, `repair`, `format` against
//       mounts and every other write), under loom with a loom Mutex as the disk's lock:
//       an owner (claim, two reads, its own write, then the claim given back – the same way
//       after an error or a kill), a mount (count, write, uncount) and an ordinary writer; then
//       two owners, one of them ending at once (an error after the claim), and a writer that
//       is refused and tries again.  Never two owners, never an owner and a mount, no foreign
//       write while the disk is claimed, both words 0 at the end and the next claim succeeds.
//       Four broken copies (the script makes them from the same file) must be caught: the
//       claim read before the lock, a mount that reads before it counts, a claim that ignores
//       mounts, a write check that ignores the claim
//
// tests/clockhost.sh puts the real file and the broken copies in build/clockhost/gen
// (CLOCKHOST_GEN).  Exit code 0 = every part PASS.

use std::sync::atomic::{AtomicUsize, Ordering as StdOrdering};

macro_rules! protocol {
    ($m:ident, $file:literal) => {
        #[allow(dead_code, unused_imports)]
        mod $m {
            type A64 = loom::sync::atomic::AtomicU64;
            use loom::sync::atomic::Ordering::{Relaxed, SeqCst};
            include!(concat!(env!("CLOCKHOST_GEN"), "/", $file));
        }
    };
}

protocol!(real, "real.rs");
protocol!(no_second_read, "broken_a.rs");
protocol!(no_odd_check, "broken_b.rs");
protocol!(relaxed, "broken_c.rs");
protocol!(close_first, "broken_d.rs");

macro_rules! spinrec {
    ($m:ident, $file:literal) => {
        #[allow(dead_code, unused_imports)]
        mod $m {
            type A64 = loom::sync::atomic::AtomicU64;
            use loom::sync::atomic::Ordering::{Acquire, Relaxed, Release, SeqCst};
            include!(concat!(env!("CLOCKHOST_GEN"), "/", $file));
        }
    };
}

spinrec!(spin_real, "spinrec_real.rs");
spinrec!(spin_old, "spinrec_old.rs");

macro_rules! claimseq {
    ($m:ident, $file:literal) => {
        #[allow(dead_code, unused_imports)]
        mod $m {
            type A64 = loom::sync::atomic::AtomicU64;
            use loom::sync::atomic::Ordering::SeqCst;
            include!(concat!(env!("CLOCKHOST_GEN"), "/", $file));
        }
    };
}

claimseq!(claim_real, "claimseq_real.rs");
claimseq!(claim_lock_late, "claimseq_a.rs");
claimseq!(claim_mount_read_first, "claimseq_b.rs");
claimseq!(claim_ignores_mounts, "claimseq_c.rs");
claimseq!(claim_write_ignores, "claimseq_d.rs");

/// The same file with ordinary atomics – the arithmetic.
#[allow(dead_code)]
mod plain {
    type A64 = std::sync::atomic::AtomicU64;
    use std::sync::atomic::Ordering::SeqCst;
    include!(concat!(env!("CLOCKHOST_GEN"), "/real.rs"));
}

use plain::{half_wrap_ms, hpet_delta, tally, target_ticks, update, wrap_risk, STEP_MAX};

/// QEMU's HPET: 100 MHz (10 ns = 10 000 000 fs); the PIT at divisor 1193: 1000.152 Hz.
const PERIOD: u64 = 10_000_000;
const MHZ: u64 = 1_000_152;
/// HPET ticks per second and per PIT period.
const HPET_HZ: u64 = 1_000_000_000_000_000 / PERIOD;
const PIT_PERIOD: u64 = HPET_HZ * 1000 / MHZ;

/// CPU 0's PIT handler, modelled: the HPET in absolute ticks (the counter shows all 64 bits or
/// the low 32), the tick count, the comparison state and the counters.
struct Sim {
    wide: bool,
    abs: u64,
    abs_first: u64,
    first: u64,
    ticks: u64,
    total: u64,
    last: u64,
    no_advance: u64,
    caught_up: u64,
    deferred_irqs: u64,
    deferred_max: u64,
}

impl Sim {
    fn new(wide: bool, abs: u64, ticks_before: u64) -> Sim {
        // The first window: the start, no tick added.
        let raw = if wide { abs } else { abs & 0xffff_ffff };
        Sim { wide, abs, abs_first: abs, first: ticks_before, ticks: ticks_before, total: 0, last: raw, no_advance: 0, caught_up: 0, deferred_irqs: 0, deferred_max: 0 }
    }
    fn raw(&self) -> u64 {
        if self.wide { self.abs } else { self.abs & 0xffff_ffff }
    }
    /// One PIT interrupt after `dt` HPET ticks: (n, due before the limit).
    fn irq(&mut self, dt: u64) -> Result<(u64, u64), String> {
        self.abs += dt;
        let before = self.ticks;
        let (n, want, total) = update(self.first, self.total, self.last, self.raw(), self.wide, self.ticks, PERIOD, MHZ);
        if n > STEP_MAX {
            return Err(format!("{} ticks in one interrupt", n));
        }
        self.ticks += n;
        self.total = total;
        self.last = self.raw();
        if self.ticks < before {
            return Err(format!("the tick count went down: {} -> {}", before, self.ticks));
        }
        let (a, b, c, d) = tally(n, want);
        self.no_advance += a;
        self.caught_up += b;
        self.deferred_irqs += c;
        if c > 0 {
            self.deferred_max = self.deferred_max.max(d);
        }
        Ok((n, want))
    }
    /// The ticks due by the real elapsed time (computed here, not by clockseq.rs).
    fn ideal(&self) -> u64 {
        self.first + ((self.abs - self.abs_first) as u128 * PERIOD as u128 * MHZ as u128 / 1_000_000_000_000_000_000u128) as u64
    }
    /// Ticks behind the real time (0 = exact: the count is the floor of the real value).
    fn behind(&self) -> i64 {
        self.ideal() as i64 - self.ticks as i64
    }
}

/// A small deterministic generator (xorshift) for the jitter of the interrupts.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    /// A PIT period ± 5 %.
    fn period(&mut self) -> u64 {
        PIT_PERIOD - PIT_PERIOD / 20 + self.next() % (PIT_PERIOD / 10)
    }
}

fn part_arith() -> Result<String, String> {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut s = Sim::new(true, 123_456_789, 5_000);
    // Regular interrupts for 2 s: exact after every one.
    for i in 0..2_000 {
        s.irq(rng.period())?;
        if s.behind() != 0 {
            return Err(format!("regular interrupt {}: {} ticks behind", i, s.behind()));
        }
    }
    // A 10 s gap, then 10 000 late interrupts 10 µs apart (each with nothing due).
    let na0 = s.no_advance;
    let (n, want) = s.irq(10 * HPET_HZ)?;
    let first_gap = (n, want);
    for i in 0..10_000 {
        s.irq(HPET_HZ / 100_000)?;
        if s.behind() < 0 {
            return Err(format!("late interrupt {}: {} ticks ahead of the real time", i, -s.behind()));
        }
    }
    if s.behind() != 0 {
        return Err(format!("after a 10 s gap and 10 000 late interrupts: {} ticks behind", s.behind()));
    }
    // Only the ticks that fell due while they came (100 ms) and the rest above the limit may be
    // added by the late interrupts; every other one adds nothing.
    let late_zero = s.no_advance - na0;
    let due_meanwhile = (HPET_HZ / 100_000 * 10_000) * 1000 / HPET_HZ * MHZ / 1_000_000 + 2 + first_gap.1.saturating_sub(first_gap.0);
    if 10_000 - late_zero > due_meanwhile {
        return Err(format!("{} of 10 000 late interrupts added ticks (at most {})", 10_000 - late_zero, due_meanwhile));
    }
    // A 60 s gap, then regular interrupts: caught up in at most 7, the limit counted here.
    let (d0, dm0) = (s.deferred_irqs, s.deferred_max);
    let mut abs = s.abs + 60 * HPET_HZ;
    let mut irqs = 0u64;
    let (mut cut, mut cut_max) = (0u64, 0u64);
    let mut dt = 60 * HPET_HZ;
    loop {
        // What is due before this interrupt, computed independently of clockseq.rs.
        let due = s.first + ((abs - s.abs_first) as u128 * PERIOD as u128 * MHZ as u128 / 1_000_000_000_000_000_000u128) as u64 - s.ticks;
        if due > STEP_MAX {
            cut += 1;
            cut_max = cut_max.max(due - STEP_MAX);
        }
        s.irq(dt)?;
        irqs += 1;
        if s.behind() == 0 {
            break;
        }
        if irqs > 20 {
            return Err(format!("a 60 s gap not made up in 20 interrupts ({} ticks behind)", s.behind()));
        }
        dt = rng.period();
        abs += dt;
    }
    if irqs > 7 {
        return Err(format!("a 60 s gap made up in {} interrupts (at most 7)", irqs));
    }
    let (dd, dmax) = (s.deferred_irqs - d0, s.deferred_max.max(dm0));
    if dd != cut || dmax != cut_max {
        return Err(format!("the limit's counters {} / {} - this test counted {} / {}", dd, dmax, cut, cut_max));
    }
    // Exactly STEP_MAX due: not a cut.
    if tally(STEP_MAX, STEP_MAX).2 != 0 || tally(STEP_MAX, STEP_MAX + 1).2 != 1 {
        return Err("exactly STEP_MAX due counted as a cut (or STEP_MAX + 1 not)".into());
    }
    // The extremes: no overflow (overflow checks are on), saturation instead.
    let big = target_ticks(u64::MAX - 5, u64::MAX, 100_000_000, 1_200_000);
    let fits = target_ticks(0, u64::MAX, 100_000_000, 1_200_000);
    let want_fits = (u64::MAX as u128 * 100_000_000 * 1_200_000 / 1_000_000_000_000_000_000u128) as u64;
    if big != u64::MAX || fits != want_fits {
        return Err(format!("extremes: {} / {} (want {} / {})", big, fits, u64::MAX, want_fits));
    }
    if hpet_delta(u64::MAX, 3, true) != 4 || hpet_delta(5, 3, true) != 0 || hpet_delta(0xffff_fff0, 0x10, false) != 0x20 {
        return Err("hpet_delta at the edges".into());
    }
    let (n, _, total) = update(0, u64::MAX - 1, 0, 10, true, u64::MAX, PERIOD, MHZ);
    if n != 0 || total != u64::MAX {
        return Err(format!("update at the edges: n {} total {}", n, total));
    }
    Ok(format!(
        "2000 regular interrupts exact; a 10 s gap (first interrupt {} of {} due) + 10 000 late interrupts ({} added nothing) exact; a 60 s gap made up in {} interrupts, {} cut by the limit (largest rest {}) as counted here; extremes saturate",
        first_gap.0, first_gap.1, late_zero, irqs, cut, cut_max
    ))
}

fn part_narrow() -> Result<String, String> {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    // A 32-bit counter starting just below a wrap.
    let mut s = Sim::new(false, (1u64 << 32) - 5 * HPET_HZ, 77);
    let mut wraps = 0;
    for i in 0..180_000 {
        let before = s.abs >> 32;
        s.irq(rng.period())?;
        wraps += (s.abs >> 32) - before;
        if s.behind() != 0 {
            return Err(format!("interrupt {}: {} ticks behind", i, s.behind()));
        }
    }
    if wraps < 4 {
        return Err(format!("only {} wraps in 3 minutes", wraps));
    }
    // A 10 s gap across a wrap: counted right.
    while (s.abs & 0xffff_ffff) < (1u64 << 32) - 3 * HPET_HZ {
        s.irq(rng.period())?;
    }
    s.irq(10 * HPET_HZ)?;
    let mut k = 0;
    while s.behind() != 0 {
        s.irq(rng.period())?;
        k += 1;
        if k > 10 {
            return Err(format!("a 10 s gap across a wrap: {} ticks behind after 10 interrupts", s.behind()));
        }
    }
    let half = half_wrap_ms(PERIOD);
    if half != 21_474 || wrap_risk(half - 1, PERIOD) || !wrap_risk(half, PERIOD) || wrap_risk(10_000, PERIOD) || !wrap_risk(30_000, PERIOD) {
        return Err(format!("the wrap risk: half a period {} ms", half));
    }
    // A gap longer than a period (50 s): the counter shows 50 − 42.9 s – the loss the risk warns about.
    s.irq(50 * HPET_HZ)?;
    for _ in 0..3 {
        s.irq(rng.period())?;
    }
    let lost = s.behind() as u64;
    let period_ticks = ((1u128 << 32) * PERIOD as u128 * MHZ as u128 / 1_000_000_000_000_000_000u128) as u64;
    if lost.abs_diff(period_ticks) > 1 || !wrap_risk(50_000, PERIOD) {
        return Err(format!("a 50 s gap: {} ticks lost, one wrap period is {}", lost, period_ticks));
    }
    Ok(format!(
        "180 000 interrupts across {} wraps exact; a 10 s gap across a wrap exact; risk from {} ms (half a period); a 50 s gap loses one period ({} ticks) and is flagged",
        wraps, half, lost
    ))
}

/// loom: a writer with 2 windows (every field = the window's number), a reader with one
/// snapshot – it must come from one window.  Ok(executions) or Err(the panic's message).
macro_rules! model {
    ($m:ident) => {{
        static EXECS: AtomicUsize = AtomicUsize::new(0);
        EXECS.store(0, StdOrdering::SeqCst);
        let r = std::panic::catch_unwind(|| {
            let mut b = loom::model::Builder::new();
            // CLOCKHOST_FULL=1: every interleaving (about 10 million executions, minutes);
            // otherwise at most 3 preemptions (thousands, a fraction of a second).
            b.preemption_bound = if std::env::var("CLOCKHOST_FULL").is_ok() { None } else { Some(3) };
            b.check(|| {
                EXECS.fetch_add(1, StdOrdering::SeqCst);
                use loom::sync::atomic::AtomicU64 as L;
                let c = loom::sync::Arc::new($m::ClockSeq {
                    seq: L::new(0),
                    started: L::new(0),
                    ticks_first: L::new(0),
                    hpet_first: L::new(0),
                    hpet_total: L::new(0),
                    hpet_last: L::new(0),
                    ticks_at_update: L::new(0),
                });
                let w = c.clone();
                let t = loom::thread::spawn(move || {
                    for k in 1..=2u64 {
                        w.write(|_| $m::Snapshot { started: k, ticks_first: k, hpet_first: k, hpet_total: k, hpet_last: k, ticks_at_update: k });
                    }
                });
                let got = c.try_read();
                // Joined first: a panic with the writer still alive would drop it outside the model.
                t.join().unwrap();
                if let Some(v) = got {
                    let f = [v.started, v.ticks_first, v.hpet_first, v.hpet_total, v.hpet_last, v.ticks_at_update];
                    if f.iter().any(|&x| x != f[0]) {
                        panic!("a snapshot from two windows: {:?}", f);
                    }
                }
            });
        });
        match r {
            Ok(()) => Ok(EXECS.load(StdOrdering::SeqCst)),
            Err(p) => Err(p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "(a panic without a message)".into())),
        }
    }};
}

/// loom: a SPIN_REC record written twice (every field = the write's number), read once – a
/// read marked consistent must have the fields of one write.
macro_rules! model_rec {
    ($m:ident) => {{
        static EXECS: AtomicUsize = AtomicUsize::new(0);
        EXECS.store(0, StdOrdering::SeqCst);
        let r = std::panic::catch_unwind(|| {
            let mut b = loom::model::Builder::new();
            b.preemption_bound = if std::env::var("CLOCKHOST_FULL").is_ok() { None } else { Some(3) };
            b.check(|| {
                EXECS.fetch_add(1, StdOrdering::SeqCst);
                use loom::sync::atomic::AtomicU64 as L;
                let rec = loom::sync::Arc::new($m::SpinRec { seq: L::new(0), f: core::array::from_fn(|_| L::new(0)) });
                let w = rec.clone();
                let t = loom::thread::spawn(move || {
                    for k in 1..=2u64 {
                        w.write([k; $m::FIELDS]);
                    }
                });
                let (v, ok) = rec.read();
                t.join().unwrap();
                if ok && v.iter().any(|&x| x != v[0]) {
                    panic!("a consistent-looking record from two writes: {:?}", v);
                }
            });
        });
        match r {
            Ok(()) => Ok(EXECS.load(StdOrdering::SeqCst)),
            Err(p) => Err(p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "(a panic without a message)".into())),
        }
    }};
}

/// loom: the disk claim.  `$m` – the protocol module.  Two models (one call each):
/// 1. an owner, a mount and an ordinary writer;  2. two owners (the first ends at once after
///    its claim) and a writer that tries twice.
macro_rules! model_claim {
    ($m:ident) => {{
        static EXECS: AtomicUsize = AtomicUsize::new(0);
        EXECS.store(0, StdOrdering::SeqCst);
        let r = std::panic::catch_unwind(|| {
            use loom::sync::atomic::{AtomicU64 as L, Ordering::SeqCst};
            use loom::sync::{Arc, Mutex};
            struct Disk {
                lock: Mutex<()>,
                claim: L,
                mounted: L,
                block: L,
                owner_on: L,
                mount_on: L,
            }
            // A violation is noted, not panicked on: a panic in a loom thread or under a loom
            // lock aborts the model.  The main thread panics after joining the others.
            static BAD: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
            fn bad(msg: String) {
                let mut b = BAD.lock().unwrap();
                if b.is_none() {
                    *b = Some(msg);
                }
            }
            fn verdict() {
                if let Some(m) = BAD.lock().unwrap().take() {
                    panic!("{}", m);
                }
            }
            fn disk() -> Arc<Disk> {
                Arc::new(Disk { lock: Mutex::new(()), claim: L::new(0), mounted: L::new(0), block: L::new(0), owner_on: L::new(0), mount_on: L::new(0) })
            }
            /// A write of `owner` the way the kernel's on_disk_w does it.  An ordinary write
            /// (owner 0) must never find the disk claimed under the lock.
            fn write(d: &Disk, owner: u64, v: u64) -> bool {
                match $m::write_enter(|| d.lock.lock().unwrap(), &d.claim, owner) {
                    Some(_g) => {
                        let c = d.claim.load(SeqCst);
                        if c != 0 && c != owner {
                            bad(format!("a foreign write while the disk is claimed (claim {}, writer {})", c, owner));
                        }
                        d.block.store(v, SeqCst);
                        true
                    }
                    None => false,
                }
            }
            fn claim(d: &Disk, id: u64) -> bool {
                let _g = d.lock.lock().unwrap();
                $m::exclusive_enter(&d.claim, &d.mounted, id)
            }
            fn release(d: &Disk, id: u64) {
                let _g = d.lock.lock().unwrap();
                $m::claim_release(&d.claim, id);
            }
            fn read(d: &Disk) -> u64 {
                let _g = d.lock.lock().unwrap();
                d.block.load(SeqCst)
            }
            let mut b = loom::model::Builder::new();
            b.preemption_bound = if std::env::var("CLOCKHOST_FULL").is_ok() { None } else { Some(3) };
            let b2 = {
                let mut b2 = loom::model::Builder::new();
                b2.preemption_bound = b.preemption_bound;
                b2
            };
            b.check(|| {
                EXECS.fetch_add(1, StdOrdering::SeqCst);
                *BAD.lock().unwrap() = None;
                let d = disk();
                let (dm, dw) = (d.clone(), d.clone());
                let mount = loom::thread::spawn(move || {
                    if $m::mount_enter(&dm.mounted, &dm.claim) {
                        dm.mount_on.store(1, SeqCst);
                        if dm.owner_on.load(SeqCst) != 0 {
                            bad(format!("a mount and an owner at once"));
                        }
                        write(&dm, 0, 100);
                        dm.mount_on.store(0, SeqCst);
                        $m::mount_leave(&dm.mounted);
                    }
                });
                let writer = loom::thread::spawn(move || {
                    write(&dw, 0, 20);
                });
                if claim(&d, 1) {
                    d.owner_on.store(1, SeqCst);
                    if d.mount_on.load(SeqCst) != 0 {
                        bad(format!("an owner and a mount at once"));
                    }
                    let v0 = read(&d);
                    let v1 = read(&d);
                    if v0 != v1 {
                        bad(format!("the claimed disk changed under its owner: {} -> {}", v0, v1));
                    }
                    if !write(&d, 1, 10) {
                        bad(format!("the owner's own write was refused"));
                    }
                    d.owner_on.store(0, SeqCst);
                    release(&d, 1);
                }
                mount.join().unwrap();
                writer.join().unwrap();
                verdict();
                if d.claim.load(SeqCst) != 0 || d.mounted.load(SeqCst) != 0 {
                    panic!("left behind: claim {}, mounted {}", d.claim.load(SeqCst), d.mounted.load(SeqCst));
                }
                if !claim(&d, 3) {
                    panic!("a claim after everything ended was refused");
                }
            });
            b2.check(|| {
                EXECS.fetch_add(1, StdOrdering::SeqCst);
                *BAD.lock().unwrap() = None;
                let d = disk();
                let (d2, dw) = (d.clone(), d.clone());
                // The second owner: claims, writes, gives back.
                let second = loom::thread::spawn(move || {
                    if claim(&d2, 2) {
                        if d2.owner_on.swap(2, SeqCst) != 0 {
                            bad(format!("two owners at once"));
                        }
                        if !write(&d2, 2, 30) {
                            bad(format!("the second owner's own write was refused"));
                        }
                        d2.owner_on.store(0, SeqCst);
                        release(&d2, 2);
                    }
                });
                // A writer refused while the disk is claimed tries once more.
                let writer = loom::thread::spawn(move || {
                    if !write(&dw, 0, 20) {
                        loom::thread::yield_now();
                        write(&dw, 0, 21);
                    }
                });
                // The first owner ends with an error right after its claim (dropped as on a kill).
                if claim(&d, 1) {
                    if d.owner_on.swap(1, SeqCst) != 0 {
                        bad(format!("two owners at once"));
                    }
                    d.owner_on.store(0, SeqCst);
                    release(&d, 1);
                }
                second.join().unwrap();
                writer.join().unwrap();
                verdict();
                if d.claim.load(SeqCst) != 0 {
                    panic!("left behind: claim {}", d.claim.load(SeqCst));
                }
                if !claim(&d, 3) {
                    panic!("a claim after everything ended was refused");
                }
            });
        });
        match r {
            Ok(()) => Ok(EXECS.load(StdOrdering::SeqCst)),
            Err(p) => Err(p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "(a panic without a message)".into())),
        }
    }};
}

fn main() {
    let mut ok = true;
    let mut report = |i: u32, what: &str, r: Result<String, String>| match r {
        Ok(t) => println!("[CLOCK HOST TEST] {}/7 {}: {} PASS", i, what, t),
        Err(e) => {
            println!("[CLOCK HOST TEST] {}/7 {}: {} - FAIL", i, what, e);
            ok = false;
        }
    };
    report(1, "the tick arithmetic", part_arith());
    report(2, "a 32-bit HPET", part_narrow());
    // loom prints nothing on its own unless asked; a broken version's panic is expected – quiet.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let real = model!(real);
    let broken = [
        ("no second read of the number", model!(no_second_read)),
        ("no odd check", model!(no_odd_check)),
        ("Relaxed instead of SeqCst", model!(relaxed)),
        ("the closing number before the fields", model!(close_first)),
    ];
    let rec_real = model_rec!(spin_real);
    let rec_old = model_rec!(spin_old);
    let claim_real = model_claim!(claim_real);
    let claim_broken = [
        ("the claim read before the lock", model_claim!(claim_lock_late)),
        ("a mount that reads before it counts", model_claim!(claim_mount_read_first)),
        ("a claim that ignores mounts", model_claim!(claim_ignores_mounts)),
        ("a write check that ignores the claim", model_claim!(claim_write_ignores)),
    ];
    std::panic::set_hook(hook);
    report(
        3,
        "the snapshot protocol under loom",
        match real {
            Ok(n) => Ok(format!(
                "{} executions ({}), every snapshot from one window",
                n,
                if std::env::var("CLOCKHOST_FULL").is_ok() { "every interleaving" } else { "at most 3 preemptions; CLOCKHOST_FULL=1 - every interleaving" }
            )),
            Err(e) => Err(format!("the real protocol failed: {}", e)),
        },
    );
    let mut caught = 0;
    let mut missed = Vec::new();
    for (name, r) in &broken {
        match r {
            Err(e) if e.contains("a snapshot from two windows") => caught += 1,
            Err(e) => missed.push(format!("{} (another failure: {})", name, e)),
            Ok(n) => missed.push(format!("{} (passed {} executions)", name, n)),
        }
    }
    report(
        4,
        "broken versions",
        if missed.is_empty() {
            Ok(format!("caught {}/4 (no second read, no odd check, Relaxed, the closing number first)", caught))
        } else {
            Err(format!("caught {}/4, not caught: {}", caught, missed.join(", ")))
        },
    );
    report(
        5,
        "the SPIN_REC record under loom",
        match rec_real {
            Ok(n) => Ok(format!("{} executions, every consistent read from one write", n)),
            Err(e) => Err(format!("the record failed: {}", e)),
        },
    );
    report(
        6,
        "the SPIN_REC protocol it replaced (Release / Acquire + Relaxed)",
        match rec_old {
            Err(e) if e.contains("from two writes") => Ok(String::from("caught - a consistent-looking read with fields of two writes")),
            Err(e) => Err(format!("another failure: {}", e)),
            Ok(n) => Err(format!("not caught in {} executions", n)),
        },
    );
    let mut missed = Vec::new();
    for (name, r) in &claim_broken {
        match r {
            Err(e) if e.contains("at once") || e.contains("foreign write") || e.contains("changed under") => {}
            Err(e) => missed.push(format!("{} (another failure: {})", name, e)),
            Ok(n) => missed.push(format!("{} (passed {} executions)", name, n)),
        }
    }
    report(
        7,
        "the disk claim protocol under loom",
        match (&claim_real, missed.is_empty()) {
            (Ok(n), true) => Ok(format!("{} executions: never two owners, never an owner and a mount, no foreign write on a claimed disk, nothing left behind after an error or a kill; broken copies caught 4/4", n)),
            (Ok(_), false) => Err(format!("broken copies not caught: {}", missed.join(", "))),
            (Err(e), _) => Err(format!("the real protocol failed: {}", e)),
        },
    );
    std::process::exit(if ok { 0 } else { 1 });
}
