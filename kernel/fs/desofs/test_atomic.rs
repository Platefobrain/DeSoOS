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
// (fs::mount_disk) removes a temporary file before the volume is in the VFS.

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
    Ok(format!(
        "100 temporary files in 3 directories next to 6 look-alike names and a directory named like one: removed in 4 batches of at most 32 ({} ms), the look-alikes kept, a second cleanup finds none; power loss at every write point of the cleanup ({} images, {} between two batches) – the next mount removes exactly the rest; {} free blocks: batches of 32 (bound {}) work where one transaction for all 100 (bound {}) would not; {} free blocks: not even one batch fits – stopped with no space, the volume still writable, all removed once space was freed; the kernel's mount at start (fs::mount_disk) removes a temporary file before the volume is in the VFS and keeps a look-alike ({} ms)",
        ms, images, partial, free, need_32, need_all, low, crate::time::uptime_ms() - t0
    ))
}
