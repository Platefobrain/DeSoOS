// DESOFS TEST 37 – the name and node cache (ncache.rs).
//
//   m1  mirror: every hit is checked against the walk through the blocks (`verify`), 5000
//       random operations with a fixed seed through the VFS (stat, read, write, truncate,
//       create, remove, rename – over an existing file too, a directory moved elsewhere –
//       mkdir, rmdir, read_dir, stat through a file) on a tree of 3 levels, against a model;
//       every 1000 operations a snapshot created and deleted (rescan) and the cache audited;
//       0 differences, more than half of the lookups hits
//   m2  a node number used again (LIFO): the old name is gone, the new one gives the new node –
//       for a file and for a directory
//   m3  an operation that fails – without mounting again (a new mount would start an empty
//       cache and prove nothing): `nc_audit()` checks every entry against the blocks right
//       after the abort, on the same Volume: a writing operation that changes a node and looks
//       it up again in its own transaction (`nc_test_abort` – the mutant ncwriteinsert leaves
//       the uncommitted node behind), a write whose commit fails (read-only after it, the
//       cache refilled from the committed state), a rename that fails on a read error after it
//       already changed the target directory
//   m4  snapshots: restore and delete clear the cache; a view has a cache of its own and keeps
//       the snapshot's state while the live volume changes
//   m5  a cached node damaged in memory: dropped on the hit (bad + 1), the answer from the blocks
//   m6  no room in the budget: the cache stays off, the same operations give the same answers
//   m7  the criterion: stat and then read of each of 1000 small files – once without the cache,
//       once with it, on the same image with the same warm-up of the block cache: block accesses
//       per operation with the cache below half of those without; the heap rise not higher

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::test_crash::{attach, formatted as formatted_img, Log, Rng};
use super::test_write::{check, formatted, mount, pattern, read_all, write_all, Model, T};
use super::vol::Volume;
use crate::block;
use crate::fs::{self, FileSystem, FileType, FsError};

macro_rules! ensure {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            return Err(format!($($msg)*));
        }
    };
}

fn join(dir: &str, name: &str) -> String {
    if dir == "/" { format!("/{}", name) } else { format!("{}/{}", dir, name) }
}

fn parent(p: &str) -> &str {
    match p.rfind('/') {
        Some(0) => "/",
        Some(i) => &p[..i],
        None => "/",
    }
}

fn dirs(m: &Model) -> Vec<String> {
    let mut v = alloc::vec![String::from("/")];
    v.extend(m.iter().filter(|(_, d)| d.is_none()).map(|(k, _)| k.clone()));
    v
}

fn files(m: &Model) -> Vec<String> {
    m.iter().filter(|(_, d)| d.is_some()).map(|(k, _)| k.clone()).collect()
}

fn pick<'a>(rng: &mut Rng, v: &'a [String]) -> Option<&'a String> {
    if v.is_empty() { None } else { Some(&v[(rng.next() % v.len() as u64) as usize]) }
}

/// The audit of the volume mounted at `at`: (checked, different, first difference).
fn audit_at(at: &str) -> Result<(usize, usize, Option<String>), String> {
    let mut r = Err(String::from("not mounted"));
    fs::with_desofs_at(at, &mut |v| r = v.nc_audit());
    r
}

