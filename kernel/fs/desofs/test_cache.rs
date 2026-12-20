// DESOFS TEST 29–32 – the block cache (cache.rs): hits without reading the disk, an
// address used again for other contents (the old copy never comes back), the global limit
// (frames + index) and its return at unmount, nothing from a failed commit, a damaged
// cached copy caught by the SHA-256 on the hit.  Every image is a RAM disk.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use core::sync::atomic::{AtomicU64, Ordering};

use super::cache;
use super::probe;
use super::test_write::{formatted, mount, params, pattern, read_all, write_all, T};

/// The test's RAM disk goes when the test ends, however it ends (declared before the
/// volume, so the volume is dropped first).  Without it every round of `LOOP=desofs` kept
/// ~20 MiB of RAM disks on the heap and the third round ran out of it.
struct Rm(usize);

impl Drop for Rm {
    fn drop(&mut self) {
        block::remove(self.0);
    }
}
use crate::block::{self, BlockDevice, BlockError, RamDisk};
use crate::fs::FileSystem;

macro_rules! ensure {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            return Err(format!($($msg)*));
        }
    };
}

/// 29: hits.  A fresh mount starts empty; the first read of a file reads the disk, the
/// second reads nothing; a block a commit wrote serves the next read straight away.
pub fn t_hits() -> T {
    let d = formatted(1024)?;
    let _rm = Rm(d);
    let data = pattern(40 * 1024, 29);
    {
        let mut v = mount(d)?;
        v.mkdir("/dir").map_err(|e| format!("mkdir: {}", e))?;
        v.create("/dir/f").map_err(|e| format!("create: {}", e))?;
        write_all(&mut v, "/dir/f", 0, &data)?;
    }
    let mut v = mount(d)?;
    ensure!(v.cache.len() == 0 && v.cache.held() == 0, "a fresh mount holds {} blocks / {} B", v.cache.len(), v.cache.held());
    let r0 = v.prof.blk_reads;
    ensure!(read_all(&mut v, "/dir/f")? == data, "first read differs");
    let (r1, h1) = (v.prof.blk_reads, v.cache.stats.hits);
    ensure!(r1 > r0, "the first read read no block from the disk");
    ensure!(read_all(&mut v, "/dir/f")? == data, "second read differs");
    let (r2, h2) = (v.prof.blk_reads, v.cache.stats.hits);
    ensure!(r2 == r1 && h2 > h1, "second read: {} disk reads (want 0), {} hits", r2 - r1, h2 - h1);
    // A commit's blocks serve the next read (after its second flush).
    let more = pattern(8 * 1024, 30);
    write_all(&mut v, "/dir/f", 0, &more)?;
    ensure!(v.cache.stats.commit_inserts > 0, "the commit put nothing into the cache");
    let r3 = v.prof.blk_reads;
    let mut want = data.clone();
    want[..more.len()].copy_from_slice(&more);
    ensure!(read_all(&mut v, "/dir/f")? == want, "read after the write differs");
    ensure!(v.prof.blk_reads == r3, "read after the write read {} blocks from the disk", v.prof.blk_reads - r3);
    Ok(format!("first read {} blocks from the disk, the second 0 ({} hits); a write's blocks served the next read from the cache", r1 - r0, h2 - h1))
}

