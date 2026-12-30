// Writes to a locked NVMe disk (docs/ARCHITECTURE.md, "Writing to an NVMe disk").
//
// The whole disk stays read-only for ever.  At most two of its partitions get a grant – "DeSo boot"
// (type "EFI System") and "DeSo system", type AND name – and only
//   * in an installed system (an A/B start): the partition it started from and the "DeSo system"
//     of the same disk (fs::init);
//   * during an installation: the two partitions the user confirmed (kernel/install.rs) – during a
//     repair of the start "DeSo boot" alone;
//   * in a system started from a stick: a "DeSo system" for one `desofs repair` or `desofs snapshot
//     restore`, whose claim holds it (`once`).
// Every grant comes after the strict check of the whole partition table (gpt::strict): one fault
// anywhere on the disk and nothing is granted.  A write then passes two range checks: the
// partition's own (block/mod.rs) and the driver's list (drivers/nvme.rs) – both filled in here.
//
// A disk that is not locked (QEMU's, no lock for tests) needs no grant; its table is checked
// all the same.

use alloc::string::String;

use super::gpt::{self, GptPartition, Refusal};
use super::{BlockError, Control};

/// The partition's place on its disk.
fn range(part: usize) -> Option<(u64, u64)> {
    super::with_device(part, |d| d.partition_range()).ok().flatten()
}

/// Whether `p` is a partition DeSo OS may ever write to on a locked disk.
pub fn is_boot(p: &GptPartition) -> bool {
    p.type_guid == gpt::ESP && p.name == gpt::DESO_BOOT_NAME
}

pub fn is_system(p: &GptPartition) -> bool {
    p.type_guid == gpt::DESO_SYSTEM && p.name == gpt::DESO_SYSTEM_NAME
}

/// The table of `disk`, strictly checked, as text on refusal.
pub fn table(disk: usize) -> Result<alloc::vec::Vec<GptPartition>, String> {
    gpt::strict(disk).map_err(|r| match r {
        Refusal::Read(e) => alloc::format!("the partition table cannot be read ({})", e),
        Refusal::Table(why) => alloc::format!("the partition table is not sound: {}", why),
    })
}

/// Whether `disk` could be written at all: it is not locked, or its driver knows grants (NVMe).
pub fn possible(disk: usize) -> bool {
    !super::is_read_only(disk) || super::control(disk, Control::Disallow { start: 0, len: 0 }).is_ok()
}

/// Gives writes to `parts` of `disk`; Ok(false) – the disk is not locked, nothing to give.  On an
/// error nothing stays given.
pub fn give(disk: usize, parts: &[usize]) -> Result<bool, String> {
    let list = table(disk)?;
    if !super::is_read_only(disk) {
        return Ok(false);
    }
    let r = parts.iter().try_for_each(|&p| {
        let r = range(p).filter(|_| super::with_device(p, |d| d.parent()) == Ok(Some(disk)));
        let id = super::partition_id(p);
        // The partition as registered at startup must be the one in the table now.
        let same = list.iter().any(|g| (is_boot(g) || is_system(g)) && Some((g.first_sector, g.sectors)) == r && id.as_ref().is_some_and(|i| i.1 == g.unique));
        let Some((start, len)) = r.filter(|_| same) else {
            return Err(String::from("not a DeSo partition of this disk"));
        };
        let allow = super::control(disk, Control::Allow { start, len }).map(|_| ());
        match allow.and_then(|_| super::set_grant(p, Some(0))) {
            Ok(()) => Ok(()),
            Err(BlockError::Unsupported) => Err(String::from("this disk cannot be given writes")),
            Err(e) => Err(alloc::format!("writes not allowed: {}", e)),
        }
    });
    if r.is_err() {
        take(disk, parts);
    }
    r.map(|_| true)
}

/// Takes the writes back (nothing to take – nothing happens).
pub fn take(disk: usize, parts: &[usize]) {
    for &p in parts {
        let _ = super::set_grant(p, None);
        if let Some((start, len)) = range(p) {
            let _ = super::control(disk, Control::Disallow { start, len });
        }
    }
}

/// The grant of one operation on one partition; taken back when it is dropped – on every way out.
/// Declared after the operation's claim, so it goes before the partition is free again.
pub struct Once {
    disk: usize,
    part: usize,
}

impl Drop for Once {
    fn drop(&mut self) {
        #[cfg(not(install_mutant = "grantstays"))]
        take(self.disk, &[self.part]);
    }
}

/// Partition `part` could get writes for one operation: "DeSo system" of a locked disk that knows
/// grants, without one now.
pub fn once_possible(part: usize) -> bool {
    let parent = super::with_device(part, |d| d.parent()).ok().flatten();
    super::is_read_only(part)
        && super::partition_kind(part) == Some(gpt::DESO_SYSTEM_NAME)
        && super::partition_id(part).is_some_and(|p| p.0 == gpt::DESO_SYSTEM_NAME)
        && parent.is_some_and(|d| super::is_read_only(d) && possible(d))
}

/// Writes to `part` for the operation that holds its claim, after the strict check of the table.
/// None – it needs no grant (it can be written) or can have none (the operation then says so).
pub fn once(part: usize) -> Result<Option<Once>, String> {
    if !once_possible(part) {
        return Ok(None);
    }
    let Some(disk) = super::with_device(part, |d| d.parent()).ok().flatten() else { return Ok(None) };
    Ok(give(disk, &[part])?.then_some(Once { disk, part }))
}
