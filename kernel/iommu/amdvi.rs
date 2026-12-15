// AMD-Vi unit control: the in-memory tables, the command buffer, the event log.
//
// Per unit the kernel owns (AMD I/O Virtualization Technology specification, 48882):
//   * the Device Table – 65536 entries of 32 bytes (2 MiB, one entry per requester ID).
//     Every entry starts as "pass through": valid, translation valid, paging mode 0 (no
//     translation), read and write allowed – devices reach memory exactly as without an
//     IOMMU.  A blocked entry uses paging mode 1 and no rights; its level-1 table holds 512
//     entries that are not present (PR = 0) but name a next level, so every access faults
//     with an IO_PAGE_FAULT in the event log – on real hardware and in QEMU 8.2, which
//     denies an all-zero entry silently, without an event.
//   * the command buffer – 256 commands of 16 bytes.  Commands used: COMPLETION_WAIT (the
//     unit stores a value into memory once every older command has finished),
//     INVALIDATE_DEVTAB_ENTRY, INVALIDATE_IOMMU_PAGES, INVALIDATE_IOMMU_ALL.
//     §2.4.11.2: an invalidation is complete only when no DMA it affects is in flight –
//     read answers received, already translated writes pushed to the host bridge – and that
//     holds before a later COMPLETION_WAIT finishes.  §2.4.2: INVALIDATE_DEVTAB_ENTRY does
//     not drop cached translations; a device leaving a domain needs INVALIDATE_IOMMU_PAGES
//     for that domain too.
//   * the event log – 256 entries of 16 bytes the unit writes (faults, errors).
//
// Enabling, per unit, every step bounded in time; a failure undoes every step already done
// on every unit (in reverse order) and frees the memory – the IOMMU is either on with every
// device passed through, or off as before.  Never half on.
//
// One lock (`UNITS`, level IOMMU – a leaf: MMIO, memory, allocation allowed above it) covers
// the units: commands are written, the tail moved and the completion awaited under it.  An
// `IrqSpinLock`: it is taken with the BKL (syscalls – dma_alloc → map, dev_claim → attach) and
// without it (DevClaim::drop → detach, the event task), and with interrupts on a device
// interrupt on the holder's CPU took the BKL while the BKL holder waited for this lock – a
// deadlock (KVM, v0.92.13).  Nothing under it waits for an interrupt: COMPLETION_WAIT only
// stores to memory, the time limits count HPET / TSC, not ticks.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::memory::{alloc_frames, free_frames, phys_to_virt};
use crate::sched::spin::{level, IrqSpinLock};
use crate::serial_println;

// Registers.
const REG_DEVTAB: usize = 0x00;
const REG_CMD_BASE: usize = 0x08;
const REG_EVT_BASE: usize = 0x10;
const REG_CONTROL: usize = 0x18;
const REG_CMD_HEAD: usize = 0x2000;
const REG_CMD_TAIL: usize = 0x2008;
const REG_EVT_HEAD: usize = 0x2010;
const REG_EVT_TAIL: usize = 0x2018;
const REG_STATUS: usize = 0x2020;

// Control register bits.
pub const CTL_IOMMU_EN: u64 = 1 << 0;
const CTL_HT_TUN_EN: u64 = 1 << 1;
pub const CTL_EVT_LOG_EN: u64 = 1 << 2;
const CTL_EVT_INT_EN: u64 = 1 << 3;
const CTL_COMWAIT_INT_EN: u64 = 1 << 4;
const CTL_INV_TIMEOUT_SHIFT: u32 = 5;
const CTL_INV_TIMEOUT_MASK: u64 = 7 << 5;
const CTL_PASS_PW: u64 = 1 << 8;
const CTL_RES_PASS_PW: u64 = 1 << 9;
const CTL_COHERENT: u64 = 1 << 10;
const CTL_ISOC: u64 = 1 << 11;
pub const CTL_CMD_BUF_EN: u64 = 1 << 12;
const CTL_PPR_LOG_EN: u64 = 1 << 13;
const CTL_PPR_INT_EN: u64 = 1 << 14;
const CTL_PPR_EN: u64 = 1 << 15;
const CTL_GT_EN: u64 = 1 << 16;
const CTL_GA_EN: u64 = 1 << 17;
/// Everything the kernel switches off before taking a unit over and when giving it back.
const CTL_OFF: u64 = CTL_IOMMU_EN | CTL_EVT_LOG_EN | CTL_EVT_INT_EN | CTL_COMWAIT_INT_EN | CTL_CMD_BUF_EN | CTL_PPR_LOG_EN | CTL_PPR_INT_EN | CTL_PPR_EN | CTL_GT_EN | CTL_GA_EN;
/// Invalidation time-out: 4 = 1 s.
const INV_TIMEOUT_1S: u64 = 4;

/// Extended Feature Register: INVALIDATE_IOMMU_ALL supported.
const EFR_IA_SUP: u64 = 1 << 6;

