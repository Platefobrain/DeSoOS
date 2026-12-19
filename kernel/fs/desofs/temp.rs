// Unfinished temporary files of `write_atomic` (desolib) – the name pattern reserved for them
// and their cleanup when a volume is mounted read-write.
//
// `write_atomic` writes the new contents to `.~<16 lowercase hex digits>.dsotmp` in the target's
// directory and renames it over the target in one transaction.  A power loss (or a program
// killed) before that rename leaves the temporary file behind; nothing else ever has such a name
// (docs/desofs/FORMAT.md: the pattern is reserved – files with it may be removed at mount).
//
// The cleanup walks the directories of the live volume and removes the files with that name:
//   - in small transactions: at most CLEAN_BATCH files and BATCH_BYTES bytes of paths per
//     transaction (Volume::remove_batch – an ordinary write_op with its space bound), never one
//     huge one;
//   - with memory known in advance, whatever the shape of the tree: the walk keeps one frame
//     per directory level (a listing position and the length of the path before that level),
//     one path buffer and one listing page (PAGE entries); it goes down into a directory as soon
//     as it meets it and comes back to the position after it.  At most WALK_DEPTH levels below
//     the root are walked (WALK_DEPTH + 1 frames with the root): a directory deeper than that is
//     not opened – it is counted as one skipped subtree (`too_deep`), and the temporary files in
//     it stay until it is moved up or removed (a warning at every mount says so);
//   - resumable: every batch is committed on its own, so a power loss in the middle leaves the
//     rest for the next mount, which walks again from the start (there is no "cleanup in
//     progress" state on disk – nothing to recover, nothing removed twice);
//   - a refused batch (no space, an I/O error) stops the cleanup with a warning – the mount goes
//     on, the files wait for the next one; only committed batches count as removed;
//   - a read-only volume is not cleaned – the files are only counted (`desofs info`).
//
// Memory of the walk and the batch together, in allocator blocks (memory/heap.rs rounds up to a
// power of two up to 32 KiB): the path buffer reserved once for PATH_MAX_WALK (16 640 B – 64
// levels of 255-byte names, each with its `/`, and a file name: a 32 KiB block), the batch at
// most BATCH_BYTES of blocks (one path of the deepest level is a 32 KiB block alone), one
// listing page of PAGE entries (16 names of up to 255 B and the page's vector: ~6 KiB), the
// frames and the batch's vector (3 KiB), plus the blocks a directory read holds at once (the
// directory block, the node-table block of an entry and a pointer block on the way down to it:
// 12 KiB).  All of it together would be ~85 KiB, so a batch heavier than READ_RESERVE is removed
// before every directory read: then the peak inside a read is 32 + 24 + 3 + 6 + 12 = 77 KiB,
// and outside reads (the batch up to BATCH_BYTES, no read blocks) 32 + 32 + 3 + 6 = 73 KiB.
// DESOFS TEST 36 measures it with heapacct (WALK_HEAP_MAX), the worst moment included (j4).
// The path buffer and the frames live through the whole walk, so the transaction of a batch
// (bounded by remove_batch_bound, measured on its own) comes on top of 67 KiB (before a read)
// or 73 KiB (a full batch).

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

/// Heap of the paths in one batch, counted in allocator blocks (`alloc_cost`): the longest
/// possible path (PATH_MAX_WALK – a 32 KiB block) always fits alone.
#[cfg(not(fs_mutant = "tmpbatchbytes"))]
pub const BATCH_BYTES: usize = 32 * 1024;
/// Mutant (fs-mutants.sh): no limit on the bytes of a batch.
#[cfg(fs_mutant = "tmpbatchbytes")]
pub const BATCH_BYTES: usize = usize::MAX;

/// Directory levels walked below the root.
#[cfg(not(fs_mutant = "tmpnodepth"))]
pub const WALK_DEPTH: usize = 64;
/// Mutant (fs-mutants.sh): no depth limit.
#[cfg(fs_mutant = "tmpnodepth")]
pub const WALK_DEPTH: usize = usize::MAX;

