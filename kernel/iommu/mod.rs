// IOMMU (AMD-Vi) – DMA isolation for the devices of user-space services.
//
// The kernel reads the ACPI IVRS table (ivrs.rs), maps the registers of every unit, works out
// for each PCI device which unit translates it and which other devices the unit cannot tell
// apart from it (a group), and switches every unit on (amdvi.rs) with every device passed
// through – kernel devices (NVMe, virtio-blk) stay so.  A device a service claims gets its
// own domain: an I/O page table that maps only that service's DMA buffers.  At the end of the
// claim the entry is blocked and the unit must confirm before any buffer goes back; without a
// confirmation the buffers stay in quarantine and the device is failed until a restart.
// Not full hardware isolation: no interrupt remapping.  A kernel task reads the event log.
//
// Build switch DESO_IOMMU (build.sh checks the value):
//   auto     (default) use the IOMMU when it works; without one, run as before and say
//            "DMA of services is NOT isolated"
//   require  without a working IOMMU services get no DMA buffers ("DMA denied")
//   off      do not touch the IOMMU at all – for diagnostics only
//
// Startup line, exactly one of:
//   [IOMMU] AMD-Vi active at 0x…, … DMA of services isolated, each device in its own domain (mode auto)
//   [IOMMU] absent - DMA of services is NOT isolated (mode auto)
//   [IOMMU] failed: <reason> - DMA of services is NOT isolated (mode auto)
//   [IOMMU] disabled by build (DESO_IOMMU=off) - DMA of services is NOT isolated
// followed by one line per PCI device a service may claim: the unit, the ID the unit sees,
// the group size, PCI Express and Function Level Reset.

pub mod amdvi;
pub mod ivrs;

use alloc::string::String;
use alloc::vec::Vec;

use crate::drivers::pci;
use crate::sched::spin::{level, IrqSpinLock, SpinLock};
use crate::serial_println;

/// The build switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Auto,
    Require,
    Off,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::Require => "require",
            Mode::Off => "off",
        }
    }
}

const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// build.sh accepts only auto, require and off; unset = auto.
pub const MODE: Mode = match option_env!("DESO_IOMMU") {
    Some(v) if same(v, "require") => Mode::Require,
    Some(v) if same(v, "off") => Mode::Off,
    _ => Mode::Auto,
};

/// What the kernel knows about the IOMMU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// DESO_IOMMU=off – not looked at.
    Off,
    /// No IVRS table.
    Absent,
    /// IVRS present, but unusable or a unit does not answer.
    Failed(String),
    /// Units on, every device passed through.
    Active,
}

/// Self-test hook: COMPLETION_WAIT never finishes.
#[cfg(selftest)]
pub static NO_COMPLETION: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Register offsets (AMD-Vi MMIO).
const REG_CONTROL: usize = 0x18;
const REG_EFR: usize = 0x30;
/// Size of the register window mapped per unit.
const MMIO_SIZE: u64 = 0x4000;
/// Control register: IommuEn.
const CONTROL_ENABLE: u64 = 1;

/// A unit's registers as found at startup (before the kernel touched them).
#[derive(Clone, Copy, Debug)]
pub struct UnitRegs {
    pub va: u64,
    pub efr: u64,
    pub control: u64,
}

/// One PCI function as the IOMMU sees it.
#[derive(Clone, Copy, Debug)]
pub struct DeviceView {
    pub address: pci::Address,
    pub lookup: ivrs::Lookup,
    /// Functions present that share the device's (unit, ID); 0 when there is no clear answer.
    pub group: usize,
    pub pcie: bool,
    /// Function Level Reset capable (PCI Express Device Capabilities, bit 28).
    pub flr: bool,
}

struct Iommu {
    table: Option<ivrs::Ivrs>,
    regs: Vec<UnitRegs>,
    devices: Vec<DeviceView>,
    /// Requester IDs invalidated one by one by a unit without INVALIDATE_IOMMU_ALL.
    #[cfg_attr(not(selftest), allow(dead_code))]
    devids: Vec<u16>,
}

static mut IOMMU: Option<Iommu> = None;

/// Never held together with the units' lock.
static STATE: SpinLock<State> = SpinLock::new("iommu state", level::IOMMU, State::Absent);

fn get() -> Option<&'static Iommu> {
    // Written once in init (before tasks start), read-only afterwards.
    unsafe { (*core::ptr::addr_of!(IOMMU)).as_ref() }
}

pub fn state() -> State {
    STATE.lock().clone()
}

fn set_state(s: State) {
    *STATE.lock() = s;
}

pub fn table() -> Option<&'static ivrs::Ivrs> {
    get()?.table.as_ref()
}

pub fn unit_regs() -> &'static [UnitRegs] {
    get().map(|i| i.regs.as_slice()).unwrap_or(&[])
}

pub fn devices() -> &'static [DeviceView] {
    get().map(|i| i.devices.as_slice()).unwrap_or(&[])
}

#[cfg_attr(not(selftest), allow(dead_code))]
pub fn device(a: pci::Address) -> Option<&'static DeviceView> {
    devices().iter().find(|d| d.address == a)
}

/// PCI Express capability: (present, FLR capable).
fn pcie_info(d: &pci::Device) -> (bool, bool) {
    const CAP_PCIE: u8 = 0x10;
    match d.find_capability(CAP_PCIE) {
        Some(cap) => (true, pci::read32(d.address, cap + 4) & (1 << 28) != 0),
        None => (false, false),
    }
}

fn mmio_read64(va: u64, off: usize) -> u64 {
    // SAFETY: `va` maps MMIO_SIZE bytes of unit registers (uncached); 8-byte aligned offsets.
    unsafe { core::ptr::read_volatile((va as usize + off) as *const u64) }
}

/// Whether a service could ever get this device (the rest is not listed at startup).
fn claimable(d: &pci::Device) -> bool {
    d.header_type & 0x7F == 0 && !pci::class_forbidden(d)
}

fn describe_lookup(l: ivrs::Lookup) -> String {
    match l {
        ivrs::Lookup::Unit { unit, seen } => {
            alloc::format!("unit {} as {:02x}:{:02x}.{}", unit, seen >> 8, (seen >> 3) & 0x1F, seen & 7)
        }
        ivrs::Lookup::Ambiguous => String::from("ambiguous mapping"),
        ivrs::Lookup::Uncovered => String::from("no unit"),
    }
}

fn device_line(v: &DeviceView) -> String {
    alloc::format!(
        "{} -> {}{}, PCIe {}, FLR {}",
        v.address,
        describe_lookup(v.lookup),
        if v.group > 1 { alloc::format!(" (group of {})", v.group) } else { String::new() },
        if v.pcie { "yes" } else { "no" },
        if v.flr { "yes" } else { "no" }
    )
}

const NOT_ISOLATED: &str = "DMA of services is NOT isolated";

/// Reads IVRS and the unit registers, then switches the units on (every device passed
/// through).  After `pci::init` (the device list), before services.
pub fn init() {
    let state;
    let mut table = None;
    let mut regs = Vec::new();
    let mut devices = Vec::new();
    let mut devids = Vec::new();
    if MODE == Mode::Off {
        serial_println!("[IOMMU] disabled by build (DESO_IOMMU=off) - {}", NOT_ISOLATED);
        state = State::Off;
    } else {
        match crate::acpi::raw_table(b"IVRS") {
            None => {
                serial_println!("[IOMMU] absent - {} (mode {})", NOT_ISOLATED, MODE.name());
                state = State::Absent;
            }
            Some(bytes) => match detect(bytes, &mut regs) {
                Err(reason) => {
                    serial_println!("[IOMMU] failed: {} - {} (mode {})", reason, NOT_ISOLATED, MODE.name());
                    state = State::Failed(reason);
                }
                Ok(t) => {
                    let ids: Vec<u16> = pci::devices()
                        .iter()
                        .map(|d| ivrs::devid(d.address.bus, d.address.device, d.address.function))
                        .collect();
                    for (d, &id) in pci::devices().iter().zip(ids.iter()) {
                        let (pcie, flr) = pcie_info(d);
                        devices.push(DeviceView {
                            address: d.address,
                            lookup: t.lookup(0, id),
                            group: t.group(0, id, &ids).len(),
                            pcie,
                            flr,
                        });
                    }
                    devids = ids;
                    devids.extend(t.special.iter().map(|s| s.devid));
                    devids.extend(t.units.iter().map(|u| u.devid));
                    devids.sort_unstable();
                    devids.dedup();
                    match amdvi::enable_all(&descs(&t, &regs), &devids) {
                        Ok(()) => {
                            let u = &t.units[0];
                            serial_println!(
                                "[IOMMU] AMD-Vi active at {:#x}, {} unit(s), IVHD type {:#x}, EFR {:#x}, {} device rules, DMA of services isolated, each device in its own domain (mode {})",
                                u.base,
                                t.units.len(),
                                u.ivhd_type,
                                regs[0].efr,
                                t.rule_count(),
                                MODE.name()
                            );
                            state = State::Active;
                        }
                        Err(reason) => {
                            serial_println!("[IOMMU] failed: {} - switched off again, {} (mode {})", reason, NOT_ISOLATED, MODE.name());
                            state = State::Failed(reason);
                        }
                    }
                    for (d, v) in pci::devices().iter().zip(devices.iter()) {
                        if claimable(d) {
                            serial_println!("[IOMMU]   {} {}", device_line(v), d.class_name());
                        }
                    }
                    table = Some(t);
                }
            },
        }
    }
    let active = state == State::Active;
    set_state(state);
    unsafe {
        *core::ptr::addr_of_mut!(IOMMU) = Some(Iommu { table, regs, devices, devids });
    }
    if active && crate::sched::spawn("iommu-events", event_task, 0).is_err() {
        serial_println!("[IOMMU] cannot start the event log task - faults are read only by 'iommu'");
    }
}