/// 30: an address used again.  (a) The key: a block cached under one checksum is not
/// found under another – the entry is dropped as stale and not found again under the old
/// one either.  (b) On a small volume files are deleted and written again with other
/// contents until blocks come back at addresses the cache holds: every read equals the new
/// contents, no stale copy ever reaches the SHA-256 check (`bad` stays 0).
pub fn t_reuse() -> T {
    // (a) the key, on its own.
    let mut c = cache::BlockCache::new();
    let (a, b) = (pattern(4096, 301), pattern(4096, 302));
    let (sa, sb) = (super::sha256(&a), super::sha256(&b));
    let mut out = alloc::vec![0u8; 4096];
    c.insert(500, &sa, &a, true, false);
    ensure!(c.get(500, &sa, &mut out) && out == a, "a block is not found under its own checksum");
    ensure!(!c.get(500, &sb, &mut out), "a block was found under another checksum");
    ensure!(c.stats.stale == 1 && !c.holds(500), "the stale entry was not dropped");
    ensure!(!c.get(500, &sa, &mut out), "the dropped entry came back");
    c.insert(500, &sa, &a, true, false);
    c.insert(500, &sb, &b, true, false);
    ensure!(c.stats.replaced == 1 && c.get(500, &sb, &mut out) && out == b && !c.get(500, &sa, &mut out), "a new block at the same address did not replace the old one");
    drop(c);
    // (b) on a volume.
    let d = formatted(128)?;
    let _rm = Rm(d);
    let mut v = mount(d)?;
    let mut rounds = 0;
    for r in 0..60u32 {
        let name = format!("/f{}", r % 3);
        let _ = v.remove(&name);
        v.create(&name).map_err(|e| format!("create {}: {}", name, e))?;
        let data = pattern(12 * 1024 + r as usize * 100, 1000 + r);
        write_all(&mut v, &name, 0, &data)?;
        ensure!(read_all(&mut v, &name)? == data, "round {}: {} differs", r, name);
        rounds += 1;
        if v.cache.stats.replaced + v.cache.stats.stale >= 20 {
            break;
        }
    }
    let again = v.cache.stats.replaced + v.cache.stats.stale;
    ensure!(again > 0, "no address was used again with other contents in {} rounds", rounds);
    ensure!(v.cache.stats.bad == 0, "{} stale copies reached the SHA-256 check (the key must catch them)", v.cache.stats.bad);
    Ok(format!("the key: another checksum = not found, the entry dropped; {} rounds on 128 blocks: {} addresses used again for other contents, every read right, 0 failed checks", rounds, again))
}

/// Resets the test limit even when the test fails half-way.
struct LimitGuard;
impl Drop for LimitGuard {
    fn drop(&mut self) {
        cache::set_test_limit(0);
    }
}

/// 31: the global limit.  With a 300 KiB limit a 1 MiB file is written and read twice:
/// the caches never hold more (frames and index together, the name and node cache's frames
/// included – they come from the same budget), the reads are right, and unmounting gives
/// every byte back.  Then the kernel heap gate (`grow_gate`) and reservations
/// racing at its edge (`reserve_race`).
pub fn t_limit() -> T {
    let d = formatted(2048)?;
    let _rm = Rm(d);
    let used0 = cache::used();
    let lim = used0 + 300 * 1024;
    let _g = LimitGuard;
    cache::set_test_limit(lim);
    let data = pattern(1024 * 1024, 31);
    let mut peak = 0;
    {
        let mut v = mount(d)?;
        v.create("/big").map_err(|e| format!("create: {}", e))?;
        for (k, c) in data.chunks(64 * 1024).enumerate() {
            v.write("/big", (k * 64 * 1024) as u64, c).map_err(|e| format!("write: {}", e))?;
            peak = peak.max(cache::used());
            ensure!(cache::used() <= lim, "after write {}: {} B held, limit {}", k, cache::used(), lim);
        }
        for pass in 0..2 {
            ensure!(read_all(&mut v, "/big")? == data, "pass {}: the file differs", pass);
            peak = peak.max(cache::used());
            ensure!(cache::used() <= lim, "after read {}: {} B held, limit {}", pass, cache::used(), lim);
        }
        ensure!(v.cache.stats.evictions > 0, "1 MiB through a 300 KiB cache replaced nothing");
        let held = v.cache.held() + v.nc.held_bytes();
        ensure!(held == cache::used() - used0, "the volume holds {} B (block cache {}, name and node cache {}), the budget says {}", held, v.cache.held(), v.nc.held_bytes(), cache::used() - used0);
    }
    ensure!(cache::used() == used0, "after unmount {} B still held (was {})", cache::used(), used0);
    let gate = grow_gate()?;
    Ok(format!("1 MiB through a {} KiB limit: at most {} KiB held (frames + index), replaced blocks, every byte back at unmount; {}", (lim - used0) / 1024, (peak - used0) / 1024, gate))
}

