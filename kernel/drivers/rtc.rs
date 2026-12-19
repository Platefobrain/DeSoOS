// Real-time clock (CMOS RTC) – date and time.
//
// Used for file timestamps (FAT) and the `date` command.
// Registers: 0x00 s, 0x02 min, 0x04 h, 0x07 day, 0x08 month, 0x09 year
// (2 digits), 0x0B status B (bit 2 = binary instead of BCD, bit 1 = 24 h).
// RTC time is usually UTC (QEMU sets it that way by default; a machine that also runs
// Windows may keep local time – that cannot be detected).
// 0x0D status D (bit 7 = VRT: the RTC kept power, its contents are valid).

use crate::arch::x86_64::interrupts::without_interrupts;
use crate::arch::x86_64::port::{inb, outb};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct DateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl core::fmt::Display for DateTime {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

fn cmos(reg: u8) -> u8 {
    without_interrupts(|| unsafe {
        outb(0x70, reg | 0x80); // bit 7: NMI disabled during the read
        let v = inb(0x71);
        outb(0x70, 0);
        v
    })
}

fn update_in_progress() -> bool {
    cmos(0x0A) & 0x80 != 0
}

fn raw() -> [u8; 6] {
    [cmos(0x00), cmos(0x02), cmos(0x04), cmos(0x07), cmos(0x08), cmos(0x09)]
}

// Reading the RTC takes ~45 port operations (two reads of six
// registers + the update flag; under KVM each one is an exit to QEMU, on hardware
// ~1 µs), and every file change calls it – also under the ramfs tree lock.
// We read the RTC once (at boot); afterwards time = boot reading + uptime.
//
// The time service corrects the wall clock (SYS_TIME_SET, time/lkg.rs `set_time`): one atomic
// i64, WALL_ADJ – the milliseconds added to "boot reading + uptime".  A reader on any CPU sees
// the old correction or the new one, never a mix.  Only the wall clock moves: the uptime,
// timeouts, sleep, timers and the scheduler count from the uptime and never see the step.
// The RTC is never written.
use core::sync::atomic::{AtomicI64, AtomicU64, Ordering};

/// Seconds since 1970-01-01 at the time of the RTC read (0 = not read yet).
static BASE_SECS: AtomicU64 = AtomicU64::new(0);
/// Uptime (ms) at that moment.
static BASE_MS: AtomicU64 = AtomicU64::new(0);
/// The time service's correction (ms); NOT_SYNCED – none: the clock is the RTC's.
static WALL_ADJ: AtomicI64 = AtomicI64::new(NOT_SYNCED);
const NOT_SYNCED: i64 = i64::MIN;

/// Days since 1970-01-01 ("days from civil" algorithm, H. Hinnant).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Inverse of `days_from_civil`: (year, month, day).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}

impl DateTime {
    /// Seconds since 1970-01-01.
    pub fn to_unix(&self) -> u64 {
        let days = days_from_civil(self.year as i64, self.month.max(1) as u32, self.day.max(1) as u32);
        (days * 86400 + self.hour as i64 * 3600 + self.minute as i64 * 60 + self.second as i64).max(0) as u64
    }

    pub fn from_unix(secs: u64) -> DateTime {
        let (y, m, d) = civil_from_days((secs / 86400) as i64);
        let rem = secs % 86400;
        DateTime {
            year: y as u16,
            month: m as u8,
            day: d as u8,
            hour: (rem / 3600) as u8,
            minute: (rem / 60 % 60) as u8,
            second: (rem % 60) as u8,
        }
    }
}

/// Reads the RTC, stores the reference point and judges the clock (boot, single CPU).
pub fn init() {
    let (hw, stable) = read_hw_checked();
    let vrt = cmos(0x0D) & 0x80 != 0;
    BASE_MS.store(crate::time::uptime_ms(), Ordering::Relaxed);
    BASE_SECS.store(hw.to_unix().max(1), Ordering::Release);
    let v = match assess(&hw, vrt, stable, BUILD_EPOCH) {
        Ok(()) => 0,
        Err(e) => e as u8,
    };
    VERDICT.store(v, Ordering::Release);
    if v != 0 {
        crate::serial_println!("[RTC] {} UTC - clock not plausible: {}", hw, Implausible::from_u8(v).map_or("?", Implausible::as_str));
    }
}

/// Current date and time: RTC reading at boot + time since that moment
/// (no port access).  Before `init` – straight from the RTC.
pub fn now() -> DateTime {
    if BASE_SECS.load(Ordering::Acquire) == 0 {
        return read_hw();
    }
    DateTime::from_unix(now_ms() / 1000)
}

/// The wall clock in Unix milliseconds: the RTC at boot + the uptime since + the time
/// service's correction (if any).
pub fn now_ms() -> u64 {
    let base = BASE_SECS.load(Ordering::Acquire);
    let ms = crate::time::uptime_ms().saturating_sub(BASE_MS.load(Ordering::Relaxed));
    let raw = (base * 1000 + ms) as i64;
    let adj = WALL_ADJ.load(Ordering::Acquire);
    let adj = if adj == NOT_SYNCED { 0 } else { adj };
    raw.saturating_add(adj).max(0) as u64
}

/// Sets the wall clock to `ms` (Unix milliseconds) – only time::lkg::set_time (the time
/// service, after the kernel's checks).  One store: every CPU sees the old or the new clock.
pub fn set_wall_ms(ms: u64) {
    WALL_SETS.fetch_add(1, Ordering::Relaxed);
    let base = BASE_SECS.load(Ordering::Acquire);
    let up = crate::time::uptime_ms().saturating_sub(BASE_MS.load(Ordering::Relaxed));
    let raw = (base * 1000 + up) as i64;
    let adj = (ms as i64).saturating_sub(raw);
    WALL_ADJ.store(if adj == NOT_SYNCED { adj + 1 } else { adj }, Ordering::Release);
}

/// How many times the wall clock was set in this boot ([RESULT-CLOCK]).
static WALL_SETS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// The clocks compared at the end of the self-tests – the [RESULT-CLOCK] line: the uptime's
/// tick count against HPET since the first tick of both, the ticks added for lost PIT
/// interrupts and the long gaps, and the wall clock without the time service's correction
/// against the RTC read now (the host's time in QEMU).
#[cfg(selftest)]
pub fn clock_report() {
    let snap = crate::time::clock_snapshot();
    let (pit_ms, hpet_ms) = match snap {
        Ok(Some(s)) => crate::time::snapshot_ms(&s),
        _ => (0, 0),
    };
    let started = matches!(snap, Ok(Some(_)));
    let (no_advance, deferred_irqs, deferred_max, wrap_risk, snapshot_fail) = crate::time::clock_counters();
    let (gap_max, gaps) = crate::time::tick_gaps();
    let base = BASE_SECS.load(Ordering::Acquire);
    let up = crate::time::uptime_ms().saturating_sub(BASE_MS.load(Ordering::Relaxed));
    let raw_s = base + up / 1000;
    let rtc_s = read_hw().to_unix();
    let diff = pit_ms as i64 - hpet_ms as i64;
    crate::serial_println!(
        "[RESULT-CLOCK] pit_ms={} hpet_ms={} pit_minus_hpet_ms={} started={} caught_up_ticks={} no_advance={} deferred_irqs={} deferred_max={} wrap_risk={} snapshot_fail={} gap_max_us={} gaps_over_2ms={} wall_raw_minus_rtc_s={} correction_ms={} synced={} wall_sets={}",
        pit_ms,
        hpet_ms,
        diff,
        if started { "yes" } else { "no" },
        crate::time::caught_up_ticks(),
        no_advance,
        deferred_irqs,
        deferred_max,
        wrap_risk,
        snapshot_fail,
        gap_max,
        gaps,
        raw_s as i64 - rtc_s as i64,
        correction_ms(),
        if synced() { "yes" } else { "no" },
        WALL_SETS.load(Ordering::Relaxed)
    );
    for ms in crate::time::wrap_gaps() {
        crate::serial_println!(
            "[CLOCK] a gap of about {} ms on a 32-bit HPET - whole wrap periods ({} s each) may be missing from the system time",
            ms,
            ((1u128 << 32) * crate::arch::x86_64::clock::period_fs() as u128 / 1_000_000_000_000_000) as u64
        );
    }
    // The ticks follow the HPET: a difference above 200 ms, a possible wrap or a reader that
    // never got a consistent snapshot fails the run (with the numbers above).
    let mut bad = alloc::string::String::new();
    if started && diff.abs() > 200 {
        bad.push_str(&alloc::format!(" the ticks {} ms from the HPET (limit 200 ms);", diff));
    }
    if wrap_risk > 0 {
        bad.push_str(&alloc::format!(" {} gap(s) that may have lost whole HPET wrap periods;", wrap_risk));
    }
    if snapshot_fail > 0 {
        bad.push_str(&alloc::format!(" {} snapshot(s) without a consistent state;", snapshot_fail));
    }
    if !bad.is_empty() {
        crate::serial_println!("[RESULT-CLOCK] FAIL:{}", bad);
        #[cfg(selftest)]
        crate::selftest::mark_failed();
    }
    // The longest gaps between PIT interrupts on CPU 0, longest first: when, how long, in
    // which suite, other interrupts taken meanwhile (0 = interrupts off or stalled), where
    // the probe NMI found CPU 0 and kernel addresses on its stack
    // (addr2line -e build/kernel.elf <address>).
    let mut gaps: alloc::vec::Vec<(usize, crate::time::Gap)> = crate::time::gap_log().into_iter().enumerate().collect();
    gaps.sort_by(|a, b| b.1.us.cmp(&a.1.us));
    for (i, g) in &gaps {
        let mut st = alloc::string::String::new();
        for a in g.stack.iter().filter(|&&a| a != 0) {
            st.push_str(&alloc::format!(" {:#x}", a));
        }
        crate::serial_println!(
            "[RESULT-CLOCK] gap {} us at {} ms in {} ints={} rip={:#x} if={} stack:{}",
            g.us,
            g.start_ms,
            crate::time::gap_suite(*i),
            g.ints,
            g.rip,
            if g.rflags & 0x200 != 0 { 1 } else { 0 },
            st
        );
    }
}

/// Whether the time service has set the clock in this boot (then the RTC's own verdict no
/// longer counts – the time is authenticated).
pub fn synced() -> bool {
    WALL_ADJ.load(Ordering::Acquire) != NOT_SYNCED
}

/// The correction in ms (0 when not synced) – `date`.
pub fn correction_ms() -> i64 {
    let adj = WALL_ADJ.load(Ordering::Acquire);
    if adj == NOT_SYNCED { 0 } else { adj }
}

/// Back to the RTC's clock (tests, after the time service's cases).
#[cfg(selftest)]
pub fn reset_wall_for_test() {
    WALL_ADJ.store(NOT_SYNCED, Ordering::Release);
}

/// Date and time straight from the RTC (CMOS ports – slow; usually use `now`).
pub fn read_hw() -> DateTime {
    read_hw_checked().0
}

/// The RTC reading and whether two readings in a row agreed (within 6 tries).
fn read_hw_checked() -> (DateTime, bool) {
    // Read twice until both readings match (the RTC may have been updating).
    let mut last = [0xFFu8; 6];
    let mut r;
    let mut tries = 0;
    loop {
        let mut spins = 0;
        while update_in_progress() && spins < 100_000 {
            spins += 1;
        }
        r = raw();
        tries += 1;
        if r == last || tries > 5 {
            break;
        }
        last = r;
    }
    let stable = r == last;

    let status_b = cmos(0x0B);
    let bcd = status_b & 0x04 == 0;
    let conv = |v: u8| if bcd { (v & 0x0F) + (v >> 4) * 10 } else { v };

    let mut hour = r[2];
    let pm = hour & 0x80 != 0;
    hour = conv(hour & 0x7F);
    if status_b & 0x02 == 0 {
        // 12-hour mode
        if pm && hour != 12 {
            hour += 12;
        } else if !pm && hour == 12 {
            hour = 0;
        }
    }

    (
        DateTime {
            year: 2000 + conv(r[5]) as u16,
            month: conv(r[4]),
            day: conv(r[3]),
            hour,
            minute: conv(r[1]),
            second: conv(r[0]),
        },
        stable,
    )
}

// ---- Is the clock plausible? (the lower bound for certificate dates – DeSoTLS) ----
//
// `time_status` is a heuristic, not a guarantee: it refuses a lost battery, a broken
// reading, dates before the image was built and dates before the last known good time
// (time/lkg.rs – a lower bound kept on the system volume), but anyone with access to the
// firmware can set any date above those bounds – only an authenticated time (NTS, the
// time service) can do better.

/// Seconds since 1970 when this image was built (build.sh: SOURCE_DATE_EPOCH when set, else
/// the build time) and where that came from.
pub const BUILD_EPOCH: u64 = parse_u64(env!("DESO_BUILD_EPOCH"));
pub const BUILD_EPOCH_SOURCE: &str = env!("DESO_BUILD_EPOCH_SOURCE");
/// The clock may be up to 24 h behind the build date (time zones, a build on a fast clock).
pub const BUILD_SLACK: u64 = 86_400;
/// 2099-12-31 23:59:59 – the RTC keeps two year digits (no century register read).
pub const LATEST: u64 = 4_102_444_799;

const fn parse_u64(s: &str) -> u64 {
    let b = s.as_bytes();
    let mut v = 0u64;
    let mut i = 0;
    while i < b.len() {
        assert!(b[i].is_ascii_digit(), "DESO_BUILD_EPOCH must be a number");
        v = v * 10 + (b[i] - b'0') as u64;
        i += 1;
    }
    v
}

/// Why the clock is not plausible.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Implausible {
    /// The RTC has not been read yet.
    NotRead = 1,
    /// Status register D bit 7 (VRT) clear: the RTC lost power, its contents are not valid.
    BatteryLost = 2,
    /// Two readings in a row never agreed.
    Unstable = 3,
    /// A field out of range (month 13, 31 April, hour 25, …).
    BadFields = 4,
    /// Earlier than the build date minus 24 h.
    BeforeBuild = 5,
    /// Later than 2099-12-31.
    TooLate = 6,
    /// Earlier than the last known good time (time/lkg.rs – margin 0 s).
    BeforeLkg = 7,
    /// The last known good time on the system volume cannot be read (time/lkg.rs).
    LkgUnreadable = 8,
}

