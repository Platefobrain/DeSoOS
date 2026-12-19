// DESOFS TEST – write_atomic through power loss, and the cleanup of its unfinished temporary
// files (temp.rs).
//
// write_atomic (desolib) = a temporary file `.~<16 hex>.dsotmp` created next to the target,
// written in 64 KiB pieces (one commit each), then renamed over the target in one commit.  The
// kernel copy below does the same steps on a Volume.  The whole sequence is recorded once and
// cut by test_crash's three power-loss modes:
//   1. after every write and inside every superblock write (a torn superblock);
//   2. writes between two flushes in any order (12 random subsets per interval – sectors or
//      whole writes; everything flushed before stays);
//   3. a write or a flush failing at each position: write_atomic returns the FIRST error – the
//      failed step's own (a failed commit answers ReadOnly: the volume turned read-only), never
//      the removal of the temporary file – and says the temporary file may be left; whatever
//      part of the unflushed writes landed.  Where the two errors differ (a full volume, a
//      removal that fails with another error) the first one is the one returned.
// Every crash image is mounted read-write and cleaned exactly as at boot, then it must hold:
//   point                                   state after the mount (cleanup included)
//   before the temporary file is committed  target = old contents, no temporary file
//   after it, during / after the writes     target = old contents, the temporary file removed
//   during the rename's commit              target = old (temporary file removed) or new – nothing else
//   after the rename's commit               target = new contents, no temporary file
// (which one: the generation the image mounts with – before the rename's commit old, from it
// new), with exact counts (the stage-1 walk), no reachable block free in the allocator, every
// other file unchanged and, where the state can change, the same after a second mount.
// Cases: the target there or not, 0 B, 1 B, 64 KiB + 1 (two writes), 1 MiB (16 writes); the
// temporary file in another directory than the target (the rename moves it).  For 1 MiB the
// points of the 16 data commits are taken at their flushes only (every sector inside the rename's
// commit, as for the others), and of the failing positions only the rename's commit – the images
// would otherwise take minutes on a slow machine.  Every line gives its time.
//
// The cleanup itself: 100 temporary files in three directories next to look-alike names –
// removed in batches of 32 (4 transactions), the look-alikes kept; power loss in the middle of
// it (the next mount removes the rest); a volume where one transaction for all 100 would not
// fit but batches of 32 do; a volume where not even one batch fits (stopped with the volume
// still writable, everything removed once there is space); the mount the kernel does at start
// (fs::mount_disk) removes a temporary file before the volume is in the VFS.  Then (f–k):
//   f   70 levels of 255-byte names: the file 10 levels down removed, the one 70 down kept, one
//       subtree skipped, 65 frames; f2 the same on a read-only disk (only counted, the warning
//       kept, the walk alone within WALK_HEAP_MAX); f3 a second mount skips it again, moved up
//       it is cleaned;
//   g   300 subdirectories in one directory – at most 3 frames;
//   h/i the position to come back to: after a batch committed while the walk was below, after a
//       subdirectory that is the last entry of a page;
//   j   paths of ~15 KiB – batches of 2 by heap blocks; j2 a write error at the 3rd batch's commit
//       (only the 2 committed batches count, both files of the 3rd are there after a new mount); j3
//       no space for the 3rd batch, exactly the blocks of the removed filler come back; j4 the
//       worst shape for the memory (64 levels and a page of 255-byte names, the longest paths);
//   k   a removed file's blocks come back exactly at the next commit, not before (on the volume
//       and through the VFS).
// Memory (f, g, j, j4), each on a fresh copy of the image after the same warm-up: A the walk and the
// batch "on paper" (WALK_HEAP_MAX; the cache unchanged during it – else the measurement is not
// clean), B the transaction of the largest batch alone, C the whole cleanup within A + B.
// Exact free-block counts go through the same commit before each count (one byte written again
// to an anchor file), and the layout under them is checked, not assumed: another live node in
// the removed file's node-table block, the directory's blocks and the node table's depth unchanged.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::temp;
use super::test_crash::{attach, build, formatted, is_superblock, sectors, snapshot, Ev, Image, Log, Rng};
use super::test_write::{check, mount, pattern, same_as, walk_ok, write_all, Model, T};
use super::vol::Volume;
use crate::block;
use crate::fs::{FileSystem, FsError};

macro_rules! ensure {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            return Err(format!($($msg)*));
        }
    };
}

/// write_atomic's failure: the first error and whether the temporary file may be left.
#[derive(Debug)]
struct AtomicFail {
    error: FsError,
    temp_left: bool,
}

/// Steps write_atomic reports to `mark`: the temporary file created, the rename about to start.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Created,
    Renaming,
}

/// The kernel's copy of desolib's write_atomic (sdk/desolib/src/fs.rs) on a volume: create
/// `tmp`, write `data` in 64 KiB pieces, rename `tmp` over `target`.  On an error the
/// temporary file is removed as a best effort; the result is always the first error.
fn write_atomic<F: FileSystem>(v: &mut F, tmp: &str, target: &str, data: &[u8], mark: &mut dyn FnMut(&F, Step)) -> Result<(), AtomicFail> {
    let fail = |v: &mut F, error: FsError| {
        let temp_left = !matches!(v.remove(tmp), Ok(()) | Err(FsError::NotFound));
        AtomicFail { error, temp_left }
    };
    if let Err(e) = v.create(tmp) {
        return Err(fail(v, e));
    }
    mark(v, Step::Created);
    for (k, c) in data.chunks(64 * 1024).enumerate() {
        if let Err(e) = v.write(tmp, (k * 64 * 1024) as u64, c) {
            return Err(fail(v, e));
        }
    }
    mark(v, Step::Renaming);
    if let Err(e) = v.rename(tmp, target) {
        return Err(fail(v, e));
    }
    Ok(())
}

struct Case {
    name: &'static str,
    blocks: u64,
    old: Option<Vec<u8>>,
    new: Vec<u8>,
    tmp: &'static str,
    /// Every write point (false: the data commits at their flushes only).
    full: bool,
}

const TARGET: &str = "/d/f";

fn cases() -> Vec<Case> {
    alloc::vec![
        Case { name: "0 B over a file", blocks: 128, old: Some(pattern(3000, 1)), new: Vec::new(), tmp: "/d/.~00000000000000a0.dsotmp", full: true },
        Case { name: "1 B, no target before", blocks: 128, old: None, new: pattern(1, 2), tmp: "/d/.~00000000000000a1.dsotmp", full: true },
        Case { name: "1 B over a file, temporary file in another directory", blocks: 128, old: Some(pattern(5000, 3)), new: pattern(1, 4), tmp: "/t/.~00000000000000a2.dsotmp", full: true },
        Case { name: "64 KiB + 1 over a file", blocks: 256, old: Some(pattern(20000, 5)), new: pattern(65537, 6), tmp: "/d/.~00000000000000a3.dsotmp", full: true },
        Case { name: "1 MiB over 1 MiB", blocks: 1024, old: Some(pattern(1 << 20, 7)), new: pattern(1 << 20, 8), tmp: "/d/.~00000000000000a4.dsotmp", full: false },
        Case { name: "1 MiB, no target before", blocks: 1024, old: None, new: pattern(1 << 20, 9), tmp: "/d/.~00000000000000a5.dsotmp", full: false },
    ]
}

/// The volume before write_atomic (directories /d and /t, an unrelated /keep, the old target)
/// and the models before and after.
fn prepare(c: &Case) -> Result<(Image, Model, Model), String> {
    let img0 = formatted(c.blocks)?;
    let d = attach(&img0, c.blocks, BTreeMap::new(), None);
    let r = (|| -> Result<(Image, Model, Model), String> {
        let mut v = mount(d)?;
        let mut m = Model::new();
        for dir in ["/d", "/t"] {
            v.mkdir(dir).map_err(|e| format!("mkdir {}: {}", dir, e))?;
            m.insert(dir.into(), None);
        }
        v.create("/keep").map_err(|e| format!("create /keep: {}", e))?;
        write_all(&mut v, "/keep", 0, &pattern(700, 11))?;
        m.insert("/keep".into(), Some(pattern(700, 11)));
        if let Some(o) = &c.old {
            v.create(TARGET).map_err(|e| format!("create {}: {}", TARGET, e))?;
            write_all(&mut v, TARGET, 0, o)?;
            m.insert(TARGET.into(), Some(o.clone()));
        }
        drop(v);
        let mut after = m.clone();
        after.insert(TARGET.into(), Some(c.new.clone()));
        Ok((snapshot(d, c.blocks)?, m, after))
    })();
    block::remove(d);
    r
}

/// One recorded write_atomic: the log, the generations (start, temporary file committed,
/// rename committed) and where the rename's writes start in the log.
struct Run {
    ev: Vec<Ev>,
    g0: u64,
    g_create: u64,
    g_ren: u64,
    ren_ev: usize,
}

fn record(c: &Case, start: &Image, after: &Model) -> Result<Run, String> {
    let log = Rc::new(RefCell::new(Log::default()));
    let d = attach(start, c.blocks, BTreeMap::new(), Some(log.clone()));
    let r = (|| -> Result<Run, String> {
        let mut v = mount(d)?;
        let g0 = v.generation();
        let (mut g_create, mut ren_ev) = (0u64, 0usize);
        log.borrow_mut().on = true;
        let res = write_atomic(&mut v, c.tmp, TARGET, &c.new, &mut |v, s| match s {
            Step::Created => g_create = v.generation(),
            Step::Renaming => ren_ev = log.borrow().ev.len(),
        });
        log.borrow_mut().on = false;
        res.map_err(|e| format!("{}: write_atomic: {:?}", c.name, e))?;
        let g_ren = v.generation();
        let pieces = c.new.len().div_ceil(64 * 1024) as u64;
        ensure!(g_create == g0 + 1 && g_ren == g0 + 2 + pieces, "{}: generations {} -> {} -> {} for {} writes (one commit per step expected)", c.name, g0, g_create, g_ren, pieces);
        check(&mut v, d, after, c.name)?;
        let ev = core::mem::take(&mut log.borrow_mut().ev);
        Ok(Run { ev, g0, g_create, g_ren, ren_ev })
    })();
    block::remove(d);
    r
}

/// Mounts a crash image as at boot (cleanup included) and checks the table at the top.
/// Returns true for the new contents.
fn verify(start: &Image, blocks: u64, over: BTreeMap<u64, Vec<u8>>, run: &Run, before: &Model, after: &Model, again: bool, what: &str) -> Result<bool, String> {
    let d = attach(start, blocks, over, None);
    let r = (|| -> Result<bool, String> {
        walk_ok(d, what)?;
        let mut v = mount(d)?;
        ensure!(v.read_only_reason().is_none(), "{}: mounted read-only ({:?})", what, v.read_only_reason());
        let g = v.generation();
        ensure!(g >= run.g0 && g <= run.g_ren, "{}: generation {} outside {}..={}", what, g, run.g0, run.g_ren);
        let is_new = g >= run.g_ren;
        let tmp_there = g >= run.g_create && !is_new;
        let c = temp::clean(&mut v);
        ensure!(c.stopped.is_none() && c.found == tmp_there as u64 && c.removed == c.found && c.batches == tmp_there as u64, "{}: generation {} – cleanup {:?}, a temporary file expected: {}", what, g, c, tmp_there);
        let m = if is_new { after } else { before };
        check(&mut v, d, m, what)?;
        if again {
            drop(v);
            let mut v = mount(d)?;
            same_as(&mut v, m, what)?;
            ensure!(matches!(temp::count(&mut v), Ok(0)), "{}: a temporary file after the second mount", what);
        }
        Ok(is_new)
    })();
    block::remove(d);
    r
}

#[derive(Default)]
struct Count {
    images: usize,
    new: usize,
    torn: usize,
}

/// Mode 1: every write point (inside superblock writes every sector).
fn points(c: &Case, start: &Image, run: &Run, before: &Model, after: &Model, n: &mut Count) -> Result<(), String> {
    let sw = sectors(&run.ev);
    let ren_sw = sectors(&run.ev[..run.ren_ev]).len();
    let mut pts = alloc::vec![0usize];
    for i in 0..sw.len() {
        let end_of_call = i + 1 == sw.len() || sw[i + 1].call != sw[i].call;
        let flush_edge = i + 1 == sw.len() || sw[i + 1].epoch != sw[i].epoch;
        let wanted = c.full || i >= ren_sw || flush_edge;
        if wanted && (end_of_call || is_superblock(sw[i].lba)) {
            pts.push(i + 1);
        }
        if wanted && is_superblock(sw[i].lba) && !end_of_call {
            n.torn += 1;
        }
    }
    for p in pts {
        let over = build(start, &sw, |i| i < p);
        let edge = p == 0 || p == sw.len() || is_superblock(sw[p - 1].lba) || sw[p].epoch != sw[p - 1].epoch;
        let a = verify(start, c.blocks, over, run, before, after, edge, &format!("{}: crash after {} of {} sectors", c.name, p, sw.len()))?;
        n.images += 1;
        n.new += a as usize;
    }
    Ok(())
}