/// The model operations through the VFS on the DeSoFS volume mounted at `at`.
fn run(at: &str, ops: usize, seed: u64, snapshots: bool) -> Result<(Model, usize), String> {
    let full = |k: &str| if k == "/" { String::from(at) } else { format!("{}{}", at, k) };
    let mut m = Model::new();
    for d in ["/d0", "/d1", "/d0/e0", "/d1/e1", "/d0/e0/f0", "/d0/m0", "/d1/m1"] {
        fs::mkdir(&full(d)).map_err(|e| format!("mkdir {}: {}", d, e))?;
        m.insert(String::from(d), None);
    }
    let mut rng = Rng(seed);
    let mut audits = 0;
    for i in 0..ops {
        let what = |op: &str, p: &str| format!("operation {} ({} {})", i, op, p);
        let r = rng.next() % 100;
        let ds = dirs(&m);
        let fl = files(&m);
        if r < 28 {
            // stat of a file name that may or may not be there
            let c = join(pick(&mut rng, &ds).unwrap(), &format!("x{}", rng.next() % 8));
            match (fs::stat(&full(&c)), m.get(&c)) {
                (Ok(md), Some(Some(data))) => ensure!(md.kind == FileType::File && md.size == data.len() as u64, "{}: size {} want {}", what("stat", &c), md.size, data.len()),
                (Ok(md), Some(None)) => ensure!(md.kind == FileType::Directory, "{}: not a directory", what("stat", &c)),
                (Err(FsError::NotFound), None) => {}
                (got, want) => return Err(format!("{}: {:?}, the model has {:?}", what("stat", &c), got.map(|x| x.size), want.map(|d| d.as_ref().map(|x| x.len())))),
            }
        } else if r < 46 {
            if let Some(f) = pick(&mut rng, &fl) {
                let md = fs::stat(&full(f)).map_err(|e| format!("{}: {}", what("stat", f), e))?;
                let mut buf = alloc::vec![0u8; md.size as usize];
                let n = if buf.is_empty() { 0 } else { fs::read(&full(f), 0, &mut buf).map_err(|e| format!("{}: {}", what("read", f), e))? };
                ensure!(n == buf.len() && Some(&buf) == m.get(f).and_then(|d| d.as_ref()), "{}: contents differ", what("read", f));
            }
        } else if r < 58 {
            let c = join(pick(&mut rng, &ds).unwrap(), &format!("x{}", rng.next() % 8));
            if matches!(m.get(&c), Some(None)) {
                continue;
            }
            let len = (rng.next() % 300) as usize;
            let data = pattern(len, rng.next() as u32);
            if m.contains_key(&c) {
                fs::truncate(&full(&c), 0).map_err(|e| format!("{}: {}", what("truncate", &c), e))?;
            } else {
                fs::create(&full(&c)).map_err(|e| format!("{}: {}", what("create", &c), e))?;
            }
            if len > 0 {
                fs::write(&full(&c), 0, &data).map_err(|e| format!("{}: {}", what("write", &c), e))?;
            }
            m.insert(c, Some(data));
        } else if r < 66 {
            if let Some(f) = pick(&mut rng, &fl).cloned() {
                fs::remove(&full(&f)).map_err(|e| format!("{}: {}", what("remove", &f), e))?;
                m.remove(&f);
            }
        } else if r < 76 {
            if let Some(f) = pick(&mut rng, &fl).cloned() {
                let t = join(pick(&mut rng, &ds).unwrap(), &format!("x{}", rng.next() % 8));
                if t == f || matches!(m.get(&t), Some(None)) {
                    continue;
                }
                fs::rename(&full(&f), &full(&t)).map_err(|e| format!("{} -> {}: {}", what("rename", &f), t, e))?;
                let d = m.remove(&f).unwrap();
                m.insert(t, d);
            }
        } else if r < 82 {
            let d = pick(&mut rng, &ds).unwrap().clone();
            let mut got: Vec<String> = fs::read_dir(&full(&d)).map_err(|e| format!("{}: {}", what("read_dir", &d), e))?.into_iter().map(|e| e.name).collect();
            got.sort();
            let mut want: Vec<String> = m.keys().filter(|k| parent(k) == d).map(|k| String::from(&k[k.rfind('/').unwrap() + 1..])).collect();
            want.sort();
            ensure!(got == want, "{}: {:?} want {:?}", what("read_dir", &d), got, want);
        } else if r < 88 {
            let t = join(if rng.next() % 2 == 0 { "/d0" } else { "/d1" }, &format!("t{}", rng.next() % 2));
            match m.get(&t) {
                None => {
                    fs::mkdir(&full(&t)).map_err(|e| format!("{}: {}", what("mkdir", &t), e))?;
                    m.insert(t, None);
                }
                Some(None) if !m.keys().any(|k| parent(k) == t) => {
                    fs::remove(&full(&t)).map_err(|e| format!("{}: {}", what("rmdir", &t), e))?;
                    m.remove(&t);
                }
                _ => {}
            }
        } else if r < 94 {
            // A directory with its files moved to the other top directory.
            let name = if rng.next() % 2 == 0 { "m0" } else { "m1" };
            let (src, dst) = if m.contains_key(&join("/d0", name)) { (join("/d0", name), join("/d1", name)) } else { (join("/d1", name), join("/d0", name)) };
            if m.contains_key(&dst) {
                continue;
            }
            fs::rename(&full(&src), &full(&dst)).map_err(|e| format!("{} -> {}: {}", what("rename a directory", &src), dst, e))?;
            let moved: Vec<String> = m.keys().filter(|k| **k == src || k.starts_with(&format!("{}/", src))).cloned().collect();
            for k in moved {
                let d = m.remove(&k).unwrap();
                m.insert(format!("{}{}", dst, &k[src.len()..]), d);
            }
        } else {
            // Paths that cannot be there: through a file, under a missing directory.
            if let Some(f) = pick(&mut rng, &fl) {
                let p = format!("{}/y", f);
                ensure!(matches!(fs::stat(&full(&p)), Err(FsError::NotADirectory) | Err(FsError::NotFound)), "{}: found", what("stat through a file", &p));
            }
            ensure!(matches!(fs::stat(&full("/nope/z")), Err(FsError::NotFound)), "{}: found", what("stat", "/nope/z"));
        }
        if (i + 1) % 1000 == 0 {
            if snapshots {
                let mut ok = Err(String::from("not mounted"));
                fs::with_desofs_at(at, &mut |v| ok = v.snapshot_create("nc").and_then(|_| v.snapshot_delete("nc")));
                ok.map_err(|e| format!("after operation {}: snapshot create + delete: {}", i, e))?;
            }
            let (checked, bad, first) = audit_at(at)?;
            ensure!(bad == 0, "after operation {}: {} of {} cache entries differ from the blocks - {}", i, bad, checked, first.unwrap_or_default());
            audits += 1;
        }
    }
    Ok((m, audits))
}