fn descs(t: &ivrs::Ivrs, regs: &[UnitRegs]) -> Vec<amdvi::UnitDesc> {
    t.units.iter().zip(regs).map(|(u, r)| amdvi::UnitDesc { base: u.base, va: r.va, efr: r.efr, ivhd_flags: u.flags }).collect()
}

/// Reads the event logs every 100 ms (faults are logged with a line limit).
fn event_task(_: usize) {
    loop {
        if amdvi::enabled() {
            amdvi::poll_events();
        }
        crate::time::sleep_ms(100);
    }
}

// --- Devices of services (user/device.rs calls these). ---

/// Self-test hook: what the IVRS table says about a device, replaced (a wrong alias, a group).
#[cfg(selftest)]
static LOOKUP_OVERRIDE: SpinLock<Vec<(pci::Address, ivrs::Lookup)>> = SpinLock::new("iommu lookup hook", level::IOMMU, Vec::new());

/// Requester IDs (unit, seen) that have a domain now – a group is handed out whole once.
/// An `IrqSpinLock`: claims take it with the BKL, `DevClaim::drop` → `release_device` without.
static SEEN_IN_USE: IrqSpinLock<Vec<(usize, u16)>> = IrqSpinLock::new("iommu seen ids", level::IOMMU, Vec::new());
/// Buffers of devices whose stop was not confirmed – never freed.
static QUARANTINE: SpinLock<Vec<alloc::sync::Arc<crate::userspace::shm::ShmObj>>> = SpinLock::new("iommu quarantine", level::IOMMU, Vec::new());
static QUARANTINED_FRAMES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Frames kept in quarantine (buffers and page tables).
pub fn quarantined_frames() -> u64 {
    QUARANTINED_FRAMES.load(core::sync::atomic::Ordering::SeqCst)
}

/// At dev_claim: with the IOMMU active the device gets its own domain (None otherwise).
/// Refused: no clear unit for the device (`Forbidden`), another device of its group already
/// claimed (`Busy`), or the unit did not confirm the switch (`Forbidden`).
pub fn attach_device(a: pci::Address) -> Result<Option<amdvi::Domain>, pci::ClaimError> {
    if state() != State::Active {
        return Ok(None);
    }
    let Some(v) = device(a) else { return Err(pci::ClaimError::Forbidden) };
    #[cfg(selftest)]
    let lookup = LOOKUP_OVERRIDE.lock().iter().find(|(x, _)| *x == a).map(|&(_, l)| l).unwrap_or(v.lookup);
    #[cfg(not(selftest))]
    let lookup = v.lookup;
    let ivrs::Lookup::Unit { unit, seen } = lookup else {
        serial_println!("[IOMMU] {}: {} - claim refused", a, describe_lookup(lookup));
        return Err(pci::ClaimError::Forbidden);
    };
    {
        let mut used = SEEN_IN_USE.lock();
        if used.contains(&(unit, seen)) {
            serial_println!("[IOMMU] {}: its group (seen as {:02x}:{:02x}.{}) is claimed already - refused", a, seen >> 8, (seen >> 3) & 0x1F, seen & 7);
            return Err(pci::ClaimError::Busy);
        }
        used.push((unit, seen));
    }
    // The firmware may still drive a USB controller (legacy keyboard/disk in SMM) with DMA of its
    // own; the empty domain would block it mid-transfer.  Take the controller over first, while
    // the device is still passed through.
    if let Some(d) = pci::devices().iter().find(|d| d.address == a) {
        if (d.class, d.subclass, d.prog_if) == (0x0C, 0x03, 0x30) {
            xhci_handoff(d);
        }
    }
    match amdvi::attach(unit, seen) {
        Ok(d) => Ok(Some(d)),
        Err(e) => {
            serial_println!("[IOMMU] {}: domain not confirmed ({}) - claim refused, the device stays unusable until restart", a, e);
            // An unknown state, not protection: the entry set to blocked, the ID stays taken (the
            // unit may still use the old entry) and the device is never handed out again.
            if let Some(i) = pci::index_of(a) {
                pci::fail_user(i);
            }
            Err(pci::ClaimError::Forbidden)
        }
    }
}

/// xHCI "USB Legacy Support": the OS asks for the controller (OS Owned), waits up to 1 s for
/// the firmware to let go (BIOS Owned clear), takes it by force otherwise, and turns off the
/// controller's SMIs - like Linux's quirk_usb_handoff_xhci at boot.  usbd repeats the same steps
/// later and then finds the controller already handed over.
fn xhci_handoff(d: &pci::Device) {
    let pci::Bar::Memory { base, size, .. } = d.bars[0] else { return };
    if d.command() & pci::CMD_MEMORY == 0 || size < 0x20 {
        // Registers not decoded: the firmware cannot be using the controller either.
        return;
    }
    let Some(regs) = crate::memory::map_mmio(base, size.min(0x10000)) else {
        serial_println!("[IOMMU] {}: xHCI registers not mapped - firmware handoff skipped", d.address);
        return;
    };
    let len = size.min(0x10000);
    let rd = |off: u64| -> u32 {
        // SAFETY: off + 4 <= len, inside the uncached mapping of BAR0.
        unsafe { core::ptr::read_volatile((regs + off) as *const u32) }
    };
    let wr = |off: u64, v: u32| {
        // SAFETY: as above.
        unsafe { core::ptr::write_volatile((regs + off) as *mut u32, v) }
    };
    let hcc1 = rd(0x10);
    if hcc1 == u32::MAX {
        return;
    }
    let mut off = ((hcc1 >> 16) & 0xFFFF) as u64 * 4;
    let mut guard = 0;
    while off != 0 && off + 8 <= len && guard < 64 {
        guard += 1;
        let v = rd(off);
        if v & 0xFF == 1 {
            let how = if v & (1 << 16) == 0 {
                "not owned by the firmware"
            } else {
                // SAFETY: byte 3 of the capability = the OS Owned semaphore.
                unsafe { core::ptr::write_volatile((regs + off + 3) as *mut u8, 1) };
                let start = crate::arch::x86_64::clock::stamp();
                let mut spins = 0u64;
                loop {
                    if rd(off) & (1 << 16) == 0 {
                        break "handed over";
                    }
                    spins += 1;
                    core::hint::spin_loop();
                    if spins > 200_000_000 || (spins % 64 == 0 && crate::arch::x86_64::clock::elapsed_us(start) > 1_000_000) {
                        wr(off, rd(off) & !(1 << 16) | 1 << 24);
                        break "TIMEOUT - taken over";
                    }
                }
            };
            // SAFETY: as above.
            unsafe { core::ptr::write_volatile((regs + off + 3) as *mut u8, 1) };
            // SMIs off, pending ones cleared (Linux: XHCI_LEGACY_DISABLE_SMI).
            let ctl = rd(off + 4);
            wr(off + 4, (ctl & ((0x7 << 1) | (0xFF << 5) | (0x7 << 17))) | (0x7 << 29));
            serial_println!("[IOMMU] {}: xHCI firmware handoff before isolation: {}", d.address, how);
            return;
        }
        let next = ((v >> 8) & 0xFF) as u64;
        if next == 0 {
            break;
        }
        off += next * 4;
    }
}