const DEVTAB_ENTRIES: usize = 65536;
const DEVTAB_FRAMES: usize = DEVTAB_ENTRIES * 32 / 4096; // 512
const RING_LEN_CODE: u64 = 8; // 2^8 = 256 entries of 16 bytes = 4 KiB
const RING_BYTES: u32 = 4096;

// Device Table Entry, first 64 bits.
const DTE_V: u64 = 1 << 0;
const DTE_TV: u64 = 1 << 1;
const DTE_MODE_SHIFT: u32 = 9;
const DTE_IR: u64 = 1 << 61;
const DTE_IW: u64 = 1 << 62;
/// Domain of every passed-through device.
pub const DOMAIN_PASS: u16 = 1;
/// Domain of blocked devices.
pub const DOMAIN_BLOCK: u16 = 2;

/// How long one command may take before the unit counts as not answering.
const COMMAND_TIMEOUT_US: u64 = 1_000_000;
/// The whole of one attach / map / stop (several commands and the COMPLETION_WAIT) – a unit
/// that stalls costs the caller at most this long, not one limit per command.
const SEQUENCE_TIMEOUT_US: u64 = 1_000_000;

/// The enabling steps, in order (a self-test can make any of them fail).
pub const STEPS: [&str; 6] = ["memory", "device table", "command buffer", "event log", "translation on", "first invalidation"];

#[cfg(selftest)]
pub static FAIL_STEP: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

#[cfg(selftest)]
fn forced(step: usize) -> bool {
    FAIL_STEP.load(Ordering::SeqCst) == step + 1
}

#[cfg(not(selftest))]
fn forced(_: usize) -> bool {
    false
}

/// Self-test: the first quadword of the last commands sent (a ring), and how many were sent.
#[cfg(selftest)]
static CMD_LOG: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
#[cfg(selftest)]
static CMD_LOG_N: AtomicU64 = AtomicU64::new(0);

/// Self-test: a point in the command log to look back to.
#[cfg(selftest)]
pub fn command_mark() -> u64 {
    CMD_LOG_N.load(Ordering::SeqCst)
}

/// Self-test: the commands (first quadword) sent since `mark`, oldest first (at most 64).
#[cfg(selftest)]
pub fn commands_since(mark: u64) -> Vec<u64> {
    let n = CMD_LOG_N.load(Ordering::SeqCst);
    (mark.max(n.saturating_sub(64))..n).map(|i| CMD_LOG[(i % 64) as usize].load(Ordering::SeqCst)).collect()
}

/// Self-test: a mapped page found already freed when its domain was detached (the buffers
/// must outlive the mappings until the unit confirms the stop).
#[cfg(selftest)]
pub static FREED_WHILE_MAPPED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

struct Hw {
    base: u64,
    va: u64,
    efr: u64,
    /// IVHD flags (HtTunEn, PassPW, ResPassPW, Isoc, Coherent …) copied into the control register.
    ivhd_flags: u8,
    devtab: u64,
    cmd: u64,
    evt: u64,
    /// The COMPLETION_WAIT store target (first 8 bytes) and the level-1 table of blocked
    /// entries – every entry not present (the second 4 KiB frame).
    sem: u64,
    empty_pt: u64,
    cmd_tail: u32,
    seq: u64,
    /// Control register as found (restored on rollback, minus everything in CTL_OFF).
    control_found: u64,
    /// Start of the attach / map / stop running now (see SEQUENCE_TIMEOUT_US).
    sequence: Option<u64>,
}

#[cfg(not(iommu_mutant = "unitsplain"))]
static UNITS: IrqSpinLock<Vec<Hw>> = IrqSpinLock::new("iommu units", level::IOMMU, Vec::new());
// Mutant (tests/iommu-mutants.sh): the plain SpinLock again – the BKL rule check reports it.
#[cfg(iommu_mutant = "unitsplain")]
static UNITS: crate::sched::spin::SpinLock<Vec<Hw>> = crate::sched::spin::SpinLock::new("iommu units", level::IOMMU, Vec::new());

/// Faults seen in the event log (all units) and the last one (for tests and `iommu`).
static FAULTS: AtomicU64 = AtomicU64::new(0);
static LAST_FAULT_DEV: AtomicU64 = AtomicU64::new(u64::MAX);
static LAST_FAULT_ADDR: AtomicU64 = AtomicU64::new(0);
static LAST_FAULT_FLAGS: AtomicU64 = AtomicU64::new(0);
static OTHER_EVENTS: AtomicU64 = AtomicU64::new(0);
static COMMANDS: AtomicU64 = AtomicU64::new(0);
/// Fault lines printed; after FAULT_LINES only every 1000th.
const FAULT_LINES: u64 = 16;

pub struct FaultInfo {
    pub count: u64,
    pub last_dev: u64,
    pub last_addr: u64,
    pub last_write: bool,
    pub other_events: u64,
    pub commands: u64,
}

