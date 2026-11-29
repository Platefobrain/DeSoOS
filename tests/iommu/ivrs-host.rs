// IVRS HOST TEST: kernel/iommu/ivrs.rs compiled for this computer and fed IVRS tables built
// here – good ones, broken ones and random damage.  The parser must give the right unit and
// requester ID for every device, refuse a table it cannot read with the right reason, and
// never panic (overflow checks are on).  tests/iommu/ivrs-host.sh builds and runs it;
// tests/test.sh runs that before QEMU.
extern crate alloc;

#[path = "../../kernel/iommu/ivrs.rs"]
mod ivrs;

use ivrs::{devid, parse, Error, Lookup};

const TOTAL: usize = 9;

/// An IVRS table under construction.
struct Table {
    blocks: Vec<Vec<u8>>,
}

impl Table {
    fn new() -> Self {
        Table { blocks: Vec::new() }
    }
    fn block(mut self, b: Vec<u8>) -> Self {
        self.blocks.push(b);
        self
    }
    fn bytes(&self) -> Vec<u8> {
        let mut t = vec![0u8; 48];
        t[0..4].copy_from_slice(b"IVRS");
        t[8] = 2;
        t[10..16].copy_from_slice(b"DESOTS");
        t[36..40].copy_from_slice(&0x0020_3040u32.to_le_bytes()); // IVinfo
        for b in &self.blocks {
            t.extend_from_slice(b);
        }
        let len = t.len() as u32;
        t[4..8].copy_from_slice(&len.to_le_bytes());
        fix_checksum(&mut t);
        t
    }
}

fn fix_checksum(t: &mut [u8]) {
    t[9] = 0;
    let sum = t.iter().fold(0u8, |a, &x| a.wrapping_add(x));
    t[9] = 0u8.wrapping_sub(sum);
}

/// An IVHD block of `kind` (0x10 / 0x11 / 0x40) for a unit at `base` with these entries.
fn ivhd(kind: u8, base: u64, unit_id: u16, entries: &[Vec<u8>]) -> Vec<u8> {
    let head = if kind == 0x10 { 24 } else { 40 };
    let mut b = vec![0u8; head];
    b[0] = kind;
    b[1] = 0xB0;
    b[4..6].copy_from_slice(&unit_id.to_le_bytes());
    b[6..8].copy_from_slice(&0x40u16.to_le_bytes());
    b[8..16].copy_from_slice(&base.to_le_bytes());
    if kind != 0x10 {
        b[24..32].copy_from_slice(&0x0000_0058_f77e_f22au64.to_le_bytes());
    }
    for e in entries {
        b.extend_from_slice(e);
    }
    let len = b.len() as u16;
    b[2..4].copy_from_slice(&len.to_le_bytes());
    b
}

fn ivmd() -> Vec<u8> {
    let mut b = vec![0u8; 32];
    b[0] = 0x20;
    b[2..4].copy_from_slice(&32u16.to_le_bytes());
    b
}

fn all() -> Vec<u8> {
    vec![1, 0, 0, 0]
}
fn select(id: u16) -> Vec<u8> {
    let i = id.to_le_bytes();
    vec![2, i[0], i[1], 0]
}
fn start(id: u16) -> Vec<u8> {
    let i = id.to_le_bytes();
    vec![3, i[0], i[1], 0]
}
fn end(id: u16) -> Vec<u8> {
    let i = id.to_le_bytes();
    vec![4, i[0], i[1], 0]
}
fn alias_select(id: u16, source: u16) -> Vec<u8> {
    let (i, s) = (id.to_le_bytes(), source.to_le_bytes());
    vec![0x42, i[0], i[1], 0, 0, s[0], s[1], 0]
}
fn alias_start(id: u16, source: u16) -> Vec<u8> {
    let (i, s) = (id.to_le_bytes(), source.to_le_bytes());
    vec![0x43, i[0], i[1], 0, 0, s[0], s[1], 0]
}
fn special_ioapic(handle: u8, id: u16) -> Vec<u8> {
    let i = id.to_le_bytes();
    vec![0x48, 0, 0, 0xD7, handle, i[0], i[1], 1]
}
fn acpi_hid(uid: &[u8]) -> Vec<u8> {
    let mut e = vec![0xF0, 0xA0, 0x00, 0];
    e.extend_from_slice(b"AMDI0020");
    e.extend_from_slice(&[0u8; 8]);
    e.push(2);
    e.push(uid.len() as u8);
    e.extend_from_slice(uid);
    e
}