/// 31, second part: the index grows only with room in the kernel heap gate.  The heap is
/// promised away in tickets (1 MiB, then 4 KiB – less than one 64-slot index is left), a
/// fresh cache's first insert must find no room: the index does not grow, the block is not
/// cached, the cache stays usable; with the tickets given back the same insert works.  The
/// window is a few microseconds – programs asking for heap meanwhile would be refused.
fn grow_gate() -> Result<String, String> {
    use crate::memory::heap;
    let (res0, under0) = heap::reserved();
    let mut c = cache::BlockCache::new();
    let data = pattern(4096, 311);
    let sha = super::sha256(&data);
    let refused0 = c.stats.refused;
    let (_, gate_refused0) = crate::memory::heapacct::grow_counts();
    let mut tickets = alloc::vec::Vec::new();
    while let Some(t) = heap::reserve(1 << 20) {
        tickets.push(t);
    }
    while let Some(t) = heap::reserve(4096) {
        tickets.push(t);
    }
    let promised: usize = tickets.iter().map(|t| t.bytes()).sum();
    c.insert(900, &sha, &data, true, false);
    let held_full = c.holds(900);
    let refused = c.stats.refused - refused0;
    drop(tickets);
    let (res1, under1) = heap::reserved();
    ensure!(!held_full, "the index grew with the heap gate closed ({} KiB promised)", promised / 1024);
    ensure!(refused == 1, "with the gate closed the insert was not refused ({} refusals)", refused);
    let (_, gate_refused1) = crate::memory::heapacct::grow_counts();
    ensure!(gate_refused1 > gate_refused0, "grow() did not report the closed gate (heapacct)");
    ensure!(res1 == res0 && under1 == under0, "after the tickets: {} B promised (was {}), {} underflows (was {})", res1, res0, under1, under0);
    c.insert(900, &sha, &data, true, false);
    let mut out = alloc::vec![0u8; 4096];
    ensure!(c.get(900, &sha, &mut out) && out == data, "with room again the block was not cached");
    let race = reserve_race()?;
    Ok(format!("heap gate closed ({} MiB promised): the index did not grow, the insert refused, with room again it worked; {}", promised >> 20, race))
}

/// 31, third part: reservations racing at the edge.  The heap is promised away down to
/// RACE_ROOM; RACE_TASKS kernel tasks then each, RACE_ROUNDS times: reserve RACE_CHUNK,
/// allocate it while holding the ticket, drop the ticket, keep the blocks a moment (the case a
/// stale `used` used to miss), free them.  The room fits three tickets, not six, so some are
/// refused.  After every allocation a task samples the heap in use: it must never pass the
/// limit minus the filler tickets (they promise, they do not allocate) by more than
/// RACE_SLACK – what the rest of the kernel allocates meanwhile without asking.  At the end
/// nothing is promised and no ticket was given back twice.
const RACE_TASKS: usize = 6;
const RACE_ROUNDS: usize = 40;
const RACE_CHUNK: usize = 192 * 1024;
const RACE_ROOM: usize = 640 * 1024;
const RACE_SLACK: usize = 1024 * 1024;
static RACE_DONE: AtomicU64 = AtomicU64::new(0);
static RACE_GOT: AtomicU64 = AtomicU64::new(0);
static RACE_REFUSED: AtomicU64 = AtomicU64::new(0);
static RACE_PEAK: AtomicU64 = AtomicU64::new(0);