/// m1 (with the cache) or m6 (without room for it): `ops` operations on a fresh volume.
fn mirror(ops: usize, room: bool) -> Result<String, String> {
    const BLOCKS: u64 = 4096;
    let at = if room { "/nctest" } else { "/nctest-off" };
    if !room {
        // Just below what the tables need, whatever the other caches hold now.
        super::cache::set_test_limit(super::cache::used() + 16 * 4096);
    }
    let d = formatted(BLOCKS)?;
    let r = (|| -> Result<String, String> {
        let mut v = mount(d)?;
        v.nc.verify = true;
        let _ = fs::mkdir(at);
        fs::mount(at, Box::new(fs::Locked::new(v))).map_err(|e| format!("mount {}: {}", at, e))?;
        let r = run(at, ops, 0x5eed_0037 + ops as u64, room);
        let mut end = Err(String::from("not mounted"));
        if let Ok((m, audits)) = &r {
            fs::with_desofs_at(at, &mut |v| {
                end = (|| -> Result<String, String> {
                    check(v, d, m, "at the end")?;
                    let s = v.nc.stats;
                    ensure!(s.verify_diff == 0, "{} hits differed from the walk through the blocks", s.verify_diff);
                    let (hits, misses) = (s.node_hits + s.name_hits, s.node_misses + s.name_misses);
                    if room {
                        ensure!(v.nc.held(), "the cache did not start");
                        ensure!(hits * 2 > hits + misses, "only {} hits of {} lookups", hits, hits + misses);
                        Ok(format!("m1: {} operations and {} audits through the VFS (snapshots every 1000), 0 differences; hits {} nodes / {} names, misses {} / {} ({} %)", ops, audits, s.node_hits, s.name_hits, s.node_misses, s.name_misses, hits * 100 / (hits + misses).max(1)))
                    } else {
                        ensure!(!v.nc.held() && s.off == 1 && hits == 0, "the cache started without room (held {}, off {}, hits {})", v.nc.held(), s.off, hits);
                        Ok(format!("m6: no room - the cache off, {} operations with the same answers", ops))
                    }
                })();
            });
        }
        let _ = fs::unmount(at);
        let _ = fs::remove(at);
        r?;
        end
    })();
    if !room {
        super::cache::set_test_limit(0);
    }
    block::remove(d);
    r
}

