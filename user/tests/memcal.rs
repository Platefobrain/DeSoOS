// memcal run – the kernel heap calibration (tests/memcal.sh).  The kernel starts it as
// `init test /bin/memcal run` (fw_cfg phase "memcal") on a quiet system: no self-tests, only the
// services.  It makes the heavy syscalls one after another, each case 5 times, so the kernel's
// heap measurement gets clean windows – how much heap one call holds at once ([MEM-CAL] lines in
// the report after it; kernel/memory/heapacct.rs).  It FORMATS the virtio disk 0 (QEMU only).
//
// Cases: files on DeSoFS (/disk) and ramfs (/memcal): create, write 64 KiB pieces (1 MiB file),
// read, stat, mkdir, readdir_part of 200 files, unlink; spawn / spawn_ex (a small program, the
// largest one, many arguments); channels (the largest message, with handles); a full pipe;
// mmap / munmap 16 MiB; shared memory; tasks, sysinfo, wait_many; every sysctl action it may
// run on the test disk (info, check, snapshots and their restore, sync, unmount / mount, RAM
// disks of 1, 64 and 128 MiB – heap before / after each printed – format, repair on one);
// close, kill, wait.  An error is printed and the next case goes on – the numbers of
// the calls that worked still count.  Exit 0 = every case was tried and none failed;
// 2 = every case was tried, but some failed (the measurement is there, the run is not clean);
// 1 = no SYSCTL handle or the disk is not the test disk (nothing measured).
#![no_std]
#![no_main]

extern crate alloc;

#[macro_use]
#[allow(unused_imports)]
extern crate libdeso;
#[allow(unused_imports)]
use libdeso as deso;

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use deso::*;

entry!(main);

const REPS: usize = 5;
const SYS: u64 = 4;
const PIECE: usize = 64 * 1024;

static mut ERRORS: u32 = 0;

fn err(case: &str, e: i64) {
    unsafe { ERRORS += 1 };
    println!("[MEMCAL] {}: {}", case, error_name(e));
}

fn ok_or(case: &str, r: i64) -> bool {
    if r < 0 {
        err(case, r);
        false
    } else {
        true
    }
}

fn read_all(fd: u64) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = read(fd, &mut buf);
        if n <= 0 {
            break;
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
    out
}