pub fn faults() -> FaultInfo {
    FaultInfo {
        count: FAULTS.load(Ordering::SeqCst),
        last_dev: LAST_FAULT_DEV.load(Ordering::SeqCst),
        last_addr: LAST_FAULT_ADDR.load(Ordering::SeqCst),
        last_write: LAST_FAULT_FLAGS.load(Ordering::SeqCst) & 0x20 != 0,
        other_events: OTHER_EVENTS.load(Ordering::SeqCst),
        commands: COMMANDS.load(Ordering::SeqCst),
    }
}

fn rd(va: u64, off: usize) -> u64 {
    // SAFETY: `va` maps the unit's register window (uncached, 16 KiB); aligned offsets.
    unsafe { core::ptr::read_volatile((va as usize + off) as *const u64) }
}

fn wr(va: u64, off: usize, v: u64) {
    // SAFETY: as in `rd`.
    unsafe { core::ptr::write_volatile((va as usize + off) as *mut u64, v) }
}

fn zero(phys: u64, frames: usize) {
    // SAFETY: frames just taken from the allocator, reached through the direct map.
    unsafe { core::ptr::write_bytes(phys_to_virt(phys) as *mut u8, 0, frames * 4096) }
}

fn fence() {
    core::sync::atomic::fence(Ordering::SeqCst);
    // SAFETY: a plain memory fence – the unit reads the tables and commands from memory.
    unsafe { core::arch::asm!("mfence", options(nostack, preserves_flags)) };
}

/// Time bound: HPET microseconds, and an iteration bound in case the clock is not running.
struct Deadline {
    start: u64,
    us: u64,
    spins: u64,
    /// Start of the sequence this wait belongs to (SEQUENCE_TIMEOUT_US for all of it).
    sequence: Option<u64>,
}

impl Deadline {
    fn new(us: u64) -> Self {
        Deadline { start: crate::arch::x86_64::clock::stamp(), us, spins: 0, sequence: None }
    }
    fn passed(&mut self) -> bool {
        use crate::arch::x86_64::clock::elapsed_us;
        self.spins += 1;
        core::hint::spin_loop();
        self.spins > 200_000_000
            || (self.spins % 64 == 0 && (elapsed_us(self.start) > self.us || self.sequence.is_some_and(|s| elapsed_us(s) > SEQUENCE_TIMEOUT_US)))
    }
}

/// Self-test hook: `map` fails before its N-th page (0 = off).
#[cfg(selftest)]
pub static MAP_FAIL_AT: AtomicU64 = AtomicU64::new(0);
/// Self-test hook: only this task's `map` fails (0 = any task) – IOMMU TEST 9 maps from a
/// second task at the same time.
#[cfg(selftest)]
pub static MAP_FAIL_TASK: AtomicU64 = AtomicU64::new(0);

impl Hw {
    fn deadline(&self) -> Deadline {
        Deadline { sequence: self.sequence, ..Deadline::new(COMMAND_TIMEOUT_US) }
    }

    /// Runs one attach / map / stop under one time limit for all its commands.
    fn sequence<T>(&mut self, f: impl FnOnce(&mut Hw) -> Result<T, &'static str>) -> Result<T, &'static str> {
        self.sequence = Some(crate::arch::x86_64::clock::stamp());
        let r = f(self);
        self.sequence = None;
        r
    }

    fn dte(&self, devid: u16) -> *mut u64 {
        (phys_to_virt(self.devtab) + devid as u64 * 32) as *mut u64
    }

    fn set_dte(&self, devid: u16, q0: u64, domain: u16) {
        let p = self.dte(devid);
        // SAFETY: the entry lies inside the 2 MiB device table this unit owns.
        unsafe {
            core::ptr::write_volatile(p.add(1), domain as u64);
            core::ptr::write_volatile(p.add(2), 0);
            core::ptr::write_volatile(p.add(3), 0);
            core::ptr::write_volatile(p, q0);
        }
    }

    fn block_dte(&self) -> u64 {
        DTE_V | DTE_TV | 1 << DTE_MODE_SHIFT | (self.empty_pt & 0x000F_FFFF_FFFF_F000)
    }

    #[cfg_attr(not(selftest), allow(dead_code))]
    fn read_dte(&self, devid: u16) -> u64 {
        // SAFETY: as in `set_dte`.
        unsafe { core::ptr::read_volatile(self.dte(devid)) }
    }

    /// Queues one command (waits for room, bounded).
    fn command(&mut self, q0: u64, q1: u64) -> Result<(), &'static str> {
        let next = (self.cmd_tail + 16) % RING_BYTES;
        let mut d = self.deadline();
        while rd(self.va, REG_CMD_HEAD) as u32 & (RING_BYTES - 1) == next {
            if d.passed() {
                return Err("command buffer full");
            }
        }
        let p = (phys_to_virt(self.cmd) + self.cmd_tail as u64) as *mut u64;
        // SAFETY: inside this unit's 4 KiB command buffer; the unit reads only up to the tail.
        unsafe {
            core::ptr::write_volatile(p, q0);
            core::ptr::write_volatile(p.add(1), q1);
        }
        fence();
        self.cmd_tail = next;
        wr(self.va, REG_CMD_TAIL, next as u64);
        COMMANDS.fetch_add(1, Ordering::Relaxed);
        #[cfg(selftest)]
        {
            let i = CMD_LOG_N.load(Ordering::SeqCst);
            CMD_LOG[(i % 64) as usize].store(q0, Ordering::SeqCst);
            CMD_LOG_N.store(i + 1, Ordering::SeqCst);
        }
        Ok(())
    }