/// Mode 2: writes between two flushes in any order.
fn reorder(c: &Case, start: &Image, run: &Run, before: &Model, after: &Model, rng: &mut Rng, n: &mut Count) -> Result<(), String> {
    let sw = sectors(&run.ev);
    let ren_epoch = sectors(&run.ev[..run.ren_ev]).last().map(|s| s.epoch).unwrap_or(0);
    let epochs = sw.last().map(|s| s.epoch).unwrap_or(0);
    for e in 0..=epochs {
        if !sw.iter().any(|s| s.epoch == e) || (!c.full && e != 0 && e < ren_epoch) {
            continue;
        }
        for k in 0..12 {
            let coins: Vec<bool> = if k % 2 == 0 {
                sw.iter().map(|_| rng.next() & 1 == 1).collect()
            } else {
                let calls = sw.last().map(|s| s.call + 1).unwrap_or(0);
                let cc: Vec<bool> = (0..calls).map(|_| rng.next() & 1 == 1).collect();
                sw.iter().map(|s| cc[s.call as usize]).collect()
            };
            let over = build(start, &sw, |i| sw[i].epoch < e || (sw[i].epoch == e && coins[i]));
            let a = verify(start, c.blocks, over, run, before, after, k < 2, &format!("{}: interval {} draw {}", c.name, e, k))?;
            n.images += 1;
            n.new += a as usize;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Fails {
    runs: usize,
    in_writes: usize,
    images: usize,
    new: usize,
}

/// Mode 3: a write or a flush failing at each position of the sequence.
fn failures(c: &Case, start: &Image, run: &Run, before: &Model, after: &Model, rng: &mut Rng, n: &mut Fails) -> Result<(), String> {
    // A clean run: how many writes and flushes, and where each step starts.
    let log = Rc::new(RefCell::new(Log::default()));
    let d = attach(start, c.blocks, BTreeMap::new(), Some(log.clone()));
    let clean = (|| -> Result<(u64, u64, u64, u64), String> {
        let mut v = mount(d)?;
        let (w0, f0) = (log.borrow().writes, log.borrow().flushes);
        let (mut w_data, mut w_ren) = (0u64, 0u64);
        write_atomic(&mut v, c.tmp, TARGET, &c.new, &mut |_, s| match s {
            Step::Created => w_data = log.borrow().writes - w0,
            Step::Renaming => w_ren = log.borrow().writes - w0,
        })
        .map_err(|e| format!("{}: clean run: {:?}", c.name, e))?;
        let l = log.borrow();
        Ok((l.writes - w0, l.flushes - f0, w_data, w_ren))
    })();
    block::remove(d);
    let (nw, nf, w_data, w_ren) = clean?;
    for k in 0..(nw + nf) {
        let (fw, ff) = if k < nw { (k + 1, 0) } else { (0, k - nw + 1) };
        // 1 MiB: only the rename's commit (its writes and its two flushes) – the create and the
        // data commits have the same shape as in the smaller cases, which take every position.
        if !c.full && ((fw != 0 && fw <= w_ren) || (ff != 0 && ff + 2 <= nf)) {
            continue;
        }
        let in_writes = fw > w_data && fw <= w_ren;
        let label = if fw != 0 { format!("{}: write {} failing", c.name, fw) } else { format!("{}: flush {} failing", c.name, ff) };
        let log = Rc::new(RefCell::new(Log::default()));
        let d = attach(start, c.blocks, BTreeMap::new(), Some(log.clone()));
        let res = (|| -> Result<Vec<Ev>, String> {
            let mut v = mount(d)?;
            {
                let mut l = log.borrow_mut();
                l.fail_write = if fw != 0 { l.writes + fw } else { 0 };
                l.fail_flush = if ff != 0 { l.flushes + ff } else { 0 };
                l.on = true;
            }
            let r = write_atomic(&mut v, c.tmp, TARGET, &c.new, &mut |_, _| {});
            let Err(f) = r else { return Err(format!("{}: write_atomic succeeded", label)) };
            // A failed commit answers ReadOnly (Tx::fail – the volume turned read-only).
            ensure!(f.error == FsError::ReadOnly, "{}: the error returned is {:?}, not the failed step's own (ReadOnly)", label, f.error);
            ensure!(v.read_only_reason().is_some(), "{}: the volume is still writable", label);
            ensure!(f.temp_left, "{}: the temporary file could not be removed (read-only volume) but temp_left = false", label);
            let mut l = log.borrow_mut();
            l.on = false;
            Ok(core::mem::take(&mut l.ev))
        })();
        block::remove(d);
        let ev = res?;
        n.runs += 1;
        n.in_writes += in_writes as usize;
        let sw = sectors(&ev);
        let last = sw.last().map(|s| s.epoch).unwrap_or(0);
        for j in 0..(if c.full { 4 } else { 2 }) {
            let coins: Vec<bool> = match j {
                0 => sw.iter().map(|_| true).collect(),
                1 => sw.iter().map(|_| false).collect(),
                _ => sw.iter().map(|_| rng.next() & 1 == 1).collect(),
            };
            let over = build(start, &sw, |i| sw[i].epoch < last || coins[i]);
            let a = verify(start, c.blocks, over, run, before, after, j < 2, &format!("{} (landed: {})", label, j))?;
            n.images += 1;
            n.new += a as usize;
        }
    }
    Ok(())
}

/// Every case through `f`; the case's start image, models and recording are made once each.
fn each_case(mut f: impl FnMut(&Case, &Image, &Run, &Model, &Model) -> Result<(), String>) -> Result<usize, String> {
    let all = cases();
    for c in &all {
        let (start, before, after) = prepare(c)?;
        let run = record(c, &start, &after)?;
        f(c, &start, &run, &before, &after)?;
    }
    Ok(all.len())
}

/// A volume whose removals fail (another error than the step's) – the first error must win.
struct NoRemove<'a> {
    v: &'a mut Volume,
}

impl FileSystem for NoRemove<'_> {
    fn kind(&self) -> &'static str {
        "desofs"
    }
    fn source(&self) -> String {
        String::from("removals fail")
    }
    fn stat(&mut self, path: &str) -> crate::fs::Result<crate::fs::Metadata> {
        self.v.stat(path)
    }
    fn read_dir(&mut self, path: &str) -> crate::fs::Result<Vec<crate::fs::DirEntry>> {
        self.v.read_dir(path)
    }
    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> crate::fs::Result<usize> {
        self.v.read(path, offset, buf)
    }
    fn write(&mut self, path: &str, offset: u64, data: &[u8]) -> crate::fs::Result<usize> {
        self.v.write(path, offset, data)
    }
    fn truncate(&mut self, path: &str, size: u64) -> crate::fs::Result<()> {
        self.v.truncate(path, size)
    }
    fn create(&mut self, path: &str) -> crate::fs::Result<()> {
        self.v.create(path)
    }
    fn mkdir(&mut self, path: &str) -> crate::fs::Result<()> {
        self.v.mkdir(path)
    }
    fn remove(&mut self, _path: &str) -> crate::fs::Result<()> {
        Err(FsError::Busy)
    }
    fn rename(&mut self, from: &str, to: &str) -> crate::fs::Result<()> {
        self.v.rename(from, to)
    }
    fn stats(&mut self) -> Option<crate::fs::FsStats> {
        self.v.stats()
    }
    fn sync(&mut self) -> crate::fs::Result<()> {
        self.v.sync()
    }
}

/// The first error wins: on a full volume the write's NoSpace is returned – with the
/// temporary file removed (temp_left false), and with a removal that fails with another error
/// (Busy) too (temp_left true); the target untouched in both, the left file removed by the
/// next cleanup.
fn first_error() -> Result<(), String> {
    const B: u64 = 128;
    let img = formatted(B)?;
    let d = attach(&img, B, BTreeMap::new(), None);
    let r = (|| -> Result<(), String> {
        let mut v = mount(d)?;
        v.create("/f").map_err(|e| format!("create: {}", e))?;
        write_all(&mut v, "/f", 0, b"old")?;
        let big = pattern(1 << 20, 3);
        let r = write_atomic(&mut v, "/.~00000000000000b0.dsotmp", "/f", &big, &mut |_, _| {});
        ensure!(matches!(&r, Err(AtomicFail { error: FsError::NoSpace, temp_left: false })), "full volume: {:?}", r);
        ensure!(matches!(temp::count(&mut v), Ok(0)), "full volume: the temporary file was not removed");
        let r = write_atomic(&mut NoRemove { v: &mut v }, "/.~00000000000000b1.dsotmp", "/f", &big, &mut |_, _| {});
        ensure!(matches!(&r, Err(AtomicFail { error: FsError::NoSpace, temp_left: true })), "full volume, the removal failing: {:?} (want the first error, NoSpace, and temp_left)", r);
        ensure!(super::test_write::read_all(&mut v, "/f")? == b"old", "the target changed");
        let c = temp::clean(&mut v);
        ensure!(c.removed == 1 && c.stopped.is_none(), "the left temporary file: {:?}", c);
        Ok(())
    })();
    block::remove(d);
    r
}

// ---------------- 33. write_atomic: power loss at every write ----------------

pub fn t_atomic_points() -> T {
    let t0 = crate::time::uptime_ms();
    let mut n = Count::default();
    let cases = each_case(|c, start, run, before, after| points(c, start, run, before, after, &mut n))?;
    ensure!(n.new > 0 && n.new < n.images, "{} images, {} new – both states must occur", n.images, n.new);
    Ok(format!("write_atomic in {} cases (target there or not, 0 B, 1 B, 64 KiB + 1, 1 MiB, the temporary file in another directory): crash after every write and inside every superblock write ({} torn) = {} images; each mounts read-write, the cleanup removes the temporary file exactly when it was committed and not renamed, the target holds the old or the new contents whole ({} new) by the generation, exact counts, the rest unchanged ({} ms)", cases, n.torn, n.images, n.new, crate::time::uptime_ms() - t0))
}

// ---------------- 34. write_atomic: writes reordered ----------------

pub fn t_atomic_reorder() -> T {
    let t0 = crate::time::uptime_ms();
    let mut n = Count::default();
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let cases = each_case(|c, start, run, before, after| reorder(c, start, run, before, after, &mut rng, &mut n))?;
    ensure!(n.new > 0 && n.new < n.images, "{} images, {} new – both states must occur", n.images, n.new);
    Ok(format!("write_atomic in {} cases: 12 random subsets per flush interval (sectors / whole writes, everything flushed before kept) = {} images: after the mount and its cleanup the old or the new contents ({} new), never a mix, no temporary file ({} ms)", cases, n.images, n.new, crate::time::uptime_ms() - t0))
}

// ---------------- 35. write_atomic: write / flush errors ----------------

pub fn t_atomic_failures() -> T {
    let t0 = crate::time::uptime_ms();
    first_error()?;
    let mut n = Fails::default();
    let mut rng = Rng(0x9FB2_1C65_1E98_DF25);
    let cases = each_case(|c, start, run, before, after| failures(c, start, run, before, after, &mut rng, &mut n))?;
    ensure!(n.in_writes > 0, "no failure inside the data writes");
    Ok(format!("the first error wins (a full volume: NoSpace with the temporary file removed, and with a removal failing as Busy: NoSpace and temp_left); write_atomic in {} cases, a write or flush failing at each position ({} runs, {} inside the data writes): the failed step's error is returned (ReadOnly – the volume turned read-only), the removal of the temporary file fails and temp_left = true; {} images of what may have landed – each mounts read-write, the cleanup removes the temporary file, old or new contents ({} new) ({} ms)", cases, n.runs, n.in_writes, n.images, n.new, crate::time::uptime_ms() - t0))
}

// ---------------- 36. the cleanup of temporary files ----------------

/// A temporary name with the number `i` in its digits.
fn temp_path(dir: &str, i: u64) -> String {
    format!("{}/.~{:016x}.dsotmp", if dir == "/" { "" } else { dir }, 0x5EED_0000_0000_0000u64 | (i * 0x9E37_79B9 & 0xFFFF_FFFF))
}

/// Look-alike names that are not temporary files (they must stay).
const DECOYS: [&str; 6] = [
    "/.~0123456789abcdeg.dsotmp",
    "/.~0123456789ABCDEF.dsotmp",
    "/a/x.dsotmp",
    "/c/.~0123456789abcde.dsotmp",
    "/.~0123456789abcdef.dsotmp.old",
    "/.~00000000000000aa.dsotmp/inside",
];

/// A volume with 100 temporary files (40 in /, 35 in /a/b, 25 in /c), the look-alikes and the
/// directory named like a temporary file; the model without the temporary files and the paths of
/// the temporary files.
fn orphans(blocks: u64) -> Result<(Image, Model, Vec<String>), String> {
    let img0 = formatted(blocks)?;
    let d = attach(&img0, blocks, BTreeMap::new(), None);
    let r = (|| -> Result<(Image, Model, Vec<String>), String> {
        let mut v = mount(d)?;
        let mut m = Model::new();
        for dir in ["/a", "/a/b", "/c", "/.~00000000000000aa.dsotmp"] {
            v.mkdir(dir).map_err(|e| format!("mkdir {}: {}", dir, e))?;
            m.insert(dir.into(), None);
        }
        for (k, p) in DECOYS.iter().enumerate() {
            v.create(p).map_err(|e| format!("create {}: {}", p, e))?;
            write_all(&mut v, p, 0, &pattern(10 + k, 50 + k as u32))?;
            m.insert((*p).into(), Some(pattern(10 + k, 50 + k as u32)));
        }
        let mut tmps = Vec::new();
        for i in 0..100u64 {
            let dir = if i < 40 { "/" } else if i < 75 { "/a/b" } else { "/c" };
            let p = temp_path(dir, i);
            v.create(&p).map_err(|e| format!("create {}: {}", p, e))?;
            if i % 10 == 0 {
                write_all(&mut v, &p, 0, &pattern(5000, i as u32))?;
            }
            tmps.push(p);
        }
        drop(v);
        Ok((snapshot(d, blocks)?, m, tmps))
    })();
    block::remove(d);
    r
}

