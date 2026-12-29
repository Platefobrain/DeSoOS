// DESOFS TEST 38 – `desofs check` in pieces: progress, stop, no Big Kernel Lock, the disk
// claim (block::claim, block/claimseq.rs) and Ctrl+C (console.rs, interruptible operations).
//
// Every disk is a RAM disk.  The image – a few hundred files in directories and a snapshot –
// is built once and copied disk to disk (never held in the heap as a whole).

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::sync::atomic::{AtomicU64, Ordering::SeqCst};

use super::check::{self, CheckReport, STOPPED};
use super::test::locate;
use super::test_crash::{Image, Log, attach};
use super::test_write::{T, formatted, mount, pattern, write_all};
use super::vol::Volume;
use crate::block::{self, BlockError, RamDisk};
use crate::fs::FileSystem;
use crate::sched::bkl;

macro_rules! ensure {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            return Err(format!($($msg)*));
        }
    };
}

const BLOCKS: u64 = 6144;
const DIRS: usize = 10;
const FILES: usize = 40;
const FILE_BYTES: usize = 32 * 1024;

/// Disks removed when the case ends, however it ends.
struct Rm(Vec<usize>);

impl Drop for Rm {
    fn drop(&mut self) {
        for &d in &self.0 {
            block::remove(d);
        }
    }
}

/// The image: DIRS directories of FILES files, a snapshot, then a fifth of the files
/// written again (their new blocks are the volume's own, the old ones the snapshot's).
fn build() -> Result<usize, String> {
    let d = formatted(BLOCKS)?;
    let r = (|| -> Result<(), String> {
        let mut v = mount(d)?;
        for k in 0..DIRS {
            v.mkdir(&format!("/d{}", k)).map_err(|e| format!("mkdir: {}", e))?;
            for f in 0..FILES {
                let p = format!("/d{}/f{}", k, f);
                v.create(&p).map_err(|e| format!("create {}: {}", p, e))?;
                write_all(&mut v, &p, 0, &pattern(FILE_BYTES, (k * FILES + f) as u32))?;
            }
        }
        v.snapshot_create("before").map_err(|e| format!("snapshot: {}", e))?;
        for k in 0..DIRS {
            for f in (0..FILES).step_by(5) {
                write_all(&mut v, &format!("/d{}/f{}", k, f), 0, &pattern(FILE_BYTES, 7_000 + (k * FILES + f) as u32))?;
            }
        }
        Ok(())
    })();
    match r {
        Ok(()) => Ok(d),
        Err(e) => {
            block::remove(d);
            Err(e)
        }
    }
}

/// A copy of disk `src` on a new RAM disk (64 KiB at a time, empty pieces skipped).
fn copy(src: usize) -> Result<usize, String> {
    let sectors = block::with_device(src, |d| d.sector_count()).map_err(|e| format!("copy: {}", e))?;
    let d = block::register(Box::new(RamDisk::new("dsfp", sectors))).ok_or("copy: no room for a disk")?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut lba = 0;
    while lba < sectors {
        let n = ((sectors - lba) as usize).min(buf.len() / 512);
        block::read(src, lba, &mut buf[..n * 512]).map_err(|e| format!("copy: read: {}", e))?;
        if buf[..n * 512].iter().any(|&b| b != 0) {
            block::write(d, lba, &buf[..n * 512]).map_err(|e| format!("copy: write: {}", e))?;
        }
        lba += n as u64;
    }
    Ok(d)
}