    /// COMPLETION_WAIT: every older command has finished (and with it the DMA guarantees of
    /// the invalidations before it).
    fn completion_wait(&mut self) -> Result<(), &'static str> {
        self.seq += 1;
        let seq = self.seq;
        let sem = phys_to_virt(self.sem) as *mut u64;
        // SAFETY: the unit's own semaphore word.
        unsafe { core::ptr::write_volatile(sem, 0) };
        fence();
        #[cfg(selftest)]
        if super::NO_COMPLETION.load(Ordering::SeqCst) {
            return Err("COMPLETION_WAIT did not finish (test hook)");
        }
        self.command((self.sem & 0x000F_FFFF_FFFF_FFF8) | 1 | 1 << 60, seq)?;
        let mut d = self.deadline();
        // SAFETY: as above.
        while unsafe { core::ptr::read_volatile(sem) } != seq {
            if d.passed() {
                return Err("COMPLETION_WAIT did not finish");
            }
        }
        Ok(())
    }

    fn inv_devtab(&mut self, devid: u16) -> Result<(), &'static str> {
        self.command(devid as u64 | 2 << 60, 0)
    }

    fn inv_domain(&mut self, domain: u16) -> Result<(), &'static str> {
        // Every page of the domain: address 0x7FFF_FFFF_FFFF_F000, S = 1, PDE = 1.
        self.command((domain as u64) << 32 | 3 << 60, 0x7FFF_FFFF_FFFF_F000 | 3)
    }

    fn inv_all(&mut self, devids: &[u16]) -> Result<(), &'static str> {
        if self.efr & EFR_IA_SUP != 0 {
            self.command(8 << 60, 0)?;
        } else {
            for &d in devids {
                self.inv_devtab(d)?;
            }
            self.inv_domain(DOMAIN_PASS)?;
            self.inv_domain(DOMAIN_BLOCK)?;
        }
        self.completion_wait()
    }

    fn free_memory(&mut self) {
        for (p, n) in [(&mut self.devtab, DEVTAB_FRAMES), (&mut self.cmd, 1), (&mut self.evt, 1), (&mut self.sem, 2)] {
            if *p != 0 {
                free_frames(*p, n);
                *p = 0;
            }
        }
        self.empty_pt = 0;
    }

    /// Switches the unit off and gives the registers back as found (minus CTL_OFF bits).
    fn switch_off(&self) {
        let c = rd(self.va, REG_CONTROL);
        wr(self.va, REG_CONTROL, c & !CTL_OFF);
        wr(self.va, REG_CONTROL, self.control_found & !CTL_OFF);
        wr(self.va, REG_DEVTAB, 0);
        wr(self.va, REG_CMD_BASE, 0);
        wr(self.va, REG_EVT_BASE, 0);
    }

    /// Steps 1–5 (step 6 – the first invalidation – needs every unit on).
    fn enable(&mut self) -> Result<(), String> {
        let base = self.base;
        let fail = move |i: usize, why: &str| Err(alloc::format!("unit at {:#x}: {}: {}", base, STEPS[i], why));
        self.control_found = rd(self.va, REG_CONTROL);
        // 1. Memory.
        if forced(0) {
            return fail(0, "test hook");
        }
        self.devtab = alloc_frames(DEVTAB_FRAMES, 1).unwrap_or(0);
        self.cmd = crate::memory::alloc_frame().unwrap_or(0);
        self.evt = crate::memory::alloc_frame().unwrap_or(0);
        self.sem = alloc_frames(2, 1).unwrap_or(0);
        if self.devtab == 0 || self.cmd == 0 || self.evt == 0 || self.sem == 0 {
            return fail(0, "out of memory");
        }
        zero(self.devtab, DEVTAB_FRAMES);
        zero(self.cmd, 1);
        zero(self.evt, 1);
        zero(self.sem, 2);
        self.empty_pt = self.sem + 4096;
        // Not present, next level 1 (bits 9–11): a fault with an event, never a silent denial.
        let pt = phys_to_virt(self.empty_pt) as *mut u64;
        for i in 0..512 {
            // SAFETY: the unit's own 4 KiB level-1 table of blocked entries.
            unsafe { core::ptr::write_volatile(pt.add(i), 1 << DTE_MODE_SHIFT) };
        }
        for id in 0..DEVTAB_ENTRIES {
            self.set_dte(id as u16, pass_dte(), DOMAIN_PASS);
        }
        fence();
        // Off first (the firmware may have left bits on), then the tables.
        wr(self.va, REG_CONTROL, self.control_found & !CTL_OFF);
        // 2. Device table.
        if forced(1) {
            return fail(1, "test hook");
        }
        wr(self.va, REG_DEVTAB, self.devtab | (DEVTAB_FRAMES as u64 - 1));
        if rd(self.va, REG_DEVTAB) & !0xFFF != self.devtab {
            return fail(1, "base not taken");
        }
        // 3. Command buffer.
        if forced(2) {
            return fail(2, "test hook");
        }
        wr(self.va, REG_CMD_BASE, self.cmd | RING_LEN_CODE << 56);
        wr(self.va, REG_CMD_HEAD, 0);
        wr(self.va, REG_CMD_TAIL, 0);
        self.cmd_tail = 0;
        let c = rd(self.va, REG_CONTROL);
        wr(self.va, REG_CONTROL, c | CTL_CMD_BUF_EN);
        // 4. Event log.
        if forced(3) {
            return fail(3, "test hook");
        }
        wr(self.va, REG_EVT_BASE, self.evt | RING_LEN_CODE << 56);
        wr(self.va, REG_EVT_HEAD, 0);
        wr(self.va, REG_EVT_TAIL, 0);
        let c = rd(self.va, REG_CONTROL);
        wr(self.va, REG_CONTROL, c | CTL_EVT_LOG_EN);
        // 5. Translation on (with the unit's IVHD flags and a 1 s invalidation time-out).
        if forced(4) {
            return fail(4, "test hook");
        }
        let f = self.ivhd_flags;
        let mut c = rd(self.va, REG_CONTROL) & !(CTL_HT_TUN_EN | CTL_PASS_PW | CTL_RES_PASS_PW | CTL_ISOC | CTL_COHERENT | CTL_INV_TIMEOUT_MASK);
        for (bit, ctl) in [(0, CTL_HT_TUN_EN), (1, CTL_PASS_PW), (2, CTL_RES_PASS_PW), (3, CTL_ISOC), (5, CTL_COHERENT)] {
            if f & (1 << bit) != 0 {
                c |= ctl;
            }
        }
        c |= INV_TIMEOUT_1S << CTL_INV_TIMEOUT_SHIFT;
        wr(self.va, REG_CONTROL, c | CTL_IOMMU_EN);
        let back = rd(self.va, REG_CONTROL);
        if back & (CTL_IOMMU_EN | CTL_CMD_BUF_EN | CTL_EVT_LOG_EN) != CTL_IOMMU_EN | CTL_CMD_BUF_EN | CTL_EVT_LOG_EN {
            return fail(4, "control register did not take the enable bits");
        }
        Ok(())
    }
}