pub fn t_cleanup() -> T {
    let t0 = crate::time::uptime_ms();
    const BLOCKS: u64 = 1024;
    let (start, model, tmps) = orphans(BLOCKS)?;
    // a. All removed in batches of 32, the look-alikes kept.
    let d = attach(&start, BLOCKS, BTreeMap::new(), None);
    let a = (|| -> Result<u64, String> {
        let mut v = mount(d)?;
        ensure!(matches!(temp::count(&mut v), Ok(100)), "count before: {:?}", temp::count(&mut v));
        let g = v.generation();
        let c = temp::clean(&mut v);
        ensure!(c.stopped.is_none() && c.found == 100 && c.removed == 100 && c.batches == 4, "cleanup: {:?} (want 100 removed in 4 batches)", c);
        ensure!(v.generation() == g + 4, "4 batches, {} commits", v.generation() - g);
        check(&mut v, d, &model, "after the cleanup")?;
        let again = temp::clean(&mut v);
        ensure!(again.found == 0 && again.batches == 0, "a second cleanup found {}", again.found);
        Ok(c.ms)
    })();
    block::remove(d);
    let ms = a?;
    // b. Power loss in the middle of it: every write point.
    let log = Rc::new(RefCell::new(Log::default()));
    let d = attach(&start, BLOCKS, BTreeMap::new(), Some(log.clone()));
    let rec = (|| -> Result<(Vec<Ev>, u64), String> {
        let mut v = mount(d)?;
        let g0 = v.generation();
        log.borrow_mut().on = true;
        let c = temp::clean(&mut v);
        log.borrow_mut().on = false;
        ensure!(c.removed == 100 && c.batches == 4, "recorded cleanup: {:?}", c);
        Ok((core::mem::take(&mut log.borrow_mut().ev), g0))
    })();
    block::remove(d);
    let (ev, g0) = rec?;
    let sw = sectors(&ev);
    let mut pts = alloc::vec![0usize];
    for i in 0..sw.len() {
        let end_of_call = i + 1 == sw.len() || sw[i + 1].call != sw[i].call;
        if end_of_call || is_superblock(sw[i].lba) {
            pts.push(i + 1);
        }
    }
    let mut images = 0;
    let mut partial = 0;
    for p in pts {
        let what = format!("cleanup crashed after {} of {} sectors", p, sw.len());
        let d = attach(&start, BLOCKS, build(&start, &sw, |i| i < p), None);
        let r = (|| -> Result<bool, String> {
            walk_ok(d, &what)?;
            let mut v = mount(d)?;
            let done = (v.generation() - g0).min(4);
            let left = 100 - (done * 32).min(100);
            ensure!(matches!(temp::count(&mut v), Ok(n) if n == left), "{}: {} batches committed, {:?} temporary files left (want {})", what, done, temp::count(&mut v), left);
            let c = temp::clean(&mut v);
            ensure!(c.stopped.is_none() && c.removed == left, "{}: the next cleanup {:?} (want {} removed)", what, c, left);
            check(&mut v, d, &model, &what)?;
            Ok(done > 0 && done < 4)
        })();
        block::remove(d);
        partial += r? as usize;
        images += 1;
    }
    ensure!(partial > 0, "no crash image between two batches");
    // c. One transaction for all 100 does not fit, batches of 32 do.
    let d = attach(&start, BLOCKS, BTreeMap::new(), None);
    let c_res = (|| -> Result<(u64, u64, u64), String> {
        let mut v = mount(d)?;
        let need_all = v.remove_batch_need(&tmps).map_err(|e| format!("bound: {}", e))?;
        let mut each: Vec<u64> = Vec::new();
        for p in &tmps {
            each.push(v.remove_batch_need(core::slice::from_ref(p)).map_err(|e| format!("bound: {}", e))? - 1);
        }
        each.sort_unstable();
        let need_32 = each.iter().rev().take(32).sum::<u64>() + 1;
        let free = v.free_blocks();
        ensure!(need_32 <= free && free < need_all, "the volume does not fit the case: free {}, one batch of 32 needs {}, all 100 at once {}", free, need_32, need_all);
        let c = temp::clean(&mut v);
        ensure!(c.stopped.is_none() && c.removed == 100 && c.batches == 4, "with {} free blocks (all at once needs {}): {:?}", free, need_all, c);
        check(&mut v, d, &model, "batches where one transaction would not fit")?;
        Ok((free, need_32, need_all))
    })();
    block::remove(d);
    let (free, need_32, need_all) = c_res?;
    // d. Not even one batch fits: stopped, the volume still writable, removed once there is space.
    let d = attach(&start, BLOCKS, BTreeMap::new(), None);
    let d_res = (|| -> Result<u64, String> {
        let mut v = mount(d)?;
        // Below the smallest batch of 32 the walk could make.
        let mut each: Vec<u64> = Vec::new();
        for p in &tmps {
            each.push(v.remove_batch_need(core::slice::from_ref(p)).map_err(|e| format!("bound: {}", e))? - 1);
        }
        each.sort_unstable();
        let need_min = each.iter().take(32).sum::<u64>() + 1;
        v.create("/fill").map_err(|e| format!("create /fill: {}", e))?;
        let mut off = 0u64;
        while v.free_blocks() >= need_min {
            match v.write("/fill", off, &pattern(4096, off as u32)) {
                Ok(_) => off += 4096,
                Err(FsError::NoSpace) => break,
                Err(e) => return Err(format!("fill: {}", e)),
            }
        }
        let left_free = v.free_blocks();
        let c = temp::clean(&mut v);
        ensure!(c.stopped == Some(FsError::NoSpace) && c.removed == 0, "{} free blocks (no batch fits): {:?}", left_free, c);
        ensure!(v.read_only_reason().is_none(), "a refused batch turned the volume read-only");
        ensure!(matches!(temp::count(&mut v), Ok(100)), "temporary files after the refused batch: {:?}", temp::count(&mut v));
        v.remove("/fill").map_err(|e| format!("remove /fill: {}", e))?;
        // The blocks /fill dropped are still in the older superblock's tree: one more commit frees them.
        v.mkdir("/x").map_err(|e| format!("mkdir /x: {}", e))?;
        v.remove("/x").map_err(|e| format!("remove /x: {}", e))?;
        let c = temp::clean(&mut v);
        ensure!(c.stopped.is_none() && c.removed == 100, "after space was freed: {:?}", c);
        check(&mut v, d, &model, "after a refused batch")?;
        Ok(left_free)
    })();
    block::remove(d);
    let low = d_res?;
    // e. Through the mount the kernel does at start (fs::mount_disk): one temporary file and a
    // look-alike – the file removed before the volume is in the VFS, the look-alike kept.
    let d = super::test_write::formatted(256)?;
    let e_res = (|| -> Result<(), String> {
        {
            let mut v = mount(d)?;
            for (p, data) in [("/.~fedcba9876543210.dsotmp", &b"unfinished"[..]), (DECOYS[0], &b"kept"[..])] {
                v.create(p).map_err(|e| format!("create {}: {}", p, e))?;
                write_all(&mut v, p, 0, data)?;
            }
        }
        let m = crate::fs::mount_disk(d, "/mt-tmp");
        ensure!(m == crate::fs::DiskMount::DeSoFs(None), "mount_disk: {:?}", m);
        let gone = crate::fs::stat("/mt-tmp/.~fedcba9876543210.dsotmp").is_err();
        let kept = crate::fs::read_file("/mt-tmp/.~0123456789abcdeg.dsotmp").map(|b| b == b"kept").unwrap_or(false);
        let last = temp::last(d);
        let _ = crate::fs::unmount("/mt-tmp");
        let _ = crate::fs::remove("/mt-tmp");
        ensure!(gone && kept && matches!(last, Some((1, 0, 1, _))), "mount_disk: temporary file gone {}, look-alike kept {}, the cleanup {:?}", gone, kept, last);
        Ok(())
    })();
    block::remove(d);
    e_res?;
    let t1 = crate::time::uptime_ms();
    let fk = cases_fk()?;
    Ok(format!(
        "100 temporary files in 3 directories next to 6 look-alike names and a directory named like one: removed in 4 batches of at most 32 ({} ms), the look-alikes kept, a second cleanup finds none; power loss at every write point of the cleanup ({} images, {} between two batches) – the next mount removes exactly the rest; {} free blocks: batches of 32 (bound {}) work where one transaction for all 100 (bound {}) would not; {} free blocks: not even one batch fits – stopped with no space, the volume still writable, all removed once space was freed; the kernel's mount at start (fs::mount_disk) removes a temporary file before the volume is in the VFS and keeps a look-alike ({} ms); {} ({} ms)",
        ms, images, partial, free, need_32, need_all, low, t1 - t0, fk, crate::time::uptime_ms() - t1
    ))
}

// ---------------- 36, cases f–k: the walk's memory and depth, batches in bytes, free blocks ----------------

use crate::memory::heapacct;

/// A name of exactly 255 bytes: `tag`, a number, filler.
fn long_name(tag: char, i: usize) -> String {
    let mut s = format!("{}{:04}", tag, i);
    while s.len() < 255 {
        s.push('x');
    }
    s
}

fn join(dir: &str, name: &str) -> String {
    if dir == "/" { format!("/{}", name) } else { format!("{}/{}", dir, name) }
}

/// `levels` directories one inside the other under `top`; the path at each level (index 0 = the
/// first level below `top`).
fn chain(v: &mut Volume, top: &str, levels: usize, long: bool, m: &mut Model) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::from(top);
    for k in 0..levels {
        cur = join(&cur, &if long { long_name('d', k) } else { format!("l{}", k) });
        v.mkdir(&cur).map_err(|e| format!("mkdir level {}: {}", k + 1, e))?;
        m.insert(cur.clone(), None);
        out.push(cur.clone());
    }
    Ok(out)
}

/// An empty temporary file at `p` (not in the model – it must go).
fn make_temp(v: &mut Volume, p: &str) -> Result<(), String> {
    v.create(p).map_err(|e| format!("create {}: {}", p, e))
}

/// A kept file at `p` with a little contents, in the model.
fn make_kept(v: &mut Volume, p: &str, k: usize, m: &mut Model) -> Result<(), String> {
    v.create(p).map_err(|e| format!("create {}: {}", p, e))?;
    write_all(v, p, 0, &pattern(20 + k, 700 + k as u32))?;
    m.insert(p.into(), Some(pattern(20 + k, 700 + k as u32)));
    Ok(())
}

/// The commit used where free blocks are compared: the same byte written again over the same
/// one-byte file – the same change every time (the same blocks copied, no new node; mkdir +
/// rmdir would take a node number that may lie in another node-table block each time).
fn anchor(v: &mut Volume) -> Result<(), String> {
    v.write("/.anchor", 0, b"a").map(|_| ()).map_err(|e| format!("anchor commit: {}", e))
}

fn anchor_make(v: &mut Volume, m: &mut Model) -> Result<(), String> {
    v.create("/.anchor").map_err(|e| format!("create /.anchor: {}", e))?;
    anchor(v)?;
    m.insert("/.anchor".into(), Some(b"a".to_vec()));
    Ok(())
}

/// The walk and the batch alone: a cleanup "on paper" (no transaction) after a warm-up one that
/// put every block it reads into the cache; heapacct's rise (the peak of this task's heap) during
/// the measured one; the cache must not change in it (else the number would be the cache's).
fn mem_walk(v: &mut Volume) -> Result<(temp::Clean, u64), String> {
    let _ = temp::clean_by(v, &mut |_, _| Ok(()));
    let (i0, e0) = (v.cache.stats.inserts, v.cache.stats.evictions);
    heapacct::scope_begin();
    let c = temp::clean_by(v, &mut |_, _| Ok(()));
    let s = heapacct::scope_read();
    ensure!(v.cache.stats.inserts == i0 && v.cache.stats.evictions == e0, "measurement not clean: the cache took {} and dropped {} blocks during it", v.cache.stats.inserts - i0, v.cache.stats.evictions - e0);
    ensure!(s.run <= 0, "the walk left {} B behind", s.run);
    Ok((c, s.rise))
}

/// The walk alone (temp::scan – what a read-only mount does), measured the same way.
fn mem_scan(v: &mut Volume) -> Result<((u64, temp::Walked), u64), String> {
    let _ = temp::scan(v);
    let (i0, e0) = (v.cache.stats.inserts, v.cache.stats.evictions);
    heapacct::scope_begin();
    let r = temp::scan(v);
    let s = heapacct::scope_read();
    let r = r.map_err(|e| format!("scan: {}", e))?;
    ensure!(v.cache.stats.inserts == i0 && v.cache.stats.evictions == e0, "measurement not clean: the cache took {} and dropped {} blocks during the scan", v.cache.stats.inserts - i0, v.cache.stats.evictions - e0);
    ensure!(s.run <= 0, "the scan left {} B behind", s.run);
    Ok((r, s.rise))
}