fn race_task(_: usize) {
    use crate::memory::heap;
    for _ in 0..RACE_ROUNDS {
        match heap::reserve(RACE_CHUNK) {
            Some(t) => {
                RACE_GOT.fetch_add(1, Ordering::SeqCst);
                let mut v: alloc::vec::Vec<u8> = alloc::vec::Vec::new();
                if v.try_reserve_exact(RACE_CHUNK - 4096).is_ok() {
                    v.resize(RACE_CHUNK - 4096, 0x5A);
                }
                RACE_PEAK.fetch_max(heap::in_use() as u64, Ordering::SeqCst);
                drop(t);
                crate::sched::yield_now();
                RACE_PEAK.fetch_max(heap::in_use() as u64, Ordering::SeqCst);
                drop(v);
            }
            None => {
                RACE_REFUSED.fetch_add(1, Ordering::SeqCst);
                crate::sched::yield_now();
            }
        }
    }
    RACE_DONE.fetch_add(1, Ordering::SeqCst);
}

fn reserve_race() -> Result<String, String> {
    use crate::memory::heap;
    let (res0, under0) = heap::reserved();
    let limit = heap::HEAP_MAX_SIZE - heap::KERNEL_RESERVE;
    RACE_DONE.store(0, Ordering::SeqCst);
    RACE_GOT.store(0, Ordering::SeqCst);
    RACE_REFUSED.store(0, Ordering::SeqCst);
    RACE_PEAK.store(0, Ordering::SeqCst);
    // Promise everything above RACE_ROOM (1 MiB tickets, then 16 KiB).
    let mut fill = alloc::vec::Vec::new();
    let room = |c: usize| limit.saturating_sub(c);
    while room(heap::committed()) > RACE_ROOM + (1 << 20) {
        match heap::reserve(1 << 20) {
            Some(t) => fill.push(t),
            None => break,
        }
    }
    while room(heap::committed()) > RACE_ROOM {
        match heap::reserve(16 * 1024) {
            Some(t) => fill.push(t),
            None => break,
        }
    }
    let filled: usize = fill.iter().map(|t| t.bytes()).sum();
    let bound = limit.saturating_sub(filled) + RACE_SLACK;
    let mut spawned = 0;
    for i in 0..RACE_TASKS {
        if crate::sched::spawn("reserve-race", race_task, i).is_ok() {
            spawned += 1;
        }
    }
    let t0 = crate::time::uptime_ms();
    while RACE_DONE.load(Ordering::SeqCst) < spawned as u64 && crate::time::uptime_ms() - t0 < 60_000 {
        crate::time::sleep_ms(1);
    }
    drop(fill);
    crate::sched::reap();
    let (res1, under1) = heap::reserved();
    let (got, refused, peak) = (RACE_GOT.load(Ordering::SeqCst), RACE_REFUSED.load(Ordering::SeqCst), RACE_PEAK.load(Ordering::SeqCst) as usize);
    ensure!(spawned == RACE_TASKS, "only {} of {} race tasks started", spawned, RACE_TASKS);
    ensure!(RACE_DONE.load(Ordering::SeqCst) == spawned as u64, "race tasks did not finish in 60 s");
    ensure!(got > 0 && refused > 0, "no race at the edge: {} reservations got, {} refused", got, refused);
    ensure!(peak <= bound, "heap in use reached {} KiB, the gate allows {} KiB with {} KiB promised away (+{} KiB slack)", peak / 1024, limit / 1024, filled / 1024, RACE_SLACK / 1024);
    ensure!(res1 == res0 && under1 == under0, "after the race: {} B promised (was {}), {} underflows (was {})", res1, res0, under1, under0);
    Ok(format!("{} tasks racing at {} KiB of room: {} reservations got, {} refused, heap in use at most {} KiB below the bound, nothing left promised", spawned, RACE_ROOM / 1024, got, refused, bound.saturating_sub(peak) / 1024))
}

static FLUSHES: AtomicU64 = AtomicU64::new(0);
static FAIL_FLUSH: AtomicU64 = AtomicU64::new(0);

