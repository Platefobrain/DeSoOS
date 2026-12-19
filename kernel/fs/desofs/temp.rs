// Unfinished temporary files of `write_atomic` (desolib) – the name pattern reserved for them
// and their cleanup when a volume is mounted read-write.
//
// `write_atomic` writes the new contents to `.~<16 lowercase hex digits>.dsotmp` in the target's
// directory and renames it over the target in one transaction.  A power loss (or a program
// killed) before that rename leaves the temporary file behind; nothing else ever has such a name
// (docs/desofs/FORMAT.md: the pattern is reserved – files with it may be removed at mount).
//
// The cleanup walks every directory of the live volume and removes the files with that name:
//   - in small transactions: at most CLEAN_BATCH files per transaction (Volume::remove_batch –
//     an ordinary write_op with its space bound), never one huge one; the walk keeps the
//     current path and, per directory level, at most one listing page (32 entries);
//   - resumable: every batch is committed on its own, so a power loss in the middle leaves the
//     rest for the next mount, which walks again from the start (there is no "cleanup in
//     progress" state on disk – nothing to recover, nothing removed twice);
//   - a refused batch (no space, an I/O error) stops the cleanup with a warning – the mount goes
//     on, the files wait for the next one;
//   - a read-only volume is not cleaned – the files are only counted (`desofs info`).

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::vol::Volume;
use crate::fs::{FileSystem, FileType, FsError};

/// Files removed per transaction.
#[cfg(not(fs_mutant = "tmponebatch"))]
pub const CLEAN_BATCH: usize = 32;
/// Mutant (fs-mutants.sh): everything in one transaction.
#[cfg(fs_mutant = "tmponebatch")]
pub const CLEAN_BATCH: usize = usize::MAX;

/// Entries read per listing page during the walk.
const PAGE: usize = 32;

const PREFIX: &str = ".~";
const SUFFIX: &str = ".dsotmp";

/// A name of write_atomic's temporary file: `.~` + 16 lowercase hex digits + `.dsotmp`.
pub fn is_temp_name(name: &str) -> bool {
    #[cfg(fs_mutant = "tmpcleanall")]
    {
        return name.starts_with('.');
    }
    #[allow(unreachable_code)]
    {
        let b = name.as_bytes();
        b.len() == PREFIX.len() + 16 + SUFFIX.len()
            && name.starts_with(PREFIX)
            && name.ends_with(SUFFIX)
            && b[2..18].iter().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
    }
}

/// What one cleanup did.
#[derive(Clone, Debug, Default)]
pub struct Clean {
    /// Temporary files found by the walk.
    pub found: u64,
    /// Removed (committed).
    pub removed: u64,
    /// Transactions that removed them.
    pub batches: u64,
    /// Why it stopped early (a refused batch or a listing error) – the rest stays.
    pub stopped: Option<FsError>,
    /// How long it took.
    pub ms: u64,
}

/// `dir` + `/` + `name`.
fn join(dir: &str, name: &str) -> String {
    let mut p = String::from(dir);
    if !p.ends_with('/') {
        p.push('/');
    }
    p.push_str(name);
    p
}