/// The memory of a cleanup in three measurements, each on a fresh copy of `img` after the same
/// warm-up: A the walk and the batch (on paper), B the transaction of the largest batch alone,
/// C the whole cleanup; A within WALK_HEAP_MAX, B within its blocks, C within A + B.  Returns C's
/// cleanup and a line.
/// A RAM disk holding `img` – its writes take no heap (the power-loss disk of test_crash keeps
/// every written sector in a heap map, which a heap measurement would count as the cleanup's).
fn ram_copy(img: &Image, blocks: u64) -> Result<usize, String> {
    let d = super::test_write::new_disk(blocks);
    for (i, b) in img.iter().enumerate() {
        if !b.is_empty() {
            if let Err(e) = block::write(d, i as u64 * super::test_crash::SECTORS_PER_BLOCK, b) {
                block::remove(d);
                return Err(format!("copy of the image: {}", e));
            }
        }
    }
    Ok(d)
}

fn memory(img: &Image, blocks: u64) -> Result<(temp::Clean, String), String> {
    // A.
    let d = ram_copy(img, blocks)?;
    let a = (|| -> Result<(temp::Clean, u64), String> { mem_walk(&mut mount(d)?) })();
    block::remove(d);
    let (ca, a) = a?;
    ensure!(a <= temp::WALK_HEAP_MAX, "the walk and the batch took {} B (limit {}; {} frames, {} B in a batch at most)", a, temp::WALK_HEAP_MAX, ca.frames_max, ca.batch_bytes_max);
    // B.
    let d = ram_copy(img, blocks)?;
    let b = (|| -> Result<(u64, u64), String> {
        let mut v = mount(d)?;
        let mut batches: Vec<Vec<String>> = Vec::new();
        let _ = temp::clean_by(&mut v, &mut |_, b| {
            batches.push(b.to_vec());
            Ok(())
        });
        let mut best: (u64, Vec<String>) = (0, Vec::new());
        for b in batches {
            let n = v.remove_batch_need(&b).map_err(|e| format!("bound: {}", e))?;
            if n > best.0 {
                best = (n, b);
            }
        }
        if best.1.is_empty() {
            return Ok((0, 0));
        }
        let _ = temp::clean_by(&mut v, &mut |_, _| Ok(()));
        let e0 = v.cache.stats.evictions;
        heapacct::scope_begin();
        let r = v.remove_batch(&best.1);
        let s = heapacct::scope_read();
        r.map_err(|e| format!("the largest batch alone: {}", e))?;
        ensure!(v.cache.stats.evictions == e0, "measurement not clean: the cache dropped {} blocks during the transaction", v.cache.stats.evictions - e0);
        ensure!(s.rise <= best.0 * 4096 * 2 + 16 * 1024, "the transaction of the largest batch (bound {} blocks) took {} B", best.0, s.rise);
        Ok((best.0, s.rise))
    })();
    block::remove(d);
    let (tx_blocks, b) = b?;
    // C.
    let d = ram_copy(img, blocks)?;
    // Where the peak came from: the heap the walk held when the batch that raised the peak
    // began, and that batch's transaction on top of it (heapacct's run and rise around it).
    let mut at_peak = (0i64, 0i64);
    // The heap the volume keeps between batches (Volume::state_heap) after each batch: the
    // dropped lists must not grow with the number of batches.
    let mut state: Vec<(u64, u64)> = Vec::new();
    let c = (|| -> Result<(temp::Clean, u64), String> {
        let mut v = mount(d)?;
        let _ = temp::clean_by(&mut v, &mut |_, _| Ok(()));
        let e0 = v.cache.stats.evictions;
        heapacct::scope_begin();
        let c = temp::clean_by(&mut v, &mut |v, b| {
            let s0 = heapacct::scope_read();
            let r = v.remove_batch(b);
            let s1 = heapacct::scope_read();
            if s1.rise > s0.rise {
                at_peak = (s0.run, s1.rise as i64 - s0.run);
            }
            if r.is_ok() && state.try_reserve(1).is_ok() {
                state.push(v.state_heap());
            }
            r
        });
        let s = heapacct::scope_read();
        ensure!(v.cache.stats.evictions == e0, "measurement not clean: the cache dropped {} blocks during the cleanup", v.cache.stats.evictions - e0);
        Ok((c, s.rise))
    })();
    block::remove(d);
    let (cc, all) = c?;
    // While a batch is removed the walk holds at most 73 KiB (temp.rs: the path, a full batch,
    // the frames and a page – no read blocks); the transaction comes on top, and 8 KiB is the
    // budget for what the volume keeps between batches (the lists of blocks the last commit
    // dropped, free node numbers) – measurement B starts without it.
    let walk_at_peak = at_peak.0.max(0) as u64;
    ensure!(walk_at_peak <= (73 + 4) * 1024, "when the batch that made the peak began the walk held {} B (want at most 73 KiB + 4 KiB)", walk_at_peak);
    let limit = a.max(73 * 1024) + b + 8 * 1024;
    ensure!(all <= limit, "the whole cleanup took {} B, more than {} B (the walk and the batch {} B, the transaction {} B; at the peak the walk held {} B and a batch's transaction {} B on top)", all, limit, a, b, at_peak.0, at_peak.1);
    let (first, max) = (state.first().copied().unwrap_or((0, 0)), state.iter().fold((0, 0), |m, s| (m.0.max(s.0), m.1.max(s.1))));
    ensure!(max.0 <= first.0 + 1024 && max.0 + max.1 <= 8 * 1024, "the volume's heap between batches grew: dropped lists {} B after the first batch, up to {} B; free node numbers up to {} B (want the lists flat, all within the 8 KiB budget)", first.0, max.0, max.1);
    Ok((cc, format!("memory: walk + batch {} B, transaction {} B ({} blocks), whole {} B (the walk {} B at the peak batch; the volume between batches: dropped lists {}..{} B, free node numbers up to {} B)", a, b, tx_blocks, all, walk_at_peak, first.0, max.0, max.1)))
}

/// The COW balance of commits, from Volume::last_commit: after every commit free = free before
/// − allocated + freed, and freed = what the commit before dropped (old copies of metadata, the
/// old root block, removed files' blocks – nothing lost, nothing back twice).
struct Bal {
    f: u64,
    d: u64,
}

impl Bal {
    /// Right after a commit.
    fn new(v: &Volume) -> Bal {
        Bal { f: v.free_blocks(), d: v.last_commit().1 }
    }

    /// After the next commit: its (allocated, dropped).
    fn step(&mut self, v: &Volume, what: &str) -> Result<(u64, u64), String> {
        let (a, d, fr) = v.last_commit();
        let f = v.free_blocks();
        ensure!(fr == self.d && f + a == self.f + fr, "{}: COW balance - free {} -> {}, allocated {}, freed {} (the commit before dropped {})", what, self.f, f, a, fr, self.d);
        self.f = f;
        self.d = d;
        Ok((a, d))
    }
}

/// A removal frees net exactly the file's blocks: the old copies of metadata it dropped equal
/// the new copies it wrote.
fn removal(a: u64, d: u64, fb: u64, what: &str) -> Result<(), String> {
    ensure!(d >= a && d - a == fb, "{}: the removal dropped {} blocks and allocated {} - net {}, want the file's {}", what, d, a, d as i64 - a as i64, fb);
    Ok(())
}

/// The layout conditions under an exact count of free blocks, checked: another live node in the
/// node-table block of `file`, another entry in its directory.  Returns (node-table block,
/// directory blocks, node-table depth) to compare after the removal.
fn layout_before(v: &mut Volume, file: &str, keep: &str) -> Result<(u64, u64, u8), String> {
    let nf = v.node_number(file).map_err(|e| format!("node of {}: {}", file, e))?;
    let nk = v.node_number(keep).map_err(|e| format!("node of {}: {}", keep, e))?;
    ensure!(nf / super::layout::NODES_PER_BLOCK == nk / super::layout::NODES_PER_BLOCK, "the layout does not fit the case: node {} of {} and node {} of {} lie in different node-table blocks", nf, file, nk, keep);
    let (dir, _) = crate::fs::split_parent(file);
    let dir = if dir.is_empty() { "/" } else { dir };
    let entries = v.read_dir(dir).map_err(|e| format!("read_dir {}: {}", dir, e))?.len();
    ensure!(entries >= 2, "the layout does not fit the case: {} has {} entries", dir, entries);
    let db = v.dir_blocks(dir).map_err(|e| format!("blocks of {}: {}", dir, e))?;
    Ok((nf / super::layout::NODES_PER_BLOCK, db, v.node_table_depth()))
}

/// After the removal of `file`: `keep` still there with its node in the same block, the
/// directory with the same blocks, the node table as deep.
fn layout_after(v: &mut Volume, file: &str, keep: &str, before: (u64, u64, u8)) -> Result<(), String> {
    let nk = v.node_number(keep).map_err(|e| format!("node of {}: {}", keep, e))?;
    let (dir, _) = crate::fs::split_parent(file);
    let dir = if dir.is_empty() { "/" } else { dir };
    let db = v.dir_blocks(dir).map_err(|e| format!("blocks of {}: {}", dir, e))?;
    ensure!(nk / super::layout::NODES_PER_BLOCK == before.0 && db == before.1 && v.node_table_depth() == before.2, "the layout changed under the count: node-table block {} -> {}, blocks of {} {} -> {}, node-table depth {} -> {}", before.0, nk / super::layout::NODES_PER_BLOCK, dir, before.1, db, before.2, v.node_table_depth());
    Ok(())
}

/// A sibling of `file` (created right before it) whose node lies in the same node-table block;
/// up to 15 tries (the block holds 15 nodes).  Returns the sibling's path.
fn sibling(v: &mut Volume, dir: &str, file: &str, data: &[u8], m: &mut Model) -> Result<String, String> {
    for k in 0..super::layout::NODES_PER_BLOCK as usize {
        let keep = join(dir, &format!("keep{}", k));
        make_kept(v, &keep, k, m)?;
        v.create(file).map_err(|e| format!("create {}: {}", file, e))?;
        let nf = v.node_number(file).map_err(|e| format!("node: {}", e))?;
        let nk = v.node_number(&keep).map_err(|e| format!("node: {}", e))?;
        if nf / super::layout::NODES_PER_BLOCK == nk / super::layout::NODES_PER_BLOCK {
            write_all(v, file, 0, data)?;
            return Ok(keep);
        }
        v.remove(file).map_err(|e| format!("remove {}: {}", file, e))?;
    }
    Err(format!("the layout does not fit the case: no sibling of {} in its node-table block after 15 tries", file))
}

/// f, f2, f3 – a chain of 70 directories with 255-byte names.
fn case_depth() -> Result<String, String> {
    const BLOCKS: u64 = 1024;
    let img0 = formatted(BLOCKS)?;
    let d = attach(&img0, BLOCKS, BTreeMap::new(), None);
    let setup = (|| -> Result<(Image, Model, Vec<String>, String, String), String> {
        let mut v = mount(d)?;
        let mut m = Model::new();
        let lv = chain(&mut v, "/", 70, true, &mut m)?;
        let t10 = temp_path(&lv[9], 1);
        let t70 = temp_path(&lv[69], 2);
        make_temp(&mut v, &t10)?;
        make_temp(&mut v, &t70)?;
        m.insert(t70.clone(), Some(Vec::new()));
        make_kept(&mut v, &join(&lv[69], ".~0123456789abcdeg.dsotmp"), 1, &mut m)?;
        drop(v);
        Ok((snapshot(d, BLOCKS)?, m, lv, t10, t70))
    })();
    block::remove(d);
    let (img, model, lv, t10, t70) = setup?;
    // f: the cleanup (C of the memory measurement is the real one).
    let (c, mem) = memory(&img, BLOCKS)?;
    ensure!(c.stopped.is_none() && c.found == 1 && c.removed == 1 && c.too_deep == 1 && c.frames_max == temp::WALK_DEPTH.saturating_add(1), "{:?} (want the file 10 levels down removed, 1 subtree skipped, {} frames)", c, temp::WALK_DEPTH.saturating_add(1));
    let d = attach(&img, BLOCKS, BTreeMap::new(), None);
    let f3 = (|| -> Result<(), String> {
        {
            let mut v = mount(d)?;
            let c = temp::clean(&mut v);
            ensure!(c.removed == 1 && c.too_deep == 1, "cleanup: {:?}", c);
            ensure!(v.stat(&t10).is_err(), "{} not removed", t10);
            check(&mut v, d, &model, "after the cleanup of the deep chain")?;
        }
        // f3: a second mount – the same subtree skipped, the file 70 levels down still there.
        {
            let mut v = mount(d)?;
            let c = temp::clean(&mut v);
            ensure!(c.found == 0 && c.too_deep == 1 && v.stat(&t70).is_ok(), "second mount: {:?}, the file 70 levels down there: {}", c, v.stat(&t70).is_ok());
            // Moved up: level 65 (the root of the skipped subtree) under level 4 – the file is 10
            // levels down now.
            let up = join(&lv[3], "up");
            v.rename(&lv[64], &up).map_err(|e| format!("rename level 65 up: {}", e))?;
        }
        {
            let mut v = mount(d)?;
            let c = temp::clean(&mut v);
            ensure!(c.stopped.is_none() && c.removed == 1 && c.too_deep == 0, "after the directory was moved up: {:?} (want the file removed, nothing skipped)", c);
        }
        Ok(())
    })();
    block::remove(d);
    f3.map_err(|e| format!("f3 second mount: {}", e))?;
    // f2: a read-only disk – only counted, the warning kept; the walk alone within the limit.
    let mut ro = Log::default();
    ro.read_only = true;
    let log = Rc::new(RefCell::new(ro));
    let d = attach(&img, BLOCKS, BTreeMap::new(), Some(log));
    let f2 = (|| -> Result<u64, String> {
        let mut v = mount(d)?;
        ensure!(v.read_only_reason().is_some(), "the volume on a read-only disk is writable");
        let ((n, w), rise) = mem_scan(&mut v)?;
        ensure!(n == 1 && w.too_deep == 1 && w.frames_max == temp::WALK_DEPTH.saturating_add(1), "scan: {} temporary files, {:?} (want 1 and 1 subtree)", n, w);
        ensure!(rise <= temp::WALK_HEAP_MAX, "the walk alone took {} B (limit {})", rise, temp::WALK_HEAP_MAX);
        ensure!(d < 64, "disk number {} outside the table of the last mounts", d);
        temp::after_mount(d, &mut v);
        ensure!(temp::last_too_deep(d) == 1, "after a read-only mount the skipped subtrees are {} (want 1)", temp::last_too_deep(d));
        Ok(rise)
    })();
    block::remove(d);
    let walk_rise = f2.map_err(|e| format!("f2 read-only: {}", e))?;
    Ok(format!("f: 70 levels of 255-byte names – the file 10 levels down removed, 1 subtree skipped, {} frames, {}; f2: read-only – counted (1, 1 subtree), the walk alone {} B; f3: a second mount skips the same subtree, moved up it is cleaned", temp::WALK_DEPTH.saturating_add(1), mem, walk_rise))
}