/// The longest path the walk builds: 64 levels of 255-byte names, each after a `/`, then a `/`
/// and a file name of 255 bytes.
pub const PATH_MAX_WALK: usize = 64 * 256 + 256;

/// What the walk and the batch may hold at once (measured by DESOFS TEST 36).
#[cfg(selftest)]
pub const WALK_HEAP_MAX: u64 = 80 * 1024;

/// Entries read per listing page during the walk (16 keeps a page of 255-byte names in ~6 KiB).
const PAGE: usize = 16;

/// A batch heavier than this (allocator blocks) is removed before the next directory read:
/// 80 KiB − the path buffer (32 KiB) − a page, the frames and the blocks of a read (24 KiB).
pub const READ_RESERVE: usize = 24 * 1024;

/// What the walk tells its caller.
enum Step<'a> {
    /// A temporary file at this path.
    File(&'a str),
    /// A directory listing page is about to be read.
    Read,
}

/// The heap block an allocation of `len` bytes takes (memory/heap.rs: powers of two from 16 B
/// up to 32 KiB, above that rounded to 16 B) – what a batch path really costs.
fn alloc_cost(len: usize) -> usize {
    if len <= 32 * 1024 { len.max(16).next_power_of_two() } else { (len + 15) & !15 }
}

/// A frame whose directory has been read to the end (popped when the walk comes back to it).
const DONE: u64 = u64::MAX;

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

/// What one walk saw besides the temporary files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Walked {
    /// Directories deeper than WALK_DEPTH that were not opened (one per skipped subtree).
    pub too_deep: u64,
    /// The most frames at once (the root's included: at most WALK_DEPTH + 1).
    pub frames_max: usize,
}

/// What one cleanup did.
#[derive(Clone, Debug, Default)]
pub struct Clean {
    /// Temporary files found by the walk.
    pub found: u64,
    /// Removed – only the files of committed batches.
    pub removed: u64,
    /// Committed transactions that removed them.
    pub batches: u64,
    /// Why it stopped early (a refused batch or a listing error) – the rest stays.
    pub stopped: Option<FsError>,
    /// How long it took.
    pub ms: u64,
    /// Subtrees deeper than WALK_DEPTH, not walked.
    pub too_deep: u64,
    /// The most frames at once.
    pub frames_max: usize,
    /// The most heap of paths in one batch (allocator blocks).
    pub batch_bytes_max: usize,
}

/// Appends `/name` to `path` ("/" stays without a second slash).
fn push_name(path: &mut String, name: &str) -> Result<(), FsError> {
    let extra = name.len() + 1;
    path.try_reserve(extra).map_err(|_| FsError::OutOfMemory)?;
    if !path.ends_with('/') {
        path.push('/');
    }
    path.push_str(name);
    Ok(())
}

/// Walks the live volume and gives every temporary file's path to `each` (false = stop).  One
/// frame per level: (listing position to go on from, length of the path before this level).
fn walk(v: &mut Volume, each: &mut dyn FnMut(&mut Volume, Step) -> bool) -> Result<Walked, FsError> {
    let mut w = Walked::default();
    let mut path = String::new();
    path.try_reserve(PATH_MAX_WALK).map_err(|_| FsError::OutOfMemory)?;
    path.push('/');
    let mut frames: Vec<(u64, usize)> = Vec::new();
    frames.try_reserve(WALK_DEPTH.min(64) + 1).map_err(|_| FsError::OutOfMemory)?;
    frames.push((0, 0));
    w.frames_max = 1;
    while let Some(&(cursor, _)) = frames.last() {
        if cursor == DONE {
            let (_, before) = frames.pop().unwrap_or((0, 0));
            path.truncate(before.max(1));
            continue;
        }
        if !each(v, Step::Read) {
            return Ok(w);
        }
        let (part, next) = v.read_dir_at(&path, cursor, PAGE)?;
        let mut down = false;
        for (i, (_, e)) in part.iter().enumerate() {
            match e.kind {
                FileType::Directory => {
                    // frames.len() = depth of this directory + 1 = depth of the one met here.
                    if frames.len() > WALK_DEPTH {
                        w.too_deep += 1;
                        continue;
                    }
                    let back = part.get(i + 1).map(|x| x.0).or(next).unwrap_or(DONE);
                    if let Some(top) = frames.last_mut() {
                        top.0 = back;
                    }
                    let before = path.len();
                    push_name(&mut path, &e.name)?;
                    crate::fs::try_push(&mut frames, (0, before))?;
                    w.frames_max = w.frames_max.max(frames.len());
                    down = true;
                    break;
                }
                FileType::File if is_temp_name(&e.name) => {
                    let before = path.len();
                    push_name(&mut path, &e.name)?;
                    let go_on = each(v, Step::File(&path));
                    path.truncate(before);
                    if !go_on {
                        return Ok(w);
                    }
                }
                _ => {}
            }
        }
        if !down {
            if let Some(top) = frames.last_mut() {
                top.0 = next.unwrap_or(DONE);
            }
        }
    }
    Ok(w)
}