/// dma_alloc for a device without a domain: allowed without a working IOMMU in modes auto
/// and off ("DMA unprotected"), refused in mode require ("DMA denied").
pub fn unprotected_dma_allowed() -> bool {
    // Mutant (tests/iommu-mutants.sh): mode require falls back to unprotected DMA.
    #[cfg(iommu_mutant = "requirefallback")]
    return state() != State::Active;
    #[cfg(not(iommu_mutant = "requirefallback"))]
    return state() != State::Active && MODE != Mode::Require;
}

/// The end of a claim: blocked and confirmed – Ok (the group is free again); not confirmed –
/// the domain back for quarantine.
pub fn release_device(a: pci::Address, d: amdvi::Domain) -> Result<(), amdvi::Domain> {
    let key = (d.unit, d.seen);
    match amdvi::detach(d) {
        Ok(()) => {
            SEEN_IN_USE.lock().retain(|k| *k != key);
            Ok(())
        }
        Err((d, e)) => {
            serial_println!("[IOMMU] {}: stop not confirmed ({})", a, e);
            Err(d)
        }
    }
}

/// Buffers and page tables of a device whose stop the unit did not confirm: kept for good,
/// counted, the device marked failed by the caller.  Only a restart gives them back.
pub fn quarantine(a: pci::Address, d: amdvi::Domain, buffers: Vec<alloc::sync::Arc<crate::userspace::shm::ShmObj>>) {
    let frames = buffers.iter().map(|b| b.frames().len() as u64).sum::<u64>() + d.table_frames() as u64;
    QUARANTINED_FRAMES.fetch_add(frames, core::sync::atomic::Ordering::SeqCst);
    amdvi::keep_forever(d);
    QUARANTINE.lock().extend(buffers);
    serial_println!("[IOMMU] {}: stop not confirmed, {} frames quarantined - the device stays unusable until restart", a, frames);
}

/// PCI Express "Transactions Pending" at the stop of a device – logged only: it tracks reads,
/// never writes, so it proves nothing (the IOMMU's confirmation does).
pub fn log_pending(d: &pci::Device) {
    if let Some(cap) = d.find_capability(0x10) {
        if pci::read16(d.address, cap + 0x0A) & (1 << 5) != 0 {
            serial_println!("[IOMMU] {}: transactions still pending at stop (only logged)", d.address);
        }
    }
}

/// `sysinfo dma` (the `services` program shows it): how the DMA of services is protected now,
/// and every device a service holds.
pub fn dma_report() -> String {
    use core::fmt::Write;
    let mut s = String::new();
    let (head, each) = match (state(), MODE) {
        (State::Active, _) => ("isolated by the IOMMU", "DMA isolated"),
        (State::Off, _) => ("NOT isolated - IOMMU disabled by build (DESO_IOMMU=off)", "DMA unprotected"),
        (_, Mode::Require) => ("denied - no working IOMMU (DESO_IOMMU=require)", "DMA denied"),
        _ => ("NOT isolated - no working IOMMU", "DMA unprotected"),
    };
    let _ = writeln!(s, "DMA of services: {} (mode {})", head, MODE.name());
    for (i, d) in pci::devices().iter().enumerate() {
        match pci::owner(i) {
            pci::OWNER_USER => {
                let _ = writeln!(s, "  {} {}: {}", d.address, d.class_name(), each);
            }
            pci::OWNER_FAILED => {
                let _ = writeln!(s, "  {} {}: failed - the IOMMU did not confirm, never handed out again", d.address, d.class_name());
            }
            _ => {}
        }
    }
    s
}

/// Switches the units on again after `disable` (self-test).
#[cfg(selftest)]
pub fn enable() -> Result<(), String> {
    let i = get().ok_or("no IOMMU")?;
    let t = i.table.as_ref().ok_or("no IVRS")?;
    let r = amdvi::enable_all(&descs(t, &i.regs), &i.devids);
    set_state(match &r {
        Ok(()) => State::Active,
        Err(e) => State::Failed(e.clone()),
    });
    r
}

/// Switches the units off (self-test).
#[cfg(selftest)]
pub fn disable() {
    amdvi::disable_all();
    set_state(State::Failed(String::from("switched off by a test")));
}

fn detect(bytes: &[u8], regs: &mut Vec<UnitRegs>) -> Result<ivrs::Ivrs, String> {
    let t = ivrs::parse(bytes).map_err(|e| alloc::format!("{}", e))?;
    for (i, u) in t.units.iter().enumerate() {
        if u.segment != 0 {
            return Err(alloc::format!("unit {} is on PCI segment {} (only segment 0 is supported)", i, u.segment));
        }
        let Some(va) = crate::memory::map_mmio(u.base, MMIO_SIZE) else {
            return Err(alloc::format!("cannot map the registers of unit {} at {:#x}", i, u.base));
        };
        let r = UnitRegs { va, efr: mmio_read64(va, REG_EFR), control: mmio_read64(va, REG_CONTROL) };
        if r.efr == u64::MAX || r.control == u64::MAX {
            return Err(alloc::format!("unit {} at {:#x} does not answer", i, u.base));
        }
        if r.control & CONTROL_ENABLE != 0 {
            // The kernel never enabled it – the firmware left translation on.
            serial_println!("[IOMMU] unit {} at {:#x}: translation left on by the firmware (control {:#x})", i, u.base, r.control);
        }
        regs.push(r);
    }
    Ok(t)
}

/// For the `iommu` shell command.
pub fn describe() -> String {
    use core::fmt::Write;
    let mut s = String::new();
    let _ = writeln!(s, "mode: {} (build switch DESO_IOMMU)", MODE.name());
    match state() {
        State::Off => {
            let _ = writeln!(s, "IOMMU: disabled by build - {}", NOT_ISOLATED);
            return s;
        }
        State::Absent => {
            let _ = writeln!(s, "IOMMU: absent (no IVRS table) - {}", NOT_ISOLATED);
            return s;
        }
        State::Failed(r) => {
            let _ = writeln!(s, "IOMMU: failed: {} - {}", r, NOT_ISOLATED);
            return s;
        }
        State::Active => {
            let f = amdvi::faults();
            let _ = writeln!(s, "IOMMU: AMD-Vi active - DMA of services isolated (each claimed device in its own domain; kernel devices passed through)");
            let _ = writeln!(s, "events: {} IO page faults, {} other events, {} commands", f.count, f.other_events, f.commands);
            let (doms, tables, pages) = amdvi::domain_stats();
            let _ = writeln!(s, "domains of services: {} ({} page-table frames, {} pages mapped), quarantined frames: {}", doms, tables, pages, quarantined_frames());
            if f.count > 0 {
                let d = f.last_dev;
                let _ = writeln!(s, "last fault: device {:02x}:{:02x}.{} address {:#x} ({})", d >> 8, (d >> 3) & 0x1F, d & 7, f.last_addr, if f.last_write { "write" } else { "read" });
            }
        }
    }
    let Some(t) = table() else { return s };
    let _ = writeln!(s, "IVRS: IVinfo {:#x}, {} device rules", t.ivinfo, t.rule_count());
    for (i, (u, r)) in t.units.iter().zip(unit_regs()).enumerate() {
        let _ = writeln!(
            s,
            "unit {}: registers {:#x}, device {:02x}:{:02x}.{}, IVHD {:#x}, EFR {:#x}, control {:#x} (at startup {:#x}), status {:#x}",
            i,
            u.base,
            u.devid >> 8,
            (u.devid >> 3) & 0x1F,
            u.devid & 7,
            u.ivhd_type,
            r.efr,
            amdvi::control_status(r.va).0,
            r.control,
            amdvi::control_status(r.va).1
        );
    }
    for sp in &t.special {
        let kind = match sp.variety {
            1 => "I/O APIC",
            2 => "HPET",
            _ => "special device",
        };
        let _ = writeln!(s, "{} {} as {:02x}:{:02x}.{} (unit {})", kind, sp.handle, sp.devid >> 8, (sp.devid >> 3) & 0x1F, sp.devid & 7, sp.unit);
    }
    if t.acpi_devices > 0 {
        let _ = writeln!(s, "ACPI devices (not PCI): {}", t.acpi_devices);
    }
    let _ = writeln!(s, "PCI devices:");
    for (d, v) in pci::devices().iter().zip(devices()) {
        let _ = writeln!(s, "  {} {}{}", device_line(v), d.class_name(), if claimable(d) { "" } else { " (never given to a service)" });
    }
    s
}

#[cfg(selftest)]
macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            serial_println!("[IOMMU TEST] FAIL: {}", format_args!($($msg)*));
            return;
        }
    };
}

/// edu (QEMU's teaching device) as a DMA engine driven by the kernel: its 4 KiB buffer at
/// device address 0x40000; a transfer RAM -> edu or edu -> RAM, polled until done.
#[cfg(selftest)]
struct Edu {
    regs: u64,
}