/// g – 300 subdirectories in one directory.
fn case_wide() -> Result<String, String> {
    const BLOCKS: u64 = 2048;
    let img0 = formatted(BLOCKS)?;
    let d = attach(&img0, BLOCKS, BTreeMap::new(), None);
    let setup = (|| -> Result<(Image, Model), String> {
        let mut v = mount(d)?;
        let mut m = Model::new();
        v.mkdir("/w").map_err(|e| format!("mkdir /w: {}", e))?;
        m.insert("/w".into(), None);
        for i in 0..3 {
            make_temp(&mut v, &temp_path("/w", 900 + i))?;
        }
        for i in 0..300u64 {
            let s = format!("/w/s{:03}", i);
            v.mkdir(&s).map_err(|e| format!("mkdir {}: {}", s, e))?;
            m.insert(s.clone(), None);
            if i % 10 == 0 {
                make_temp(&mut v, &temp_path(&s, i))?;
            }
        }
        for i in 0..3 {
            make_temp(&mut v, &temp_path("/w", 950 + i))?;
        }
        make_kept(&mut v, "/w/x.dsotmp", 2, &mut m)?;
        drop(v);
        Ok((snapshot(d, BLOCKS)?, m))
    })();
    block::remove(d);
    let (img, model) = setup?;
    let (c, mem) = memory(&img, BLOCKS)?;
    ensure!(c.stopped.is_none() && c.found == 36 && c.removed == 36 && c.too_deep == 0 && c.frames_max <= 3, "{:?} (want 36 removed, at most 3 frames)", c);
    let d = attach(&img, BLOCKS, BTreeMap::new(), None);
    let r = (|| -> Result<(), String> {
        let mut v = mount(d)?;
        let c = temp::clean(&mut v);
        ensure!(c.removed == 36, "cleanup: {:?}", c);
        check(&mut v, d, &model, "after the cleanup of 300 subdirectories")
    })();
    block::remove(d);
    r?;
    Ok(format!("g: 300 subdirectories – 36 removed with at most {} frames, {}", c.frames_max, mem))
}

/// h, i – the position to come back to: after removals in the same directory, and after a
/// subdirectory that is the last entry of a page.
fn case_back() -> Result<String, String> {
    const BLOCKS: u64 = 1024;
    let img0 = formatted(BLOCKS)?;
    let d = attach(&img0, BLOCKS, BTreeMap::new(), None);
    let setup = (|| -> Result<(Image, Model), String> {
        let mut v = mount(d)?;
        let mut m = Model::new();
        // h: 3 before /h/sub, 40 inside (a batch committed while the walk is down there), 3 after.
        v.mkdir("/h").map_err(|e| format!("mkdir /h: {}", e))?;
        m.insert("/h".into(), None);
        for i in 0..3 {
            make_temp(&mut v, &temp_path("/h", 300 + i))?;
        }
        v.mkdir("/h/sub").map_err(|e| format!("mkdir /h/sub: {}", e))?;
        m.insert("/h/sub".into(), None);
        for i in 0..40 {
            make_temp(&mut v, &temp_path("/h/sub", 400 + i))?;
        }
        for i in 0..3 {
            make_temp(&mut v, &temp_path("/h", 500 + i))?;
        }
        // i: 31 files, then /i/z as the 32nd entry – the last of the walk's second page (16
        // entries a page) – then 5 temporary files on the next page.
        v.mkdir("/i").map_err(|e| format!("mkdir /i: {}", e))?;
        m.insert("/i".into(), None);
        for k in 0..31 {
            make_kept(&mut v, &format!("/i/n{:02}", k), k, &mut m)?;
        }
        v.mkdir("/i/z").map_err(|e| format!("mkdir /i/z: {}", e))?;
        m.insert("/i/z".into(), None);
        make_temp(&mut v, &temp_path("/i/z", 600))?;
        for i in 0..5 {
            make_temp(&mut v, &temp_path("/i", 700 + i))?;
        }
        let (part, next) = v.read_dir_at("/i", 0, 32).map_err(|e| format!("read_dir_at /i: {}", e))?;
        ensure!(part.len() == 32 && part[31].1.name == "z" && next.is_some(), "the layout does not fit the case: the first page of /i has {} entries, the last {:?}", part.len(), part.last().map(|x| x.1.name.clone()));
        drop(v);
        Ok((snapshot(d, BLOCKS)?, m))
    })();
    block::remove(d);
    let (img, model) = setup?;
    let d = attach(&img, BLOCKS, BTreeMap::new(), None);
    let r = (|| -> Result<temp::Clean, String> {
        let mut v = mount(d)?;
        let c = temp::clean(&mut v);
        ensure!(c.stopped.is_none() && c.found == 52 && c.removed == 52, "{:?} (want 46 from /h and 6 from /i removed)", c);
        check(&mut v, d, &model, "after the cleanup of /h and /i")?;
        Ok(c)
    })();
    block::remove(d);
    let c = r?;
    Ok(format!("h: a batch committed while the walk was below /h – the 3 files after /h/sub still found; i: /i/z the last entry of a page – the next page found; 52 removed in {} batches", c.batches))
}

/// j, j2, j3 – paths of ~15 KiB: batches in bytes, a write error and no space in the middle.
fn case_bytes() -> Result<String, String> {
    const BLOCKS: u64 = 1024;
    let img0 = formatted(BLOCKS)?;
    let d = attach(&img0, BLOCKS, BTreeMap::new(), None);
    let setup = (|| -> Result<(Image, Model, Vec<String>), String> {
        let mut v = mount(d)?;
        let mut m = Model::new();
        let lv = chain(&mut v, "/", 60, true, &mut m)?;
        let mut t = Vec::new();
        for i in 0..40 {
            let p = temp_path(&lv[59], 800 + i);
            make_temp(&mut v, &p)?;
            t.push(p);
        }
        make_kept(&mut v, &join(&lv[59], "x.dsotmp"), 3, &mut m)?;
        drop(v);
        Ok((snapshot(d, BLOCKS)?, m, t))
    })();
    block::remove(d);
    let (img, model, t) = setup?;
    // j.
    let (c, mem) = memory(&img, BLOCKS)?;
    let per = t[0].len();
    // A path of ~15 KiB is a 16 KiB heap block: two of them fill a batch.
    ensure!(c.stopped.is_none() && c.removed == 40 && c.batches == 20 && c.batch_bytes_max <= temp::BATCH_BYTES && c.batch_bytes_max == 2 * per.next_power_of_two(), "{:?} (paths of {} B: want 20 batches of 2, at most {} B of heap blocks)", c, per, temp::BATCH_BYTES);
    // j2: a write error at the commit of the 3rd batch.  First a clean run: every commit is two
    // flushes (else the failing position below would not be the 3rd batch's).
    let log = Rc::new(RefCell::new(Log::default()));
    let d = attach(&img, BLOCKS, BTreeMap::new(), Some(log.clone()));
    let per_commit = (|| -> Result<(), String> {
        let mut v = mount(d)?;
        let f0 = log.borrow().flushes;
        let c = temp::clean(&mut v);
        let fl = log.borrow().flushes - f0;
        ensure!(c.batches == 20 && fl == 2 * c.batches, "the test does not fit: {} flushes for {} batches", fl, c.batches);
        Ok(())
    })();
    block::remove(d);
    per_commit.map_err(|e| format!("j2 write error: {}", e))?;
    let log = Rc::new(RefCell::new(Log::default()));
    let d = attach(&img, BLOCKS, BTreeMap::new(), Some(log.clone()));
    let failed = (|| -> Result<Vec<Ev>, String> {
        let mut v = mount(d)?;
        {
            let mut l = log.borrow_mut();
            l.fail_flush = l.flushes + 2 * 2 + 1;
            l.on = true;
        }
        let c = temp::clean(&mut v);
        ensure!(c.stopped == Some(FsError::ReadOnly) && c.removed == 4 && c.batches == 2, "{:?} (want stopped read-only, 4 removed in 2 committed batches)", c);
        let mut l = log.borrow_mut();
        l.on = false;
        Ok(core::mem::take(&mut l.ev))
    })();
    block::remove(d);
    let ev = failed.map_err(|e| format!("j2 write error: {}", e))?;
    let sw = sectors(&ev);
    let last = sw.last().map(|s| s.epoch).unwrap_or(0);
    for (j, what) in ["everything written landed", "the unflushed writes lost"].iter().enumerate() {
        let over = build(&img, &sw, |i| j == 0 || sw[i].epoch < last);
        let d = attach(&img, BLOCKS, over, None);
        let r = (|| -> Result<(), String> {
            walk_ok(d, what)?;
            let mut v = mount(d)?;
            for (k, p) in t.iter().enumerate().take(6) {
                ensure!(v.stat(p).is_ok() == (k >= 4), "{}: temporary file {} of the {} batch {}", what, k, if k < 4 { "committed" } else { "failed" }, if k < 4 { "still there" } else { "gone" });
            }
            ensure!(matches!(temp::count(&mut v), Ok(36)), "{}: {:?} temporary files left (want 36)", what, temp::count(&mut v));
            let c = temp::clean(&mut v);
            ensure!(c.stopped.is_none() && c.removed == 36 && c.batches == 18, "{}: the next cleanup {:?}", what, c);
            check(&mut v, d, &model, what)
        })();
        block::remove(d);
        r.map_err(|e| format!("j2 write error: {}", e))?;
    }
    // j3: no space for the 3rd batch – 5 long paths (batches 1 and 2 of 2, the 3rd starts with the
    // 5th) and 31 short ones in /b (the 3rd batch fills up to 32 with them: a large bound).
    let j3 = (|| -> Result<String, String> {
        let img0 = formatted(BLOCKS)?;
        let d = attach(&img0, BLOCKS, BTreeMap::new(), None);
        let r = (|| -> Result<String, String> {
            let mut v = mount(d)?;
            let mut m = Model::new();
            anchor_make(&mut v, &mut m)?;
            let lv = chain(&mut v, "/", 60, true, &mut m)?;
            let mut t = Vec::new();
            for i in 0..5 {
                let p = temp_path(&lv[59], 860 + i);
                make_temp(&mut v, &p)?;
                t.push(p);
            }
            v.mkdir("/b").map_err(|e| format!("mkdir /b: {}", e))?;
            m.insert("/b".into(), None);
            for i in 0..31 {
                make_temp(&mut v, &temp_path("/b", 870 + i))?;
            }
            // The batches the cleanup will make, and their bounds.
            let mut batches: Vec<Vec<String>> = Vec::new();
            let _ = temp::clean_by(&mut v, &mut |_, b| {
                batches.push(b.to_vec());
                Ok(())
            });
            ensure!(batches.len() >= 3 && batches[0].len() == 2 && batches[1].len() == 2, "the layout does not fit the case: batches of {:?}", batches.iter().map(|b| b.len()).collect::<Vec<_>>());
            let need1 = v.remove_batch_need(&batches[0]).map_err(|e| format!("bound: {}", e))?;
            let need2 = v.remove_batch_need(&batches[1]).map_err(|e| format!("bound: {}", e))?;
            let need3 = v.remove_batch_need(&batches[2]).map_err(|e| format!("bound: {}", e))?;
            // Filled until the 3rd batch does not fit, the first two still do.
            let keep = sibling(&mut v, "/", "/fill", &[], &mut m)?;
            let mut off = 0u64;
            // 40 blocks below the 3rd batch's bound: the first two batches may give back a few.
            while v.free_blocks() + 40 >= need3 {
                let len = if v.free_blocks() > need3 + 100 { 64 * 1024 } else { 4096 };
                match v.write("/fill", off, &pattern(len, off as u32)) {
                    Ok(_) => off += len as u64,
                    Err(FsError::NoSpace) => break,
                    Err(e) => return Err(format!("fill: {}", e)),
                }
            }
            anchor(&mut v)?;
            let free_a = v.free_blocks();
            ensure!(need1.max(need2) <= free_a && free_a < need3, "the layout does not fit the case: {} free, batches need {}, {}, {}", free_a, need1, need2, need3);
            let c = temp::clean(&mut v);
            ensure!(c.stopped == Some(FsError::NoSpace) && c.removed == 4 && c.batches == 2, "{} free, batches need {}/{}/{}: {:?} (want stopped with no space after 2 committed batches)", free_a, need1, need2, need3, c);
            ensure!(v.read_only_reason().is_none(), "a refused batch turned the volume read-only");
            for (k, p) in t.iter().enumerate() {
                ensure!(v.stat(p).is_ok() == (k >= 4), "temporary file {} {}", k, if k < 4 { "of a committed batch still there" } else { "of the refused batch gone" });
            }
            // The cause: freeing /fill gives exactly its blocks, enough for the 3rd batch.
            anchor(&mut v)?;
            let free_c = v.free_blocks();
            ensure!(free_c < need3, "after the refused batch {} free – the 3rd batch (bound {}) would have fitted", free_c, need3);
            let mut bal = Bal::new(&v);
            let before = layout_before(&mut v, "/fill", &keep)?;
            let fb = v.file_blocks("/fill").map_err(|e| format!("blocks of /fill: {}", e))?;
            v.remove("/fill").map_err(|e| format!("remove /fill: {}", e))?;
            let (ar, dr) = bal.step(&v, "remove /fill")?;
            removal(ar, dr, fb, "remove /fill")?;
            layout_after(&mut v, "/fill", &keep, before)?;
            anchor(&mut v)?;
            bal.step(&v, "the commit after remove /fill")?;
            let free_b = v.free_blocks();
            ensure!(free_b == free_c + fb && free_b >= need3, "after removing /fill ({} blocks): {} free, want {} + {} = {} and at least {}", fb, free_b, free_c, fb, free_c + fb, need3);
            let c = temp::clean(&mut v);
            ensure!(c.stopped.is_none() && c.removed == 32, "after space was freed: {:?} (want the 32 left removed)", c);
            check(&mut v, d, &m, "after the refused 3rd batch")?;
            Ok(format!("j3: {} free – batches 1, 2 (bound {}, {}) committed, the 3rd (bound {}) refused with no space; /fill removed: exactly +{} blocks, then the rest removed", free_a, need1, need2, need3, fb))
        })();
        block::remove(d);
        r
    })();
    let j3 = j3.map_err(|e| format!("j3 no space: {}", e))?;
    // j4: the worst moment for the memory (temp.rs) – the deepest level walked (64) with 255-byte
    // names all the way, read while the batch is as heavy as it may be before a read: two
    // temporary files met on the way down (levels 25 and 40, listed before the next level –
    // heap blocks of 8 and 16 KiB = READ_RESERVE, not more); there two pages of 255-byte names
    // and then two temporary files with the longest paths (32 KiB blocks: a batch of one each).
    let img0 = formatted(BLOCKS)?;
    let d = attach(&img0, BLOCKS, BTreeMap::new(), None);
    let setup = (|| -> Result<(Image, usize), String> {
        let mut v = mount(d)?;
        let mut m = Model::new();
        let mut cur = String::from("/");
        let mut early = 0usize;
        for k in 0..temp::WALK_DEPTH.min(64) {
            cur = join(&cur, &long_name('d', k));
            v.mkdir(&cur).map_err(|e| format!("mkdir level {}: {}", k + 1, e))?;
            if k == 24 || k == 39 {
                let t = temp_path(&cur, 980 + k as u64);
                early += if t.len() <= 32 * 1024 { t.len().max(16).next_power_of_two() } else { t.len() };
                make_temp(&mut v, &t)?;
            }
        }
        for k in 0..32 {
            make_kept(&mut v, &join(&cur, &long_name('n', k)), k, &mut m)?;
        }
        for i in 0..2 {
            make_temp(&mut v, &temp_path(&cur, 990 + i))?;
        }
        drop(v);
        Ok((snapshot(d, BLOCKS)?, early))
    })();
    block::remove(d);
    let (img4, early) = setup.map_err(|e| format!("j4 worst shape: {}", e))?;
    ensure!(early == temp::READ_RESERVE, "j4 worst shape: the layout does not fit the case: the files met on the way down weigh {} B, want READ_RESERVE ({} B)", early, temp::READ_RESERVE);
    let (c4, mem4) = memory(&img4, BLOCKS).map_err(|e| format!("j4 worst shape: {}", e))?;
    ensure!(c4.stopped.is_none() && c4.removed == 4 && c4.batches == 3 && c4.too_deep == 0 && c4.frames_max == temp::WALK_DEPTH.saturating_add(1), "j4 worst shape: {:?} (want the 4 files removed in 3 batches: the two from the way down, then one per deepest file)", c4);
    Ok(format!("j: paths of {} B – 20 batches of 2 ({} B at most), {}; j2: a write error at the 3rd batch's commit – 4 removed in 2 batches, after a new mount both files of the 3rd batch are there (whatever landed), the next cleanup removes 36; {}; j4 the worst moment (a batch of READ_RESERVE while pages of 255-byte names are read 64 levels down, then paths of 32 KiB blocks – one per batch): {}", per, c.batch_bytes_max, mem, j3, mem4))
}