/// m2 – a node number used again.
fn reuse() -> Result<String, String> {
    let d = formatted(1024)?;
    let r = (|| -> Result<String, String> {
        let mut v = mount(d)?;
        v.mkdir("/a").map_err(|e| format!("mkdir: {}", e))?;
        v.create("/a/f").map_err(|e| format!("create: {}", e))?;
        write_all(&mut v, "/a/f", 0, &pattern(100, 1))?;
        ensure!(read_all(&mut v, "/a/f")? == pattern(100, 1), "/a/f");
        let n1 = v.node_number("/a/f").map_err(|e| format!("number: {}", e))?;
        v.remove("/a/f").map_err(|e| format!("remove: {}", e))?;
        v.create("/a/g").map_err(|e| format!("create g: {}", e))?;
        write_all(&mut v, "/a/g", 0, &pattern(7, 2))?;
        let n2 = v.node_number("/a/g").map_err(|e| format!("number g: {}", e))?;
        ensure!(n1 == n2, "the case needs the number back: /a/f had {}, /a/g got {}", n1, n2);
        ensure!(matches!(v.stat("/a/f"), Err(FsError::NotFound)), "/a/f still found");
        ensure!(v.stat("/a/g").map(|m| m.size).ok() == Some(7) && read_all(&mut v, "/a/g")? == pattern(7, 2), "/a/g");
        // A directory with a file: removed, its number given to another directory.
        v.mkdir("/b").map_err(|e| format!("mkdir b: {}", e))?;
        v.create("/b/x").map_err(|e| format!("create b/x: {}", e))?;
        ensure!(v.stat("/b/x").is_ok(), "/b/x");
        let nb = v.node_number("/b").map_err(|e| format!("number b: {}", e))?;
        v.remove("/b/x").map_err(|e| format!("remove b/x: {}", e))?;
        v.remove("/b").map_err(|e| format!("rmdir b: {}", e))?;
        v.mkdir("/c").map_err(|e| format!("mkdir c: {}", e))?;
        let nc = v.node_number("/c").map_err(|e| format!("number c: {}", e))?;
        ensure!(matches!(v.stat("/b"), Err(FsError::NotFound)) && matches!(v.stat("/b/x"), Err(FsError::NotFound)), "/b or /b/x still found");
        ensure!(v.read_dir("/c").map(|l| l.is_empty()).unwrap_or(false), "/c not empty");
        let (checked, bad, first) = v.nc_audit()?;
        ensure!(bad == 0 && checked > 0, "audit: {} of {} differ - {}", bad, checked, first.unwrap_or_default());
        Ok(format!("m2: node {} of a removed file given to a new one, directory {} -> {} ({}), the old names gone", n1, nb, nc, if nb == nc { "the same number" } else { "another number" }))
    })();
    block::remove(d);
    r
}

fn audit_clean(v: &mut Volume, what: &str) -> Result<usize, String> {
    let (checked, bad, first) = v.nc_audit()?;
    ensure!(bad == 0, "{}: {} of {} cache entries differ from the blocks - {}", what, bad, checked, first.unwrap_or_default());
    ensure!(checked > 0, "{}: the audit found an empty cache", what);
    Ok(checked)
}