fn pass_dte() -> u64 {
    DTE_V | DTE_TV | DTE_IR | DTE_IW
}

/// What a unit needs to be taken over.
pub struct UnitDesc {
    pub base: u64,
    pub va: u64,
    pub efr: u64,
    pub ivhd_flags: u8,
}

/// Switches every unit on with every device passed through.  `devids` – the requester IDs to
/// invalidate one by one when a unit has no INVALIDATE_IOMMU_ALL.  On any failure every unit
/// is switched off again and its memory freed.
pub fn enable_all(units: &[UnitDesc], devids: &[u16]) -> Result<(), String> {
    let mut list = UNITS.lock();
    if !list.is_empty() {
        return Err(String::from("already enabled"));
    }
    for u in units {
        list.push(Hw {
            base: u.base,
            va: u.va,
            efr: u.efr,
            ivhd_flags: u.ivhd_flags,
            devtab: 0,
            cmd: 0,
            evt: 0,
            sem: 0,
            empty_pt: 0,
            cmd_tail: 0,
            seq: 0,
            control_found: 0,
            sequence: None,
        });
    }
    let mut result = Ok(());
    for hw in list.iter_mut() {
        if let Err(e) = hw.enable() {
            result = Err(e);
            break;
        }
    }
    if result.is_ok() {
        // 6. The first invalidation – proves the command path works end to end.
        for hw in list.iter_mut() {
            let r = if forced(5) { Err("test hook") } else { hw.inv_all(devids) };
            if let Err(e) = r {
                result = Err(alloc::format!("unit at {:#x}: {}: {}", hw.base, STEPS[5], e));
                break;
            }
        }
    }
    if result.is_err() {
        for hw in list.iter_mut().rev() {
            hw.switch_off();
            hw.free_memory();
        }
        list.clear();
    }
    result
}

/// Switches every unit off and frees its memory (self-test: rollback and re-enable).  DMA
/// goes on untranslated, as without an IOMMU.
#[cfg(selftest)]
pub fn disable_all() {
    let mut list = UNITS.lock();
    for hw in list.iter_mut().rev() {
        hw.switch_off();
        hw.free_memory();
    }
    list.clear();
}

pub fn enabled() -> bool {
    !UNITS.lock().is_empty()
}