#[cfg(selftest)]
impl Edu {
    const BUF: u64 = 0x40000;
    fn wr(&self, r: u64, v: u64) {
        // SAFETY: edu's BAR0 mapped uncached.
        unsafe { core::ptr::write_volatile((self.regs + r) as *mut u64, v) }
    }
    fn rd(&self, r: u64) -> u64 {
        // SAFETY: as above.
        unsafe { core::ptr::read_volatile((self.regs + r) as *const u64) }
    }
    /// One transfer of 4 KiB; false = edu did not finish in 3 s.
    fn dma(&self, ram: u64, to_ram: bool) -> bool {
        let (src, dst) = if to_ram { (Self::BUF, ram) } else { (ram, Self::BUF) };
        self.wr(0x80, src);
        self.wr(0x88, dst);
        self.wr(0x90, 4096);
        self.wr(0x98, 1 | if to_ram { 2 } else { 0 });
        for _ in 0..3000 {
            if self.rd(0x98) & 1 == 0 {
                return true;
            }
            crate::time::sleep_ms(1);
        }
        false
    }
}

#[cfg(selftest)]
fn fill(phys: u64, b: u8) {
    // SAFETY: a frame the test owns, through the direct map.
    unsafe { core::ptr::write_bytes(crate::memory::phys_to_virt(phys) as *mut u8, b, 4096) }
}

#[cfg(selftest)]
fn all_bytes(phys: u64, b: u8) -> bool {
    // SAFETY: as in `fill`.
    let s = unsafe { core::slice::from_raw_parts(crate::memory::phys_to_virt(phys) as *const u8, 4096) };
    s.iter().all(|&x| x == b)
}

/// IOMMU TEST (QEMU with -device amd-iommu, tests/test.sh): IVRS read, units on with every
/// device passed through, every PCI device mapped, PCI Express read, isolation (edu reaches
/// only its buffers), the stop (blocked, the right invalidations, confirmed), two domains,
/// wrong table answers refused, every enabling step rolled back, quarantine, the counters.
#[cfg(selftest)]
pub fn self_test() {
    serial_println!("[IOMMU TEST] Starting AMD-Vi tests...");
    crate::selftest::begin();

    // 1. Mode and state: the test build is the default (auto); QEMU has amd-iommu.
    check!(MODE == Mode::Auto, "test build must use DESO_IOMMU=auto, got {}", MODE.name());
    check!(state() == State::Active, "state {:?} (QEMU needs -device amd-iommu, see tests/test.sh)", state());
    let t = table().unwrap();
    check!(!t.units.is_empty() && t.units.iter().all(|u| u.base != 0 && u.segment == 0), "units {:?}", t.units);
    let text = crate::shell::sysinfo("iommu").unwrap_or_default();
    check!(text.contains("mode: auto") && text.contains("AMD-Vi active") && text.contains("00:06.0 -> unit 0"), "sysinfo iommu: {:?}", text);
    serial_println!(
        "[IOMMU TEST] 1/13 IVRS: {} unit(s) at {:#x}, IVHD type {:#x}, {} device rules, mode auto, active, 'iommu' command PASS",
        t.units.len(),
        t.units[0].base,
        t.units[0].ivhd_type,
        t.rule_count()
    );

    // 2. Registers: found off (neither the firmware nor anyone else had enabled it), now on
    // with the command buffer and the event log; commands answered.
    let regs = unit_regs();
    check!(regs.len() == t.units.len(), "{} register sets for {} units", regs.len(), t.units.len());
    let on = amdvi::CTL_IOMMU_EN | amdvi::CTL_CMD_BUF_EN | amdvi::CTL_EVT_LOG_EN;
    for (i, r) in regs.iter().enumerate() {
        check!(r.efr != 0 && r.efr != u64::MAX, "unit {}: EFR {:#x}", i, r.efr);
        check!(r.control & CONTROL_ENABLE == 0, "unit {}: was already enabled at startup (control {:#x})", i, r.control);
        let (c, _) = amdvi::control_status(r.va);
        check!(c & on == on, "unit {}: control {:#x} – translation, command buffer or event log off", i, c);
    }
    check!(amdvi::faults().commands > 0, "no command was ever sent");
    serial_println!("[IOMMU TEST] 2/13 unit registers: EFR {:#x}, control {:#x} at startup, now {:#x} (translation, commands, event log on) PASS", regs[0].efr, regs[0].control, amdvi::control_status(regs[0].va).0);

    // 3. Every PCI device has one clear unit; edu (00:06.0) is seen under its own ID, alone.
    let edu_addr = pci::Address { bus: 0, device: 6, function: 0 };
    for v in devices() {
        check!(matches!(v.lookup, ivrs::Lookup::Unit { .. }), "{}: {:?}", v.address, v.lookup);
    }
    check!(devices().len() == pci::devices().len(), "{} views for {} devices", devices().len(), pci::devices().len());
    let edu = device(edu_addr);
    check!(edu.is_some(), "no edu at 00:06.0");
    let edu = edu.unwrap();
    let edu_id = ivrs::devid(0, 6, 0);
    check!(edu.lookup == ivrs::Lookup::Unit { unit: 0, seen: edu_id } && edu.group == 1, "edu: {:?}, group {}", edu.lookup, edu.group);
    serial_println!("[IOMMU TEST] 3/13 all {} PCI devices mapped to a unit, edu alone under its own ID PASS", devices().len());

    // 4. PCI Express / FLR read: edu is a plain PCI device, e1000e a PCI Express one.
    check!(!edu.pcie && !edu.flr, "edu reported as PCIe {} / FLR {}", edu.pcie, edu.flr);
    let nic = pci::devices().iter().find(|d| d.class == 0x02 && d.vendor == 0x8086);
    check!(nic.is_some(), "no Intel network card (e1000e) on PCI");
    let nic = device(nic.unwrap().address).unwrap();
    check!(nic.pcie, "e1000e at {} without a PCI Express capability", nic.address);
    let pcie = devices().iter().filter(|v| v.pcie).count();
    let flr = devices().iter().filter(|v| v.flr).count();
    serial_println!("[IOMMU TEST] 4/13 PCI Express read: {} of {} devices PCIe, {} with FLR; edu plain PCI, e1000e PCIe (FLR {}) PASS", pcie, devices().len(), flr, if nic.flr { "yes" } else { "no" });

    // 5. Isolation: edu claimed gets its own domain; DMA to its buffer works, a write or a read
    // anywhere else does not reach memory.
    let edu2_addr = pci::Address { bus: 0, device: 8, function: 0 };
    check!(device(edu2_addr).is_some(), "no second edu at 00:08.0 (QEMU needs -device edu,addr=08, see tests/test.sh)");
    let stats0 = amdvi::domain_stats();
    let q0 = quarantined_frames();
    let r = isolation_check(edu_addr, edu_id);
    check!(r.is_ok(), "{}", r.err().unwrap_or_default());
    serial_println!("[IOMMU TEST] 5/13 edu isolated: own domain (paging mode 4), DMA to its buffer works, a write outside left memory untouched{}, a read outside brought nothing in PASS", r.unwrap());

    // 6. Stop: the claim ends while edu is about to write – blocked and confirmed before the
    // buffer could go back; the group free again, the entry blocked, nothing left.
    let r = stop_check(edu_addr, edu_id);
    check!(r.is_ok(), "{}", r.err().unwrap_or_default());
    check!(amdvi::domain_stats() == stats0, "domains / tables / pages {:?} after the stop, were {:?}", amdvi::domain_stats(), stats0);
    serial_println!("[IOMMU TEST] 6/13 claim ended during a transfer: entry blocked and confirmed, the late write did not land, domain and tables back, edu claimable again PASS");

    // 7. Two domains: edu A cannot write into edu B's buffer; B reaches its own.
    let r = two_domains_check(edu_addr, edu2_addr);
    check!(r.is_ok(), "{}", r.err().unwrap_or_default());
    serial_println!("[IOMMU TEST] 7/13 two domains: edu 00:06.0 cannot write into the buffer of edu 00:08.0, which reaches it itself PASS");

    // 8. Wrong table answers: a device the table maps ambiguously is refused; two devices the
    // unit sees under one ID (a group) go to one claim only, and the group is free again after it.
    let r = alias_check(edu_addr, edu2_addr, edu_id);
    check!(r.is_ok(), "{}", r.err().unwrap_or_default());
    serial_println!("[IOMMU TEST] 8/13 table hook: ambiguous mapping refused; a group of two (00:08.0 seen as 00:06.0) - the second claim busy, free again after the first PASS");

    // 9. A mapping that fails half-way (test hook): the buffer refused, the pages mapped so far
    // counted and inside the claim's own buffer, the claim still works, all of it freed at the end.
    let r = partial_map_check(edu_addr);
    check!(r.is_ok(), "{}", r.err().unwrap_or_default());
    serial_println!("[IOMMU TEST] 9/13 mapping failed half-way (test hook): {} PASS", r.unwrap_or_default());

    // 10. Every enabling step rolled back: off, then each step made to fail – nothing left on,
    // the memory back – then on again and every entry passes through.  (No claim is live.)
    disable();
    for (i, r) in regs.iter().enumerate() {
        check!(amdvi::control_status(r.va).0 & on == 0, "unit {}: still on after disable", i);
    }
    let free0 = crate::memory::free_frame_count();
    for step in 1..=amdvi::STEPS.len() {
        amdvi::FAIL_STEP.store(step, core::sync::atomic::Ordering::SeqCst);
        let r = enable();
        amdvi::FAIL_STEP.store(0, core::sync::atomic::Ordering::SeqCst);
        check!(r.is_err(), "step {} ({}) made to fail, but enabling succeeded", step, amdvi::STEPS[step - 1]);
        check!(matches!(state(), State::Failed(_)) && !amdvi::enabled(), "step {}: state {:?}", step, state());
        for (i, u) in regs.iter().enumerate() {
            let c = amdvi::control_status(u.va).0;
            check!(c & on == 0, "step {} ({}): unit {} left half on (control {:#x})", step, amdvi::STEPS[step - 1], i, c);
        }
        let free1 = crate::memory::free_frame_count();
        check!(free1 + 64 >= free0, "step {} ({}): {} frames not given back", step, amdvi::STEPS[step - 1], free0.saturating_sub(free1));
    }
    let r = enable();
    check!(r.is_ok() && state() == State::Active, "enabling again: {:?}", r);
    check!(amdvi::dte(0, edu_id).map(|q| q & 0x7 == 3 && q >> 61 & 3 == 3) == Some(true), "edu's entry is not 'pass through' after enabling again: {:?}", amdvi::dte(0, edu_id));
    serial_println!("[IOMMU TEST] 10/13 {} enabling steps made to fail: each rolled back (units off, memory back, state failed); enabled again: active PASS", amdvi::STEPS.len());

    // 11. Quarantine: the unit does not confirm the stop of edu 00:08.0 – its buffer and tables
    // are kept, the device is failed and refused from now on (for the rest of this run).
    let r = quarantine_check(edu2_addr);
    check!(r.is_ok(), "{}", r.err().unwrap_or_default());
    let q = quarantined_frames() - q0;
    serial_println!("[IOMMU TEST] 11/13 stop not confirmed (test hook): {} frames quarantined, 00:08.0 failed and refused, 'dma' says so PASS", q);

    // 12. The switch to a domain not confirmed (test hook) at dev_claim of a third edu: refused,
    // the device failed for good (an unknown state is not protection), its entry blocked.
    let edu3_addr = pci::Address { bus: 0, device: 9, function: 0 };
    check!(device(edu3_addr).is_some(), "no third edu at 00:09.0 (QEMU needs -device edu,addr=09, see tests/test.sh)");
    let q1 = quarantined_frames();
    let r = attach_fail_check(edu3_addr);
    check!(r.is_ok(), "{}", r.err().unwrap_or_default());
    FAILED_BY_TEST.store(true, core::sync::atomic::Ordering::SeqCst);
    serial_println!("[IOMMU TEST] 12/13 domain switch not confirmed (test hook): 00:09.0 refused and failed, entry blocked, {} frame kept, a second claim refused, 'dma' says so PASS", quarantined_frames() - q1);

    // 13. Counters: no domain, table or mapping left live (the quarantined ones are counted apart).
    check!(amdvi::domain_stats() == stats0, "domains / tables / pages {:?} at the end, were {:?}", amdvi::domain_stats(), stats0);
    let seen = SEEN_IN_USE.lock().clone();
    check!(seen.len() == 2, "requester IDs in use: {:?} (only the failed 00:08.0 and 00:09.0 expected)", seen);
    serial_println!("[IOMMU TEST] 13/13 counters: no live domain, page table or mapping left; quarantine {} frames PASS", quarantined_frames());

    crate::selftest::pass();
}