/// k – a removed file's blocks come back exactly at the next commit (the mechanism under the
/// free-block counts of renametest and FILE TEST 10): on the volume and through the VFS.
fn case_free() -> Result<String, String> {
    const BLOCKS: u64 = 1024;
    let data = pattern(64 * 4096, 77);
    // On the volume.
    let d = super::test_write::formatted(BLOCKS)?;
    let r = (|| -> Result<u64, String> {
        let mut v = mount(d)?;
        let mut m = Model::new();
        anchor_make(&mut v, &mut m)?;
        anchor(&mut v)?;
        v.mkdir("/k").map_err(|e| format!("mkdir /k: {}", e))?;
        let keep = sibling(&mut v, "/k", "/k/file", &data, &mut m)?;
        anchor(&mut v)?;
        let mut bal = Bal::new(&v);
        let before = layout_before(&mut v, "/k/file", &keep)?;
        let f0 = v.free_blocks();
        let fb = v.file_blocks("/k/file").map_err(|e| format!("blocks: {}", e))?;
        v.remove("/k/file").map_err(|e| format!("remove: {}", e))?;
        let (ar, dr) = bal.step(&v, "remove")?;
        removal(ar, dr, fb, "remove")?;
        let f1 = v.free_blocks();
        ensure!(f1 < f0 + fb, "the blocks of the removed file came back at once ({} -> {}, the file {} blocks)", f0, f1, fb);
        layout_after(&mut v, "/k/file", &keep, before)?;
        anchor(&mut v)?;
        bal.step(&v, "the next commit")?;
        let f2 = v.free_blocks();
        ensure!(f2 == f0 + fb, "after the next commit {} free, want {} + {} = {}", f2, f0, fb, f0 + fb);
        anchor(&mut v)?;
        bal.step(&v, "one more commit")?;
        let f3 = v.free_blocks();
        ensure!(f3 == f2, "one more commit: {} -> {} free (nothing more should come back)", f2, f3);
        Ok(fb)
    })();
    block::remove(d);
    let fb = r?;
    // Through the VFS (fs::write / fs::remove – the path renametest's calls take).
    let d = super::test_write::formatted(BLOCKS)?;
    let at = "/mt-free";
    let r = (|| -> Result<(), String> {
        ensure!(crate::fs::mount_disk(d, at) == crate::fs::DiskMount::DeSoFs(None), "mount_disk {}", at);
        let p = |s: &str| format!("{}{}", at, s);
        let anchor_vfs = || crate::fs::write(&p("/.anchor"), 0, b"a").map(|_| ()).map_err(|e| format!("anchor commit: {}", e));
        crate::fs::create(&p("/.anchor")).map_err(|e| format!("create anchor: {}", e))?;
        anchor_vfs()?;
        anchor_vfs()?;
        crate::fs::mkdir(&p("/k")).map_err(|e| format!("mkdir: {}", e))?;
        let mut keep = String::new();
        for k in 0..super::layout::NODES_PER_BLOCK as usize {
            let kp = format!("/k/keep{}", k);
            crate::fs::write_file(&p(&kp), b"keep").map_err(|e| format!("keep: {}", e))?;
            crate::fs::create(&p("/k/file")).map_err(|e| format!("create: {}", e))?;
            let mut same = false;
            crate::fs::with_desofs_at(at, &mut |v| {
                same = matches!((v.node_number("/k/file"), v.node_number(&kp)), (Ok(a), Ok(b)) if a / super::layout::NODES_PER_BLOCK == b / super::layout::NODES_PER_BLOCK);
            });
            if same {
                keep = kp;
                break;
            }
            crate::fs::remove(&p("/k/file")).map_err(|e| format!("remove: {}", e))?;
        }
        ensure!(!keep.is_empty(), "the layout does not fit the case: no sibling in the node-table block of /k/file");
        for (k, c) in data.chunks(64 * 1024).enumerate() {
            crate::fs::write(&p("/k/file"), (k * 64 * 1024) as u64, c).map_err(|e| format!("write: {}", e))?;
        }
        anchor_vfs()?;
        let mut res: Result<(u64, u64, (u64, u64, u8), Bal), String> = Err(String::from("no volume"));
        crate::fs::with_desofs_at(at, &mut |v| {
            res = (|| -> Result<(u64, u64, (u64, u64, u8), Bal), String> { Ok((v.free_blocks(), v.file_blocks("/k/file").map_err(|e| format!("blocks: {}", e))?, layout_before(v, "/k/file", &keep)?, Bal::new(v))) })();
        });
        let (f0, fb, before, mut bal) = res?;
        crate::fs::remove(&p("/k/file")).map_err(|e| format!("remove: {}", e))?;
        let mut f1 = 0;
        let mut after: Result<(), String> = Err(String::from("no volume"));
        crate::fs::with_desofs_at(at, &mut |v| {
            f1 = v.free_blocks();
            after = (|| -> Result<(), String> {
                let (ar, dr) = bal.step(v, "remove")?;
                removal(ar, dr, fb, "remove")?;
                layout_after(v, "/k/file", &keep, before)
            })();
        });
        after?;
        ensure!(f1 < f0 + fb, "through the VFS the blocks came back at once ({} -> {})", f0, f1);
        anchor_vfs()?;
        let mut f2 = 0;
        let mut st: Result<(u64, u64), String> = Err(String::from("no volume"));
        crate::fs::with_desofs_at(at, &mut |v| {
            f2 = v.free_blocks();
            st = bal.step(v, "the next commit");
        });
        st?;
        ensure!(f2 == f0 + fb, "through the VFS after the next commit {} free, want {} + {} = {}", f2, f0, fb, f0 + fb);
        anchor_vfs()?;
        let mut f3 = 0;
        let mut st: Result<(u64, u64), String> = Err(String::from("no volume"));
        crate::fs::with_desofs_at(at, &mut |v| {
            f3 = v.free_blocks();
            st = bal.step(v, "one more commit");
        });
        st?;
        ensure!(f3 == f2, "through the VFS one more commit: {} -> {}", f2, f3);
        Ok(())
    })();
    let _ = crate::fs::unmount(at);
    let _ = crate::fs::remove(at);
    block::remove(d);
    r.map_err(|e| format!("through the VFS: {}", e))?;
    Ok(format!("k: a removed file of {} blocks – not free right after the removal, exactly +{} at the next commit, nothing more at the one after (the node-table block shared, the directory's blocks and the node table unchanged – checked; the COW balance of every commit exact, the removal net the file's blocks); the same through the VFS", fb, fb))
}

// ---------------- 36, case l: removing a large file – memory not growing with the file ----------------

/// The removal of `file` (its sibling `keep` in its node-table block) measured: warm-up (the
/// pointer blocks the removal walks read into the cache by file_blocks), heapacct's rise of the
/// removal itself with the cache unchanged by reads, the COW balance, and after the next commit
/// exactly +the file's blocks.  Returns (rise, blocks).
fn unlink_measured(v: &mut Volume, file: &str, keep: &str, what: &str) -> Result<(u64, u64), String> {
    let before = layout_before(v, file, keep)?;
    let fb = v.file_blocks(file).map_err(|e| format!("{}: blocks: {}", what, e))?;
    let f0 = v.free_blocks();
    let st = v.cache.stats;
    let (i0, e0) = (st.inserts - st.commit_inserts, st.evictions);
    let mut bal = Bal::new(v);
    heapacct::scope_begin();
    let r = v.remove(file);
    let s = heapacct::scope_read();
    r.map_err(|e| format!("{}: remove: {}", what, e))?;
    let st = v.cache.stats;
    ensure!(st.evictions == e0 && st.inserts - st.commit_inserts == i0, "{}: measurement not clean: the cache took {} blocks by reads and dropped {} during the removal", what, st.inserts - st.commit_inserts - i0, st.evictions - e0);
    let (ar, dr) = bal.step(v, what)?;
    removal(ar, dr, fb, what)?;
    ensure!(v.pending_trees_len() == 1 && v.pending_tree_blocks() == fb, "{}: {} subtrees ({} blocks) wait for the next commit, want the file's one ({} blocks)", what, v.pending_trees_len(), v.pending_tree_blocks(), fb);
    layout_after(v, file, keep, before)?;
    anchor(v)?;
    bal.step(v, &format!("{}: the next commit", what))?;
    ensure!(v.free_blocks() == f0 + fb, "{}: after the next commit {} free, want {} + {} = {}", what, v.free_blocks(), f0, fb, f0 + fb);
    Ok((s.rise, fb))
}