/// Control and status registers of a unit's register window, read now.
pub fn control_status(va: u64) -> (u64, u64) {
    (rd(va, REG_CONTROL), rd(va, REG_STATUS))
}

/// The first 64 bits of a requester ID's device table entry (tests).
#[cfg(selftest)]
pub fn dte(unit: usize, devid: u16) -> Option<u64> {
    UNITS.lock().get(unit).map(|hw| hw.read_dte(devid))
}

/// Reads every unit's event log and logs what is new.  Called by the event task and by tests.
///
/// Entries are read from the head up to the tail register and zeroed once read.  When the
/// tail register says "nothing new", the entry at the head is still looked at: a non-zero
/// event type there is a new entry whose tail move has not been seen (QEMU's emulated IOMMU
/// wrote events without moving the tail register in IOMMU TEST).  Zeroing what was read
/// keeps a stale entry from being taken twice.
pub fn poll_events() {
    let mut list = UNITS.lock();
    for hw in list.iter_mut() {
        let mut head = rd(hw.va, REG_EVT_HEAD) as u32 & (RING_BYTES - 1);
        for _ in 0..RING_BYTES / 16 {
            let tail = rd(hw.va, REG_EVT_TAIL) as u32 & (RING_BYTES - 1);
            let p = (phys_to_virt(hw.evt) + head as u64) as *mut u32;
            // SAFETY: inside this unit's 4 KiB event log.
            let e = unsafe { [core::ptr::read_volatile(p), core::ptr::read_volatile(p.add(1)), core::ptr::read_volatile(p.add(2)), core::ptr::read_volatile(p.add(3))] };
            if head == tail && e[1] >> 28 == 0 {
                break;
            }
            record(hw.base, e);
            // SAFETY: as above.
            unsafe { core::ptr::write_bytes(p, 0, 4) };
            head = (head + 16) % RING_BYTES;
        }
        wr(hw.va, REG_EVT_HEAD, head as u64);
        // Event log overflow (status bit 0): the unit stopped logging – start it again.
        let st = rd(hw.va, REG_STATUS);
        if st & 1 != 0 {
            serial_println!("[IOMMU] unit at {:#x}: event log overflow - events lost", hw.base);
            wr(hw.va, REG_STATUS, 1);
            let c = rd(hw.va, REG_CONTROL);
            wr(hw.va, REG_CONTROL, c & !CTL_EVT_LOG_EN);
            zero(hw.evt, 1);
            wr(hw.va, REG_EVT_HEAD, 0);
            wr(hw.va, REG_EVT_TAIL, 0);
            wr(hw.va, REG_CONTROL, c | CTL_EVT_LOG_EN);
        }
    }
}

fn record(base: u64, e: [u32; 4]) {
    let kind = e[1] >> 28;
    let devid = e[0] & 0xFFFF;
    let addr = (e[3] as u64) << 32 | e[2] as u64;
    let flags = (e[1] >> 16) & 0xFFF;
    let bdf = |d: u32| alloc::format!("{:02x}:{:02x}.{}", d >> 8, (d >> 3) & 0x1F, d & 7);
    if kind == 2 {
        LAST_FAULT_DEV.store(devid as u64, Ordering::SeqCst);
        LAST_FAULT_ADDR.store(addr, Ordering::SeqCst);
        LAST_FAULT_FLAGS.store(flags as u64, Ordering::SeqCst);
        let n = FAULTS.fetch_add(1, Ordering::SeqCst) + 1;
        if n <= FAULT_LINES || n % 1000 == 0 {
            serial_println!(
                "[IOMMU] IO_PAGE_FAULT device {} address {:#x} ({}){}",
                bdf(devid),
                addr,
                if flags & 0x20 != 0 { "write" } else { "read" },
                if n == FAULT_LINES { " - further faults: every 1000th" } else { "" }
            );
        }
    } else {
        let n = OTHER_EVENTS.fetch_add(1, Ordering::SeqCst) + 1;
        if n <= FAULT_LINES {
            serial_println!("[IOMMU] unit at {:#x}: event type {} device {} address {:#x} flags {:#x}", base, kind, bdf(devid), addr, flags);
        }
    }
}

// ------------------------------------------------------------
// Domains: one per device claimed by a service.
// ------------------------------------------------------------
//
// A domain = a DomainID and a 4-level I/O page table (paging mode 4, 48-bit device
// addresses).  It maps exactly the service's DMA buffers, each at the device address equal
// to its physical address (ABI 1.0 unchanged: dma_phys is what the device is told), read and
// write.  Everything else faults.  Its device table entry is the one of the requester ID the
// unit sees the device under (`seen` – after aliases), so a group shares one entry.
//
// Detaching: the entry blocked, then INVALIDATE_DEVTAB_ENTRY + INVALIDATE_IOMMU_PAGES for the
// domain + COMPLETION_WAIT.  Only a confirmed detach frees the tables and the DomainID; the
// caller frees the buffers then.  Unconfirmed – everything stays (quarantine, iommu/mod.rs).