/// Removes the unfinished temporary files of a read-write live volume (see the top).
pub fn clean(v: &mut Volume) -> Clean {
    clean_by(v, &mut |v, batch| v.remove_batch(batch))
}

/// `clean` with the batch removed by `remove` – the one point a batch leaves through.  The
/// cleanup is `Volume::remove_batch`; DESOFS TEST 36 also passes a removal "on paper" (the walk
/// and the batch without a transaction – their memory measured alone) and one that only
/// records the batches.
pub fn clean_by(v: &mut Volume, remove: &mut dyn FnMut(&mut Volume, &[String]) -> Result<(), FsError>) -> Clean {
    // Mutant (fs-mutants.sh): no cleanup at all.
    #[cfg(fs_mutant = "tmpnoclean")]
    {
        let _ = (v, remove);
        return Clean::default();
    }
    #[allow(unreachable_code)]
    let t0 = crate::time::uptime_ms();
    let mut c = Clean::default();
    if v.read_only_reason().is_some() || v.is_view() {
        return c;
    }
    let mut batch: Vec<String> = Vec::new();
    if batch.try_reserve(CLEAN_BATCH.min(32)).is_err() {
        c.stopped = Some(FsError::OutOfMemory);
        return c;
    }
    let mut bytes = 0usize;
    let mut stopped: Option<FsError> = None;
    // Removes the batch; the counters grow only when it was committed.
    let mut flush = |v: &mut Volume, batch: &mut Vec<String>, bytes: &mut usize, c: &mut Clean, stopped: &mut Option<FsError>| -> bool {
        if batch.is_empty() {
            return true;
        }
        match remove(v, batch) {
            Ok(()) => {
                c.removed += batch.len() as u64;
                c.batches += 1;
                batch.clear();
                *bytes = 0;
                true
            }
            Err(e) => {
                *stopped = Some(e);
                false
            }
        }
    };
    let r = walk(v, &mut |v, step| {
        let p = match step {
            // A heavy batch goes before the read (the read's blocks and page on top of it would
            // pass WALK_HEAP_MAX).
            Step::Read => return bytes <= READ_RESERVE || flush(v, &mut batch, &mut bytes, &mut c, &mut stopped),
            Step::File(p) => p,
        };
        c.found += 1;
        let cost = alloc_cost(p.len());
        if !batch.is_empty() && bytes.saturating_add(cost) > BATCH_BYTES && !flush(v, &mut batch, &mut bytes, &mut c, &mut stopped) {
            return false;
        }
        let mut s = String::new();
        if s.try_reserve(p.len()).is_err() || batch.try_reserve(1).is_err() {
            stopped = Some(FsError::OutOfMemory);
            return false;
        }
        s.push_str(p);
        batch.push(s);
        bytes += cost;
        c.batch_bytes_max = c.batch_bytes_max.max(bytes);
        if batch.len() >= CLEAN_BATCH {
            return flush(v, &mut batch, &mut bytes, &mut c, &mut stopped);
        }
        true
    });
    match r {
        Ok(w) => {
            c.too_deep = w.too_deep;
            c.frames_max = w.frames_max;
        }
        Err(e) => {
            stopped.get_or_insert(e);
        }
    }
    if stopped.is_none() {
        flush(v, &mut batch, &mut bytes, &mut c, &mut stopped);
    }
    c.stopped = stopped;
    c.ms = crate::time::uptime_ms().saturating_sub(t0);
    c
}