#[cfg(selftest)]
fn edu_regs(claim: &crate::userspace::device::DevClaim) -> Result<Edu, String> {
    let Some(&pci::Bar::Memory { base, .. }) = claim.dev().bars.first() else { return Err(String::from("edu without BAR0")) };
    crate::memory::map_mmio(base, 0x1000).map(|regs| Edu { regs }).ok_or_else(|| String::from("cannot map edu's registers"))
}

#[cfg(selftest)]
fn claim_edu(a: pci::Address) -> Result<(crate::userspace::device::DevClaim, Edu, alloc::sync::Arc<crate::userspace::shm::ShmObj>, u64), String> {
    let claim = crate::userspace::device::DevClaim::claim(a).map_err(|e| alloc::format!("cannot claim {}: {:?}", a, e))?;
    if !claim.isolated() {
        return Err(alloc::format!("{} claimed without a domain", a));
    }
    let e = edu_regs(&claim)?;
    // With the BKL, as the dma_alloc syscall (IOMMU TEST 5 ends the claim without it – the
    // `iommu units` lock is then taken both ways; the mutant unitsplain must be reported).
    let buf = crate::sched::bkl::with(|| claim.dma_alloc(4096, 28)).map_err(|e| alloc::format!("dma_alloc for {}: {}", a, e))?;
    let phys = buf.dma_phys().unwrap_or(0);
    Ok((claim, e, buf, phys))
}

/// A logged fault of a write by device `id` to frame `f`: None – not that one, Some(whether the address was missing).
/// QEMU from 10.2 on logs every fault with address 0 and as a read: taken only where the script says that it is
/// such a QEMU (tests/iommu/device.sh).
#[cfg(selftest)]
fn judge_fault(id: u16, f: u64, bare_ok: bool, dev: u64, addr: u64, write: bool) -> Option<bool> {
    let bare_ok = bare_ok || cfg!(iommu_mutant = "barefault");
    let bare = addr == 0 && !write;
    (dev == id as u64 && if bare { bare_ok } else { write && addr & !0xFFF == f }).then_some(bare)
}

#[cfg(selftest)]
fn isolation_check(a: pci::Address, id: u16) -> Result<String, String> {
    amdvi::FREED_WHILE_MAPPED.store(false, core::sync::atomic::Ordering::SeqCst);
    let (claim, e, buf, b) = claim_edu(a)?;
    let dte = amdvi::dte(0, id).unwrap_or(0);
    if dte >> 9 & 7 != 4 || dte >> 61 & 3 != 3 {
        return Err(alloc::format!("edu's entry is not a paging-mode-4 domain: {:#x}", dte));
    }
    let f = crate::memory::alloc_frames_below(1, 1, 1 << 28).ok_or("no frame below 256 MiB")?;
    let r = (|| -> Result<String, String> {
        fill(b, 0x11);
        if !e.dma(b, false) {
            return Err(String::from("edu: its buffer -> edu did not finish"));
        }
        fill(b, 0x22);
        if !e.dma(b, true) || !all_bytes(b, 0x11) {
            return Err(String::from("isolated edu could not reach its own buffer"));
        }
        let faults0 = amdvi::faults().count;
        fill(f, 0x33);
        if !e.dma(f, true) {
            return Err(String::from("edu: write outside did not finish"));
        }
        amdvi::poll_events();
        if !all_bytes(f, 0x33) {
            return Err(String::from("isolated edu wrote into a frame outside its buffers"));
        }
        // The judge of the records below, on made-up ones (an older QEMU logs none).
        let id64 = id as u64;
        let judged = [
            (judge_fault(id, f, false, id64, f + 8, true), Some(false)),
            (judge_fault(id, f, true, id64, 0, false), Some(true)),
            (judge_fault(id, f, false, id64, 0, false), None),
            (judge_fault(id, f, true, id64 + 1, 0, false), None),
            (judge_fault(id, f, true, id64, f + 4096, true), None),
            (judge_fault(id, f, true, id64, f, false), None),
        ];
        if let Some(i) = judged.iter().position(|(got, want)| got != want) {
            return Err(alloc::format!("the judge of IO_PAGE_FAULT records: case {} gave {:?}", i, judged[i].0));
        }
        let fi = amdvi::faults();
        let note = if fi.count > faults0 {
            let bare_ok = crate::selftest::fw_cfg_file(b"opt/deso/iommubare", 8).is_some();
            let wrong = || alloc::format!("wrong IO_PAGE_FAULT: device {:#x} address {:#x} write {}", fi.last_dev, fi.last_addr, fi.last_write);
            let bare = judge_fault(id, f, bare_ok, fi.last_dev, fi.last_addr, fi.last_write).ok_or_else(wrong)?;
            String::from(if bare { " (IO_PAGE_FAULT logged, without its address)" } else { " (IO_PAGE_FAULT logged)" })
        } else {
            String::from(" (no IO_PAGE_FAULT logged by this IOMMU)")
        };
        fill(f, 0x77);
        if !e.dma(f, false) {
            return Err(String::from("edu: read outside did not finish"));
        }
        fill(b, 0x22);
        if !e.dma(b, true) || all_bytes(b, 0x77) {
            return Err(String::from("isolated edu read a frame outside its buffers"));
        }
        Ok(note)
    })();
    crate::memory::free_frame(f);
    // Only the claim holds the buffer now: it must stay allocated until the unit confirmed.
    drop(buf);
    // The claim ends without the BKL with interrupts on – the path of the KVM deadlock
    // (DevClaim::drop -> detach), while dma_alloc above ran with it.
    let unlocked = crate::sched::bkl::unlocked(|| {
        let on = !crate::sched::bkl::held() && crate::arch::x86_64::interrupts::are_enabled();
        drop(claim);
        on
    });
    if amdvi::FREED_WHILE_MAPPED.load(core::sync::atomic::Ordering::SeqCst) {
        return Err(String::from("a DMA buffer was freed while its domain still mapped it (before the stop was confirmed)"));
    }
    if !unlocked {
        return Err(String::from("the claim's end ran with the BKL or interrupts off (the test needs it without)"));
    }
    r
}