impl Implausible {
    pub fn as_str(self) -> &'static str {
        match self {
            Implausible::NotRead => "RTC not read yet",
            Implausible::BatteryLost => "RTC lost power (VRT clear)",
            Implausible::Unstable => "RTC readings do not agree",
            Implausible::BadFields => "RTC date or time out of range",
            Implausible::BeforeBuild => "clock earlier than the build date",
            Implausible::TooLate => "clock later than 2099",
            Implausible::BeforeLkg => "clock earlier than the last known good time",
            Implausible::LkgUnreadable => "last known good time unreadable",
        }
    }

    fn from_u8(v: u8) -> Option<Implausible> {
        Some(match v {
            1 => Implausible::NotRead,
            2 => Implausible::BatteryLost,
            3 => Implausible::Unstable,
            4 => Implausible::BadFields,
            5 => Implausible::BeforeBuild,
            6 => Implausible::TooLate,
            7 => Implausible::BeforeLkg,
            8 => Implausible::LkgUnreadable,
            _ => return None,
        })
    }
}

/// The verdict on one reading (pure – the tests call it with made-up readings).
pub fn assess(dt: &DateTime, vrt: bool, stable: bool, build_epoch: u64) -> Result<(), Implausible> {
    if !vrt {
        return Err(Implausible::BatteryLost);
    }
    if !stable {
        return Err(Implausible::Unstable);
    }
    let leap = (dt.year % 4 == 0 && dt.year % 100 != 0) || dt.year % 400 == 0;
    let mdays = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(1..=12).contains(&dt.month) || dt.day < 1 || dt.day > mdays[(dt.month - 1) as usize] || dt.hour > 23 || dt.minute > 59 || dt.second > 59 {
        return Err(Implausible::BadFields);
    }
    let secs = dt.to_unix();
    if secs + BUILD_SLACK < build_epoch {
        return Err(Implausible::BeforeBuild);
    }
    if secs > LATEST {
        return Err(Implausible::TooLate);
    }
    Ok(())
}