/// l1 – the memory of a removal does not depend on the file's size (1 MiB and 8 MiB).
fn l_unlink() -> Result<String, String> {
    const BLOCKS: u64 = 4096;
    let d = super::test_write::formatted(BLOCKS)?;
    let r = (|| -> Result<String, String> {
        let mut v = mount(d)?;
        let mut m = Model::new();
        anchor_make(&mut v, &mut m)?;
        let mut got = Vec::new();
        for (i, mib) in [1usize, 8].into_iter().enumerate() {
            let dir = format!("/l{}", mib);
            v.mkdir(&dir).map_err(|e| format!("mkdir {}: {}", dir, e))?;
            m.insert(dir.clone(), None);
            let file = join(&dir, "file");
            let keep = sibling(&mut v, &dir, &file, &pattern(mib << 20, 900 + i as u32), &mut m)?;
            anchor(&mut v)?;
            got.push(unlink_measured(&mut v, &file, &keep, &format!("{} MiB", mib))?);
        }
        let ((r1, b1), (r8, b8)) = (got[0], got[1]);
        // The quota of SYS_UNLINK (abi.toml, checked by MEM TEST's control C) as the upper bound.
        ensure!(r8 <= r1 + 4096 && r1 <= 64 * 1024 && r8 <= 64 * 1024, "the removal of 8 MiB took {} B, of 1 MiB {} B (want the same within 4 KiB, both at most 64 KiB - the quota of unlink)", r8, r1);
        check(&mut v, d, &m, "after the removals")?;
        Ok(format!("l1: removal of 1 MiB ({} blocks) {} B, of 8 MiB ({} blocks) {} B; exact +blocks at the next commit", b1, r1, b8, r8))
    })();
    block::remove(d);
    r
}

/// The l2 setup: a file of 2 MiB, snapshot s1, 1 MiB more (younger than s1), the next commit.
/// Returns (the file's sibling, blocks younger than s1, all its blocks).
fn snap_setup(v: &mut Volume, m: &mut Model) -> Result<(String, u64, u64), String> {
    anchor_make(v, m)?;
    v.mkdir("/s").map_err(|e| format!("mkdir /s: {}", e))?;
    m.insert("/s".into(), None);
    let keep = sibling(v, "/s", "/s/f", &pattern(2 << 20, 31), m)?;
    v.snapshot_create("s1")?;
    write_all(v, "/s/f", 2 << 20, &pattern(1 << 20, 32))?;
    anchor(v)?;
    let young = v.file_blocks_after("/s/f", v.newest_snap()).map_err(|e| format!("blocks after s1: {}", e))?;
    let all = v.file_blocks("/s/f").map_err(|e| format!("blocks: {}", e))?;
    ensure!(young > 0 && young < all, "the layout does not fit the case: {} of {} blocks younger than s1", young, all);
    Ok((keep, young, all))
}

/// The snapshot s1 still holds the file's first 2 MiB.
fn s1_intact(d: usize) -> Result<(), String> {
    let mut s1 = Volume::mount_snapshot(d, "s1")?;
    let got = super::test_write::read_all(&mut s1, "/s/f")?;
    ensure!(got == pattern(2 << 20, 31), "snapshot s1: the file is not the 2 MiB it held ({} B)", got.len());
    Ok(())
}

/// l2 – snapshots: the removal drops only the blocks younger than s1 (a TreeDrop with s1 frozen
/// in it); (a) nothing changes before the next commit; (b) s2 created / s1 deleted first.
fn l_snap(variant: u8) -> Result<String, String> {
    const BLOCKS: u64 = 4096;
    let d = super::test_write::formatted(BLOCKS)?;
    let r = (|| -> Result<String, String> {
        let mut v = mount(d)?;
        let mut m = Model::new();
        let (_keep, young, all) = snap_setup(&mut v, &mut m)?;
        let mut bal = Bal::new(&v);
        v.remove("/s/f").map_err(|e| format!("remove: {}", e))?;
        bal.step(&v, "remove")?;
        ensure!(v.pending_trees_len() == 1 && v.pending_tree_blocks() == young, "after the removal {} subtrees of {} blocks wait, want 1 of the {} blocks younger than s1", v.pending_trees_len(), v.pending_tree_blocks(), young);
        let out = match variant {
            0 => {
                anchor(&mut v)?;
                bal.step(&v, "the next commit")?;
                s1_intact(d)?;
                format!("l2a: {} of {} blocks younger than s1 dropped as one subtree, freed exactly at the next commit, s1 intact", young, all)
            }
            1 => {
                // A newer snapshot before the next commit: that commit frees the subtree by s1
                // (frozen in it) – s2 would keep every block of the file.
                v.snapshot_create("s2")?;
                bal.step(&v, "the commit of snapshot s2")?;
                ensure!(v.pending_trees_len() == 0, "after the commit of s2 {} subtrees still wait", v.pending_trees_len());
                let mut s2 = Volume::mount_snapshot(d, "s2")?;
                ensure!(s2.stat("/s/f").is_err(), "snapshot s2 holds the removed file");
                drop(s2);
                s1_intact(d)?;
                anchor(&mut v)?;
                bal.step(&v, "the commit after s2")?;
                format!("l2b s2: the commit of a newer snapshot frees the {} blocks by s1, s2 without the file, s1 intact", young)
            }
            _ => {
                // s1 deleted before the next commit: commit, then the map from a fresh walk
                // (rescan) – no subtree may wait after it (it would be freed again over blocks
                // given out since) and nothing may be counted twice.
                v.snapshot_delete("s1")?;
                ensure!(v.pending_trees_len() == 0, "after rescan {} subtrees still wait (they would be freed again)", v.pending_trees_len());
                ensure!(v.pending_free_bad() == 0, "after rescan {} pending blocks are free in the map", v.pending_free_bad());
                let w = v.walk_free()?;
                ensure!(v.free_blocks() == v.map_free() && v.free_blocks() == w, "after rescan {} free, {} by the map, {} by a fresh walk", v.free_blocks(), v.map_free(), w);
                // New blocks over the freed ones, then two commits: nothing given out may be freed.
                v.create("/s/g").map_err(|e| format!("create /s/g: {}", e))?;
                write_all(&mut v, "/s/g", 0, &pattern(2 << 20, 33))?;
                m.insert("/s/g".into(), Some(pattern(2 << 20, 33)));
                m.remove("/s/f");
                anchor(&mut v)?;
                anchor(&mut v)?;
                let w = v.walk_free()?;
                ensure!(v.free_blocks() == w, "after a new file and two commits {} free, {} by a fresh walk", v.free_blocks(), w);
                ensure!(super::test_write::read_all(&mut v, "/s/g")? == pattern(2 << 20, 33), "the new file over the freed blocks is damaged");
                format!("l2b s1 deleted: rescan - no subtree waits, free = map = a fresh walk; a new 2 MiB file over the freed blocks intact after two commits")
            }
        };
        ensure!(v.counters.double_free == 0, "{} blocks found already free", v.counters.double_free);
        let w = v.walk_free()?;
        ensure!(v.free_blocks() == w, "{} free, {} by a fresh walk", v.free_blocks(), w);
        check(&mut v, d, &m, "at the end")?;
        Ok(out)
    })();
    block::remove(d);
    r
}

/// The l3 setup: /.anchor and /p/file of 1 MiB (a data tree of 2 levels) next to a sibling.
fn crash_setup(blocks: u64) -> Result<(Image, Model, String), String> {
    let img0 = formatted(blocks)?;
    let d = attach(&img0, blocks, BTreeMap::new(), None);
    let r = (|| -> Result<(Image, Model, String), String> {
        let mut v = mount(d)?;
        let mut m = Model::new();
        anchor_make(&mut v, &mut m)?;
        v.mkdir("/p").map_err(|e| format!("mkdir /p: {}", e))?;
        m.insert("/p".into(), None);
        sibling(&mut v, "/p", "/p/file", &pattern(1 << 20, 41), &mut m)?;
        anchor(&mut v)?;
        drop(v);
        Ok((snapshot(d, blocks)?, m, String::from("/p/file")))
    })();
    block::remove(d);
    r
}

/// l3 – power loss: the removal of 1 MiB and two commits after it cut at every write point.
fn l_crash() -> Result<String, String> {
    const BLOCKS: u64 = 1024;
    let (img, _m, file) = crash_setup(BLOCKS)?;
    let log = Rc::new(RefCell::new(Log::default()));
    let d = attach(&img, BLOCKS, BTreeMap::new(), Some(log.clone()));
    let ev = (|| -> Result<Vec<Ev>, String> {
        let mut v = mount(d)?;
        log.borrow_mut().on = true;
        v.remove(&file).map_err(|e| format!("remove: {}", e))?;
        anchor(&mut v)?;
        anchor(&mut v)?;
        let mut l = log.borrow_mut();
        l.on = false;
        Ok(core::mem::take(&mut l.ev))
    })();
    block::remove(d);
    let ev = ev?;
    let sw = sectors(&ev);
    let mut pts = alloc::vec![0usize];
    for i in 0..sw.len() {
        let end_of_call = i + 1 == sw.len() || sw[i + 1].call != sw[i].call;
        if end_of_call || is_superblock(sw[i].lba) {
            pts.push(i + 1);
        }
    }
    let data = pattern(1 << 20, 41);
    let (mut gone, mut whole) = (0, 0);
    for &p in &pts {
        let over = build(&img, &sw, |i| i < p);
        let d = attach(&img, BLOCKS, over, None);
        let r = (|| -> Result<(), String> {
            let what = format!("crash after {} of {} sectors", p, sw.len());
            walk_ok(d, &what)?;
            let mut v = mount(d)?;
            if v.stat(&file).is_ok() {
                ensure!(super::test_write::read_all(&mut v, &file)? == data, "{}: the file is there but not whole", what);
                whole += 1;
            } else {
                gone += 1;
            }
            let bad = v.map_violations()?;
            ensure!(bad == 0, "{}: {} reachable blocks free in the allocator", what, bad);
            let w = v.walk_free()?;
            ensure!(v.free_blocks() == w, "{}: {} free, {} by a fresh walk", what, v.free_blocks(), w);
            Ok(())
        })();
        block::remove(d);
        r?;
    }
    ensure!(gone > 0 && whole > 0, "the cut points never saw both states ({} whole, {} gone)", whole, gone);
    Ok(format!("l3: power loss at {} points of the removal and two commits – each mounts with exact counts, the file whole ({}) or gone ({})", pts.len(), whole, gone))
}

/// l3b – a read error while a dropped subtree is freed (the next commit): what was freed stays
/// free, the rest stays used until the next mount – which frees it (and so does rescan).
fn l_read_free(by_rescan: bool) -> Result<String, String> {
    const BLOCKS: u64 = 1024;
    let (img, m, file) = crash_setup(BLOCKS)?;
    let log = Rc::new(RefCell::new(Log::default()));
    let d = attach(&img, BLOCKS, BTreeMap::new(), Some(log.clone()));
    let r = (|| -> Result<String, String> {
        let (bad, leaked, free_now);
        {
            let mut v = mount(d)?;
            let ptrs = v.file_dspt(&file).map_err(|e| format!("pointer blocks: {}", e))?;
            ensure!(ptrs.len() >= 4, "the layout does not fit the case: the file's tree has {} pointer blocks at its top (want a root and 3+ children)", ptrs.len());
            bad = ptrs[3];
            anchor(&mut v)?;
            let mut bal = Bal::new(&v);
            v.remove(&file).map_err(|e| format!("remove: {}", e))?;
            let (_, dr) = bal.step(&v, "remove")?;
            let tree = v.pending_tree_blocks();
            log.borrow_mut().fail_read = Some(bad);
            v.cache.reject(bad);
            let l0 = v.counters.tree_leaked;
            anchor(&mut v)?;
            leaked = v.counters.tree_leaked - l0;
            let (a, _, fr) = v.last_commit();
            ensure!(leaked > 0 && leaked < tree && fr + leaked == dr && v.free_blocks() + a == bal.f + fr, "the commit with the unreadable block: {} of the subtree's {} blocks left used, {} freed of {} dropped, {} allocated, free {} -> {}", leaked, tree, fr, dr, a, bal.f, v.free_blocks());
            ensure!(v.read_only_reason().is_none(), "a read error while freeing turned the volume read-only");
            ensure!(!v.is_free(bad), "the unreadable block {} was freed", bad);
            free_now = v.free_blocks();
            ensure!(v.map_free() == free_now, "{} free, {} by the map", free_now, v.map_free());
            let w = v.walk_free()?;
            ensure!(w == free_now + leaked, "a fresh walk sees {} free, want {} + the {} left used", w, free_now, leaked);
            if by_rescan {
                v.snapshot_create("e")?;
                v.snapshot_delete("e")?;
                let w = v.walk_free()?;
                ensure!(v.is_free(bad) && v.free_blocks() == w, "after rescan: block {} free {}, {} free, {} by a fresh walk", bad, v.is_free(bad), v.free_blocks(), w);
                check(&mut v, d, &m, "after rescan")?;
                return Ok(format!("l3b rescan: {} blocks left used by the read error, free again after rescan", leaked));
            }
        }
        // The next mount (the unreadable block still unreadable – no superblock reaches it).
        let mut v = mount(d)?;
        ensure!(v.free_blocks() == free_now + leaked && v.is_free(bad), "after a new mount {} free, want {} + {}, block {} free {}", v.free_blocks(), free_now, leaked, bad, v.is_free(bad));
        check(&mut v, d, &m, "after the new mount")?;
        Ok(format!("l3b: a read error while freeing - {} blocks left used, the volume writable; free again after the next mount", leaked))
    })();
    block::remove(d);
    r
}