#[cfg(selftest)]
fn stop_check(a: pci::Address, id: u16) -> Result<(), String> {
    let (claim, e, buf, b) = claim_edu(a)?;
    fill(b, 0x11);
    if !e.dma(b, false) {
        return Err(String::from("edu: buffer -> edu did not finish"));
    }
    fill(b, 0x22);
    // edu starts the transfer about 100 ms later; the claim ends at once.
    e.wr(0x80, Edu::BUF);
    e.wr(0x88, b);
    e.wr(0x90, 4096);
    e.wr(0x98, 1 | 2);
    let did = claim.domain_id().unwrap_or(0);
    let mark = amdvi::command_mark();
    drop(claim);
    // What the unit was told: the entry's and the domain's invalidations, then COMPLETION_WAIT
    // (AMD 48882 §2.4.2, §2.4.11.2) – a unit that caches translations needs both.
    let cmds = amdvi::commands_since(mark);
    let op = |q: u64| q >> 60 & 0xF;
    let devtab = cmds.iter().position(|&q| op(q) == 2 && q & 0xFFFF == id as u64);
    let pages = cmds.iter().position(|&q| op(q) == 3 && (q >> 32) & 0xFFFF == did as u64);
    let wait = cmds.iter().rposition(|&q| op(q) == 1);
    match (devtab, pages, wait) {
        (Some(d), Some(p), Some(w)) if w > d && w > p => {}
        _ => return Err(alloc::format!("stop of domain {}: INVALIDATE_DEVTAB_ENTRY {:?}, INVALIDATE_IOMMU_PAGES {:?}, COMPLETION_WAIT {:?} after them (commands {:x?})", did, devtab, pages, wait, cmds)),
    }
    crate::time::sleep_ms(300);
    if !all_bytes(b, 0x22) {
        return Err(String::from("edu's write landed in its buffer after the claim ended"));
    }
    drop(buf);
    let dte = amdvi::dte(0, id).unwrap_or(0);
    if dte >> 9 & 7 != 1 || dte >> 61 & 3 != 0 {
        return Err(alloc::format!("edu's entry is not blocked after the claim: {:#x}", dte));
    }
    let i = pci::index_of(a).unwrap_or(usize::MAX);
    if pci::owner(i) != pci::OWNER_FREE {
        return Err(String::from("edu not free after the claim ended"));
    }
    let again = crate::userspace::device::DevClaim::claim(a).map_err(|e| alloc::format!("edu not claimable again: {:?}", e))?;
    drop(again);
    Ok(())
}

#[cfg(selftest)]
fn two_domains_check(a: pci::Address, b_addr: pci::Address) -> Result<(), String> {
    let (ca, ea, _ba, pa) = claim_edu(a)?;
    let (cb, eb, _bb, pb) = claim_edu(b_addr)?;
    let r = (|| -> Result<(), String> {
        fill(pa, 0x66);
        if !ea.dma(pa, false) {
            return Err(String::from("edu A: buffer -> edu did not finish"));
        }
        fill(pb, 0x55);
        if !ea.dma(pb, true) || !all_bytes(pb, 0x55) {
            return Err(String::from("edu A wrote into edu B's buffer"));
        }
        if !eb.dma(pb, false) {
            return Err(String::from("edu B: buffer -> edu did not finish"));
        }
        fill(pb, 0);
        if !eb.dma(pb, true) || !all_bytes(pb, 0x55) {
            return Err(String::from("edu B could not reach its own buffer"));
        }
        Ok(())
    })();
    drop(ca);
    drop(cb);
    r
}

#[cfg(selftest)]
fn alias_check(a: pci::Address, b: pci::Address, id: u16) -> Result<(), String> {
    use crate::userspace::device::DevClaim;
    LOOKUP_OVERRIDE.lock().push((a, ivrs::Lookup::Ambiguous));
    let r = DevClaim::claim(a);
    LOOKUP_OVERRIDE.lock().clear();
    match r {
        Err(pci::ClaimError::Forbidden) => {}
        Err(e) => return Err(alloc::format!("an ambiguous mapping must be refused as forbidden, got {:?}", e)),
        Ok(_) => return Err(String::from("a device with an ambiguous mapping was handed out")),
    }
    if pci::owner(pci::index_of(a).unwrap_or(usize::MAX)) != pci::OWNER_FREE {
        return Err(String::from("the refused device was left claimed"));
    }
    LOOKUP_OVERRIDE.lock().push((b, ivrs::Lookup::Unit { unit: 0, seen: id }));
    let r = (|| -> Result<(), String> {
        let first = DevClaim::claim(a).map_err(|e| alloc::format!("first of the group: {:?}", e))?;
        let second = DevClaim::claim(b);
        let busy = matches!(second, Err(pci::ClaimError::Busy));
        let got = match &second {
            Ok(_) => String::from("handed out"),
            Err(e) => alloc::format!("{:?}", e),
        };
        drop(second);
        drop(first);
        if !busy {
            return Err(alloc::format!("the second device of a group while the first is claimed: {} (expected Busy)", got));
        }
        let again = DevClaim::claim(b).map_err(|e| alloc::format!("the group is free again, but {} was refused: {:?}", b, e))?;
        drop(again);
        Ok(())
    })();
    LOOKUP_OVERRIDE.lock().clear();
    r
}

/// IOMMU TEST 9: the second task's dma_alloc calls on the test's claim (a pointer – the test
/// waits for the task to end before the claim goes): (ok, ERROR_OUT_OF_MEMORY, other).
#[cfg(selftest)]
static P9_CLAIM: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
#[cfg(selftest)]
static P9_RUN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
#[cfg(selftest)]
static P9_DONE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
#[cfg(selftest)]
static P9_COUNT: [core::sync::atomic::AtomicU64; 3] = [const { core::sync::atomic::AtomicU64::new(0) }; 3];
/// At most this many buffers (64 × 4 KiB – far below the 16 MiB limit: the claim's next
/// buffer must still fit).
#[cfg(selftest)]
const P9_MAX: u64 = 64;

#[cfg(selftest)]
fn p9_task(_: usize) {
    use core::sync::atomic::Ordering::SeqCst;
    crate::sched::bkl::unlocked(|| {
        // SAFETY: the test keeps the claim alive until P9_DONE (it waits for it).
        let claim = unsafe { &*(P9_CLAIM.load(SeqCst) as *const crate::userspace::device::DevClaim) };
        while P9_RUN.load(SeqCst) && P9_COUNT[0].load(SeqCst) < P9_MAX {
            match claim.dma_alloc(4096, 28) {
                Ok(_) => P9_COUNT[0].fetch_add(1, SeqCst),
                Err(crate::userspace::syscalls::ERROR_OUT_OF_MEMORY) => P9_COUNT[1].fetch_add(1, SeqCst),
                Err(_) => P9_COUNT[2].fetch_add(1, SeqCst),
            };
            core::hint::spin_loop();
        }
    });
    P9_DONE.store(true, SeqCst);
}