/// m3 – failed operations, the cache audited on the same Volume.
fn failed() -> Result<String, String> {
    const BLOCKS: u64 = 2048;
    let img = formatted_img(BLOCKS)?;
    let log = Rc::new(RefCell::new(Log::default()));
    let d = attach(&img, BLOCKS, BTreeMap::new(), Some(log.clone()));
    let r = (|| -> Result<String, String> {
        let mut v = mount(d)?;
        for p in ["/p", "/q"] {
            v.mkdir(p).map_err(|e| format!("mkdir {}: {}", p, e))?;
        }
        for (p, n, s) in [("/p/a", 100, 3u32), ("/q/other", 50, 4), ("/q/big", 1 << 20, 5)] {
            v.create(p).map_err(|e| format!("create {}: {}", p, e))?;
            write_all(&mut v, p, 0, &pattern(n, s))?;
        }
        let warm = |v: &mut Volume| -> Result<(), String> {
            for (p, n, s) in [("/p/a", 100, 3u32), ("/q/other", 50, 4)] {
                ensure!(read_all(v, p)? == pattern(n, s), "{} differs", p);
            }
            ensure!(v.stat("/q/big").map(|m| m.size).ok() == Some(1 << 20), "/q/big");
            Ok(())
        };
        // 1. A node changed and looked up again inside one writing operation, then an error.
        warm(&mut v)?;
        let n = v.nc_test_abort("/p/a")?;
        let c1 = audit_clean(&mut v, "after the aborted change")?;
        ensure!(!v.nc.node_entries().iter().any(|(k, _)| *k == n), "node {} (changed, then aborted) still in the cache", n);
        warm(&mut v)?;
        // 2. A read error in a rename after it already removed the target's entry (it drops
        //    the replaced file's tree): aborted whole, the volume stays writable.
        warm(&mut v)?;
        let qn = v.node_number("/q").map_err(|e| format!("number /q: {}", e))?;
        let ptrs = v.file_dspt("/q/big").map_err(|e| format!("pointer blocks: {}", e))?;
        ensure!(ptrs.len() >= 3, "the layout does not fit the case: {} pointer blocks at the top", ptrs.len());
        log.borrow_mut().fail_read = Some(ptrs[2]);
        v.cache.reject(ptrs[2]);
        let rr = v.rename("/p/a", "/q/big");
        log.borrow_mut().fail_read = None;
        ensure!(rr.is_err(), "the rename succeeded with an unreadable pointer block of the replaced file");
        ensure!(v.read_only_reason().is_none(), "a read error turned the volume read-only");
        ensure!(!v.nc.name_entries().iter().any(|(dir, _, _)| *dir == qn), "names of /q (changed in the aborted rename) still in the cache");
        let c2 = audit_clean(&mut v, "after the failed rename").or_else(|e| if e.contains("empty cache") { Ok(0) } else { Err(e) })?;
        warm(&mut v)?;
        let c2b = audit_clean(&mut v, "after the failed rename, refilled")?;
        ensure!(read_all(&mut v, "/q/big")? == pattern(1 << 20, 5), "/q/big not whole after the failed rename");
        // 3. A write whose commit fails: read-only, the cache only from the committed state.
        warm(&mut v)?;
        let w = log.borrow().writes;
        log.borrow_mut().fail_write = w + 1;
        ensure!(v.write("/p/a", 0, &pattern(100, 9)).is_err(), "the write with a failing commit succeeded");
        ensure!(v.read_only_reason().is_some(), "not read-only after the failed commit");
        warm(&mut v)?;
        let c3 = audit_clean(&mut v, "after the failed commit")?;
        Ok(format!("m3: an aborted change ({} entries audited, the node gone), a failed rename ({} + {} after refilling, the names of /q gone), a failed commit ({}) - 0 differences, no remount", c1, c2, c2b, c3))
    })();
    block::remove(d);
    r
}

/// m4 – snapshots.
fn snapshots() -> Result<String, String> {
    let d = formatted(1024)?;
    let r = (|| -> Result<String, String> {
        let mut v = mount(d)?;
        v.mkdir("/s").map_err(|e| format!("mkdir: {}", e))?;
        v.create("/s/f").map_err(|e| format!("create: {}", e))?;
        write_all(&mut v, "/s/f", 0, &pattern(10, 1))?;
        v.snapshot_create("s1")?;
        write_all(&mut v, "/s/f", 0, &pattern(20, 2))?;
        ensure!(read_all(&mut v, "/s/f")? == pattern(20, 2), "live after the change");
        let mut view = Volume::mount_snapshot(d, "s1")?;
        ensure!(read_all(&mut view, "/s/f")? == pattern(10, 1), "the view");
        write_all(&mut v, "/s/f", 0, &pattern(30, 3))?;
        ensure!(read_all(&mut v, "/s/f")? == pattern(30, 3), "live after a second change");
        ensure!(read_all(&mut view, "/s/f")? == pattern(10, 1) && view.nc.stats.node_hits > 0, "the view after the live change (hits {})", view.nc.stats.node_hits);
        drop(view);
        ensure!(v.nc.counts().0 > 0, "nothing cached before the restore");
        v.snapshot_restore("s1")?;
        ensure!(v.nc.counts() == (0, 0), "the cache not empty after the restore: {:?}", v.nc.counts());
        ensure!(read_all(&mut v, "/s/f")? == pattern(10, 1), "live after the restore");
        ensure!(v.nc.counts().0 > 0, "nothing cached after the restore");
        v.snapshot_delete("s1")?;
        ensure!(v.nc.counts() == (0, 0), "the cache not empty after the delete: {:?}", v.nc.counts());
        ensure!(read_all(&mut v, "/s/f")? == pattern(10, 1), "live after the delete");
        Ok(String::from("m4: a view keeps the snapshot's state (its own cache) while the live file changes twice; restore and delete empty the cache"))
    })();
    block::remove(d);
    r
}