/// 0 = plausible, otherwise an Implausible (decided once at boot – the time only moves on
/// from there).
static VERDICT: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(Implausible::NotRead as u8);

/// Unix seconds now, and whether the clock is plausible (syscall 59, DeSoTLS).
/// Tests: makes the RTC's reading count as "battery lost" (only in the self-test build) – a
/// clock the time service sets later is plausible again, as with a real bad RTC.
#[cfg(selftest)]
pub static FORCE_IMPLAUSIBLE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

pub fn time_status() -> (u64, Result<(), Implausible>) {
    let secs = now().to_unix();
    #[allow(unused_mut)]
    let mut v = VERDICT.load(Ordering::Acquire);
    #[cfg(selftest)]
    if FORCE_IMPLAUSIBLE.load(Ordering::Acquire) {
        v = Implausible::BatteryLost as u8;
    }
    // Set by the time service (NTS from two operators, checked by the kernel): the RTC's
    // reading no longer matters – only 2099, the LKG file and the LKG below.
    if synced() {
        v = 0;
    }
    let reading = match Implausible::from_u8(v) {
        None if secs > LATEST => Err(Implausible::TooLate),
        None => Ok(()),
        Some(e) => Err(e),
    };
    // With the last known good time (time/lkg.rs): reasons 8 and 7, in their order.
    (secs, crate::time::lkg::verdict(reading, secs, crate::time::lkg::file_bad(), crate::time::lkg::bound()))
}