/// Walks the live volume and gives every temporary file's path to `each` (false = stop).
fn walk(v: &mut Volume, each: &mut dyn FnMut(&mut Volume, String) -> bool) -> Result<(), FsError> {
    // (directory, listing position to go on from).
    let mut stack: Vec<(String, u64)> = alloc::vec![(String::from("/"), 0)];
    while let Some((dir, cursor)) = stack.pop() {
        let (part, next) = v.read_dir_at(&dir, cursor, PAGE)?;
        if let Some(n) = next {
            stack.push((dir.clone(), n));
        }
        for (_, e) in part {
            let p = join(&dir, &e.name);
            match e.kind {
                FileType::Directory => stack.push((p, 0)),
                FileType::File if is_temp_name(&e.name) => {
                    if !each(v, p) {
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Removes the unfinished temporary files of a read-write live volume (see the top).
pub fn clean(v: &mut Volume) -> Clean {
    // Mutant (fs-mutants.sh): no cleanup at all.
    #[cfg(fs_mutant = "tmpnoclean")]
    {
        let _ = v;
        return Clean::default();
    }
    #[allow(unreachable_code)]
    let t0 = crate::time::uptime_ms();
    let mut c = Clean::default();
    if v.read_only_reason().is_some() || v.is_view() {
        return c;
    }
    let mut batch: Vec<String> = Vec::new();
    let mut stopped: Option<FsError> = None;
    let flush = |v: &mut Volume, batch: &mut Vec<String>, c: &mut Clean, stopped: &mut Option<FsError>| -> bool {
        if batch.is_empty() {
            return true;
        }
        match v.remove_batch(batch) {
            Ok(()) => {
                c.removed += batch.len() as u64;
                c.batches += 1;
                batch.clear();
                true
            }
            Err(e) => {
                *stopped = Some(e);
                false
            }
        }
    };
    let r = walk(v, &mut |v, p| {
        c.found += 1;
        if batch.try_reserve(1).is_err() {
            stopped = Some(FsError::OutOfMemory);
            return false;
        }
        batch.push(p);
        if batch.len() >= CLEAN_BATCH {
            return flush(v, &mut batch, &mut c, &mut stopped);
        }
        true
    });
    if let Err(e) = r {
        stopped.get_or_insert(e);
    }
    if stopped.is_none() {
        flush(v, &mut batch, &mut c, &mut stopped);
    }
    c.stopped = stopped;
    c.ms = crate::time::uptime_ms().saturating_sub(t0);
    c
}

/// The temporary files of a volume, only counted (a read-only one is never cleaned).
pub fn count(v: &mut Volume) -> Result<u64, FsError> {
    let mut n = 0u64;
    walk(v, &mut |_, _| {
        n += 1;
        true
    })?;
    Ok(n)
}

/// The last mount's cleanup per disk (disks 0..64): removed, left behind, batches, ms; and
/// whether there was one (u64::MAX = none since boot).
static LAST_REMOVED: [AtomicU64; 64] = [const { AtomicU64::new(u64::MAX) }; 64];
static LAST_LEFT: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
static LAST_BATCHES: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
static LAST_MS: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];

/// The last mount's cleanup of `disk`: (removed, left behind, batches, ms).
pub fn last(disk: usize) -> Option<(u64, u64, u64, u64)> {
    let r = LAST_REMOVED.get(disk)?.load(Relaxed);
    (r != u64::MAX).then(|| (r, LAST_LEFT[disk].load(Relaxed), LAST_BATCHES[disk].load(Relaxed), LAST_MS[disk].load(Relaxed)))
}

/// After `Volume::mount` of `disk`, before it goes into the VFS: a read-write volume is cleaned
/// (one line on the serial console when there was anything to do, a warning when a batch was
/// refused); a read-only one only counted.
pub fn after_mount(disk: usize, v: &mut Volume) {
    use crate::serial_println;
    if v.is_view() {
        return;
    }
    if v.read_only_reason().is_some() {
        if let Ok(n) = count(v) {
            if n > 0 {
                serial_println!("[DESOFS] disk {}: {} unfinished temporary files (read-only - not removed)", disk, n);
            }
        }
        return;
    }
    let c = clean(v);
    if let Some(i) = LAST_REMOVED.get(disk) {
        i.store(c.removed, Relaxed);
        LAST_LEFT[disk].store(c.found - c.removed, Relaxed);
        LAST_BATCHES[disk].store(c.batches, Relaxed);
        LAST_MS[disk].store(c.ms, Relaxed);
    }
    if c.found > 0 {
        serial_println!("[DESOFS] disk {}: removed {} unfinished temporary files in {} batches ({} ms)", disk, c.removed, c.batches, c.ms);
    }
    if let Some(e) = &c.stopped {
        serial_println!("[DESOFS] disk {}: WARNING: cleanup of temporary files stopped ({}) - {} left for the next mount", disk, e, c.found - c.removed);
    }
}