/// l3c – a read error while the removal walks the tree (in the transaction): the whole
/// transaction aborted – the file there, nothing dropped, nothing counted; alone and in a batch.
fn l_read_drop() -> Result<String, String> {
    const BLOCKS: u64 = 1024;
    let (img, mut m, file) = crash_setup(BLOCKS)?;
    let log = Rc::new(RefCell::new(Log::default()));
    let d = attach(&img, BLOCKS, BTreeMap::new(), Some(log.clone()));
    let r = (|| -> Result<String, String> {
        let mut v = mount(d)?;
        let data = pattern(1 << 20, 41);
        let second = "/p/second";
        v.create(second).map_err(|e| format!("create: {}", e))?;
        write_all(&mut v, second, 0, &data)?;
        anchor(&mut v)?;
        for (k, paths) in [alloc::vec![String::from(file.as_str())], alloc::vec![String::from(second), String::from(file.as_str())]].into_iter().enumerate() {
            let what = if k == 0 { "unlink" } else { "a batch of two" };
            let ptrs = v.file_dspt(&file).map_err(|e| format!("pointer blocks: {}", e))?;
            ensure!(ptrs.len() >= 3, "the layout does not fit the case: {} pointer blocks at the top", ptrs.len());
            let bad = ptrs[2];
            let before = (v.free_blocks(), v.pending_free_len(), v.pending_trees_len(), v.last_commit(), v.counters.commits);
            log.borrow_mut().fail_read = Some(bad);
            v.cache.reject(bad);
            let r = if k == 0 { v.remove(&file) } else { v.remove_batch(&paths) };
            log.borrow_mut().fail_read = None;
            ensure!(r.is_err(), "{}: succeeded with an unreadable pointer block", what);
            let after = (v.free_blocks(), v.pending_free_len(), v.pending_trees_len(), v.last_commit(), v.counters.commits);
            ensure!(before == after, "{}: the failed removal changed (free, pending blocks, pending subtrees, last commit, commits) {:?} -> {:?}", what, before, after);
            ensure!(v.read_only_reason().is_none(), "{}: a read error turned the volume read-only", what);
            for p in &paths {
                ensure!(super::test_write::read_all(&mut v, p)? == data, "{}: {} not whole after the failed removal", what, p);
            }
            let bad_map = v.map_violations()?;
            ensure!(bad_map == 0, "{}: {} reachable blocks free in the allocator", what, bad_map);
        }
        // Without the error both go, exactly.
        let f0 = v.free_blocks();
        let fb = v.file_blocks(&file).map_err(|e| format!("blocks: {}", e))? + v.file_blocks(second).map_err(|e| format!("blocks: {}", e))?;
        let mut bal = Bal::new(&v);
        v.remove_batch(&[String::from(second), file.clone()]).map_err(|e| format!("the batch without the error: {}", e))?;
        bal.step(&v, "the batch without the error")?;
        anchor(&mut v)?;
        bal.step(&v, "the commit after it")?;
        m.remove(&file);
        ensure!(v.free_blocks() >= f0 + fb, "after the batch and the next commit {} free, want at least {} + {}", v.free_blocks(), f0, fb);
        check(&mut v, d, &m, "after the removals")?;
        Ok(String::from("l3c: a read error in the removal's walk - unlink and a batch of two aborted whole (the files intact, free, pending and the last commit unchanged), the volume writable"))
    })();
    block::remove(d);
    r
}

/// l4 – the same as l1 for 8 MiB through the VFS (fs::remove – the path SYS_unlink takes).
fn l_vfs() -> Result<String, String> {
    const BLOCKS: u64 = 4096;
    let d = super::test_write::formatted(BLOCKS)?;
    let at = "/mt-drop";
    let r = (|| -> Result<String, String> {
        ensure!(crate::fs::mount_disk(d, at) == crate::fs::DiskMount::DeSoFs(None), "mount_disk {}", at);
        let p = |s: &str| format!("{}{}", at, s);
        let anchor_vfs = || crate::fs::write(&p("/.anchor"), 0, b"a").map(|_| ()).map_err(|e| format!("anchor commit: {}", e));
        crate::fs::create(&p("/.anchor")).map_err(|e| format!("create anchor: {}", e))?;
        anchor_vfs()?;
        crate::fs::mkdir(&p("/l")).map_err(|e| format!("mkdir: {}", e))?;
        let mut keep = String::new();
        for k in 0..super::layout::NODES_PER_BLOCK as usize {
            let kp = format!("/l/keep{}", k);
            crate::fs::write_file(&p(&kp), b"keep").map_err(|e| format!("keep: {}", e))?;
            crate::fs::create(&p("/l/file")).map_err(|e| format!("create: {}", e))?;
            let mut same = false;
            crate::fs::with_desofs_at(at, &mut |v| {
                same = matches!((v.node_number("/l/file"), v.node_number(&kp)), (Ok(a), Ok(b)) if a / super::layout::NODES_PER_BLOCK == b / super::layout::NODES_PER_BLOCK);
            });
            if same {
                keep = kp;
                break;
            }
            crate::fs::remove(&p("/l/file")).map_err(|e| format!("remove: {}", e))?;
        }
        ensure!(!keep.is_empty(), "the layout does not fit the case: no sibling in the node-table block of /l/file");
        let data = pattern(8 << 20, 51);
        for (k, c) in data.chunks(64 * 1024).enumerate() {
            crate::fs::write(&p("/l/file"), (k * 64 * 1024) as u64, c).map_err(|e| format!("write: {}", e))?;
        }
        anchor_vfs()?;
        let mut pre: Result<(u64, u64, (u64, u64, u8), Bal, u64, u64), String> = Err(String::from("no volume"));
        crate::fs::with_desofs_at(at, &mut |v| {
            pre = (|| -> Result<(u64, u64, (u64, u64, u8), Bal, u64, u64), String> {
                let before = layout_before(v, "/l/file", &keep)?;
                let fb = v.file_blocks("/l/file").map_err(|e| format!("blocks: {}", e))?;
                let st = v.cache.stats;
                Ok((v.free_blocks(), fb, before, Bal::new(v), st.inserts - st.commit_inserts, st.evictions))
            })();
        });
        let (f0, fb, before, mut bal, i0, e0) = pre?;
        heapacct::scope_begin();
        let r = crate::fs::remove(&p("/l/file"));
        let s = heapacct::scope_read();
        r.map_err(|e| format!("remove: {}", e))?;
        let mut post: Result<(), String> = Err(String::from("no volume"));
        crate::fs::with_desofs_at(at, &mut |v| {
            post = (|| -> Result<(), String> {
                let st = v.cache.stats;
                ensure!(st.evictions == e0 && st.inserts - st.commit_inserts == i0, "measurement not clean: the cache took {} blocks by reads and dropped {} during the removal", st.inserts - st.commit_inserts - i0, st.evictions - e0);
                let (ar, dr) = bal.step(v, "remove")?;
                removal(ar, dr, fb, "remove")?;
                layout_after(v, "/l/file", &keep, before)
            })();
        });
        post?;
        ensure!(s.rise <= 64 * 1024, "the removal of 8 MiB through the VFS took {} B (want at most 64 KiB - the quota of unlink)", s.rise);
        anchor_vfs()?;
        let mut post: Result<u64, String> = Err(String::from("no volume"));
        crate::fs::with_desofs_at(at, &mut |v| {
            post = bal.step(v, "the next commit").map(|_| v.free_blocks());
        });
        let f2 = post?;
        ensure!(f2 == f0 + fb, "after the next commit {} free, want {} + {} = {}", f2, f0, fb, f0 + fb);
        Ok(format!("l4: through the VFS the removal of 8 MiB ({} blocks) {} B, exact +blocks at the next commit", fb, s.rise))
    })();
    let _ = crate::fs::unmount(at);
    let _ = crate::fs::remove(at);
    block::remove(d);
    r
}

/// l5 – a block freed twice, really tried (nothing else ever makes one): the same pending block
/// twice, the same subtree twice, a subtree's root also as a single block.  The guard counts it
/// once – free grows by exactly what was dropped.
fn l_double(kind: u8) -> Result<u64, String> {
    const BLOCKS: u64 = 1024;
    let (img, m, file) = crash_setup(BLOCKS)?;
    let d = attach(&img, BLOCKS, BTreeMap::new(), None);
    let r = (|| -> Result<u64, String> {
        let mut v = mount(d)?;
        anchor(&mut v)?;
        let mut bal = Bal::new(&v);
        v.remove(&file).map_err(|e| format!("remove: {}", e))?;
        let (_, dr) = bal.step(&v, "remove")?;
        let tree = v.pending_tree_blocks();
        v.expect_double_free = true;
        v.counters.double_free = 0;
        v.test_pending_dup(kind)?;
        let f1 = v.free_blocks();
        anchor(&mut v)?;
        let (a, _, fr) = v.last_commit();
        let want = if kind == 1 { tree } else { 1 };
        let twice = v.counters.double_free;
        v.expect_double_free = false;
        v.counters.double_free = 0;
        ensure!(twice == want && fr == dr && v.free_blocks() + a == f1 + dr, "entry {}: {} found already free (want {}), freed {} of {} dropped, free {} -> {} with {} allocated", kind, twice, want, fr, dr, f1, v.free_blocks(), a);
        let w = v.walk_free()?;
        ensure!(v.free_blocks() == v.map_free() && v.free_blocks() == w, "entry {}: {} free, {} by the map, {} by a fresh walk", kind, v.free_blocks(), v.map_free(), w);
        check(&mut v, d, &m, "after the double entry")?;
        Ok(twice)
    })();
    block::remove(d);
    r
}

/// Case l (see the top of this part); every error names its part.
fn case_drop() -> Result<String, String> {
    let l1 = l_unlink().map_err(|e| format!("l unlink memory: {}", e))?;
    let l2a = l_snap(0).map_err(|e| format!("l snapshot: {}", e))?;
    let l2s2 = l_snap(1).map_err(|e| format!("l snapshot change: s2: {}", e))?;
    let l2del = l_snap(2).map_err(|e| format!("l snapshot change: s1 deleted: {}", e))?;
    let l3 = l_crash().map_err(|e| format!("l power loss: {}", e))?;
    let l3b = l_read_free(false).map_err(|e| format!("l read error: while freeing: {}", e))?;
    let l3br = l_read_free(true).map_err(|e| format!("l read error: while freeing, rescan: {}", e))?;
    let l3c = l_read_drop().map_err(|e| format!("l read error: in the removal: {}", e))?;
    let l4 = l_vfs().map_err(|e| format!("l unlink memory: VFS: {}", e))?;
    let mut twice = Vec::new();
    for k in 0..3 {
        twice.push(l_double(k).map_err(|e| format!("l double free: {}", e))?);
    }
    Ok(format!("{}; {}; {}; {}; {}; {}; {}; {}; {}; l5: a block freed twice counted once (a block twice: {}, a subtree twice: {}, a root also as a block: {}), free exact", l1, l2a, l2s2, l2del, l3, l3b, l3br, l3c, l4, twice[0], twice[1], twice[2]))
}

/// Cases f–k (see the top of this part).
/// Every case runs even after one fails (each starts from a fresh image); the failures are
/// joined into one line.
fn cases_fk() -> Result<String, String> {
    let all = [
        case_depth().map_err(|e| format!("f depth: {}", e)),
        case_wide().map_err(|e| format!("g wide: {}", e)),
        case_back().map_err(|e| format!("h/i position: {}", e)),
        case_bytes().map_err(|e| format!("j batch bytes: {}", e)),
        case_free().map_err(|e| format!("k free blocks: {}", e)),
        case_drop(),
    ];
    let (mut ok, mut bad) = (Vec::new(), Vec::new());
    for r in all {
        match r {
            Ok(s) => ok.push(s),
            Err(e) => bad.push(e),
        }
    }
    if bad.is_empty() {
        Ok(ok.join("; "))
    } else {
        Err(bad.join(" | "))
    }
}
