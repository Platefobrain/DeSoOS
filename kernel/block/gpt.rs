// GPT partition table – read-only.
//
// A GPT disk: sector 0 = "protective" MBR (type 0xEE), block 1 = the
// "EFI PART" header (entry table address, entry count and size, CRC32 sums),
// then 128 B entries: type GUID, start and end (in device blocks
// – 512 or 4096 B), name in UTF-16.  Both CRC32 sums are checked;
// a corrupted header = no partitions (we do not guess).
//
// Used by block::scan_partitions – partitions become separate disks.  Before anything is written
// to a partition of a locked disk the whole table is checked again, strictly (`strict`).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::block::{self, BlockError, SECTOR_SIZE};

pub struct GptPartition {
    /// Entry number in the table (from 1, as in Linux).
    pub index: usize,
    /// Start and length in 512 B sectors.
    pub first_sector: u64,
    pub sectors: u64,
    #[allow(dead_code)]
    pub type_guid: [u8; 16],
    /// The partition's own (unique) GUID, as on disk.
    pub unique: [u8; 16],
    pub name: String,
    pub kind: &'static str,
}

/// GUID in text form -> bytes as on disk (first 3 fields little-endian).
const fn guid(s: &[u8; 36]) -> [u8; 16] {
    const fn hex(c: u8) -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            _ => 0,
        }
    }
    const fn byte(s: &[u8; 36], i: usize) -> u8 {
        hex(s[i]) << 4 | hex(s[i + 1])
    }
    // Positions of digit pairs in "xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx".
    let p = [6, 4, 2, 0, 11, 9, 16, 14, 19, 21, 24, 26, 28, 30, 32, 34];
    let mut out = [0u8; 16];
    let mut i = 0;
    while i < 16 {
        out[i] = byte(s, p[i]);
        i += 1;
    }
    out
}

pub const ESP: [u8; 16] = guid(b"C12A7328-F81F-11D2-BA4B-00A0C93EC93B");
/// "DeSo system" – the only partition type a USB disk may ever be written in (the
/// write rules: docs/ARCHITECTURE.md, "Writing to a USB disk").  The same GUID is in make-usb.sh
/// and tests/mkgpt.py.
pub const DESO_SYSTEM: [u8; 16] = guid(b"1A0E2E7D-DE32-4C13-9442-9FCB2649CA02");
/// Its name in `kind` (compared by the write rules).
pub const DESO_SYSTEM_NAME: &str = "DeSo system";
/// The type name of an ESP in `kind`, and the partition name of the A/B start's own ESP.
pub const ESP_NAME: &str = "EFI System";
pub const DESO_BOOT_NAME: &str = "DeSo boot";

/// Known partition types: (GUID, name).
pub const KINDS: &[([u8; 16], &str)] = &[
    (ESP, ESP_NAME),
    (DESO_SYSTEM, DESO_SYSTEM_NAME),
    (guid(b"0FC63DAF-8483-4772-8E79-3D69D8477DE4"), "Linux filesystem"),
    (guid(b"0657FD6D-A4AB-43C4-84E5-0933C84B4F4F"), "Linux swap"),
    (guid(b"E6D6D379-F507-44C2-A23C-238F2A3DF928"), "Linux LVM"),
    (guid(b"A19D880F-05FC-4D3B-A006-743F0F84911E"), "Linux RAID"),
    (guid(b"4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709"), "Linux root (x86-64)"),
    (guid(b"BC13C2FF-59E6-4262-A352-B275FD6F7172"), "Linux /boot (XBOOTLDR)"),
    (guid(b"EBD0A0A2-B9E5-4433-87C0-68B6B72699C7"), "Microsoft basic data"),
    (guid(b"E3C9E316-0B5C-4DB8-817D-F92DF00215AE"), "Microsoft reserved"),
    (guid(b"DE94BBA4-06D1-4D40-A16A-BFD50179D6AC"), "Windows recovery"),
    (guid(b"21686148-6449-6E6F-744E-656564454649"), "BIOS boot"),
];

pub fn kind_name(type_guid: &[u8; 16]) -> &'static str {
    KINDS.iter().find(|(g, _)| g == type_guid).map(|(_, n)| *n).unwrap_or("unknown type")
}