const PTE_PR: u64 = 1;
const ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;
/// First DomainID for services (1 = passed through, 2 = blocked).
const FIRST_DOMAIN: u16 = 3;

/// An `IrqSpinLock` for the same reason as `UNITS`: taken in `attach` (with the BKL, under
/// `UNITS`) and in `detach` after `UNITS` is let go (without the BKL).
static DOMAIN_IDS: IrqSpinLock<Vec<u64>> = IrqSpinLock::new("iommu domain ids", level::IOMMU_IDS, Vec::new());
static DOMAINS_LIVE: AtomicU64 = AtomicU64::new(0);
static TABLE_FRAMES_LIVE: AtomicU64 = AtomicU64::new(0);
static MAPPED_PAGES_LIVE: AtomicU64 = AtomicU64::new(0);

/// Live domains, their page-table frames and mapped pages (tests, `iommu`).
pub fn domain_stats() -> (u64, u64, u64) {
    (DOMAINS_LIVE.load(Ordering::SeqCst), TABLE_FRAMES_LIVE.load(Ordering::SeqCst), MAPPED_PAGES_LIVE.load(Ordering::SeqCst))
}

fn alloc_domain_id() -> Option<u16> {
    let mut ids = DOMAIN_IDS.lock();
    if ids.is_empty() {
        ids.resize(1024, 0); // 65536 bits
    }
    for id in FIRST_DOMAIN as usize..65536 {
        if ids[id / 64] & 1 << (id % 64) == 0 {
            ids[id / 64] |= 1 << (id % 64);
            return Some(id as u16);
        }
    }
    None
}

fn free_domain_id(id: u16) {
    let mut ids = DOMAIN_IDS.lock();
    if let Some(w) = ids.get_mut(id as usize / 64) {
        *w &= !(1 << (id % 64));
    }
}

pub struct Domain {
    pub unit: usize,
    pub seen: u16,
    pub id: u16,
    root: u64,
    /// Every table frame (root first).
    tables: Vec<u64>,
    pages: u64,
    /// Self-test: every mapped page (checked at detach).
    #[cfg(selftest)]
    mapped: Vec<u64>,
}

impl Domain {
    /// Table frames and mapped pages – what a quarantine keeps.
    pub fn table_frames(&self) -> usize {
        self.tables.len()
    }
}

fn new_table() -> Result<u64, &'static str> {
    let f = crate::memory::alloc_frame().ok_or("out of memory for an I/O page table")?;
    zero(f, 1);
    TABLE_FRAMES_LIVE.fetch_add(1, Ordering::SeqCst);
    Ok(f)
}