/// A RAM disk whose N-th flush fails (counted from the start).
struct FlushFail {
    inner: RamDisk,
}

impl BlockDevice for FlushFail {
    fn name(&self) -> &str {
        "flushfail"
    }
    fn description(&self) -> String {
        String::from("RAM disk with a failing flush")
    }
    fn sector_count(&self) -> u64 {
        self.inner.sector_count()
    }
    fn read_only(&self) -> bool {
        false
    }
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), BlockError> {
        self.inner.read(lba, buf)
    }
    fn write(&mut self, lba: u64, buf: &[u8]) -> Result<(), BlockError> {
        self.inner.write(lba, buf)
    }
    fn flush(&mut self) -> Result<(), BlockError> {
        let n = FLUSHES.fetch_add(1, Ordering::SeqCst) + 1;
        if n == FAIL_FLUSH.load(Ordering::SeqCst) {
            return Err(BlockError::Io);
        }
        Ok(())
    }
}

/// 32: nothing uncommitted, a damaged copy caught.  (a) A commit whose first or second
/// flush fails puts nothing into the cache (the volume turns read-only as before).
/// (b) Every cached copy of a file damaged in memory: the next read still returns the
/// right contents – each hit fails its SHA-256, is dropped and read from the disk.
pub fn t_safety() -> T {
    let mut flushes = [0u64; 2];
    for (k, which) in [1u64, 2].iter().enumerate() {
        FAIL_FLUSH.store(0, Ordering::SeqCst);
        let d = block::register(Box::new(FlushFail { inner: RamDisk::new("flushfail", 512 * 8) })).unwrap_or(usize::MAX);
        let _rm = Rm(d);
        super::format::format(d, &params()).map_err(|e| format!("format: {}", e))?;
        let mut v = mount(d)?;
        v.create("/f").map_err(|e| format!("create: {}", e))?;
        write_all(&mut v, "/f", 0, &pattern(8 * 1024, 32))?;
        let before = v.cache.stats.commit_inserts;
        FAIL_FLUSH.store(FLUSHES.load(Ordering::SeqCst) + which, Ordering::SeqCst);
        let r = v.write("/f", 0, &pattern(8 * 1024, 33));
        FAIL_FLUSH.store(0, Ordering::SeqCst);
        ensure!(r.is_err(), "the write with flush {} failing succeeded", which);
        ensure!(v.read_only_reason().is_some(), "flush {} failed but the volume stayed writable", which);
        ensure!(v.cache.stats.commit_inserts == before, "flush {} failed but {} blocks of that commit entered the cache", which, v.cache.stats.commit_inserts - before);
        flushes[k] = *which;
    }
    // (b) damaged copies.
    let d = formatted(1024)?;
    let _rm = Rm(d);
    let data = pattern(64 * 1024, 34);
    {
        let mut v = mount(d)?;
        v.create("/g").map_err(|e| format!("create: {}", e))?;
        write_all(&mut v, "/g", 0, &data)?;
    }
    let mut v = mount(d)?;
    ensure!(read_all(&mut v, "/g")? == data, "first read differs");
    let total = probe(d).total_blocks;
    let mut damaged = 0;
    for a in 0..total {
        if v.cache.damage(a) {
            damaged += 1;
        }
    }
    ensure!(damaged > 0, "nothing was cached to damage");
    let r0 = v.prof.blk_reads;
    ensure!(read_all(&mut v, "/g")? == data, "a damaged cached copy was returned");
    ensure!(v.cache.stats.bad > 0, "no hit noticed the damage");
    ensure!(v.read_only_reason().is_none(), "the volume turned read-only because of a damaged cache copy (the disk is fine)");
    Ok(format!("a failing flush {} / {}: nothing of that commit cached; {} cached copies damaged: {} caught by the SHA-256 on the hit, read again from the disk ({} blocks), contents right", flushes[0], flushes[1], damaged, v.cache.stats.bad, v.prof.blk_reads - r0))
}