// ------------------------------------------------------------
// CRC32 (IEEE, as in GPT / zip)
// ------------------------------------------------------------

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

/// GPT partitions of a disk; Ok(None) = disk without GPT (or with a corrupted one).
pub fn read(disk: usize) -> Result<Option<Vec<GptPartition>>, BlockError> {
    let (bs, total) = block::with_device(disk, |d| (d.logical_block_size(), d.sector_count()))?;
    if bs < SECTOR_SIZE || bs % SECTOR_SIZE != 0 {
        return Ok(None);
    }
    let spb = (bs / SECTOR_SIZE) as u64; // 512 B sectors per device block
    if total < 3 * spb {
        return Ok(None);
    }

    // Protective MBR: an entry of type 0xEE.
    let mut mbr = [0u8; SECTOR_SIZE];
    block::read(disk, 0, &mut mbr)?;
    let protective = mbr[510] == 0x55 && mbr[511] == 0xAA && (0..4).any(|i| mbr[446 + i * 16 + 4] == 0xEE);
    if !protective {
        return Ok(None);
    }

    let mut hdr = vec![0u8; bs];
    block::read(disk, spb, &mut hdr)?;
    if &hdr[0..8] != b"EFI PART" {
        return Ok(None);
    }
    let hsize = u32_at(&hdr, 12) as usize;
    if !(92..=bs).contains(&hsize) {
        return Ok(None);
    }
    let mut check = hdr[..hsize].to_vec();
    check[16..20].fill(0);
    if crc32(&check) != u32_at(&hdr, 16) {
        crate::serial_println!("[GPT] disk {}: header CRC mismatch - partitions ignored", disk);
        return Ok(None);
    }
    let entries_lba = u64_at(&hdr, 72);
    let count = u32_at(&hdr, 80) as usize;
    let esize = u32_at(&hdr, 84) as usize;
    if esize < 128 || esize % 8 != 0 || count == 0 || count > 1024 {
        return Ok(None);
    }
    let bytes = count * esize;
    let sectors = bytes.div_ceil(SECTOR_SIZE);
    let first = entries_lba.checked_mul(spb).ok_or(BlockError::OutOfRange)?;
    if first + sectors as u64 > total {
        return Ok(None);
    }
    let mut table = vec![0u8; sectors * SECTOR_SIZE];
    block::read(disk, first, &mut table)?;
    if crc32(&table[..bytes]) != u32_at(&hdr, 88) {
        crate::serial_println!("[GPT] disk {}: partition table CRC mismatch - partitions ignored", disk);
        return Ok(None);
    }

    let mut out = Vec::new();
    for i in 0..count {
        let Some(part) = entry(i, &table[i * esize..(i + 1) * esize], spb) else { continue };
        if part.sectors == 0 || part.first_sector + part.sectors > total {
            continue; // an impossible range or beyond the disk – skip
        }
        out.push(part);
    }
    Ok(Some(out))
}

/// Why a table did not pass `strict`.
pub enum Refusal {
    /// A sector could not be read – nothing is known about the disk.
    Read(BlockError),
    /// What is wrong with the table.
    Table(String),
}

fn table<T>(why: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal::Table(why.into()))
}

/// One GPT header, its own checksum and place checked, and its entry table.
struct Half {
    first_usable: u64,
    last_usable: u64,
    disk_guid: [u8; 16],
    lba: u64,
    count: usize,
    esize: usize,
    table: Vec<u8>,
}

