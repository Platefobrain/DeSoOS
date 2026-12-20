// Self-tests of file objects, pipes and process memory (selftest build only,
// --cfg selftest).  The tests run in programs from /bin (real syscalls from
// ring 3); the kernel checks the exit code and the output.

use alloc::string::String;

use crate::userspace::*;
use crate::{sched, serial_println};
use crate::time::ticks;

macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            serial_println!("[FILE TEST] FAIL: {}", format_args!($($msg)*));
            return;
        }
    };
}

fn wait_for(ms: u64, cond: impl Fn() -> bool) -> bool {
    let end = ticks() + ms;
    while !cond() {
        if ticks() > end {
            return false;
        }
        crate::time::sleep_ms(1);
    }
    true
}

/// Program from /bin with captured output; (how it ended, output).
fn run(path: &str, args: &[&str], ms: u64) -> Option<(ExitKind, String)> {
    let opts = SpawnOptions { stdin: Some(alloc::vec::Vec::new()), capture: true, ..SpawnOptions::default() };
    let id = exec(path, args, "/", &opts).ok()?;
    if !wait_for(ms, || sched::task_info(id).is_none()) {
        let _ = sched::request_exit(id);
        return None;
    }
    let kind = exit_info(id)?.kind;
    Some((kind, String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned()))
}

/// Removes a file or a directory with its contents; number of removed entries.
fn rm_rf(path: &str) -> u64 {
    let mut n = 0;
    if let Ok(entries) = crate::fs::read_dir(path) {
        for e in entries {
            n += rm_rf(&alloc::format!("{}/{}", path.trim_end_matches('/'), e.name));
        }
    }
    if crate::fs::remove(path).is_ok() {
        n += 1;
    }
    n
}

