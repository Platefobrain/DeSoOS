// IVRS – the ACPI table that describes AMD-Vi IOMMUs (AMD I/O Virtualization Technology
// specification, document 48882, chapter "IVRS").  Parsing only: no hardware access, no
// allocation beyond the result, never a panic on bad input – the same file is compiled for
// the host by tests/iommu/ivrs-host.rs and fed broken tables.
//
// Layout:
//   0   SDT header (36 bytes; signature "IVRS", length, checksum)
//   36  IVinfo (u32), 40..48 reserved
//   48  blocks, one after another: type (u8), flags (u8), length (u16), …
//
// Block types:
//   0x10 / 0x11 / 0x40  IVHD – one IOMMU (unit) and the devices it translates.
//                       Firmware may describe the same unit several times, once per
//                       type; we use the highest type we know for each unit (like Linux).
//   0x20 / 0x21 / 0x22  IVMD – memory ranges that must stay mapped; only checked for size.
//
// IVHD device entries – the length follows from the type:
//   0–63 four bytes, 64–127 eight bytes, 128–191 sixteen bytes; 192–255 variable – only
//   0xF0 (ACPI HID device) is known, any other variable type makes the table unreadable.
//   1 all, 2 select, 3 range start, 4 range end, 0x42 alias select, 0x43 alias range start,
//   0x46 extended select, 0x47 extended range start, 0x48 special (I/O APIC, HPET).
//
// The result answers one question for the kernel: "which unit translates this PCI device,
// and under which requester ID does the unit see it?".  Devices the unit sees under the
// same ID cannot be told apart by the IOMMU – they form one group.  When the table does
// not give one clear answer for a device the answer is `Ambiguous`; the kernel then refuses
// to hand that device to a service.

use alloc::vec::Vec;

/// Why a table cannot be used at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    TooShort,
    BadSignature,
    /// The length field is larger than the data (a truncated table) or smaller than the header.
    BadLength,
    BadChecksum,
    /// A block runs past the end of the table, or its length is below its header.
    BadBlock { offset: usize },
    /// A device entry runs past the end of its block.
    BadEntry { offset: usize },
    /// A device entry type whose length cannot be known.
    UnknownEntry { offset: usize, kind: u8 },
    /// A range start without an end, an end without a start, a start inside a range,
    /// or a range that ends before it starts.
    BadRange { offset: usize },
    /// An IVHD block with base address 0.
    NoBase { offset: usize },
    /// No IVHD block at all.
    NoUnits,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match *self {
            Error::TooShort => write!(f, "IVRS too short"),
            Error::BadSignature => write!(f, "not an IVRS table"),
            Error::BadLength => write!(f, "IVRS length does not match its data"),
            Error::BadChecksum => write!(f, "IVRS checksum wrong"),
            Error::BadBlock { offset } => write!(f, "IVRS block at {:#x} has a bad length", offset),
            Error::BadEntry { offset } => write!(f, "IVRS device entry at {:#x} runs past its block", offset),
            Error::UnknownEntry { offset, kind } => write!(f, "IVRS device entry type {:#x} at {:#x} has no known length", kind, offset),
            Error::BadRange { offset } => write!(f, "IVRS device range at {:#x} is not closed properly", offset),
            Error::NoBase { offset } => write!(f, "IVRS unit at {:#x} has no register address", offset),
            Error::NoUnits => write!(f, "IVRS describes no IOMMU unit"),
        }
    }
}

/// One IOMMU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unit {
    /// Physical address of the registers.
    pub base: u64,
    pub segment: u16,
    /// Requester ID of the IOMMU's own PCI function.
    pub devid: u16,
    pub cap_offset: u16,
    /// IVHD type the unit was taken from (0x10, 0x11 or 0x40).
    pub ivhd_type: u8,
    pub flags: u8,
    pub info: u16,
    /// Copy of the Extended Feature Register the firmware put in IVHD 0x11 / 0x40.
    pub efr_image: Option<u64>,
}

/// A device that is not on PCI (IVHD entry 0x48): I/O APIC (variety 1) or HPET (2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Special {
    pub unit: usize,
    pub handle: u8,
    pub devid: u16,
    pub variety: u8,
}

/// Where a requester ID belongs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// Translated by `unit`; the unit sees the device's requests as coming from `seen`.
    Unit { unit: usize, seen: u16 },
    /// The table gives more than one answer.
    Ambiguous,
    /// No unit claims the device.
    Uncovered,
}