#[cfg(selftest)]
fn partial_map_check(a: pci::Address) -> Result<String, String> {
    use core::sync::atomic::Ordering::SeqCst;
    let before = amdvi::domain_stats();
    amdvi::FREED_WHILE_MAPPED.store(false, SeqCst);
    let claim = crate::userspace::device::DevClaim::claim(a).map_err(|e| alloc::format!("cannot claim {}: {:?}", a, e))?;
    let r = (|| -> Result<String, String> {
        if !claim.isolated() {
            return Err(alloc::format!("{} claimed without a domain", a));
        }
        // A second task takes 4 KiB buffers of the same claim meanwhile (dma_alloc's buffer is
        // made outside the claim's lock – two calls at once); the failing mapping only in ours.
        P9_CLAIM.store(&claim as *const _ as usize, SeqCst);
        P9_RUN.store(true, SeqCst);
        for c in &P9_COUNT {
            c.store(0, SeqCst);
        }
        let two = crate::sched::spawn("t-dma-par", p9_task, 0).is_ok();
        if !two {
            P9_RUN.store(false, SeqCst);
            return Err(String::from("spawn of the second dma_alloc task"));
        }
        // Let it start (it counts every call).
        let t0 = crate::time::ticks();
        while P9_COUNT[0].load(SeqCst) + P9_COUNT[1].load(SeqCst) + P9_COUNT[2].load(SeqCst) == 0 && crate::time::ticks() < t0 + 2_000 {
            crate::sched::yield_now();
        }
        let bad = crate::sched::bkl::unlocked(|| {
            amdvi::MAP_FAIL_TASK.store(crate::sched::current_id(), SeqCst);
            amdvi::MAP_FAIL_AT.store(3, SeqCst);
            let bad = claim.dma_alloc(4 * 4096, 28);
            amdvi::MAP_FAIL_AT.store(0, SeqCst);
            amdvi::MAP_FAIL_TASK.store(0, SeqCst);
            bad
        });
        let t1 = crate::time::ticks();
        while crate::time::ticks() < t1 + 200 && P9_COUNT[0].load(SeqCst) < P9_MAX {
            crate::sched::yield_now();
        }
        P9_RUN.store(false, SeqCst);
        let t2 = crate::time::ticks();
        while !P9_DONE.load(SeqCst) && crate::time::ticks() < t2 + 5_000 {
            crate::sched::yield_now();
        }
        if !P9_DONE.swap(false, SeqCst) {
            return Err(String::from("the second dma_alloc task did not end"));
        }
        if bad.as_ref().err() != Some(&crate::userspace::syscalls::ERROR_OUT_OF_MEMORY) {
            return Err(alloc::format!("a buffer whose mapping failed must be ERROR_OUT_OF_MEMORY, got {:?}", bad.as_ref().map(|b| b.dma_phys())));
        }
        let (ok, oom, other) = (P9_COUNT[0].load(SeqCst), P9_COUNT[1].load(SeqCst), P9_COUNT[2].load(SeqCst));
        if other != 0 {
            return Err(alloc::format!("the second task's dma_alloc: {} ok, {} ERROR_OUT_OF_MEMORY, {} other errors (none expected)", ok, oom, other));
        }
        let (n, sum, counter) = claim.dma_counts();
        let want = 4 * 4096 + ok * 4096;
        if counter != sum || sum != want || n as u64 != 1 + ok || counter > crate::userspace::device::DMA_DEV_MAX {
            return Err(alloc::format!("the claim's buffers: {} on the list, {} B summed, the limit counter {} B; expected {} buffers, {} B (limit {} B)", n, sum, counter, 1 + ok, want, crate::userspace::device::DMA_DEV_MAX));
        }
        let mid = amdvi::domain_stats();
        if mid.0 != before.0 + 1 || mid.2 != before.2 + 2 + ok {
            return Err(alloc::format!("after the failed mapping: domains / tables / pages {:?}, were {:?} (expected one domain, the 2 pages mapped before the failure and {} of the second task)", mid, before, ok));
        }
        // The claim keeps working: a new buffer, edu's DMA through it.
        let e = edu_regs(&claim)?;
        let buf = claim.dma_alloc(4096, 28).map_err(|e| alloc::format!("dma_alloc after the failed mapping: {}", e))?;
        let b = buf.dma_phys().unwrap_or(0);
        fill(b, 0x3C);
        let there = e.dma(b, false);
        fill(b, 0);
        if !(there && e.dma(b, true) && all_bytes(b, 0x3C)) {
            return Err(String::from("edu's DMA through a new buffer did not work after the failed mapping"));
        }
        drop(buf);
        let cpus = if crate::arch::x86_64::smp::online_count() > 1 { "" } else { ", 1 CPU" };
        Ok(alloc::format!(
            "ERROR_OUT_OF_MEMORY, 2 of 4 pages counted, meanwhile {} buffers of a second task ({} at the limit{}) - list, limit and pages agree; the claim's next buffer works",
            ok, oom, cpus
        ))
    })();
    drop(claim);
    let r = r?;
    if amdvi::domain_stats() != before {
        return Err(alloc::format!("after the claim: domains / tables / pages {:?}, were {:?}", amdvi::domain_stats(), before));
    }
    if amdvi::FREED_WHILE_MAPPED.load(SeqCst) {
        return Err(String::from("the half-mapped buffer was freed while its domain still mapped it"));
    }
    Ok(alloc::format!("{}, everything freed at the stop", r))
}

#[cfg(selftest)]
fn attach_fail_check(a: pci::Address) -> Result<(), String> {
    use core::sync::atomic::Ordering::SeqCst;
    let i = pci::index_of(a).ok_or("no index")?;
    let q = quarantined_frames();
    NO_COMPLETION.store(true, SeqCst);
    let r = crate::userspace::device::DevClaim::claim(a);
    NO_COMPLETION.store(false, SeqCst);
    match r {
        Err(pci::ClaimError::Forbidden) => {}
        Err(e) => return Err(alloc::format!("an unconfirmed domain switch must refuse the claim as forbidden, got {:?}", e)),
        Ok(_) => return Err(String::from("a device whose domain switch was not confirmed was handed out")),
    }
    if pci::owner(i) != pci::OWNER_FAILED {
        return Err(alloc::format!("{} not failed after the unconfirmed switch (owner {})", a, pci::owner(i)));
    }
    if quarantined_frames() != q + 1 {
        return Err(alloc::format!("{} frames kept for the unconfirmed domain (expected its root table)", quarantined_frames() - q));
    }
    let id = match device(a).map(|v| v.lookup) {
        Some(ivrs::Lookup::Unit { seen, .. }) => seen,
        _ => return Err(String::from("no requester ID")),
    };
    let dte = amdvi::dte(0, id).unwrap_or(0);
    if dte & 1 == 0 || dte >> 9 & 7 != 1 || dte >> 61 & 3 != 0 {
        return Err(alloc::format!("{}'s entry is not blocked after the unconfirmed switch: {:#x}", a, dte));
    }
    if !matches!(crate::userspace::device::DevClaim::claim(a), Err(pci::ClaimError::Forbidden)) {
        return Err(alloc::format!("{} handed out again after it failed", a));
    }
    if !dma_report().contains(&alloc::format!("{}", a)) || !dma_report().contains("failed - the IOMMU did not confirm") {
        return Err(alloc::format!("'dma' does not show {} failed: {:?}", a, dma_report()));
    }
    Ok(())
}

/// IOMMU TEST left 00:08.0 and 00:09.0 failed (checked again by USB DISK TEST 3/3).
#[cfg(selftest)]
static FAILED_BY_TEST: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// USB DISK TEST 3/3 after init ended twice: the devices IOMMU TEST failed (00:08.0, 00:09.0)
/// are still failed and refused – no reset of user space gives them back.
#[cfg(selftest)]
pub fn failed_still_refused() -> Result<String, String> {
    if state() != State::Active || !FAILED_BY_TEST.load(core::sync::atomic::Ordering::SeqCst) {
        return Ok(String::from("no devices failed by IOMMU TEST here"));
    }
    for dev in [8u8, 9] {
        let a = pci::Address { bus: 0, device: dev, function: 0 };
        let Some(i) = pci::index_of(a) else { continue };
        if pci::owner(i) != pci::OWNER_FAILED {
            return Err(alloc::format!("{} no longer failed after init ended (owner {})", a, pci::owner(i)));
        }
        if !matches!(crate::userspace::device::DevClaim::claim(a), Err(pci::ClaimError::Forbidden)) {
            return Err(alloc::format!("{} handed out after init ended", a));
        }
    }
    Ok(String::from("00:08.0 and 00:09.0 still failed and refused"))
}