fn half(disk: usize, total: u64, at: u64, other: u64, which: &str) -> Result<Half, Refusal> {
    let mut h = [0u8; SECTOR_SIZE];
    block::read(disk, at, &mut h).map_err(Refusal::Read)?;
    if &h[0..8] != b"EFI PART" {
        return table(alloc::format!("no {} GPT header", which));
    }
    let hsize = u32_at(&h, 12) as usize;
    if !(92..=SECTOR_SIZE).contains(&hsize) {
        return table(alloc::format!("{} GPT header: bad size", which));
    }
    let mut check = h;
    check[16..20].fill(0);
    if crc32(&check[..hsize]) != u32_at(&h, 16) {
        return table(alloc::format!("{} GPT header: bad checksum", which));
    }
    if u64_at(&h, 24) != at || u64_at(&h, 32) != other {
        return table(alloc::format!("{} GPT header: it is not where it says, or the other copy is not in the disk's last sector", which));
    }
    let (count, esize) = (u32_at(&h, 80) as usize, u32_at(&h, 84) as usize);
    if esize < 128 || esize % 8 != 0 || esize > 4096 || count == 0 || count > 1024 {
        return table(alloc::format!("{} GPT header: bad entry count or size", which));
    }
    let bytes = count * esize;
    let lba = u64_at(&h, 72);
    let sectors = bytes.div_ceil(SECTOR_SIZE);
    if lba.checked_add(sectors as u64).is_none_or(|end| end > total) {
        return table(alloc::format!("{} GPT table outside the disk", which));
    }
    let mut t = vec![0u8; sectors * SECTOR_SIZE];
    block::read(disk, lba, &mut t).map_err(Refusal::Read)?;
    t.truncate(bytes);
    if crc32(&t) != u32_at(&h, 88) {
        return table(alloc::format!("{} GPT table: bad checksum", which));
    }
    let mut disk_guid = [0u8; 16];
    disk_guid.copy_from_slice(&h[56..72]);
    Ok(Half { first_usable: u64_at(&h, 40), last_usable: u64_at(&h, 48), disk_guid, lba, count, esize, table: t })
}

/// The partition table as it must be before anything is written to a partition of the disk (the
/// installer, every start of an installed system) – 512 B blocks, both copies sound and the same,
/// the usable range clear of the MBR and of both tables, every entry inside it, no two partitions
/// with a common sector, no GUID twice.  One fault anywhere – no partition of this disk is known
/// to be where it seems.  Ordinary reading goes on with `read`.
pub fn strict(disk: usize) -> Result<Vec<GptPartition>, Refusal> {
    let (bs, total) = block::with_device(disk, |d| (d.logical_block_size(), d.sector_count())).map_err(Refusal::Read)?;
    if bs != SECTOR_SIZE {
        return table(alloc::format!("{} B blocks (only 512 B are supported)", bs));
    }
    if total < 68 {
        return table("disk too small for a GPT");
    }
    let mut mbr = [0u8; SECTOR_SIZE];
    block::read(disk, 0, &mut mbr).map_err(Refusal::Read)?;
    if mbr[510] != 0x55 || mbr[511] != 0xAA || !(0..4).any(|i| mbr[446 + i * 16 + 4] == 0xEE) {
        return table("no protective MBR");
    }
    let p = half(disk, total, 1, total - 1, "primary")?;
    let b = half(disk, total, total - 1, 1, "backup")?;
    if (p.first_usable, p.last_usable, p.disk_guid, p.count, p.esize) != (b.first_usable, b.last_usable, b.disk_guid, b.count, b.esize) || p.table != b.table {
        return table("the primary and the backup GPT differ");
    }
    // MBR, header, primary table < usable range < backup table, backup header.
    let len = (p.table.len().div_ceil(SECTOR_SIZE)) as u64;
    if p.lba < 2 || p.lba + len > p.first_usable || p.first_usable > p.last_usable || p.last_usable >= b.lba || b.lba + len > total - 1 {
        return table("the usable range covers the MBR or a GPT table");
    }
    let mut out: Vec<GptPartition> = Vec::new();
    for i in 0..p.count {
        let e = &p.table[i * p.esize..(i + 1) * p.esize];
        let Some(part) = entry(i, e, 1) else { continue };
        let (lo, hi) = (u64_at(e, 32), u64_at(e, 40));
        if hi < lo || lo < p.first_usable || hi > p.last_usable {
            return table(alloc::format!("partition {}: sectors {}-{} are not in the usable range {}-{}", i + 1, lo, hi, p.first_usable, p.last_usable));
        }
        if part.unique == [0u8; 16] || out.iter().any(|o| o.unique == part.unique) {
            return table(alloc::format!("partition {}: its GUID is empty or used twice", i + 1));
        }
        out.push(part);
    }
    #[cfg(not(install_mutant = "overlap"))]
    for (k, a) in out.iter().enumerate() {
        for b in &out[k + 1..] {
            if a.first_sector < b.first_sector + b.sectors && b.first_sector < a.first_sector + a.sectors {
                return table(alloc::format!("partitions {} and {} overlap", a.index, b.index));
            }
        }
    }
    Ok(out)
}