pub fn self_test() {
    serial_println!("[FILE TEST] Starting file object / pipe / process memory tests...");
    crate::selftest::begin();

    // 1. File objects: dup, dup2, seek, shared position (also with a child).
    let r = run("/bin/fdtest", &["fdtest"], 10_000);
    check!(r.is_some(), "fdtest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "fdtest: {:?} {:?}", kind, out.trim());
    serial_println!("[FILE TEST] 1/11 dup, dup2, seek, shared position (also with a spawned child): {} PASS", out.trim());

    // 2. Pipes: read / write, end of data, ERROR_CLOSED, 200 KiB through cat,
    // child output through a pipe, a waiting reader; chunk edges (4 KiB chunks), a full pipe
    // in small writes, two writers at once, throughput.
    use core::sync::atomic::Ordering::Relaxed as R;
    let (kb_p0, _) = crate::userspace::kbuf::stats();
    let (unused0, retry0) = (crate::userspace::pipe::PREPARED_UNUSED.load(R), crate::userspace::pipe::RETRIES.load(R));
    let r = run("/bin/pipetest", &["pipetest"], 60_000);
    check!(r.is_some(), "pipetest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "pipetest: {:?} {:?}", kind, out.trim());
    // Every byte's budget given back: no pipe of the test is left with data.
    check!(wait_for(2_000, || crate::userspace::kbuf::stats().0 <= kb_p0), "pipes: IPC buffer budget not returned: {} before, {} after", kb_p0, crate::userspace::kbuf::stats().0);
    serial_println!(
        "[FILE TEST] 2/11 pipes: EOF, ERROR_CLOSED, 200 KiB through cat, child output, blocking reader, chunk edges, the writers' pattern (no equal blocks, swaps found), two writers (prepared chunks unused {}, rounds repeated {}): {} PASS",
        crate::userspace::pipe::PREPARED_UNUSED.load(R) - unused0,
        crate::userspace::pipe::RETRIES.load(R) - retry0,
        out.trim()
    );

    // 3. Pipes in the shell: program | program, builtin | program,
    // three stages with redirection, syntax errors.
    let script: &[u8] = b"echo one two | cat\nprimes 30 | cat | cat > /pipe.out\ncat /pipe.out\nhelp | cat\necho x |\n\
mkdir /nd\necho inside > /nd/x.txt\nnofiles --dir-ro /nd cat x.txt\nnofiles --dir-ro /nd cat ../pipe.out\n\
nofiles --dir-ro /nd cp x.txt y.txt\nnofiles --dir /nd cp x.txt y.txt\ncat /nd/y.txt\nrm /nd/x.txt\nrm /nd/y.txt\nrm /nd\nrm /pipe.out\n";
    let opts = SpawnOptions { stdin: Some(script.to_vec()), capture: true, ..SpawnOptions::default() };
    let sh = exec("/bin/sh", &["sh"], "/", &opts).ok();
    check!(sh.is_some(), "sh did not start");
    let sh = sh.unwrap();
    check!(wait_for(20_000, || sched::task_info(sh).is_none()), "sh with pipelines did not finish");
    let out = String::from_utf8_lossy(&captured_output(sh).unwrap_or_default()).into_owned();
    check!(out.contains("one two\n"), "echo | cat: {:?}", out);
    check!(out.contains("10 primes below 30"), "primes | cat | cat > file, cat file: {:?}", out);
    check!(out.contains("Programs in /bin"), "help | cat: {:?}", out);
    check!(out.contains("missing command around |"), "syntax error not reported: {:?}", out);
    check!(crate::fs::stat("/pipe.out").is_err(), "/pipe.out left behind");
    // nofiles --dir: the program works inside one directory only.
    check!(out.matches("inside\n").count() == 2, "nofiles --dir: cat x.txt / the copy made inside: {:?}", out);
    check!(out.contains("cat: ../pipe.out: access denied"), "nofiles --dir-ro: a path above the directory: {:?}", out);
    check!(out.contains("access denied") && crate::fs::stat("/nd").is_err(), "nofiles --dir-ro cp must be refused, /nd removed: {:?}", out);
    serial_println!("[FILE TEST] 3/11 shell: echo | cat, primes | cat | cat > file, help | cat, syntax error, nofiles --dir / --dir-ro PASS");

    // 4. Process memory: brk, mmap / munmap (also partial), lazy pages
    // (64 MiB region, a few pages used), kernel copying into
    // untouched pages, allocator (4 MiB Vec, 20000 small blocks),
    // growing stack, #PF after munmap and an 8 MiB stack overflow.
    let frames = crate::memory::free_frame_count();
    let r = run("/bin/memtest", &["memtest"], 30_000);
    check!(r.is_some(), "memtest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "memtest: {:?} {:?}", kind, out.trim());
    // Frames come back (reap in the idle loop – shortly after the process ends).
    check!(
        wait_for(3_000, || crate::memory::free_frame_count() + 64 >= frames),
        "memtest leaked frames: {} before, {} after",
        frames,
        crate::memory::free_frame_count()
    );
    serial_println!("[FILE TEST] 4/11 process memory: brk, mmap/munmap, lazy pages, growing stack, allocator: {} PASS", out.trim());

    // 5. System call fuzzer: children without handles call random
    // syscalls with extreme arguments; the kernel must not crash or
    // hang, frames come back.
    let root0: alloc::vec::Vec<String> = crate::fs::read_dir("/").map(|v| v.into_iter().map(|e| e.name).collect()).unwrap_or_default();
    let frames = crate::memory::free_frame_count();
    let r = run("/bin/sysfuzz", &["sysfuzz", "32", "3000"], 120_000);
    check!(r.is_some(), "sysfuzz did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("kernel survived"), "sysfuzz: {:?} {:?}", kind, out.trim());
    // Junk from random paths (files and directories with odd names in /fuzz
    // and in /) – removed by the kernel, recursively, so it does not disturb later tests.
    let mut junk = rm_rf("/fuzz");
    for e in crate::fs::read_dir("/").unwrap_or_default() {
        if !root0.contains(&e.name) {
            junk += rm_rf(&alloc::format!("/{}", e.name));
        }
    }
    check!(
        wait_for(3_000, || crate::memory::free_frame_count() + 256 >= frames),
        "sysfuzz leaked frames: {} before, {} after",
        frames,
        crate::memory::free_frame_count()
    );
    check!(crate::fs::stat("/fuzz").is_err(), "/fuzz could not be removed");
    serial_println!("[FILE TEST] 5/11 syscall fuzzer: {}; {} junk entries removed PASS", out.trim(), junk);

    // 6. Limits – process bomb, shared memory, memory
    // hog, filling ramfs, IPC buffers.  The program gets an error or dies,
    // the kernel keeps running; after the test everything comes back.
    use core::sync::atomic::Ordering::Relaxed;
    let procs0 = crate::userspace::process::LIVE_PROCS.load(Relaxed);
    let (kb0, _) = crate::userspace::kbuf::stats();
    let ram0 = crate::fs::ramfs::bytes_used();
    // As in stress: stacks of finished tasks stay mapped for reuse
    // (free_frames_flushed counts them), the heap returns pages with a delay.
    let frames = crate::sched::stack::free_frames_flushed();
    let heap0 = crate::memory::heap::mapped_bytes() as u64;
    let r = run("/bin/limtest", &["limtest"], 600_000);
    check!(r.is_some(), "limtest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "limtest: {:?} {:?}", kind, out.trim());
    check!(wait_for(5_000, || crate::userspace::process::LIVE_PROCS.load(Relaxed) <= procs0), "processes left: {} before, {} after", procs0, crate::userspace::process::LIVE_PROCS.load(Relaxed));
    check!(crate::userspace::kbuf::stats().0 <= kb0, "IPC buffer budget not returned: {} before, {} after", kb0, crate::userspace::kbuf::stats().0);
    check!(crate::fs::ramfs::bytes_used() <= ram0, "ramfs bytes not returned: {} before, {} after", ram0, crate::fs::ramfs::bytes_used());
    let heap_growth = || (crate::memory::heap::mapped_bytes() as u64).saturating_sub(heap0) / 4096;
    check!(
        wait_for(5_000, || crate::sched::stack::free_frames_flushed() + heap_growth() + 256 >= frames),
        "limtest leaked frames: {} before, {} after (+{} heap pages)",
        frames,
        crate::sched::stack::free_frames_flushed(),
        heap_growth()
    );
    let r = run("/bin/hello", &["hello"], 10_000);
    check!(matches!(r, Some((ExitKind::Exit(0), _))), "a program must run normally after the limits test: {:?}", r.map(|x| x.0));
    // ramfs files in 64 KiB chunks: 4 KiB appends, reads across chunk edges at odd
    // offsets, truncate + extend (zeros), and the time for 10 MiB of appends (each
    // used to copy the whole file).
    {
        let path = "/ramchunk.tmp";
        let pat = |i: usize| (i * 13 + i / 4093) as u8;
        let ram_a = crate::fs::ramfs::bytes_used();
        check!(crate::fs::create(path).is_ok(), "create {}", path);
        let mut piece = [0u8; 4096];
        for k in 0..75 {
            for (j, b) in piece.iter_mut().enumerate() {
                *b = pat(k * 4096 + j);
            }
            check!(crate::fs::write(path, (k * 4096) as u64, &piece) == Ok(4096), "append {}", k);
        }
        let mut buf = [0u8; 5000];
        for &off in &[0usize, 65_000, 131_071, 196_600, 302_000] {
            let n = crate::fs::read(path, off as u64, &mut buf).unwrap_or(0);
            let want = (300 * 1024 - off).min(5000);
            check!(n == want && (0..n).all(|i| buf[i] == pat(off + i)), "read at {}: {} bytes, pattern {}", off, n, (0..n).all(|i| buf[i] == pat(off + i)));
        }
        check!(crate::fs::truncate(path, 70_000).is_ok(), "truncate");
        check!(crate::fs::write(path, 139_999, &[7]) == Ok(1), "extend by writing");
        // A write of 0 bytes past the end changes nothing; a directory is refused with or
        // without data.
        check!(crate::fs::write(path, 1_000_000, &[]) == Ok(0) && crate::fs::stat(path).map(|m| m.size).ok() == Some(140_000), "a write of 0 bytes past the end changed the file");
        check!(crate::fs::mkdir("/ramchunk.dir").is_ok(), "mkdir /ramchunk.dir");
        check!(crate::fs::write("/ramchunk.dir", 0, &[]) == Err(crate::fs::FsError::IsADirectory), "a write of 0 bytes to a directory: {:?}", crate::fs::write("/ramchunk.dir", 0, &[]));
        check!(crate::fs::write("/ramchunk.dir", 0, b"x") == Err(crate::fs::FsError::IsADirectory), "a write of 1 byte to a directory: {:?}", crate::fs::write("/ramchunk.dir", 0, b"x"));
        check!(crate::fs::remove("/ramchunk.dir").is_ok(), "remove /ramchunk.dir");
        let n = crate::fs::read(path, 69_000, &mut buf).unwrap_or(0);
        check!(n == 5000 && (0..1000).all(|i| buf[i] == pat(69_000 + i)) && buf[1000..].iter().all(|&b| b == 0), "after truncate + extend: old bytes, then zeros");
        let t0 = crate::time::ticks();
        for k in 75..2560 {
            check!(crate::fs::write(path, (k * 4096) as u64, &piece) == Ok(4096), "append {} (10 MiB)", k);
        }
        let ms = crate::time::ticks() - t0;
        check!(crate::fs::remove(path).is_ok(), "remove");
        check!(crate::fs::ramfs::bytes_used() == ram_a, "ramfs bytes after the chunk test: {} -> {}", ram_a, crate::fs::ramfs::bytes_used());
        serial_println!("[FILE TEST]   ramfs chunks: 300 KiB pattern, edges, truncate + extend, a write of 0 bytes past the end, a directory refused with 0 and 1 byte OK; 10 MiB of 4 KiB appends in {} ms", ms);
    }
    serial_println!("[FILE TEST] 6/11 limits (processes, kernel memory reserve, ramfs, IPC buffers): {} PASS", out.trim());

    // 7. File sandbox: a child started with SPAWN_NO_FILES cannot use any path
    // (open, stat, readdir, mkdir, unlink, chdir, spawn) and works only with the
    // handles it was given, with their rights; the kernel counts the refusals.
    let denied0 = crate::userspace::syscalls::SANDBOX_DENIED.load(Relaxed);
    let r = run("/bin/sandtest", &["sandtest"], 30_000);
    check!(r.is_some(), "sandtest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "sandtest: {:?} {:?}", kind, out.trim());
    let denied = crate::userspace::syscalls::SANDBOX_DENIED.load(Relaxed) - denied0;
    check!(denied >= 11, "sandbox refusals counted: {}", denied);
    check!(crate::fs::stat("/sandtest.tmp").is_err(), "sandtest left its file");
    let line = out.lines().find(|l| l.contains("checks OK")).unwrap_or("").trim();
    serial_println!("[FILE TEST] 7/11 file sandbox: {} ({} path calls refused) PASS", line, denied);

    // 8. Directory handles: work inside one directory, no way out, rights, a
    // sandboxed child with only a read-only directory.
    let r = run("/bin/dirtest", &["dirtest"], 30_000);
    check!(r.is_some(), "dirtest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "dirtest: {:?} {:?}", kind, out.trim());
    check!(crate::fs::stat("/dirtest").is_err() && crate::fs::stat("/dirtest-outside.txt").is_err(), "dirtest left its files");
    serial_println!("[FILE TEST] 8/11 directory handles: {} PASS", out.trim());

    // 9. The kernel heap: empty files up to the ramfs limit (nodes count), IPC messages,
    // then children with thousands of memory areas until the heap reserve; allocating calls
    // get ERROR_OUT_OF_MEMORY, the kernel keeps running, and after the cleanup the heap is back.
    let heap0 = crate::memory::heap::used_bytes();
    let refused0 = crate::userspace::heapgate::REFUSED.load(core::sync::atomic::Ordering::Relaxed);
    let r = run("/bin/oomtest", &["oomtest"], 300_000);
    check!(r.is_some(), "oomtest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "oomtest: {:?} {:?}", kind, out.trim());
    let refused = crate::userspace::heapgate::REFUSED.load(core::sync::atomic::Ordering::Relaxed) - refused0;
    check!(refused >= 5, "only {} calls refused by the heap reserve", refused);
    // Killed children are reaped lazily (their area lists are freed then), so wait
    // for the reaper instead of measuring at once.
    let limit = heap0 + 2 * 1024 * 1024;
    let _ = wait_for(5_000, || {
        crate::sched::reap();
        crate::memory::heap::used_bytes() <= limit
    });
    let heap1 = crate::memory::heap::used_bytes();
    check!(heap1 <= heap0 + 2 * 1024 * 1024, "kernel heap not given back: {} KiB before, {} KiB after", heap0 / 1024, heap1 / 1024);
    let line = out.lines().find(|l| l.starts_with("oomtest:")).unwrap_or("").trim();
    serial_println!("[FILE TEST] 9/11 kernel heap reserve: {} ({} calls refused, heap {} -> {} KiB) PASS", line, refused, heap0 / 1024, heap1 / 1024);
    // 10. rename, renameat, write_atomic and mv (ABI 1.2) on DeSoFS: three RAM disks – a
    // 16 MiB volume (8 MiB moved where a copy would not fit), a read-only one with a file and a
    // directory, a 64-block one (its small reserve lets a rename run out of space).
    match rename_volumes() {
        Ok(line) => serial_println!("[FILE TEST] 10/11 rename and write_atomic on DeSoFS: {} PASS", line),
        Err(e) => {
            serial_println!("[FILE TEST] FAIL: rename and write_atomic: {}", e);
            return;
        }
    }
    // 11. `desofs check` from a program: progress as it happens, kill stops it.
    match check_kill() {
        Ok(line) => serial_println!("[FILE TEST] 11/11 desofs check from a program: {} PASS", line),
        Err(e) => {
            serial_println!("[FILE TEST] FAIL: desofs check from a program: {}", e);
            return;
        }
    }
    serial_println!("[FILE TEST] All file tests passed!");
    crate::selftest::pass();
}

/// The read-only switch of the second RAM disk of test 10.
static RO_SWITCH: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// A RAM disk that turns read-only when RO_SWITCH is set.
struct SwitchDisk {
    inner: crate::block::RamDisk,
}

impl crate::block::BlockDevice for SwitchDisk {
    fn name(&self) -> &str {
        "rodisk"
    }
    fn description(&self) -> String {
        String::from("RAM disk, read-only when switched")
    }
    fn sector_count(&self) -> u64 {
        self.inner.sector_count()
    }
    fn read_only(&self) -> bool {
        RO_SWITCH.load(core::sync::atomic::Ordering::SeqCst)
    }
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), crate::block::BlockError> {
        self.inner.read(lba, buf)
    }
    fn write(&mut self, lba: u64, buf: &[u8]) -> Result<(), crate::block::BlockError> {
        if self.read_only() {
            return Err(crate::block::BlockError::ReadOnly);
        }
        self.inner.write(lba, buf)
    }
    fn flush(&mut self) -> Result<(), crate::block::BlockError> {
        self.inner.flush()
    }
}

const RN_MAIN: &str = "/rntest";
const RN_RO: &str = "/rntest-ro";
const RN_SMALL: &str = "/rntest-small";

/// Test 10: the volumes, /bin/renametest on them, then nothing left behind – no temporary file,
/// nothing on the RAM file system, and on the main volume exactly the free blocks it had before
/// (after the same anchor commit, with the root directory and the node table unchanged).
fn rename_volumes() -> Result<String, String> {
    use crate::fs::desofs::{temp, test_write::formatted_ram, vol::Volume};
    use crate::fs::{self, FileSystem};
    let main = formatted_ram(4096)?;
    let small = formatted_ram(64)?;
    RO_SWITCH.store(false, core::sync::atomic::Ordering::SeqCst);
    let ro = crate::block::register(alloc::boxed::Box::new(SwitchDisk { inner: crate::block::RamDisk::new("rodisk", 64 * 8) })).unwrap_or(usize::MAX);
    let r = (|| -> Result<String, String> {
        crate::fs::desofs::format::format(ro, &crate::fs::desofs::test_write::params()).map_err(|e| alloc::format!("format the read-only disk: {}", e))?;
        {
            let mut v = Volume::mount(ro)?;
            v.create("/f").map_err(|e| alloc::format!("create /f: {}", e))?;
            v.write("/f", 0, b"read-only file").map_err(|e| alloc::format!("write /f: {}", e))?;
            v.mkdir("/d").map_err(|e| alloc::format!("mkdir /d: {}", e))?;
        }
        RO_SWITCH.store(true, core::sync::atomic::Ordering::SeqCst);
        for (disk, at) in [(main, RN_MAIN), (ro, RN_RO), (small, RN_SMALL)] {
            let v = Volume::mount(disk)?;
            let _ = fs::mkdir(at);
            fs::mount(at, alloc::boxed::Box::new(fs::Locked::new(v))).map_err(|e| alloc::format!("mount {}: {}", at, e))?;
        }
        // The free blocks of the main volume before: after the commit of the same byte to an
        // anchor file (the same change before both counts), with the root directory's entries,
        // its blocks and the node table's depth – the layout under an exact count, compared after.
        let anchor_path = alloc::format!("{}/.anchor", RN_MAIN);
        fs::create(&anchor_path).map_err(|e| alloc::format!("create {}: {}", anchor_path, e))?;
        let anchor = || fs::write(&anchor_path, 0, b"a").map(|_| ()).map_err(|e| alloc::format!("anchor commit: {}", e));
        anchor()?;
        anchor()?;
        let state = || -> Result<(u64, u64, u8, alloc::vec::Vec<String>), String> {
            let mut r: Result<(u64, u64, u8, alloc::vec::Vec<String>), String> = Err(String::from("no DeSoFS volume"));
            fs::with_desofs_at(RN_MAIN, &mut |v| {
                r = (|| {
                    let mut names: alloc::vec::Vec<String> = v.read_dir("/").map_err(|e| alloc::format!("read_dir /: {}", e))?.into_iter().map(|e| e.name).collect();
                    names.sort();
                    Ok((v.free_blocks(), v.dir_blocks("/").map_err(|e| alloc::format!("blocks of /: {}", e))?, v.node_table_depth(), names))
                })();
            });
            r
        };
        let before = state()?;
        let res = run("/bin/renametest", &["renametest", RN_MAIN, RN_RO, RN_SMALL], 300_000);
        let (kind, out) = res.ok_or_else(|| String::from("renametest did not finish"))?;
        let line = out.lines().find(|l| l.contains("checks OK")).unwrap_or("").trim();
        if kind != ExitKind::Exit(0) || line.is_empty() {
            return Err(alloc::format!("renametest: {:?} {:?}", kind, out.trim()));
        }
        // No temporary file on any volume, nothing left on the RAM file system.
        let mut tmp = 0u64;
        for at in [RN_MAIN, RN_SMALL] {
            fs::with_desofs_at(at, &mut |v| tmp += temp::count(v).unwrap_or(u64::MAX));
        }
        if tmp != 0 {
            return Err(alloc::format!("{} temporary files left on the volumes", tmp));
        }
        for p in ["/renametest-src.txt", "/renametest-ram.txt", "/renametest-ram-a", "/renametest-ram-b", "/renametest-z", "/renametest-moved"] {
            if fs::stat(p).is_ok() {
                return Err(alloc::format!("renametest left {}", p));
            }
        }
        // No block lost on the main volume (two writes to a full volume included): the same
        // layout, then after the same anchor commit exactly the same free blocks.
        anchor()?;
        let after = state()?;
        if (after.1, after.2, &after.3) != (before.1, before.2, &before.3) {
            return Err(alloc::format!("the layout of {} changed under the free-block count: root blocks {} -> {}, node-table depth {} -> {}, root entries {:?} -> {:?}", RN_MAIN, before.1, after.1, before.2, after.2, before.3, after.3));
        }
        if after.0 != before.0 {
            let mut chk = String::new();
            fs::with_desofs_at(RN_MAIN, &mut |v| chk = alloc::format!("{:?}", v.map_violations()));
            return Err(alloc::format!("{}: {} free blocks before renametest, {} after (map check: {})", RN_MAIN, before.0, after.0, chk));
        }
        Ok(alloc::format!("{}; {} free blocks before and after", line, after.0))
    })();
    for at in [RN_MAIN, RN_RO, RN_SMALL] {
        let _ = crate::fs::unmount(at);
        let _ = crate::fs::remove(at);
    }
    for d in [main, ro, small] {
        crate::block::remove(d);
    }
    RO_SWITCH.store(false, core::sync::atomic::Ordering::SeqCst);
    r
}

/// Test 11: a 128 MiB RAM disk with 96 MiB of files; /bin/dsfstest checkkill (with the SYSCTL
/// handle, as init has it) – the child's check is read line by line, killed, checked again.
fn check_kill() -> Result<String, String> {
    use crate::fs::FileSystem;
    let d = crate::block::register(alloc::boxed::Box::new(crate::block::RamDisk::new("dsfk", 128 * 2048))).ok_or("no room for a disk")?;
    let r = (|| -> Result<String, String> {
        crate::fs::desofs::format::format(d, &crate::fs::desofs::test_write::params()).map_err(|e| alloc::format!("format: {}", e))?;
        {
            let mut v = crate::fs::desofs::vol::Volume::mount(d)?;
            let piece: alloc::vec::Vec<u8> = (0..64 * 1024u32).map(|i| (i * 31 + i / 4096) as u8).collect();
            for f in 0..24 {
                let p = alloc::format!("/f{}", f);
                v.create(&p).map_err(|e| alloc::format!("create {}: {}", p, e))?;
                for k in 0..64u64 {
                    let mut c = piece.clone();
                    c[0] = f as u8;
                    c[1] = k as u8;
                    v.write(&p, k * 64 * 1024, &c).map_err(|e| alloc::format!("write {}: {}", p, e))?;
                }
            }
        }
        let opts = SpawnOptions { stdin: Some(alloc::vec::Vec::new()), capture: true, sysctl: true, ..SpawnOptions::default() };
        let ds = alloc::format!("{}", d);
        let id = exec("/bin/dsfstest", &["dsfstest", "checkkill", &ds], "/", &opts).map_err(|e| alloc::format!("exec dsfstest: {:?}", e))?;
        if !wait_for(300_000, || sched::task_info(id).is_none()) {
            let _ = sched::request_exit(id);
            return Err(String::from("dsfstest checkkill did not end in 300 s"));
        }
        let kind = exit_info(id).map(|e| e.kind);
        let out = String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned();
        if kind != Some(ExitKind::Exit(0)) || !out.contains("checks OK") {
            return Err(alloc::format!("dsfstest checkkill: {:?} {}", kind, out.trim()));
        }
        if crate::block::is_claimed(d) {
            return Err(String::from("the disk is still claimed"));
        }
        Ok(String::from(out.lines().find(|l| l.contains("checks OK")).unwrap_or("").trim()))
    })();
    crate::block::remove(d);
    r
}