#[derive(Clone, Copy, Debug)]
struct Rule {
    unit: usize,
    segment: u16,
    first: u16,
    last: u16,
    /// Requests of the whole range appear under this ID (alias entries); None = own ID.
    alias: Option<u16>,
    /// A select / range / alias entry; false = the "all devices" entry.
    explicit: bool,
}

#[derive(Clone, Debug)]
pub struct Ivrs {
    pub ivinfo: u32,
    pub units: Vec<Unit>,
    pub special: Vec<Special>,
    /// ACPI HID devices (entry 0xF0) – counted only; they are not PCI devices.
    pub acpi_devices: usize,
    rules: Vec<Rule>,
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn u64_at(b: &[u8], o: usize) -> u64 {
    u32_at(b, o) as u64 | (u32_at(b, o + 4) as u64) << 32
}

const HEADER: usize = 48;

fn is_ivhd(kind: u8) -> bool {
    matches!(kind, 0x10 | 0x11 | 0x40)
}

/// Where the device entries of an IVHD block start.
fn ivhd_header(kind: u8) -> usize {
    if kind == 0x10 { 24 } else { 40 }
}

/// Parses a whole IVRS table (header included) and checks its checksum.
pub fn parse(t: &[u8]) -> Result<Ivrs, Error> {
    if t.len() < HEADER {
        return Err(Error::TooShort);
    }
    if &t[0..4] != b"IVRS" {
        return Err(Error::BadSignature);
    }
    let length = u32_at(t, 4) as usize;
    if length < HEADER || length > t.len() {
        return Err(Error::BadLength);
    }
    let t = &t[..length];
    if t.iter().fold(0u8, |a, &x| a.wrapping_add(x)) != 0 {
        return Err(Error::BadChecksum);
    }

    // Pass 1: the blocks and, per unit, the highest IVHD type we know.
    let mut blocks: Vec<(usize, u8, usize)> = Vec::new(); // (offset, type, length)
    let mut o = HEADER;
    while o < t.len() {
        if o + 4 > t.len() {
            return Err(Error::BadBlock { offset: o });
        }
        let kind = t[o];
        let len = u16_at(t, o + 2) as usize;
        let min = if is_ivhd(kind) {
            ivhd_header(kind)
        } else if matches!(kind, 0x20..=0x22) {
            32
        } else {
            4
        };
        if len < min || o + len > t.len() {
            return Err(Error::BadBlock { offset: o });
        }
        blocks.push((o, kind, len));
        o += len;
    }

    let mut out = Ivrs { ivinfo: u32_at(t, 36), units: Vec::new(), special: Vec::new(), acpi_devices: 0, rules: Vec::new() };
    // Unit identity: segment + register address.  Keep the block with the highest type.
    let mut chosen: Vec<(u16, u64, usize, u8)> = Vec::new(); // (segment, base, block offset, type)
    for &(off, kind, _) in &blocks {
        if !is_ivhd(kind) {
            continue;
        }
        let b = &t[off..];
        let base = u64_at(b, 8);
        let segment = u16_at(b, 16);
        if base == 0 {
            return Err(Error::NoBase { offset: off });
        }
        match chosen.iter_mut().find(|c| c.0 == segment && c.1 == base) {
            Some(c) => {
                if kind > c.3 {
                    c.2 = off;
                    c.3 = kind;
                }
            }
            None => chosen.push((segment, base, off, kind)),
        }
    }
    if chosen.is_empty() {
        return Err(Error::NoUnits);
    }
    chosen.sort_by_key(|c| c.2);

    // Pass 2: the device entries of each chosen block.
    for &(segment, base, off, kind) in &chosen {
        let len = u16_at(t, off + 2) as usize;
        let b = &t[off..off + len];
        let unit = out.units.len();
        out.units.push(Unit {
            base,
            segment,
            devid: u16_at(b, 4),
            cap_offset: u16_at(b, 6),
            ivhd_type: kind,
            flags: b[1],
            info: u16_at(b, 18),
            efr_image: if kind == 0x10 { None } else { Some(u64_at(b, 24)) },
        });
        parse_entries(b, off, ivhd_header(kind), unit, segment, &mut out)?;
    }
    Ok(out)
}

fn parse_entries(b: &[u8], block_off: usize, start: usize, unit: usize, segment: u16, out: &mut Ivrs) -> Result<(), Error> {
    // An open range: (first ID, alias, entry offset).
    let mut open: Option<(u16, Option<u16>, usize)> = None;
    let mut o = start;
    while o < b.len() {
        let at = block_off + o;
        let kind = b[o];
        let size = match kind {
            0..=63 => 4,
            64..=127 => 8,
            128..=191 => 16,
            0xF0 => {
                // type, DeviceID (2), DTE setting, HID (8), CID (8), UID format, UID length, UID…
                if o + 22 > b.len() {
                    return Err(Error::BadEntry { offset: at });
                }
                22 + b[o + 21] as usize
            }
            _ => return Err(Error::UnknownEntry { offset: at, kind }),
        };
        if o + size > b.len() {
            return Err(Error::BadEntry { offset: at });
        }
        let e = &b[o..o + size];
        let id = if size >= 4 { u16_at(e, 1) } else { 0 };
        match kind {
            1 => {
                if open.is_some() {
                    return Err(Error::BadRange { offset: at });
                }
                out.rules.push(Rule { unit, segment, first: 0, last: 0xFFFF, alias: None, explicit: false });
            }
            2 | 0x46 => {
                if open.is_some() {
                    return Err(Error::BadRange { offset: at });
                }
                out.rules.push(Rule { unit, segment, first: id, last: id, alias: None, explicit: true });
            }
            0x42 => {
                if open.is_some() {
                    return Err(Error::BadRange { offset: at });
                }
                out.rules.push(Rule { unit, segment, first: id, last: id, alias: Some(u16_at(e, 5)), explicit: true });
            }
            3 | 0x47 | 0x43 => {
                if open.is_some() {
                    return Err(Error::BadRange { offset: at });
                }
                let alias = if kind == 0x43 { Some(u16_at(e, 5)) } else { None };
                open = Some((id, alias, at));
            }
            4 => {
                let Some((first, alias, _)) = open.take() else {
                    return Err(Error::BadRange { offset: at });
                };
                if id < first {
                    return Err(Error::BadRange { offset: at });
                }
                out.rules.push(Rule { unit, segment, first, last: id, alias, explicit: true });
            }
            0x48 => out.special.push(Special { unit, handle: e[4], devid: u16_at(e, 5), variety: e[7] }),
            0xF0 => out.acpi_devices += 1,
            _ => {} // padding and reserved types of a known size
        }
        o += size;
    }
    if let Some((_, _, at)) = open {
        return Err(Error::BadRange { offset: at });
    }
    Ok(())
}

/// Requester ID of a PCI function.
pub fn devid(bus: u8, device: u8, function: u8) -> u16 {
    (bus as u16) << 8 | ((device as u16) & 0x1F) << 3 | (function as u16) & 7
}

impl Ivrs {
    /// Which unit translates requester ID `id` on `segment`, and as which ID it sees it.
    pub fn lookup(&self, segment: u16, id: u16) -> Lookup {
        let mut found: Option<(usize, u16)> = None;
        let mut explicit_seen = false;
        // Explicit entries first; the "all devices" entry only when none matches.
        for pass_explicit in [true, false] {
            if !pass_explicit && explicit_seen {
                break;
            }
            for r in self.rules.iter().filter(|r| r.explicit == pass_explicit) {
                if r.segment != segment || id < r.first || id > r.last {
                    continue;
                }
                let answer = (r.unit, r.alias.unwrap_or(id));
                match found {
                    None => found = Some(answer),
                    Some(a) if a == answer => {}
                    Some(_) => return Lookup::Ambiguous,
                }
                if pass_explicit {
                    explicit_seen = true;
                }
            }
        }
        match found {
            Some((unit, seen)) => Lookup::Unit { unit, seen },
            None => Lookup::Uncovered,
        }
    }

    /// The members of `id`'s group among `ids` (requester IDs of the PCI functions present):
    /// the functions the same unit sees under the same ID.  Empty when `id` itself has no
    /// clear answer.
    pub fn group(&self, segment: u16, id: u16, ids: &[u16]) -> Vec<u16> {
        let Lookup::Unit { unit, seen } = self.lookup(segment, id) else {
            return Vec::new();
        };
        ids.iter().copied().filter(|&o| self.lookup(segment, o) == (Lookup::Unit { unit, seen })).collect()
    }

    /// Number of device rules (select, range and alias entries; the "all" entry counts once).
    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }
}