/// Entry `i` (0-based) of a table; None – an empty one.  `spb`: 512 B sectors per device block.
/// The range is not checked (an impossible one has `sectors` 0).
fn entry(i: usize, e: &[u8], spb: u64) -> Option<GptPartition> {
    let mut type_guid = [0u8; 16];
    type_guid.copy_from_slice(&e[0..16]);
    if type_guid == [0u8; 16] {
        return None;
    }
    let (lo, hi) = (u64_at(e, 32), u64_at(e, 40));
    let blocks = hi.checked_sub(lo).and_then(|n| n.checked_add(1)).unwrap_or(0);
    let range = lo.checked_mul(spb).zip(blocks.checked_mul(spb)).filter(|(s, n)| s.checked_add(*n).is_some());
    let mut unique = [0u8; 16];
    unique.copy_from_slice(&e[16..32]);
    let units: Vec<u16> = e[56..128].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
    Some(GptPartition {
        index: i + 1,
        first_sector: range.map_or(0, |r| r.0),
        sectors: range.map_or(0, |r| r.1),
        type_guid,
        unique,
        name: String::from_utf16_lossy(&units),
        kind: kind_name(&type_guid),
    })
}

/// Tests: writes a GPT with one `type_guid` partition from block 2048 to the end
/// (minus the backup copy), on a disk with 512 B blocks.
#[cfg(selftest)]
pub fn write_test_gpt(disk: usize, type_guid: [u8; 16], name: &str) -> Result<(u64, u64), BlockError> {
    let total = block::with_device(disk, |d| d.sector_count())?;
    let last_usable = total - 34;
    let (first, last) = (2048u64, last_usable);
    // Protective MBR.
    let mut mbr = [0u8; SECTOR_SIZE];
    mbr[446 + 4] = 0xEE;
    mbr[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
    mbr[446 + 12..446 + 16].copy_from_slice(&((total - 1).min(0xFFFF_FFFF) as u32).to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xAA;
    block::write(disk, 0, &mbr)?;
    // Table: 128 entries x 128 B = 32 sectors from LBA 2.
    let mut table = vec![0u8; 128 * 128];
    table[0..16].copy_from_slice(&type_guid);
    table[16..32].copy_from_slice(&[0x5a; 16]);
    table[32..40].copy_from_slice(&first.to_le_bytes());
    table[40..48].copy_from_slice(&last.to_le_bytes());
    for (i, u) in name.encode_utf16().take(36).enumerate() {
        table[56 + i * 2..58 + i * 2].copy_from_slice(&u.to_le_bytes());
    }
    block::write(disk, 2, &table)?;
    let mut hdr = [0u8; SECTOR_SIZE];
    hdr[0..8].copy_from_slice(b"EFI PART");
    hdr[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    hdr[12..16].copy_from_slice(&92u32.to_le_bytes());
    hdr[24..32].copy_from_slice(&1u64.to_le_bytes());
    hdr[32..40].copy_from_slice(&(total - 1).to_le_bytes());
    hdr[40..48].copy_from_slice(&34u64.to_le_bytes());
    hdr[48..56].copy_from_slice(&last_usable.to_le_bytes());
    hdr[56..72].copy_from_slice(&[0x11; 16]);
    hdr[72..80].copy_from_slice(&2u64.to_le_bytes());
    hdr[80..84].copy_from_slice(&128u32.to_le_bytes());
    hdr[84..88].copy_from_slice(&128u32.to_le_bytes());
    hdr[88..92].copy_from_slice(&crc32(&table).to_le_bytes());
    let c = crc32(&hdr[..92]);
    hdr[16..20].copy_from_slice(&c.to_le_bytes());
    block::write(disk, 1, &hdr)?;
    Ok((first, last - first + 1))
}