fn text(r: &CheckReport) -> String {
    let mut s = String::new();
    for (_, l) in &r.lines {
        s.push_str(l);
        s.push_str(" | ");
    }
    s
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

fn full(d: usize) -> Result<CheckReport, String> {
    check::check(d, &mut |_, _| true)
}

fn stopped<R>(r: &Result<R, String>) -> bool {
    matches!(r, Err(e) if e == STOPPED)
}

/// A whole DESOFS TEST 38 step.
pub fn t_pieces() -> T {
    let base = build()?;
    let _rm = Rm(vec![base]);
    let reference = full(base)?;
    ensure!(reference.errors == 0 && reference.data_blocks > 2_000 && reference.snapshots == 1, "the image: {}", text(&reference));
    let mut done: Vec<String> = Vec::new();
    done.push(c1(base, &reference)?);
    done.push(c2_c4(base, &reference)?);
    done.push(c5(base)?);
    done.push(c6(base)?);
    done.push(c7(base, &reference)?);
    done.push(c8(base)?);
    done.push(c9()?);
    done.push(c10(base, &reference)?);
    done.push(c11()?);
    done.push(r1(base)?);
    done.push(i1_i4(base)?);
    done.push(i5()?);
    done.push(i6(base)?);
    done.push(i7()?);
    Ok(format!("{} data blocks in {} files: {}", reference.data_blocks, reference.files, done.join("; ")))
}

/// c1 – the question comes during the walk (0, 0) and every <= 256 data blocks; done grows to
/// total; the report is the same as without questions – on a sound and on a damaged volume.
fn c1(base: usize, reference: &CheckReport) -> Result<String, String> {
    let mut calls: Vec<(u64, u64)> = Vec::new();
    let rep = check::check(base, &mut |d, t| {
        calls.push((d, t));
        true
    })?;
    ensure!(text(&rep) == text(reference), "c1: the report with questions differs: {} / {}", text(&rep), text(reference));
    let walk = calls.iter().filter(|c| **c == (0, 0)).count();
    let data: Vec<(u64, u64)> = calls.iter().copied().filter(|c| c.1 != 0).collect();
    ensure!(walk >= 1, "c1: no question during the walk ({} calls)", calls.len());
    ensure!(data.len() >= 8, "c1: {} questions while reading {} data blocks", data.len(), rep.data_blocks);
    let total = data[0].1;
    ensure!(data.iter().all(|c| c.1 == total), "c1: the total changes: {:?}", data);
    // done counts data blocks, total every used block (metadata too): the last call jumps to total.
    let body = &data[..data.len() - 1];
    ensure!(body.windows(2).all(|w| w[1].0 >= w[0].0 && w[1].0 - w[0].0 <= 256), "c1: done does not grow by <= 256: {:?}", data);
    ensure!(data[0].0 <= 256 && body.last().map(|c| c.0) <= Some(rep.data_blocks) && data.last().map(|c| c.0) == Some(total), "c1: done from {} to {:?} of {}", data[0].0, data.last(), total);
    // Damaged: superblock A's checksum.
    let d = copy(base)?;
    let _rm = Rm(vec![d]);
    let mut b = vec![0u8; 4096];
    let _ = block::read(d, 8, &mut b);
    b[100] ^= 1;
    block::write(d, 8, &b).map_err(|e| format!("c1: damage: {}", e))?;
    let a = full(d)?;
    let mut n = 0;
    let b2 = check::check(d, &mut |_, _| {
        n += 1;
        true
    })?;
    ensure!(a.errors > 0 && text(&a) == text(&b2) && n > 0, "c1: damaged volume: {} errors, {} questions, reports {} / {}", a.errors, n, text(&a), text(&b2));
    Ok(format!("c1 {} questions in the walk, {} in the data (steps <= 256 blocks), report unchanged, damaged too", walk, data.len()))
}

/// c2 – stopped in the data at ~10 / 50 / 90 %: "stopped", the disk unchanged, not claimed;
/// c3 – stopped in the walk; c4 – the next check is whole.
fn c2_c4(base: usize, reference: &CheckReport) -> Result<String, String> {
    let sum = super::disk_sha256(base);
    let mut at = Vec::new();
    // Per cent of the data blocks (the question's total also counts metadata).
    let data = reference.data_blocks;
    for pct in [10u64, 50, 90] {
        let mut where_ = 0;
        let r = check::check(base, &mut |d, t| {
            if t != 0 && d * 100 >= data * pct {
                where_ = d;
                return false;
            }
            true
        });
        ensure!(stopped(&r), "c2: {} %: not stopped: {:?}", pct, r.as_ref().map(text));
        ensure!(where_ * 100 < data * (pct + 15), "c2: {} %: stopped at {} of {} data blocks", pct, where_, data);
        ensure!(super::disk_sha256(base) == sum && !block::is_claimed(base), "c2: {} %: disk changed or still claimed", pct);
        at.push(where_ * 100 / data);
    }
    let r = check::check(base, &mut |d, t| !(d == 0 && t == 0));
    ensure!(stopped(&r) && super::disk_sha256(base) == sum && !block::is_claimed(base), "c3: stop in the walk: {:?}", r.as_ref().map(text));
    let again = full(base)?;
    ensure!(text(&again) == text(reference), "c4: the check after a stop: {}", text(&again));
    Ok(format!("c2 stopped at {:?} % (disk unchanged), c3 stopped in the walk, c4 whole again", at))
}

/// c5 – while the disk is checked (inside the question): every other use of it is refused.
fn c5(base: usize) -> Result<String, String> {
    let d = copy(base)?;
    // A partitioned disk: its partition writes through the parent.
    let parent = block::register(Box::new(RamDisk::new("dsfpp", 8192))).ok_or("c5: no room for a disk")?;
    let _rm = Rm(vec![d, parent]);
    block::gpt::write_test_gpt(parent, block::gpt::ESP, "C5").map_err(|e| format!("c5: gpt: {}", e))?;
    ensure!(block::scan_partitions(parent) == 1, "c5: no partition");
    let part = (0..block::count()).find(|&i| block::with_device(i, |x| x.parent()).ok().flatten() == Some(parent)).ok_or("c5: partition not found")?;
    // The partition goes too (removing the parent does not remove it): a partition left
    // behind would point at the parent's number, which the next disk – a USB stick – gets.
    let _rm_part = Rm(vec![part]);
    let mut cases: Vec<String> = Vec::new();
    let mut fail: Option<String> = None;
    let sum = super::disk_sha256(d);
    let refused0 = block::CLAIM_REFUSED.load(SeqCst);
    let mut asked = false;
    let r = check::check(d, &mut |_, _| {
        if asked {
            return true;
        }
        asked = true;
        // The refusals as the shell meets them (under the BKL); the check itself runs without it.
        bkl::with(|| {
            let mut note = |what: &str, ok: bool, got: String| {
                if ok {
                    cases.push(String::from(what));
                } else if fail.is_none() {
                    fail = Some(format!("{}: {}", what, got));
                }
            };
            let busy = |e: &str| e.contains("being checked");
            let m = Volume::mount(d).map(|_| ());
            note("mount", matches!(&m, Err(e) if busy(e)), format!("{:?}", m));
            let m = Volume::mount_snapshot(d, "before").map(|_| ());
            note("snapshot mount", matches!(&m, Err(e) if busy(e)), format!("{:?}", m));
            let f = super::format::format(d, &super::test_write::params());
            note("format", matches!(&f, Err(e) if busy(e)), format!("{:?}", f));
            let rp = check::repair(d, true, &mut |_, _| true);
            note("repair", matches!(&rp, Err(e) if busy(e)), format!("{:?}", rp));
            let c = check::check(d, &mut |_, _| true).map(|r| text(&r));
            note("second check", matches!(&c, Err(e) if busy(e)), format!("{:?}", c));
            let mut cwd = String::from("/");
            for (what, op, name) in [("sysctl info", crate::shell::SYSCTL_DESOFS_INFO, None), ("sysctl snapshot create", crate::shell::SYSCTL_SNAPSHOT_CREATE, Some("x")), ("sysctl mount", crate::shell::SYSCTL_DESOFS_MOUNT, None)] {
                let out = crate::shell::sysctl(op, d as u64, name, &mut cwd, &mut |_| {}).unwrap_or_default();
                note(what, busy(&out), out);
            }
            let one = [0x5Au8; 4096];
            note("block::write", block::write(d, 0, &one) == Err(BlockError::Busy), String::from("written"));
            note("block::flush", block::flush(d) == Err(BlockError::Busy), String::from("flushed"));
            let uid = block::uid(d).unwrap_or(0);
            note("block::write_as", block::write_as(d, uid, 0, 0, &one) == Err(BlockError::Busy), String::from("written"));
            note("block::flush_as", block::flush_as(d, uid, 0) == Err(BlockError::Busy), String::from("flushed"));
            match block::hold(d) {
                Some(h) => {
                    note("Held::write", h.write(0, &one) == Err(BlockError::Busy), String::from("written"));
                    note("Held::flush", h.flush() == Err(BlockError::Busy), String::from("flushed"));
                }
                None => note("Held", false, String::from("no disk")),
            }
            let fat = crate::fs::fat32::mkfs(d, "X", true);
            note("FAT32 mkfs", fat.is_err(), String::from("formatted"));
        });
        true
    });
    ensure!(r.is_ok(), "c5: the check itself: {:?}", r.err());
    if let Some(f) = fail {
        return Err(format!("c5: not refused while checked: {}", f));
    }
    ensure!(super::disk_sha256(d) == sum, "c5: the checked disk changed");
    // A claimed parent: its partition does not write either; the partition's own claim too.
    let one = [0xA5u8; 4096];
    {
        let c = block::claim(parent, None).map_err(|e| format!("c5: claim parent: {}", e))?;
        ensure!(block::write(part, 0, &one) == Err(BlockError::Busy) && block::flush(part) == Err(BlockError::Busy), "c5: a partition of a claimed disk wrote");
        drop(c);
        let c = block::claim(part, None).map_err(|e| format!("c5: claim partition: {}", e))?;
        ensure!(block::write(part, 0, &one) == Err(BlockError::Busy), "c5: a claimed partition took a foreign write");
        ensure!(c.write(0, &one).is_ok() && c.flush().is_ok(), "c5: the partition's owner cannot write");
    }
    ensure!(block::write(part, 0, &one).is_ok(), "c5: the partition does not write after the claims");
    // A claim that is gone (its number) never writes again, not even after a new claim.
    let old = block::claim(d, None).map_err(|e| format!("c5: claim: {}", e))?;
    let old_id = old.id();
    drop(old);
    let new = block::claim(d, None).map_err(|e| format!("c5: claim again: {}", e))?;
    ensure!(block::write_owner(d, old_id, 0, &one) == Err(BlockError::Busy), "c5: an old claim number wrote");
    ensure!(new.write(0, &one).is_ok(), "c5: the new owner cannot write");
    drop(new);
    ensure!(block::write(d, 0, &one).is_ok() && !block::is_claimed(d), "c5: the disk stays claimed");
    let refused = block::CLAIM_REFUSED.load(SeqCst) - refused0;
    Ok(format!("c5 refused while checked: {} ({} writes / flushes Busy); partition of a claimed disk, claimed partition, old claim number: Busy", cases.join(", "), refused))
}

/// c6 – another disk is mounted, written and unmounted during the check.
fn c6(base: usize) -> Result<String, String> {
    let other = formatted(512)?;
    let _rm = Rm(vec![other]);
    let mut res: Option<Result<(), String>> = None;
    let rep = check::check(base, &mut |_, _| {
        if res.is_none() {
            res = Some(bkl::with(|| -> Result<(), String> {
                let mut v = mount(other)?;
                v.create("/c6").map_err(|e| format!("create: {}", e))?;
                write_all(&mut v, "/c6", 0, b"during a check of another disk")?;
                Ok(())
            }));
        }
        true
    })?;
    ensure!(rep.errors == 0, "c6: the check: {}", text(&rep));
    match res {
        Some(Ok(())) => {}
        Some(Err(e)) => return Err(format!("c6: the other disk: {}", e)),
        None => return Err(String::from("c6: no question asked")),
    }
    let o = full(other)?;
    // `files` counts the file in each superblock's tree (both hold it here).
    ensure!(o.errors == 0 && o.files >= 1 && o.lines.iter().any(|(_, l)| l.contains("live: 1 files")), "c6: the other disk afterwards: {}", text(&o));
    Ok(String::from("c6 another disk mounted, written, unmounted during the check"))
}

static PAR_DISK: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static PAR_SUM: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static PAR_CPU: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static PAR_DONE: AtomicU64 = AtomicU64::new(0);

fn par_task(k: usize) {
    PAR_CPU[k].store(crate::arch::x86_64::cpu::id() as u64, SeqCst);
    let d = PAR_DISK[k].load(SeqCst) as usize;
    let s = match check::check(d, &mut |_, _| true) {
        Ok(r) => fnv(&text(&r)),
        Err(e) => fnv(&e) | 1,
    };
    PAR_SUM[k].store(s, SeqCst);
    PAR_DONE.fetch_add(1, SeqCst);
}

/// Waits (without the BKL – the waited for may need it) for `cond`, at most `ms`.
fn wait_for(ms: u64, cond: impl Fn() -> bool) -> bool {
    let t0 = crate::time::uptime_ms();
    while !cond() {
        if crate::time::uptime_ms() - t0 > ms {
            return false;
        }
        bkl::with(|| crate::time::sleep_ms(1));
    }
    true
}

/// c7 – two disks checked at once by two tasks: both end, the reports are the sequential ones.
fn c7(base: usize, reference: &CheckReport) -> Result<String, String> {
    let a = copy(base)?;
    let b = copy(base)?;
    let _rm = Rm(vec![a, b]);
    let want = fnv(&text(reference));
    PAR_DISK[0].store(a as u64, SeqCst);
    PAR_DISK[1].store(b as u64, SeqCst);
    PAR_DONE.store(0, SeqCst);
    for k in 0..2 {
        crate::sched::spawn("check-par", par_task, k).map_err(|e| format!("c7: spawn: {}", e))?;
    }
    let ended = bkl::unlocked(|| wait_for(120_000, || PAR_DONE.load(SeqCst) == 2));
    crate::sched::reap();
    ensure!(ended, "c7: the two checks did not end in 120 s");
    ensure!(PAR_SUM[0].load(SeqCst) == want && PAR_SUM[1].load(SeqCst) == want, "c7: a parallel report differs from the sequential one");
    Ok(format!("c7 two disks at once (CPU {} and {}), reports = sequential", PAR_CPU[0].load(SeqCst), PAR_CPU[1].load(SeqCst)))
}

static HOLD_DISK: AtomicU64 = AtomicU64::new(0);
static HOLD_STATE: AtomicU64 = AtomicU64::new(0); // 1 paused in the check, 2 let go, 3 ended

fn hold_task(_: usize) {
    let d = HOLD_DISK.load(SeqCst) as usize;
    // Taken here on purpose: the check itself must give the BKL away.
    let _ = bkl::with(|| {
        check::check(d, &mut |_, t| {
            if t != 0 && HOLD_STATE.load(SeqCst) == 0 {
                HOLD_STATE.store(1, SeqCst);
                let t0 = crate::time::uptime_ms();
                while HOLD_STATE.load(SeqCst) == 1 && crate::time::uptime_ms() - t0 < 5_000 {
                    core::hint::spin_loop();
                }
            }
            true
        })
    });
    HOLD_STATE.store(3, SeqCst);
}

/// c8 – while a check waits inside its question, another task takes the BKL at once.
fn c8(base: usize) -> Result<String, String> {
    HOLD_DISK.store(base as u64, SeqCst);
    HOLD_STATE.store(0, SeqCst);
    crate::sched::spawn("check-hold", hold_task, 0).map_err(|e| format!("c8: spawn: {}", e))?;
    let (paused, took) = bkl::unlocked(|| {
        let paused = wait_for(60_000, || HOLD_STATE.load(SeqCst) != 0);
        let t0 = crate::time::uptime_ms();
        bkl::with(|| {});
        let took = crate::time::uptime_ms() - t0;
        HOLD_STATE.store(2, SeqCst);
        let _ = wait_for(60_000, || HOLD_STATE.load(SeqCst) == 3);
        (paused, took)
    });
    crate::sched::reap();
    ensure!(paused, "c8: the check never reached its question");
    ensure!(took < 100, "c8: the BKL taken after {} ms while the check waited (it holds the BKL)", took);
    Ok(format!("c8 the BKL taken in {} ms during a check", took))
}

/// c9 – a data block that cannot be read: an ERROR with its block and path, the check ends;
/// a tree block: the tree is damaged (as before).
fn c9() -> Result<String, String> {
    let img = crate::initrd::DESOFS_REF.to_vec();
    let m = locate(&img);
    let blocks = (img.len() / super::layout::BLOCK) as u64;
    let base: Image = Rc::new(img.chunks(super::layout::BLOCK).map(|c| if c.iter().all(|&x| x == 0) { Vec::new() } else { c.to_vec() }).collect());
    let mut lines = Vec::new();
    for (bad, what) in [(m.a_txt, "data"), (m.nt5, "tree")] {
        let log = Rc::new(RefCell::new(Log::default()));
        log.borrow_mut().fail_read = Some(bad);
        let d = attach(&base, blocks, BTreeMap::new(), Some(log));
        let r = full(d);
        let claimed = block::is_claimed(d);
        block::remove(d);
        let r = r.map_err(|e| format!("c9: {} block unreadable: {}", what, e))?;
        ensure!(!claimed, "c9: still claimed");
        let line = r.lines.iter().find(|(_, l)| if what == "data" { l.contains("read error") && l.contains(&format!("disk block {}", bad)) && l.contains('/') } else { l.contains("tree damaged") });
        ensure!(r.errors > 0 && line.is_some(), "c9: {} block {} unreadable: {}", what, bad, text(&r));
        lines.push(format!("{} -> \"{}\"", what, line.map(|l| l.1.as_str()).unwrap_or("")));
    }
    Ok(format!("c9 unreadable {}", lines.join(", ")))
}

/// c10 – the N-th allocation of the check's maps refused, N = 1, 2, ... until the check
/// passes: every time "not enough memory for check", not claimed, the task's heap back to
/// where it was.
fn c10(base: usize, reference: &CheckReport) -> Result<String, String> {
    use crate::memory::heapacct;
    let me = crate::sched::current_id();
    let set = |n: u64| {
        super::FAIL_ALLOC[1].store(0, SeqCst);
        super::FAIL_ALLOC[0].store(me, SeqCst);
        super::FAIL_ALLOC[2].store(0, SeqCst);
        super::FAIL_ALLOC[1].store(n, SeqCst);
    };
    let mut n = 1;
    let passed = loop {
        ensure!(n <= 500, "c10: still refused after 500 allocations");
        set(n);
        heapacct::scope_begin();
        let r = check::check(base, &mut |_, _| true);
        let oom = matches!(&r, Err(e) if e == "not enough memory for check");
        let ok_same = matches!(&r, Ok(rep) if text(rep) == text(reference));
        let other = match &r {
            Err(e) if !oom => Some(e.len()),
            _ => None,
        };
        drop(r);
        let s = heapacct::scope_read();
        set(0);
        if ok_same {
            break n;
        }
        ensure!(oom, "c10: allocation {} refused: another result ({:?} B of error text)", n, other);
        ensure!(!block::is_claimed(base), "c10: allocation {} refused: still claimed", n);
        ensure!(s.run == 0, "c10: allocation {} refused: the task's heap moved by {} B", n, s.run);
        n += 1;
    };
    Ok(format!("c10 allocations 1..{} refused one by one -> not enough memory, heap back to 0 B, then the check passes", passed - 1))
}

static RACE_DISK: AtomicU64 = AtomicU64::new(0);
static RACE_LEFT: AtomicU64 = AtomicU64::new(0);
/// [checks done, checks refused, mounts done, mounts refused, overlaps]
static RACE_N: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
static RACE_ERR: AtomicU64 = AtomicU64::new(0);

const RACE_ROUNDS: u64 = 2000;

fn race_check(_: usize) {
    let d = RACE_DISK.load(SeqCst) as usize;
    for _ in 0..RACE_ROUNDS {
        let r = check::check(d, &mut |_, _| {
            if super::is_mounted(d) {
                RACE_N[4].fetch_add(1, SeqCst);
            }
            false
        });
        match r {
            Ok(_) => RACE_N[0].fetch_add(1, SeqCst),
            Err(e) if e == STOPPED => RACE_N[0].fetch_add(1, SeqCst),
            Err(e) if e.contains("mounted") || e.contains("busy") => RACE_N[1].fetch_add(1, SeqCst),
            Err(_) => RACE_ERR.fetch_add(1, SeqCst),
        };
        crate::sched::yield_now();
    }
    RACE_LEFT.fetch_sub(1, SeqCst);
}

fn race_mount(_: usize) {
    let d = RACE_DISK.load(SeqCst) as usize;
    for k in 0..RACE_ROUNDS {
        match Volume::mount(d) {
            Ok(mut v) => {
                if block::is_claimed(d) {
                    RACE_N[4].fetch_add(1, SeqCst);
                }
                if v.write("/r", 0, &k.to_le_bytes()).is_err() {
                    RACE_ERR.fetch_add(1, SeqCst);
                }
                if block::is_claimed(d) {
                    RACE_N[4].fetch_add(1, SeqCst);
                }
                drop(v);
                RACE_N[2].fetch_add(1, SeqCst);
            }
            Err(e) if e.contains("being checked") => {
                RACE_N[3].fetch_add(1, SeqCst);
            }
            Err(_) => {
                RACE_ERR.fetch_add(1, SeqCst);
            }
        }
        crate::sched::yield_now();
    }
    RACE_LEFT.fetch_sub(1, SeqCst);
}

/// c11 – a check stopped at once and a mount + write + unmount, 2000 rounds each on two tasks:
/// never both at once, no write reaches the claimed disk.
fn c11() -> Result<String, String> {
    let d = formatted(256)?;
    let _rm = Rm(vec![d]);
    {
        let mut v = mount(d)?;
        v.create("/r").map_err(|e| format!("c11: {}", e))?;
    }
    let leaked0 = block::CLAIM_LEAKED.load(SeqCst);
    RACE_DISK.store(d as u64, SeqCst);
    RACE_LEFT.store(2, SeqCst);
    RACE_ERR.store(0, SeqCst);
    for c in RACE_N.iter() {
        c.store(0, SeqCst);
    }
    crate::sched::spawn("race-check", race_check, 0).map_err(|e| format!("c11: spawn: {}", e))?;
    crate::sched::spawn("race-mount", race_mount, 0).map_err(|e| format!("c11: spawn: {}", e))?;
    let ended = bkl::unlocked(|| wait_for(600_000, || RACE_LEFT.load(SeqCst) == 0));
    crate::sched::reap();
    ensure!(ended, "c11: the race did not end in 600 s");
    let n: Vec<u64> = RACE_N.iter().map(|c| c.load(SeqCst)).collect();
    let leaked = block::CLAIM_LEAKED.load(SeqCst) - leaked0;
    ensure!(n[4] == 0 && leaked == 0, "c11: check and mount at once {} times, {} writes reached the claimed disk", n[4], leaked);
    ensure!(RACE_ERR.load(SeqCst) == 0, "c11: {} other errors", RACE_ERR.load(SeqCst));
    ensure!(n[0] + n[1] == RACE_ROUNDS && n[2] + n[3] == RACE_ROUNDS && n[0] > 0 && n[2] > 0, "c11: rounds {:?}", n);
    let after = full(d)?;
    ensure!(after.errors == 0, "c11: the volume afterwards: {}", text(&after));
    Ok(format!("c11 {} rounds: {} checks ({} refused), {} mounts ({} refused), 0 at once, 0 writes to the claimed disk", RACE_ROUNDS, n[0], n[1], n[2], n[3]))
}

/// r1 – a repair stopped in its check writes nothing; whole, it repairs as before.
fn r1(base: usize) -> Result<String, String> {
    let d = copy(base)?;
    let _rm = Rm(vec![d]);
    // Superblock A damaged: the repair would copy B over it.
    let mut b = vec![0u8; 4096];
    let _ = block::read(d, 8, &mut b);
    b[100] ^= 1;
    block::write(d, 8, &b).map_err(|e| format!("r1: damage: {}", e))?;
    let sum = super::disk_sha256(d);
    let mut n = 0;
    let r = check::repair(d, true, &mut |_, _| {
        n += 1;
        n < 3
    });
    ensure!(stopped(&r) && super::disk_sha256(d) == sum && !block::is_claimed(d), "r1: stopped repair: {:?}", r);
    let r = check::repair(d, true, &mut |_, _| true).map_err(|e| format!("r1: repair: {}", e))?;
    let after = full(d)?;
    ensure!(super::disk_sha256(d) != sum && after.errors == 0, "r1: whole repair ({}): {}", r, text(&after));
    Ok(String::from("r1 repair stopped in its check: disk unchanged; whole: repaired"))
}

// Ctrl+C: the "processes" are numbers that are no task (far above every task number), so a
// wrong request_exit hits nobody; i4 has a real task to see who is asked to end.
const P1: u64 = 0x3000_0000_0001;
const P2: u64 = 0x3000_0000_0002;

/// Ctrl+C state saved and given back (the foreground stack taken off for the cases).
struct Keys {
    reader: u64,
    shell: u64,
    stack: Vec<u64>,
}

impl Keys {
    fn take() -> Result<Keys, String> {
        let stack = crate::console::foreground_take();
        Ok(Keys { reader: crate::console::line_reader(), shell: crate::console::kernel_shell(), stack })
    }
}

/// What was on the foreground stack when the Ctrl+C cases began: "pid name" or "pid (gone)".
fn stack_names(ids: &[u64]) -> String {
    let v: Vec<String> = ids
        .iter()
        .map(|&id| match crate::sched::task_info(id) {
            Some(t) => format!("{} {}", id, t.name),
            None => format!("{} (gone)", id),
        })
        .collect();
    if v.is_empty() { String::from("empty") } else { v.join(", ") }
}

impl Drop for Keys {
    fn drop(&mut self) {
        // Only what still lives: a process that ended meanwhile could not take itself off.
        let alive: Vec<u64> = self.stack.iter().copied().filter(|&id| crate::sched::task_info(id).is_some()).collect();
        crate::console::foreground_restore(&alive);
        crate::console::forget_line_reader(crate::console::line_reader());
        if self.reader != 0 {
            crate::console::note_line_reader(self.reader);
        }
        crate::console::set_kernel_shell(self.shell);
    }
}

/// A check as `pid`'s interruptible operation; `press` – Ctrl+C at the third question.  The
/// time from the key to the end of the check.
fn check_as(d: usize, pid: u64, press: bool) -> (Result<CheckReport, String>, u64) {
    let stop = crate::console::interruptible_begin(pid);
    let mut n = 0;
    let mut pressed = 0;
    let r = check::check(d, &mut |_, _| {
        n += 1;
        if press && n == 3 {
            crate::console::interrupt_foreground();
            pressed = crate::time::uptime_ms();
        }
        !stop.as_ref().map(|s| s.stopped()).unwrap_or(false)
    });
    let took = if pressed == 0 { u64::MAX } else { crate::time::uptime_ms() - pressed };
    (r, took)
}

static I4_STATE: AtomicU64 = AtomicU64::new(0); // 1 waiting, 2 asked to end, 3 timed out

fn i4_task(_: usize) {
    I4_STATE.store(1, SeqCst);
    let t0 = crate::time::uptime_ms();
    loop {
        if crate::sched::should_exit() {
            I4_STATE.store(2, SeqCst);
            return;
        }
        if crate::time::uptime_ms() - t0 > 30_000 {
            I4_STATE.store(3, SeqCst);
            return;
        }
        crate::time::sleep_ms(1);
    }
}

/// i1 – the top of the stack; i2 – the last line reader (empty stack); i3 – the kernel shell;
/// i4 – a process with no operation on top: it is asked to end, the operation below goes on.
fn i1_i4(base: usize) -> Result<String, String> {
    let keys = Keys::take()?;
    crate::console::set_kernel_shell(0);
    crate::console::forget_line_reader(crate::console::line_reader());
    let mut times = Vec::new();
    // i1
    crate::console::push_foreground(P1);
    let (r, took) = check_as(base, P1, true);
    crate::console::remove_foreground(P1);
    ensure!(stopped(&r) && took < 1_000, "i1: the top of the stack: {:?} after {} ms", r.as_ref().map(text), took);
    times.push(took);
    // i2
    crate::console::note_line_reader(P1);
    let (r, took) = check_as(base, P1, true);
    crate::console::forget_line_reader(P1);
    ensure!(stopped(&r) && took < 1_000, "i2: the line reader: {:?} after {} ms", r.as_ref().map(text), took);
    times.push(took);
    // i3
    crate::console::set_kernel_shell(P2);
    let (r, took) = check_as(base, P2, true);
    crate::console::set_kernel_shell(0);
    ensure!(stopped(&r) && took < 1_000, "i3: the kernel shell: {:?} after {} ms", r.as_ref().map(text), took);
    times.push(took);
    // i4 – a real task on top, without an operation; the check (P1, line reader) is below.
    I4_STATE.store(0, SeqCst);
    let t = crate::sched::spawn("i4-top", i4_task, 0).map_err(|e| format!("i4: spawn: {}", e))?;
    let started = bkl::unlocked(|| wait_for(10_000, || I4_STATE.load(SeqCst) != 0));
    ensure!(started, "i4: the task did not start");
    crate::console::push_foreground(t);
    crate::console::note_line_reader(P1);
    let (r, _) = check_as(base, P1, true);
    crate::console::remove_foreground(t);
    crate::console::forget_line_reader(P1);
    let ended = bkl::unlocked(|| wait_for(10_000, || I4_STATE.load(SeqCst) >= 2));
    crate::sched::reap();
    let before = stack_names(&keys.stack);
    ensure!(r.is_ok(), "i4: the operation below the top was stopped: {:?}", r.err());
    ensure!(ended && I4_STATE.load(SeqCst) == 2, "i4: the top task was not asked to end (state {})", I4_STATE.load(SeqCst));
    drop(keys);
    Ok(format!("i1-i3 Ctrl+C stopped the top / the line reader / the kernel shell in {:?} ms, the task lives on; i4 a task on top is asked to end, the operation below goes on (foreground stack before the cases, put back after: {})", times, before))
}

/// i5 – races of Ctrl+C with the end of an operation and of a process.
fn i5() -> Result<String, String> {
    let keys = Keys::take()?;
    crate::console::set_kernel_shell(0);
    crate::console::forget_line_reader(crate::console::line_reader());
    // The operation ended just before the key: nobody is stopped.
    crate::console::note_line_reader(P1);
    let g = crate::console::interruptible_begin(P1).ok_or("i5: no free entry")?;
    drop(g);
    ensure!(!crate::console::interrupt_foreground(), "i5: Ctrl+C after the end of the operation was used");
    // The line reader ended: LINE_READER = 0, Ctrl+C on an empty stack does nothing.
    let g = crate::console::interruptible_begin(P1).ok_or("i5: no free entry")?;
    crate::console::forget_line_reader(P1);
    ensure!(crate::console::line_reader() == 0, "i5: the line reader stays after its end");
    ensure!(!crate::console::interrupt_foreground() && !g.stopped(), "i5: Ctrl+C reached a process that ended reading");
    drop(g);
    // A stop does not pass to the next owner of the entry.
    crate::console::note_line_reader(P1);
    let g = crate::console::interruptible_begin(P1).ok_or("i5: no free entry")?;
    ensure!(crate::console::interrupt_foreground() && g.stopped(), "i5: Ctrl+C did not stop the line reader");
    drop(g);
    let g2 = crate::console::interruptible_begin(P2).ok_or("i5: no free entry")?;
    ensure!(!g2.stopped(), "i5: a new operation inherited the stop");
    drop(g2);
    crate::console::forget_line_reader(P1);
    drop(keys);
    Ok(String::from("i5 Ctrl+C after the end of an operation / of the line reader: nothing; a stop never passes to the next owner"))
}

static I6_STATE: AtomicU64 = AtomicU64::new(0); // 1 line seen, 2 go on, 3 ended
static I6_OUT: AtomicU64 = AtomicU64::new(0); // bit 0 "not available" line, bit 1 "stopped"
static I6_DISK: AtomicU64 = AtomicU64::new(0);

fn i6_task(_: usize) {
    let d = I6_DISK.load(SeqCst);
    let mut cwd = String::from("/");
    let out = bkl::with(|| {
        crate::shell::sysctl(crate::shell::SYSCTL_DESOFS_CHECK, d, None, &mut cwd, &mut |line| {
            if line.contains("Ctrl+C is not available now") && line.contains("kill ") {
                I6_OUT.fetch_or(1, SeqCst);
                I6_STATE.store(1, SeqCst);
                let t0 = crate::time::uptime_ms();
                while I6_STATE.load(SeqCst) == 1 && crate::time::uptime_ms() - t0 < 10_000 {
                    crate::time::sleep_ms(1);
                }
            }
        })
    })
    .unwrap_or_default();
    if out.contains(": stopped") && out.contains("nothing was changed") {
        I6_OUT.fetch_or(2, SeqCst);
    }
    I6_STATE.store(3, SeqCst);
}

/// i6 – every entry taken: the check runs without Ctrl+C and says so; kill still stops it.
fn i6(base: usize) -> Result<String, String> {
    let full0 = crate::console::INTERRUPTIBLE_FULL.load(SeqCst);
    let mut taken = Vec::new();
    while let Some(g) = crate::console::interruptible_begin(P2 + 16 + taken.len() as u64) {
        taken.push(g);
        ensure!(taken.len() <= 64, "i6: more than 64 entries");
    }
    // Without Ctrl+C a whole check goes to its end.
    let (r, _) = check_as(base, P1, false);
    let after_full = crate::console::INTERRUPTIBLE_FULL.load(SeqCst) - full0;
    ensure!(r.is_ok() && after_full >= 1, "i6: no entry: the check {:?}, {} counted", r.err(), after_full);
    I6_DISK.store(base as u64, SeqCst);
    I6_STATE.store(0, SeqCst);
    I6_OUT.store(0, SeqCst);
    let t = crate::sched::spawn("i6-check", i6_task, 0).map_err(|e| format!("i6: spawn: {}", e))?;
    let ok = bkl::unlocked(|| {
        let seen = wait_for(60_000, || I6_STATE.load(SeqCst) != 0);
        crate::sched::request_exit(t);
        I6_STATE.store(2, SeqCst);
        seen && wait_for(60_000, || I6_STATE.load(SeqCst) == 3)
    });
    crate::sched::reap();
    let n = taken.len();
    drop(taken);
    ensure!(ok, "i6: the check through sysctl did not end");
    ensure!(I6_OUT.load(SeqCst) == 3, "i6: output flags {} (1 the \"not available\" line, 2 stopped by kill)", I6_OUT.load(SeqCst));
    Ok(format!("i6 all {} entries taken: the check says Ctrl+C is not available, kill still stops it", n))
}

static I7_LEFT: AtomicU64 = AtomicU64::new(0);
const I7_TASKS: usize = 4;
const I7_ROUNDS: u64 = 100_000;

fn i7_task(k: usize) {
    let id = P2 + 1_000 + k as u64;
    for _ in 0..I7_ROUNDS {
        crate::console::push_foreground(id);
        crate::console::remove_foreground(id);
    }
    I7_LEFT.fetch_sub(1, SeqCst);
}

/// i7 – the foreground stack changed from four tasks at once (as processes start and end on
/// several CPUs): 100 000 pushes and removals each; at the end the stack is empty again – no
/// removed entry came back.
fn i7() -> Result<String, String> {
    let keys = Keys::take()?;
    I7_LEFT.store(I7_TASKS as u64, SeqCst);
    let mut spawned = 0;
    for k in 0..I7_TASKS {
        if crate::sched::spawn("fg-race", i7_task, k).is_ok() {
            spawned += 1;
        }
    }
    if spawned < I7_TASKS {
        I7_LEFT.fetch_sub((I7_TASKS - spawned) as u64, SeqCst);
    }
    let ended = bkl::unlocked(|| wait_for(120_000, || I7_LEFT.load(SeqCst) == 0));
    crate::sched::reap();
    let left = crate::console::foreground_take();
    drop(keys);
    ensure!(spawned == I7_TASKS && ended, "i7: {} of {} tasks, ended {}", spawned, I7_TASKS, ended);
    ensure!(left.is_empty(), "i7: entries left on the foreground stack after the race: {:?}", left);
    Ok(format!("i7 {} tasks x {} pushes and removals at once: the foreground stack empty after", I7_TASKS, I7_ROUNDS))
}