/// The temporary files of a volume and the subtrees too deep to walk, only counted (a read-only
/// volume is never cleaned).
pub fn scan(v: &mut Volume) -> Result<(u64, Walked), FsError> {
    let mut n = 0u64;
    let w = walk(v, &mut |_, step| {
        if let Step::File(_) = step {
            n += 1;
        }
        true
    })?;
    Ok((n, w))
}

/// The temporary files of a volume, only counted.
#[cfg(selftest)]
pub fn count(v: &mut Volume) -> Result<u64, FsError> {
    scan(v).map(|(n, _)| n)
}

/// The last mount's cleanup per disk (disks 0..64): removed, left behind, batches, ms, subtrees
/// too deep; and whether there was one (u64::MAX = none since boot).
static LAST_REMOVED: [AtomicU64; 64] = [const { AtomicU64::new(u64::MAX) }; 64];
static LAST_LEFT: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
static LAST_BATCHES: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
static LAST_MS: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
static LAST_DEEP: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];

/// The last mount's cleanup of `disk`: (removed, left behind, batches, ms).
pub fn last(disk: usize) -> Option<(u64, u64, u64, u64)> {
    let r = LAST_REMOVED.get(disk)?.load(Relaxed);
    (r != u64::MAX).then(|| (r, LAST_LEFT[disk].load(Relaxed), LAST_BATCHES[disk].load(Relaxed), LAST_MS[disk].load(Relaxed)))
}

/// Subtrees deeper than WALK_DEPTH seen by the last mount of `disk` (read-write or read-only).
pub fn last_too_deep(disk: usize) -> u64 {
    LAST_DEEP.get(disk).map(|d| d.load(Relaxed)).unwrap_or(0)
}

fn too_deep_line(disk: usize, n: u64) {
    if n > 0 {
        crate::serial_println!("[DESOFS] disk {}: temporary-file cleanup skipped {} subtrees deeper than {} levels", disk, n, WALK_DEPTH);
    }
}

/// After `Volume::mount` of `disk`, before it goes into the VFS: a read-write volume is cleaned
/// (one line on the serial console when there was anything to do, a warning when a batch was
/// refused or a subtree was too deep); a read-only one only counted.
pub fn after_mount(disk: usize, v: &mut Volume) {
    use crate::serial_println;
    if v.is_view() {
        return;
    }
    if v.read_only_reason().is_some() {
        if let Ok((n, w)) = scan(v) {
            if n > 0 {
                serial_println!("[DESOFS] disk {}: {} unfinished temporary files (read-only - not removed)", disk, n);
            }
            if let Some(d) = LAST_DEEP.get(disk) {
                d.store(w.too_deep, Relaxed);
            }
            too_deep_line(disk, w.too_deep);
        }
        return;
    }
    let c = clean(v);
    if let Some(i) = LAST_REMOVED.get(disk) {
        i.store(c.removed, Relaxed);
        LAST_LEFT[disk].store(c.found - c.removed, Relaxed);
        LAST_BATCHES[disk].store(c.batches, Relaxed);
        LAST_MS[disk].store(c.ms, Relaxed);
        LAST_DEEP[disk].store(c.too_deep, Relaxed);
    }
    if c.found > 0 {
        serial_println!("[DESOFS] disk {}: removed {} unfinished temporary files in {} batches ({} ms)", disk, c.removed, c.batches, c.ms);
    }
    if let Some(e) = &c.stopped {
        serial_println!("[DESOFS] disk {}: WARNING: cleanup of temporary files stopped ({}) - {} left for the next mount", disk, e, c.found - c.removed);
    }
    too_deep_line(disk, c.too_deep);
}