fn free_tables(tables: &[u64]) {
    for &t in tables {
        crate::memory::free_frame(t);
        TABLE_FRAMES_LIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A domain for requester ID `seen` on `unit`: empty page table, entry switched to it,
/// confirmed by the unit.  From now on the device reaches nothing until `map`.
pub fn attach(unit: usize, seen: u16) -> Result<Domain, &'static str> {
    let mut list = UNITS.lock();
    let hw = list.get_mut(unit).ok_or("IOMMU not enabled")?;
    let id = alloc_domain_id().ok_or("no free DomainID")?;
    let root = match new_table() {
        Ok(r) => r,
        Err(e) => {
            free_domain_id(id);
            return Err(e);
        }
    };
    let q0 = DTE_V | DTE_TV | 4 << DTE_MODE_SHIFT | (root & ADDR_MASK) | DTE_IR | DTE_IW;
    // Mutant (tests/iommu-mutants.sh): the entry is never switched to the domain.
    #[cfg(not(iommu_mutant = "noattach"))]
    hw.set_dte(seen, q0, id);
    #[cfg(iommu_mutant = "noattach")]
    let _ = q0;
    fence();
    let r = hw.sequence(|hw| hw.inv_devtab(seen).and_then(|_| hw.inv_domain(DOMAIN_PASS)).and_then(|_| hw.inv_domain(DOMAIN_BLOCK)).and_then(|_| hw.completion_wait()));
    if let Err(e) = r {
        // Not confirmed: an unknown state, not protection – the entry is set to blocked (also
        // unconfirmed), the root table and the DomainID are never reused (the unit may still
        // hold them); the caller marks the device failed.
        hw.set_dte(seen, hw.block_dte(), DOMAIN_BLOCK);
        TABLE_FRAMES_LIVE.fetch_sub(1, Ordering::SeqCst);
        super::QUARANTINED_FRAMES.fetch_add(1, Ordering::SeqCst);
        return Err(e);
    }
    DOMAINS_LIVE.fetch_add(1, Ordering::SeqCst);
    Ok(Domain {
        unit,
        seen,
        id,
        root,
        tables: alloc::vec![root],
        pages: 0,
        #[cfg(selftest)]
        mapped: Vec::new(),
    })
}

/// Maps `[phys, phys + len)` at the same device address, read and write; confirmed.
pub fn map(d: &mut Domain, phys: u64, len: u64) -> Result<(), &'static str> {
    let mut list = UNITS.lock();
    let hw = list.get_mut(d.unit).ok_or("IOMMU not enabled")?;
    let mut a = phys & ADDR_MASK;
    let end = phys + len;
    #[cfg(selftest)]
    let mut nth = 0u64;
    // A failure half-way leaves the pages mapped so far: they point only into this claim's own
    // buffer, which stays with the claim until its stop – the counters count exactly them.
    while a < end {
        #[cfg(selftest)]
        {
            nth += 1;
            let task = MAP_FAIL_TASK.load(Ordering::SeqCst);
            if MAP_FAIL_AT.load(Ordering::SeqCst) == nth && (task == 0 || task == crate::sched::current_id()) {
                return Err("test hook");
            }
        }
        let mut table = d.root;
        for level in (2..=4u32).rev() {
            let idx = (a >> (12 + 9 * (level - 1))) & 0x1FF;
            let e = (phys_to_virt(table) + idx * 8) as *mut u64;
            // SAFETY: a table frame this domain owns.
            let v = unsafe { core::ptr::read_volatile(e) };
            table = if v & PTE_PR != 0 {
                v & ADDR_MASK
            } else {
                let t = new_table()?;
                d.tables.push(t);
                // SAFETY: as above.
                unsafe { core::ptr::write_volatile(e, PTE_PR | ((level - 1) as u64) << DTE_MODE_SHIFT | t | DTE_IR | DTE_IW) };
                t
            };
        }
        let idx = (a >> 12) & 0x1FF;
        let e = (phys_to_virt(table) + idx * 8) as *mut u64;
        // SAFETY: as above; a leaf of a 4 KiB page.
        unsafe { core::ptr::write_volatile(e, PTE_PR | a | DTE_IR | DTE_IW) };
        d.pages += 1;
        #[cfg(selftest)]
        d.mapped.push(a);
        MAPPED_PAGES_LIVE.fetch_add(1, Ordering::SeqCst);
        a += 4096;
    }
    fence();
    // Some units cache not-present entries – drop the domain's cached translations.
    let id = d.id;
    hw.sequence(|hw| hw.inv_domain(id).and_then(|_| hw.completion_wait()))
}

/// Blocks the domain's entry and waits for the unit to confirm that no DMA through the old
/// mappings is in flight.  Ok – tables and DomainID freed (the caller may free the buffers);
/// Err – nothing freed, the domain is handed back for quarantine.
pub fn detach(d: Domain) -> Result<(), (Domain, &'static str)> {
    let mut list = UNITS.lock();
    let Some(hw) = list.get_mut(d.unit) else { return Err((d, "IOMMU not enabled")) };
    #[cfg(selftest)]
    if d.mapped.iter().any(|&p| !crate::memory::frame_issued(p)) {
        FREED_WHILE_MAPPED.store(true, Ordering::SeqCst);
    }
    hw.set_dte(d.seen, hw.block_dte(), DOMAIN_BLOCK);
    fence();
    // Mutants (tests/iommu-mutants.sh): no invalidation at all / no INVALIDATE_IOMMU_PAGES
    // of the domain (AMD 48882 §2.4.2: the entry's invalidation leaves its translations cached).
    let (seen, id) = (d.seen, d.id);
    #[cfg(not(any(iommu_mutant = "noinval", iommu_mutant = "nodomaininval")))]
    let r = hw.sequence(|hw| hw.inv_devtab(seen).and_then(|_| hw.inv_domain(id)).and_then(|_| hw.inv_domain(DOMAIN_BLOCK)).and_then(|_| hw.completion_wait()));
    #[cfg(iommu_mutant = "noinval")]
    let r = hw.sequence(|hw| {
        let _ = (seen, id);
        hw.completion_wait()
    });
    #[cfg(iommu_mutant = "nodomaininval")]
    let r = hw.sequence(|hw| {
        let _ = id;
        hw.inv_devtab(seen).and_then(|_| hw.inv_domain(DOMAIN_BLOCK)).and_then(|_| hw.completion_wait())
    });
    drop(list);
    if let Err(e) = r {
        return Err((d, e));
    }
    free_tables(&d.tables);
    free_domain_id(d.id);
    DOMAINS_LIVE.fetch_sub(1, Ordering::SeqCst);
    MAPPED_PAGES_LIVE.fetch_sub(d.pages, Ordering::SeqCst);
    Ok(())
}

/// A domain whose detach was not confirmed: its tables stay allocated for good.
pub fn keep_forever(d: Domain) {
    DOMAINS_LIVE.fetch_sub(1, Ordering::SeqCst);
    MAPPED_PAGES_LIVE.fetch_sub(d.pages, Ordering::SeqCst);
    TABLE_FRAMES_LIVE.fetch_sub(d.tables.len() as u64, Ordering::SeqCst);
    core::mem::forget(d);
}