/// m5 – a damaged cached node.
fn damaged() -> Result<String, String> {
    let d = formatted(1024)?;
    let r = (|| -> Result<String, String> {
        let mut v = mount(d)?;
        v.create("/f").map_err(|e| format!("create: {}", e))?;
        write_all(&mut v, "/f", 0, &pattern(123, 1))?;
        ensure!(v.stat("/f").map(|m| m.size).ok() == Some(123), "/f");
        let n = v.node_number("/f").map_err(|e| format!("number: {}", e))?;
        ensure!(v.nc.corrupt_node(n), "node {} not in the cache", n);
        let bad0 = v.nc.stats.bad;
        ensure!(v.stat("/f").map(|m| m.size).ok() == Some(123), "/f after the damage");
        ensure!(v.nc.stats.bad == bad0 + 1, "bad {} -> {}", bad0, v.nc.stats.bad);
        ensure!(v.stat("/f").map(|m| m.size).ok() == Some(123) && v.nc.stats.bad == bad0 + 1, "/f read again");
        Ok(String::from("m5: a damaged cached node dropped on the hit (bad + 1), the answer from the blocks"))
    })();
    block::remove(d);
    r
}

/// m7 – the criterion: one pass of stat + read per file.
fn pass(v: &mut Volume, n: usize) -> Result<(), String> {
    for i in 0..n {
        let p = format!("/bench/s{:04}", i);
        let md = v.stat(&p).map_err(|e| format!("stat {}: {}", p, e))?;
        let mut b = [0u8; 100];
        let got = v.read(&p, 0, &mut b[..md.size as usize]).map_err(|e| format!("read {}: {}", p, e))?;
        ensure!(got == 100, "read {}: {} bytes", p, got);
    }
    Ok(())
}

fn criterion() -> Result<String, String> {
    use crate::memory::heapacct;
    const FILES: usize = 1000;
    let d = formatted(2048)?;
    let r = (|| -> Result<String, String> {
        {
            let mut v = mount(d)?;
            v.mkdir("/bench").map_err(|e| format!("mkdir: {}", e))?;
            for i in 0..FILES {
                let p = format!("/bench/s{:04}", i);
                v.create(&p).map_err(|e| format!("create {}: {}", p, e))?;
                v.write(&p, 0, &pattern(100, i as u32)).map_err(|e| format!("write {}: {}", p, e))?;
            }
        }
        // (block accesses, heap rise) of the measured pass, the cache off or on; both after the
        // same warm-up pass (the cache off) on a fresh mount of the same image.
        let measure = |on: bool| -> Result<(u64, u64), String> {
            let mut v = mount(d)?;
            v.nc.disabled = true;
            pass(&mut v, FILES)?;
            v.nc.disabled = !on;
            let a0 = v.block_accesses();
            heapacct::scope_begin();
            pass(&mut v, FILES)?;
            let s = heapacct::scope_read();
            Ok((v.block_accesses() - a0, s.rise))
        };
        let (off, rise_off) = measure(false)?;
        let (on, rise_on) = measure(true)?;
        let ops = 2 * FILES as u64;
        ensure!(on * 2 < off, "with the cache {} block accesses ({:.1} per operation), without {} - not below half", on, on as f64 / ops as f64, off);
        ensure!(rise_on <= rise_off, "the heap rise with the cache {} B, without {} B", rise_on, rise_off);
        Ok(format!(
            "m7: {} files, stat + read each - block accesses per operation {}.{} with the cache, {}.{} without ({} %); heap rise {} B / {} B",
            FILES,
            on * 10 / ops / 10,
            on * 10 / ops % 10,
            off * 10 / ops / 10,
            off * 10 / ops % 10,
            on * 100 / off.max(1),
            rise_on,
            rise_off
        ))
    })();
    block::remove(d);
    r
}

pub fn t_name_cache() -> T {
    let mut parts = Vec::new();
    let mut errors = Vec::new();
    let cases: [(&str, fn() -> Result<String, String>); 7] = [
        ("m1", || mirror(5000, true)),
        ("m2", reuse),
        ("m3", failed),
        ("m4", snapshots),
        ("m5", damaged),
        ("m6", || mirror(2000, false)),
        ("m7", criterion),
    ];
    for (name, f) in cases {
        match f() {
            Ok(s) => parts.push(s),
            Err(e) => errors.push(format!("{}: {}", name, e)),
        }
    }
    ensure!(errors.is_empty(), "{}", errors.join(" | "));
    Ok(parts.join("; "))
}