const BASE: u64 = 0xFED8_0000;
const BASE2: u64 = 0xFD20_0000;

fn bdf(b: u8, d: u8, f: u8) -> u16 {
    devid(b, d, f)
}

static mut PASSED: usize = 0;

fn ok(n: usize, what: &str) {
    println!("[IVRS HOST TEST] {}/{} {} PASS", n, TOTAL, what);
    unsafe { PASSED += 1 };
}

fn fail(n: usize, what: &str) -> ! {
    println!("[IVRS HOST TEST] {}/{} FAIL: {}", n, TOTAL, what);
    std::process::exit(1);
}

static mut PART: usize = 0;

macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            fail(unsafe { PART }, &format!($($msg)*));
        }
    };
}

fn main() {
    // 1. The QEMU shape: one IVHD 0x10 with "all devices" – every ID under its own ID.
    {
        unsafe { PART = 1 };
        let t = Table::new().block(ivhd(0x10, BASE, bdf(0, 2, 0), &[all(), special_ioapic(0, bdf(0, 0x14, 0))])).bytes();
        let r = parse(&t);
        check!(r.is_ok(), "{:?}", r.err());
        let r = r.unwrap();
        check!(r.units.len() == 1 && r.units[0].base == BASE && r.units[0].ivhd_type == 0x10 && r.units[0].efr_image.is_none(), "units {:?}", r.units);
        check!(r.ivinfo == 0x0020_3040, "ivinfo {:#x}", r.ivinfo);
        for id in [0u16, bdf(0, 6, 0), bdf(3, 0, 1), 0xFFFF] {
            check!(r.lookup(0, id) == (Lookup::Unit { unit: 0, seen: id }), "id {:#x}: {:?}", id, r.lookup(0, id));
        }
        check!(r.lookup(1, 5) == Lookup::Uncovered, "segment 1 must be uncovered");
        check!(r.special.len() == 1 && r.special[0].variety == 1 && r.special[0].devid == bdf(0, 0x14, 0), "special {:?}", r.special);
        ok(1, "QEMU shape: IVHD 0x10, all devices, I/O APIC entry");
    }

    // 2. Select, ranges, aliases (a PCIe-to-PCI bridge) – groups follow the alias.
    {
        unsafe { PART = 2 };
        let bridge = bdf(0, 0x14, 4);
        let entries = [
            select(bdf(0, 0, 0)),
            start(bdf(0, 1, 0)),
            end(bdf(0, 1, 7)),
            alias_select(bdf(5, 0, 0), bridge),
            alias_start(bdf(6, 0, 0), bridge),
            end(bdf(6, 31, 7)),
            select(bridge),
            acpi_hid(b"\\_SB.FUR0"),
            vec![0, 0, 0, 0], // padding
        ];
        let t = Table::new().block(ivhd(0x11, BASE, bdf(0, 0, 2), &entries)).block(ivmd()).bytes();
        let r = parse(&t);
        check!(r.is_ok(), "{:?}", r.err());
        let r = r.unwrap();
        check!(r.units[0].efr_image == Some(0x0000_0058_f77e_f22a), "EFR image {:?}", r.units[0].efr_image);
        check!(r.acpi_devices == 1, "ACPI devices {}", r.acpi_devices);
        check!(r.rule_count() == 5, "rules {}", r.rule_count());
        check!(r.lookup(0, bdf(0, 0, 0)) == (Lookup::Unit { unit: 0, seen: bdf(0, 0, 0) }), "select");
        check!(r.lookup(0, bdf(0, 1, 3)) == (Lookup::Unit { unit: 0, seen: bdf(0, 1, 3) }), "range");
        check!(r.lookup(0, bdf(0, 2, 0)) == Lookup::Uncovered, "outside every entry must be uncovered");
        check!(r.lookup(0, bdf(5, 0, 0)) == (Lookup::Unit { unit: 0, seen: bridge }), "alias select");
        check!(r.lookup(0, bdf(6, 17, 2)) == (Lookup::Unit { unit: 0, seen: bridge }), "alias range");
        let present = [bdf(0, 0, 0), bdf(0, 1, 0), bdf(0, 1, 1), bdf(5, 0, 0), bdf(6, 0, 0), bdf(6, 1, 0), bridge];
        let g = r.group(0, bdf(5, 0, 0), &present);
        check!(g == vec![bdf(5, 0, 0), bdf(6, 0, 0), bdf(6, 1, 0), bridge], "alias group {:x?}", g);
        check!(r.group(0, bdf(0, 1, 1), &present) == vec![bdf(0, 1, 1)], "a device under its own ID is alone");
        check!(r.group(0, bdf(0, 2, 0), &present).is_empty(), "uncovered device has no group");
        ok(2, "select, ranges, alias select / range: groups follow the alias, uncovered stays uncovered");
    }

    // 3. One unit described as 0x10 and 0x11: only the 0x11 block counts.
    {
        unsafe { PART = 3 };
        let t = Table::new()
            .block(ivhd(0x10, BASE, bdf(0, 0, 2), &[all()]))
            .block(ivhd(0x11, BASE, bdf(0, 0, 2), &[select(bdf(0, 8, 0))]))
            .bytes();
        let r = parse(&t);
        check!(r.is_ok(), "{:?}", r.err());
        let r = r.unwrap();
        check!(r.units.len() == 1 && r.units[0].ivhd_type == 0x11, "units {:?}", r.units);
        check!(r.lookup(0, bdf(0, 8, 0)) == (Lookup::Unit { unit: 0, seen: bdf(0, 8, 0) }), "0x11 entry");
        check!(r.lookup(0, bdf(0, 9, 0)) == Lookup::Uncovered, "the 0x10 'all' entry must be ignored");
        ok(3, "one unit in IVHD 0x10 and 0x11: the higher type is used, the other ignored");
    }

    // 4. Two units: separate devices fine; the same device in both = ambiguous; explicit beats "all".
    {
        unsafe { PART = 4 };
        let t = Table::new()
            .block(ivhd(0x11, BASE, bdf(0, 0, 2), &[all(), select(bdf(0, 8, 0))]))
            .block(ivhd(0x11, BASE2, bdf(0x40, 0, 2), &[select(bdf(0x40, 1, 0)), select(bdf(0, 8, 0))]))
            .bytes();
        let r = parse(&t);
        check!(r.is_ok(), "{:?}", r.err());
        let r = r.unwrap();
        check!(r.units.len() == 2, "units {:?}", r.units);
        check!(r.lookup(0, bdf(0x40, 1, 0)) == (Lookup::Unit { unit: 1, seen: bdf(0x40, 1, 0) }), "explicit entry of unit 1 must beat unit 0's 'all'");
        check!(r.lookup(0, bdf(0, 3, 0)) == (Lookup::Unit { unit: 0, seen: bdf(0, 3, 0) }), "'all' of unit 0");
        check!(r.lookup(0, bdf(0, 8, 0)) == Lookup::Ambiguous, "a device in both units must be ambiguous");
        // The same device with two different aliases in one unit.
        let t = Table::new().block(ivhd(0x10, BASE, 2, &[alias_select(bdf(1, 0, 0), bdf(0, 1, 0)), alias_select(bdf(1, 0, 0), bdf(0, 2, 0))])).bytes();
        let r = parse(&t).unwrap();
        check!(r.lookup(0, bdf(1, 0, 0)) == Lookup::Ambiguous, "two aliases must be ambiguous");
        check!(r.group(0, bdf(1, 0, 0), &[bdf(1, 0, 0)]).is_empty(), "ambiguous device has no group");
        ok(4, "two units: explicit entry beats 'all', a device in both units or with two aliases is ambiguous");
    }

    // 5. Header problems: short, signature, length, checksum, no units, base 0.
    {
        unsafe { PART = 5 };
        let good = Table::new().block(ivhd(0x10, BASE, 2, &[all()])).bytes();
        check!(matches!(parse(&good[..40]), Err(Error::TooShort)), "short");
        let mut t = good.clone();
        t[0] = b'X';
        check!(matches!(parse(&t), Err(Error::BadSignature)), "signature");
        check!(matches!(parse(&good[..good.len() - 1]), Err(Error::BadLength)), "truncated table: {:?}", parse(&good[..good.len() - 1]).err());
        let mut t = good.clone();
        t[4..8].copy_from_slice(&20u32.to_le_bytes());
        check!(matches!(parse(&t), Err(Error::BadLength)), "length below header");
        let mut t = good.clone();
        t[60] ^= 1;
        check!(matches!(parse(&t), Err(Error::BadChecksum)), "checksum");
        let t = Table::new().block(ivmd()).bytes();
        check!(matches!(parse(&t), Err(Error::NoUnits)), "no units: {:?}", parse(&t).err());
        let t = Table::new().block(ivhd(0x10, 0, 2, &[all()])).bytes();
        check!(matches!(parse(&t), Err(Error::NoBase { .. })), "base 0");
        ok(5, "header: too short, wrong signature, truncated, length below header, checksum, no units, base 0 refused");
    }

    // 6. Block and entry lengths.
    {
        unsafe { PART = 6 };
        let mut b = ivhd(0x10, BASE, 2, &[all()]);
        b[2..4].copy_from_slice(&200u16.to_le_bytes()); // past the end
        let t = Table::new().block(b).bytes();
        check!(matches!(parse(&t), Err(Error::BadBlock { .. })), "block past the end: {:?}", parse(&t).err());
        let mut b = ivhd(0x11, BASE, 2, &[]);
        b[2..4].copy_from_slice(&24u16.to_le_bytes()); // below the 0x11 header
        let t = Table::new().block(b[..24].to_vec()).bytes();
        check!(matches!(parse(&t), Err(Error::BadBlock { .. })), "block below its header: {:?}", parse(&t).err());
        // An 8-byte entry cut after 4 bytes.
        let t = Table::new().block(ivhd(0x10, BASE, 2, &[vec![0x42, 0, 1, 0]])).bytes();
        check!(matches!(parse(&t), Err(Error::BadEntry { .. })), "cut entry: {:?}", parse(&t).err());
        // ACPI HID entry whose UID runs past the block.
        let mut e = acpi_hid(b"ABCD");
        e[21] = 40;
        let t = Table::new().block(ivhd(0x40, BASE, 2, &[e])).bytes();
        check!(matches!(parse(&t), Err(Error::BadEntry { .. })), "long UID: {:?}", parse(&t).err());
        // Unknown variable-length entry.
        let t = Table::new().block(ivhd(0x10, BASE, 2, &[vec![0xC5, 0, 0, 0]])).bytes();
        check!(matches!(parse(&t), Err(Error::UnknownEntry { kind: 0xC5, .. })), "unknown entry: {:?}", parse(&t).err());
        // Reserved fixed-size types are skipped by their size.
        let t = Table::new().block(ivhd(0x10, BASE, 2, &[vec![0x30, 0, 0, 0], vec![0x70, 0, 0, 0, 0, 0, 0, 0], vec![0x90; 16], select(7)])).bytes();
        let r = parse(&t);
        check!(r.as_ref().map(|r| r.lookup(0, 7)) == Ok(Lookup::Unit { unit: 0, seen: 7 }), "reserved sizes: {:?}", r.err());
        ok(6, "lengths: block past the end / below its header, cut entry, long UID, unknown variable type refused; reserved types skipped");
    }

    // 7. Ranges that are not closed properly.
    {
        unsafe { PART = 7 };
        let cases: [(&str, Vec<Vec<u8>>); 5] = [
            ("start without end", vec![start(8)]),
            ("end without start", vec![end(8)]),
            ("start inside a range", vec![start(8), start(9), end(10)]),
            ("end before start", vec![start(9), end(8)]),
            ("select inside a range", vec![start(8), select(9), end(10)]),
        ];
        for (what, entries) in cases {
            let t = Table::new().block(ivhd(0x10, BASE, 2, &entries)).bytes();
            check!(matches!(parse(&t), Err(Error::BadRange { .. })), "{}: {:?}", what, parse(&t).err());
        }
        ok(7, "ranges: start without end, end without start, nested start, end before start, entry inside a range refused");
    }

    // 8. Random damage never panics: byte flips (checksum fixed) and cuts of good tables.
    {
        unsafe { PART = 8 };
        let seeds: Vec<Vec<u8>> = vec![
            Table::new().block(ivhd(0x10, BASE, 2, &[all(), special_ioapic(1, 0xA0)])).bytes(),
            Table::new()
                .block(ivhd(0x11, BASE, 2, &[select(1), start(8), end(16), alias_select(0x500, 0xA4), alias_start(0x600, 0xA4), end(0x6FF), acpi_hid(b"X")]))
                .block(ivmd())
                .block(ivhd(0x40, BASE2, 3, &[all()]))
                .bytes(),
        ];
        let mut x: u64 = 0x2545_F491_4F6C_DD1D;
        let mut rnd = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let mut parsed = 0;
        let rounds = 40_000;
        for i in 0..rounds {
            let mut t = seeds[i % seeds.len()].clone();
            let flips = 1 + (rnd() % 4) as usize;
            for _ in 0..flips {
                let at = 36 + (rnd() as usize) % (t.len() - 36);
                t[at] = rnd() as u8;
            }
            if rnd() % 4 == 0 {
                let cut = 48 + (rnd() as usize) % (t.len() - 47);
                t.truncate(cut);
                let len = t.len() as u32;
                t[4..8].copy_from_slice(&len.to_le_bytes());
            }
            fix_checksum(&mut t);
            if let Ok(r) = parse(&t) {
                parsed += 1;
                for id in [0u16, 1, 8, 0x500, 0x6FF, 0xFFFF] {
                    let _ = r.lookup(0, id);
                    let _ = r.group(0, id, &[0, 1, 8, 0x500]);
                }
            }
        }
        check!(parsed > 0 && parsed < rounds, "parsed {} of {}", parsed, rounds);
        ok(8, &format!("{} damaged tables: no panic ({} still readable, {} refused)", rounds, parsed, rounds - parsed));
    }

    // 9. Every refusal has a readable reason.
    {
        unsafe { PART = 9 };
        let errors = [
            Error::TooShort,
            Error::BadSignature,
            Error::BadLength,
            Error::BadChecksum,
            Error::BadBlock { offset: 48 },
            Error::BadEntry { offset: 72 },
            Error::UnknownEntry { offset: 72, kind: 0xC5 },
            Error::BadRange { offset: 76 },
            Error::NoBase { offset: 48 },
            Error::NoUnits,
        ];
        for e in errors {
            let s = format!("{}", e);
            check!(s.contains("IVRS") && s.len() > 10, "reason for {:?}: {:?}", e, s);
        }
        ok(9, "every refusal reason names IVRS");
    }

    let passed = unsafe { PASSED };
    if passed != TOTAL {
        fail(TOTAL, &format!("{} of {} parts ran", passed, TOTAL));
    }
}