#[cfg(selftest)]
fn quarantine_check(a: pci::Address) -> Result<(), String> {
    let q0 = quarantined_frames();
    let (claim, _e, buf, _b) = claim_edu(a)?;
    NO_COMPLETION.store(true, core::sync::atomic::Ordering::SeqCst);
    drop(claim);
    NO_COMPLETION.store(false, core::sync::atomic::Ordering::SeqCst);
    drop(buf);
    let q = quarantined_frames() - q0;
    if q < 2 {
        return Err(alloc::format!("{} frames quarantined (expected the buffer and the page tables)", q));
    }
    let i = pci::index_of(a).unwrap_or(usize::MAX);
    if pci::owner(i) != pci::OWNER_FAILED {
        return Err(String::from("the device is not marked failed"));
    }
    match crate::userspace::device::DevClaim::claim(a) {
        Err(pci::ClaimError::Forbidden) => {}
        Err(e) => return Err(alloc::format!("a failed device must be refused as forbidden, got {:?}", e)),
        Ok(_) => return Err(String::from("a failed device was handed out again")),
    }
    if !dma_report().contains("failed - the IOMMU did not confirm") {
        return Err(alloc::format!("'dma' does not show the failed device: {:?}", dma_report()));
    }
    Ok(())
}

#[cfg(selftest)]
macro_rules! mcheck {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            serial_println!("[IOMMU MODES TEST] FAIL: {}", format_args!($($msg)*));
            return;
        }
    };
}

/// IOMMU MODES TEST (tests/iommu-modes.sh): one start per case, a build with the mode the case
/// needs.  "off" – DESO_IOMMU=off with an IOMMU present: never touched, DMA unprotected and
/// working; "require-absent" – require without an IOMMU; "require-failed" – require with an
/// IOMMU whose enabling was made to fail at startup (test hook): both deny every DMA buffer and
/// never fall back to unprotected DMA, while the rest of the system keeps working.
#[cfg(selftest)]
pub fn modes_test(case: &str) {
    use crate::userspace::device::DevClaim;
    serial_println!("[IOMMU MODES TEST] Starting case {}...", case);
    crate::selftest::begin();

    // 1. Mode, state and what `iommu` says.
    let st = state();
    let (mode, state_ok, says) = match case {
        "off" => (Mode::Off, st == State::Off, "IOMMU: disabled by build"),
        "require-absent" => (Mode::Require, st == State::Absent, "IOMMU: absent"),
        "require-failed" => (Mode::Require, matches!(st, State::Failed(_)), "IOMMU: failed:"),
        _ => {
            serial_println!("[IOMMU MODES TEST] FAIL: unknown case {:?} (off, require-absent, require-failed)", case);
            return;
        }
    };
    mcheck!(MODE == mode, "case {} needs a DESO_IOMMU={} build, this one is {}", case, mode.name(), MODE.name());
    mcheck!(state_ok, "state {:?} (case {}: see tests/iommu-modes.sh for what QEMU must have)", st, case);
    mcheck!(!amdvi::enabled(), "a unit is on in state {:?}", st);
    let text = crate::shell::sysinfo("iommu").unwrap_or_default();
    mcheck!(text.contains(&alloc::format!("mode: {}", mode.name())) && text.contains(says) && text.contains(NOT_ISOLATED), "sysinfo iommu: {:?}", text);
    serial_println!("[IOMMU MODES TEST] 1/3 mode {}, state {:?}, no unit on, 'iommu' says so PASS", mode.name(), st);

    // 2. edu claimed (no domain): off – its DMA works the old way; require – denied.
    let edu = pci::Address { bus: 0, device: 6, function: 0 };
    let i = pci::index_of(edu).unwrap_or(usize::MAX);
    mcheck!(i < pci::devices().len(), "no edu at 00:06.0 (QEMU needs -device edu,addr=06)");
    // The firmware may have left bus mastering on: off, so the checks below see what the claim does.
    pci::devices()[i].set_bus_master(false);
    let claim = DevClaim::claim(edu);
    mcheck!(claim.is_ok(), "edu at 00:06.0 not claimable: {:?}", claim.as_ref().err());
    let claim = claim.unwrap();
    mcheck!(!claim.isolated(), "edu got a domain without a working IOMMU");
    let buf = claim.dma_alloc(4096, 28);
    let report = dma_report();
    if mode == Mode::Off {
        mcheck!(buf.is_ok(), "mode off: dma_alloc refused ({:?})", buf.as_ref().err());
        let b = buf.as_ref().unwrap().dma_phys().unwrap_or(0);
        let e = edu_regs(&claim);
        mcheck!(e.is_ok(), "{}", e.as_ref().err().cloned().unwrap_or_default());
        let e = e.unwrap();
        fill(b, 0x5A);
        let there = e.dma(b, false);
        fill(b, 0);
        mcheck!(there && e.dma(b, true) && all_bytes(b, 0x5A), "mode off: edu's DMA through its buffer did not work");
        mcheck!(report.contains("NOT isolated - IOMMU disabled by build") && report.contains("00:06.0") && report.contains("DMA unprotected"), "'dma': {:?}", report);
    } else {
        mcheck!(buf.as_ref().err() == Some(&crate::userspace::syscalls::ERROR_ACCESS_DENIED), "mode require without a working IOMMU: dma_alloc must be ERROR_ACCESS_DENIED, got {:?}", buf.as_ref().map(|b| b.dma_phys()));
        mcheck!(claim.dev().command() & pci::CMD_BUS_MASTER == 0, "bus mastering switched on for a denied device");
        mcheck!(report.contains("denied - no working IOMMU") && report.contains("00:06.0") && report.contains("DMA denied"), "'dma': {:?}", report);
    }
    drop(buf);
    drop(claim);
    mcheck!(pci::owner(i) == pci::OWNER_FREE && pci::devices()[i].command() & pci::CMD_BUS_MASTER == 0, "edu not free / bus mastering on after the claim");
    serial_println!(
        "[IOMMU MODES TEST] 2/3 edu without a domain: {} PASS",
        if mode == Mode::Off { "DMA works unprotected, 'dma' says DMA unprotected" } else { "dma_alloc ERROR_ACCESS_DENIED, no bus mastering, 'dma' says DMA denied" }
    );

    // 3. User space through the syscalls: /bin/dmatest – passes in mode off; in mode require
    // it ends with its clean error at its first buffer, and the device comes back.
    let r = run_bin("/bin/dmatest", 30_000);
    mcheck!(r.is_some(), "dmatest did not finish");
    let (kind, out) = r.unwrap();
    if mode == Mode::Off {
        mcheck!(kind == crate::userspace::ExitKind::Exit(0) && out.contains("checks OK"), "dmatest: {:?} {:?}", kind, out.trim());
    } else {
        mcheck!(kind == crate::userspace::ExitKind::Exit(1) && out.contains("dma_alloc: access denied"), "dmatest: {:?} {:?}", kind, out.trim());
    }
    mcheck!(pci::owner(i) == pci::OWNER_FREE, "edu still claimed after dmatest");
    serial_println!("[IOMMU MODES TEST] 3/3 /bin/dmatest: {} PASS", if mode == Mode::Off { "passes" } else { "refused at its first buffer (access denied), edu free again" });

    crate::selftest::pass();
}

/// Runs a program with the HW_ROOT handle; (how it ended, its output).
#[cfg(selftest)]
fn run_bin(path: &str, ms: u64) -> Option<(crate::userspace::ExitKind, String)> {
    let opts = crate::userspace::SpawnOptions { stdin: Some(Vec::new()), capture: true, hw_root: true, ..crate::userspace::SpawnOptions::default() };
    let id = crate::userspace::exec(path, &[path.rsplit('/').next().unwrap_or(path)], "/", &opts).ok()?;
    let end = crate::time::ticks() + ms;
    while crate::sched::task_info(id).is_some() {
        if crate::time::ticks() > end {
            let _ = crate::sched::request_exit(id);
            return None;
        }
        crate::time::sleep_ms(5);
    }
    let kind = crate::userspace::exit_info(id)?.kind;
    Some((kind, String::from_utf8_lossy(&crate::userspace::captured_output(id).unwrap_or_default()).into_owned()))
}

/// tests/iommu-mutants.sh: only IOMMU TEST.
#[cfg(selftest)]
pub fn phase(case: &str) {
    if case == "only" {
        self_test();
    } else {
        modes_test(case);
    }
}