fn sysctl_text(op: u64, arg: u64, name: Option<&str>) -> Result<String, i64> {
    let (r, w) = pipe()?;
    let rc = match name {
        Some(n) => sysctl_name(SYS, op, arg, w, n),
        None => sysctl(SYS, op, arg, w),
    };
    close(w);
    let out = read_all(r);
    close(r);
    if rc < 0 {
        return Err(rc);
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// heap_used from `sysinfo counters` (bytes; 0 when missing).
fn heap_used() -> u64 {
    info_text("counters")
        .lines()
        .find_map(|l| l.strip_prefix("heap_used ").and_then(|v| v.trim().parse().ok()))
        .unwrap_or(0)
}

fn info_text(topic: &str) -> String {
    let mut buf = vec![0u8; 64 * 1024];
    match sysinfo(topic, &mut buf) {
        Ok(n) => String::from_utf8_lossy(&buf[..n]).into_owned(),
        Err(_) => String::new(),
    }
}

fn main(args: Args) -> i32 {
    if args.get(1) != Some("run") {
        eprintln!("usage: memcal run   (only from tests/memcal.sh - it formats disk 0)");
        return 1;
    }
    if handle_info(SYS).map(|(k, _)| k) != Ok(KIND_SYSCTL) {
        eprintln!("memcal: needs the SYSCTL handle (tests/memcal.sh starts it)");
        return 1;
    }
    let disks = info_text("disk");
    let d0 = String::from(disks.lines().find(|l| l.starts_with("0: ")).unwrap_or(""));
    if !d0.contains("virtio") || d0.contains("read-only") {
        eprintln!("memcal: disk 0 is not a writable virtio disk ({:?}) - QEMU only", d0);
        return 1;
    }
    println!("[MEMCAL] start: {}", info_text("ver").trim());
    match sysctl_text(SYSCTL_DESOFS_FORMAT, SYSCTL_YES, None) {
        Ok(t) if t.contains("mounted at /disk") => {}
        r => {
            println!("[MEMCAL] desofs format of disk 0: {:?}", r);
            return 1;
        }
    }
    // Let the services settle (DHCP, the USB disks) – the windows want a quiet system.
    sleep_ms(3000);

    files("/disk");
    let _ = mkdir("/memcal");
    files("/memcal");
    spawning();
    ipc();
    memory();
    info();
    sysctls();
    endings();

    let errors = unsafe { ERRORS };
    println!("[MEMCAL] done: {} errors (the numbers of the calls that worked still count)", errors);
    // Tried everything is not the same as everything worked: errors end with 2, not 0.
    if errors == 0 { 0 } else { 2 }
}

/// Files: create, 1 MiB in 64 KiB pieces, read back, stat, mkdir, a directory of 200 files
/// listed in parts, unlink.
fn files(root: &str) {
    let data = vec![0x5Au8; PIECE];
    let mut back = vec![0u8; PIECE];
    for rep in 0..REPS {
        let p = format!("{}/big{}", root, rep);
        let fd = open(&p, O_WRITE | O_CREATE | O_TRUNC);
        if ok_or("open (create)", fd) {
            for _ in 0..16 {
                if !ok_or("write 64 KiB", write(fd as u64, &data)) {
                    break;
                }
            }
            close(fd as u64);
        }
        let fd = open(&p, O_READ);
        if ok_or("open (read)", fd) {
            for _ in 0..16 {
                if read(fd as u64, &mut back) <= 0 {
                    break;
                }
            }
            close(fd as u64);
        }
        if let Err(e) = stat(&p) {
            err("stat", e);
        }
        let d = format!("{}/dir{}", root, rep);
        ok_or("mkdir", mkdir(&d));
    }
    // A directory of 200 small files, listed in parts.
    let many = format!("{}/many", root);
    let _ = mkdir(&many);
    for i in 0..200 {
        let fd = open(&format!("{}/f{:03}", many, i), O_WRITE | O_CREATE | O_TRUNC);
        if fd >= 0 {
            write(fd as u64, b"x");
            close(fd as u64);
        }
    }
    let mut buf = vec![0u8; 16 * 1024];
    for _ in 0..REPS {
        match dir_open(&many, O_READ) {
            d if d >= 0 => {
                let mut cursor = 0u64;
                while readdir_part(d as u64, "", &mut buf, &mut cursor) > 0 && cursor != 0 {}
                close(d as u64);
            }
            e => err("dir_open", e),
        }
    }
    for i in 0..200 {
        ok_or("unlink (small)", unlink(&format!("{}/f{:03}", many, i)));
    }
    for rep in 0..REPS {
        ok_or("unlink (1 MiB)", unlink(&format!("{}/big{}", root, rep)));
        ok_or("unlink (directory)", unlink(&format!("{}/dir{}", root, rep)));
    }
    ok_or("unlink (directory of 200)", unlink(&many));
}

/// spawn / spawn_ex: a small program, the largest program, many arguments.
fn spawning() {
    // The most the kernel takes: 32 arguments, 4096 bytes with the NULs ("args" + 31 × 128).
    let long = "a".repeat(128);
    let mut many: Vec<&str> = vec!["args"];
    for _ in 0..31 {
        many.push(&long);
    }
    for _ in 0..REPS {
        for (path, argv) in [("/bin/hello", vec!["hello"]), ("/bin/desopkg", vec!["desopkg"]), ("/bin/args", many.clone())] {
            let pid = spawn(path, &argv, 0, 0);
            if ok_or(path, pid) {
                let _ = wait(pid as u64, 0);
            }
        }
        let pid = spawn_ex("/bin/desopkg", &["desopkg"], &[(1, 1), (2, 2)], 0);
        if ok_or("spawn_ex /bin/desopkg", pid) {
            let _ = wait(pid as u64, 0);
        }
    }
}

/// Channels (the largest message, with handles), a full pipe, wait_many.
fn ipc() {
    let msg = vec![0xA5u8; MSG_MAX];
    let mut buf = vec![0u8; MSG_MAX];
    for _ in 0..REPS {
        let Ok((a, b)) = channel_create() else {
            err("channel_create", -1);
            continue;
        };
        // Up to 4 handles moved with the message (pipe ends).
        let mut hs = Vec::new();
        for _ in 0..2 {
            if let Ok((r, w)) = pipe() {
                hs.push(r);
                hs.push(w);
            }
        }
        ok_or("chan_send (with handles)", chan_send_h(a, &msg, &hs, 0));
        let mut got = [0u64; 8];
        let mut info = RecvInfo::default();
        if ok_or("chan_recv (with handles)", chan_recv_h(b, &mut buf, &mut got, 0, &mut info)) {
            for &h in got.iter().take(info.handles as usize) {
                close(h);
            }
        }
        for _ in 0..16 {
            if chan_send(a, &msg, CHAN_NONBLOCK) < 0 {
                break;
            }
        }
        while chan_recv(b, &mut buf, CHAN_NONBLOCK, &mut info) >= 0 {}
        close(a);
        close(b);
        // A pipe filled up and emptied.
        if let Ok((r, w)) = pipe() {
            let chunk = vec![1u8; 4096];
            let mut n = 0;
            while n < 64 * 1024 && write(w, &chunk) > 0 {
                n += 4096;
            }
            close(w);
            let _ = read_all(r);
            close(r);
        }
        // wait_many on 16 pipe ends (read ends: not ready; write ends: W_WRITABLE).
        let mut ends = Vec::new();
        let mut list = Vec::new();
        for _ in 0..8 {
            if let Ok((r, w)) = pipe() {
                list.push((r, W_READABLE));
                list.push((w, W_WRITABLE));
                ends.push(r);
                ends.push(w);
            }
        }
        if let Err(e) = wait_many(&list, 0) {
            err("wait_many", e);
        }
        for h in ends {
            close(h);
        }
    }
}

/// mmap / munmap 16 MiB (touched), shared memory 1 MiB.
fn memory() {
    for _ in 0..REPS {
        match mmap(16 << 20, PROT_READ | PROT_WRITE) {
            Ok(a) => {
                for off in (0..(16u64 << 20)).step_by(4096) {
                    unsafe { core::ptr::write_volatile((a + off) as *mut u8, 1) };
                }
                ok_or("munmap 16 MiB", munmap(a, 16 << 20));
            }
            Err(e) => err("mmap 16 MiB", e),
        }
        let h = shm_create(1 << 20);
        if ok_or("shm_create 1 MiB", h) {
            match shm_map(h as u64, PROT_READ | PROT_WRITE) {
                Ok(_) => {}
                Err(e) => err("shm_map", e),
            }
            close(h as u64);
        }
    }
}

/// tasks, sysinfo topics.
fn info() {
    let mut buf = vec![0u8; 64 * 1024];
    for _ in 0..REPS {
        ok_or("tasks", tasks(&mut buf));
        for topic in ["counters", "disk", "ver", "mem"] {
            let _ = sysinfo(topic, &mut buf);
        }
    }
}

/// The sysctl actions it may run on the test disk and on a RAM disk it makes.
fn sysctls() {
    for _ in 0..REPS {
        if let Err(e) = sysctl_text(SYSCTL_DESOFS_INFO, 0, None) {
            err("sysctl desofs info", e);
        }
        if let Err(e) = sysctl_text(SYSCTL_SYNC, 0, None) {
            err("sysctl sync", e);
        }
    }
    // A few files so that snapshots and the check have something to do.
    let data = vec![0x33u8; PIECE];
    for i in 0..8 {
        let fd = open(&format!("/disk/s{}", i), O_WRITE | O_CREATE | O_TRUNC);
        if fd >= 0 {
            for _ in 0..4 {
                write(fd as u64, &data);
            }
            close(fd as u64);
        }
    }
    for rep in 0..REPS {
        let name = format!("cal{}", rep);
        if let Err(e) = sysctl_text(SYSCTL_SNAPSHOT_CREATE, 0, Some(&name)) {
            err("sysctl snapshot create", e);
        }
        if let Err(e) = sysctl_text(SYSCTL_SNAPSHOT_LIST, 0, None) {
            err("sysctl snapshot list", e);
        }
    }
    for rep in 0..REPS {
        let name = format!("cal{}", rep);
        if rep == 0 {
            match sysctl_text(SYSCTL_SNAPSHOT_MOUNT, 0, Some(&name)) {
                Ok(_) => {}
                Err(e) => err("sysctl snapshot mount", e),
            }
        }
        if let Err(e) = sysctl_text(SYSCTL_SNAPSHOT_DELETE, SYSCTL_YES, Some(&name)) {
            err("sysctl snapshot delete", e);
        }
    }
    // A snapshot to go back to: restored on the unmounted volume in every round (snapshots stay).
    if let Err(e) = sysctl_text(SYSCTL_SNAPSHOT_CREATE, 0, Some("rst")) {
        err("sysctl snapshot create rst", e);
    }
    for _ in 0..REPS {
        if let Err(e) = sysctl_text(SYSCTL_DESOFS_UNMOUNT, 0, None) {
            err("sysctl desofs unmount", e);
            continue;
        }
        if let Err(e) = sysctl_text(SYSCTL_DESOFS_CHECK, 0, None) {
            err("sysctl desofs check", e);
        }
        match sysctl_text(SYSCTL_SNAPSHOT_RESTORE, SYSCTL_YES, Some("rst")) {
            Ok(t) if t.contains("back to snapshot") => {}
            Ok(t) => {
                unsafe { ERRORS += 1 };
                println!("[MEMCAL] sysctl snapshot restore: {:?}", t.trim());
            }
            Err(e) => err("sysctl snapshot restore", e),
        }
        if let Err(e) = sysctl_text(SYSCTL_DESOFS_MOUNT, 0, None) {
            err("sysctl desofs mount", e);
        }
    }
    // RAM disks of 1, 64 and 128 MiB: the kernel keeps a list of their frames on the heap
    // (8 B a page = 2 KiB a MiB, for good) – heap_used before / after shows it per size.
    let mut fmt_disk = None;
    for mib in [1u64, 64, 128] {
        let before = heap_used();
        let r = sysctl_text(SYSCTL_RAMDISK, mib, None);
        let after = heap_used();
        println!("[MEMCAL] ramdisk {} MiB: heap +{} KiB (expected about {} KiB)", mib, after.saturating_sub(before) / 1024, 2 * mib);
        match r {
            Ok(t) => {
                if mib == 64 {
                    fmt_disk = Some(t);
                }
            }
            Err(e) => err("sysctl ramdisk", e),
        }
    }
    // Format and repair on the 64 MiB one (never on a real disk).
    match fmt_disk.ok_or(-1i64) {
        Ok(t) => match t.strip_prefix("disk ").and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse::<u64>().ok()) {
            Some(n) => {
                for _ in 0..REPS {
                    if let Err(e) = sysctl_text(SYSCTL_DESOFS_FORMAT, n | SYSCTL_YES, None) {
                        err("sysctl desofs format (RAM disk)", e);
                    }
                    if let Err(e) = sysctl_text(SYSCTL_DESOFS_REPAIR, n | SYSCTL_YES, None) {
                        err("sysctl desofs repair (RAM disk)", e);
                    }
                }
            }
            None => println!("[MEMCAL] sysctl ramdisk: {:?}", t.trim()),
        },
        Err(_) => {}
    }
}

/// close, kill, wait: a child that sleeps 5 s, killed and waited for.
fn endings() {
    for _ in 0..REPS {
        let pid = spawn("/bin/sleep", &["sleep", "5000"], 0, 0);
        if ok_or("spawn /bin/sleep", pid) {
            sleep_ms(50);
            ok_or("kill", kill(pid as u64));
            if let Err(e) = wait(pid as u64, 0) {
                err("wait", e);
            }
        }
        if let Ok((r, w)) = pipe() {
            ok_or("close", close(r));
            ok_or("close", close(w));
        }
    }
}
