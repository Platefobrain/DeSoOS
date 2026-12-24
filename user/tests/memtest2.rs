// memtest2 – the program side of MEM TEST (kernel/tests/mem.rs).  The kernel starts it in one
// of these modes; at a full kernel heap it must not allocate itself (its own heap grows with brk,
// which is gated), so everything it needs is made before and the results go into a fixed buffer.
//
//   gated MOUNT     MEM TEST 2/5 and 3/5.  Handles from the kernel: HW_ROOT 3, SYSCTL 4, INPUT 5,
//                   BLK 6, SETTIME 7, SCREEN 8, control channel 9, "done" channel 10.  It makes one
//                   handle of every kind it can, gets the list of gated calls from the kernel
//                   ("G nr reg:kinds:rights …", "S op arg" for the gated sysctl actions, "U path" /
//                   "A name" for unlink / unlinkat on DeSoFS), says "ready" and waits (wait_many –
//                   W1: no reservation after the wake).  At the full heap every gated call must get
//                   ERROR_OUT_OF_MEMORY (brk: its end unchanged); then the bounded calls must work
//                   (close, seek, munmap, kill, wait – also for a child that exits now –, unlink on
//                   ramfs, an unknown sysctl action, irq_read, the screen's present / event).  It closes the
//                   "done" channel (bounded), and once the kernel freed the heap it sends the result.
//   writer I START  MEM TEST 4/5: waits until uptime START, then writes 64 KiB to MOUNT/wI 12 times
//                   (each at offset 0); exit code = ok × 13 + refused (250: another error).
//   killme PATH     MEM TEST 5/5: writes 64 KiB to PATH again and again until killed.
//   waiter KIND     MEM TEST 5/5: sets up and waits for ever – pr: reads an empty pipe, pw: writes
//                   to a full one, cr: receives on an empty channel, cs: sends to a full one, wm:
//                   wait_many on an empty pipe, rk: readkey.  Exit 10+ when the set-up failed.
//   alive PATH      MEM TEST 5/5 (while 1000 wait): writes 64 KiB to PATH, starts /bin/hello and
//                   waits for it; exit 0 when all of it worked.
//   w1 CASE         MEM TEST 5/5 (exception W1): channel 3; wait_many on it (wake: until a message,
//                   timeout: 300 ms, kill: until killed), then sends "mask=N" once the heap is free.
#![no_std]
#![no_main]

extern crate alloc;

#[macro_use]
#[allow(unused_imports)]
extern crate desolib;
#[allow(unused_imports)]
use desolib as deso;

use alloc::string::String;
use alloc::vec::Vec;
use deso::*;

entry!(main);

const CTRL: u64 = 9;
const DONE: u64 = 10;
const SYSH: u64 = 4;
const SCREENH: u64 = 8;
const PIECE: usize = 64 * 1024;
static mut BUF64: [u8; PIECE] = [0x5a; PIECE];

/// Text into a fixed buffer – no allocation (used at the full heap).
struct Out {
    b: [u8; 4096],
    n: usize,
}

impl Out {
    const fn new() -> Self {
        Out { b: [0; 4096], n: 0 }
    }
    fn s(&mut self, t: &str) {
        for &c in t.as_bytes() {
            if self.n < self.b.len() {
                self.b[self.n] = c;
                self.n += 1;
            }
        }
    }
    fn num(&mut self, mut v: u64) {
        let mut d = [0u8; 20];
        let mut i = d.len();
        loop {
            i -= 1;
            d[i] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        for &c in &d[i..] {
            self.s(core::str::from_utf8(&[c]).unwrap_or("?"));
        }
    }
    fn bytes(&self) -> &[u8] {
        &self.b[..self.n]
    }
}

fn piece() -> &'static [u8] {
    unsafe { &*core::ptr::addr_of!(BUF64) }
}

/// Sends `data` on `h`, retrying while the heap gate refuses (the kernel frees the heap soon).
fn send_when_free(h: u64, data: &[u8]) -> bool {
    for _ in 0..4000 {
        let r = chan_send(h, data, 0);
        if r == 0 {
            return true;
        }
        if r != ERROR_OUT_OF_MEMORY {
            return false;
        }
        sleep_ms(5);
    }
    false
}

fn main(args: Args) -> i32 {
    match args.get(1) {
        Some("gated") => gated(args.get(2).unwrap_or("/mt-mem")),
        Some("writer") => writer(args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0), args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0), args.get(4).unwrap_or("/mt-mem")),
        Some("killme") => killme(args.get(2).unwrap_or("/mt-mem/k")),
        Some("waiter") => waiter(args.get(2).unwrap_or("")),
        Some("alive") => alive(args.get(2).unwrap_or("/mt-mem/alive")),
        Some("w1") => w1(args.get(2).unwrap_or("")),
        _ => {
            eprintln!("usage: memtest2 gated|writer|killme|waiter|alive|w1 … (MEM TEST, kernel/tests/mem.rs)");
            2
        }
    }
}

/// One handle of this process: (handle, kind, rights).
type H = (u64, u64, u64);

fn info(h: u64) -> Option<H> {
    handle_info(h).ok().map(|(k, r)| (h, k, r))
}

fn gated(mount: &str) -> i32 {
    // Handles of every kind this process can have; the preferred one of a kind first (a file for
    // read / write – never the console or an empty pipe, which would block if the gate failed).
    let file = open("/tmp/mt2-file", O_READ | O_WRITE | O_CREATE | O_TRUNC);
    if file < 0 {
        println!("memtest2: open: {}", error_name(file));
        return 3;
    }
    let file = file as u64;
    let _ = write(file, b"memtest2");
    let _ = seek(file, 0, SEEK_SET);
    // A DeSoFS write while the heap is free (what the quota check sees for write).
    let dw = open(&alloc::format!("{}/mt2-setup", mount), O_WRITE | O_CREATE | O_TRUNC);
    if dw >= 0 {
        let _ = write(dw as u64, piece());
        close(dw as u64);
    }
    let dirh = dir_open("/tmp", O_READ | O_WRITE);
    let mtdir = dir_open(mount, O_READ | O_WRITE);
    let Ok((pr, pw)) = pipe() else { return 4 };
    let _ = write(pw, b"x");
    let Ok((ca, cb)) = channel_create() else { return 5 };
    let _ = chan_send(ca, b"x", 0); // cb has a message: a recv on it does not block
    let shm = shm_create(4096);
    let dev = match dev_find(3, 0x00ff00, 0) {
        b if b >= 0 => dev_claim(3, b as u64),
        e => e,
    };
    let irq = if dev >= 0 { irq_bind(dev as u64) } else { -1 };
    let extra = dup(1);
    let area = mmap(4096, PROT_READ).unwrap_or(0);
    let brk0 = brk(0);
    let _ = write_file("/tmp/mt2-unlink");
    let sleeper = spawn("/bin/sleep", &["sleep", "100000"], 0, STDIO);
    let mut hs: Vec<H> = Vec::new();
    for h in [file, cb, ca, shm.max(-1) as u64, dirh.max(-1) as u64, mtdir.max(-1) as u64, dev.max(-1) as u64, irq.max(-1) as u64, 3, 4, 5, 6, 7, 8, 0, 1, 2, pr, pw] {
        if let Some(x) = info(h) {
            hs.push(x);
        }
    }

    // The list from the kernel.
    let mut msg = alloc::vec![0u8; 8192];
    let mut ri = RecvInfo { len: 0, handles: 0, sender: 0 };
    let n = chan_recv(CTRL, &mut msg, 0, &mut ri);
    if n < 0 {
        println!("memtest2: no list: {}", error_name(n));
        return 6;
    }
    let spec = String::from_utf8_lossy(&msg[..ri.len as usize]).into_owned();
    struct Call {
        nr: u64,
        regs: [u64; 6],
        ok: bool,
    }
    let mut calls: Vec<Call> = Vec::new();
    let mut sysctl_ops: Vec<(u64, u64)> = Vec::new();
    let (mut upath, mut uname) = (String::new(), String::new());
    for line in spec.lines() {
        let mut w = line.split_whitespace();
        match w.next() {
            Some("G") => {
                let nr: u64 = w.next().and_then(|s| s.parse().ok()).unwrap_or(u64::MAX);
                let mut regs = [0u64; 6];
                let mut ok = true;
                for req in w {
                    let mut f = req.split(':');
                    let reg: usize = f.next().and_then(|s| s.parse().ok()).unwrap_or(9);
                    let kinds = u64::from_str_radix(f.next().unwrap_or("0"), 16).unwrap_or(0);
                    let need = u64::from_str_radix(f.next().unwrap_or("0"), 16).unwrap_or(0);
                    match hs.iter().find(|&&(_, k, r)| kinds >> k & 1 == 1 && r & need == need) {
                        Some(&(h, _, _)) if reg < 6 => regs[reg] = h,
                        _ => ok = false,
                    }
                }
                if nr == SYS_BRK {
                    regs[0] = brk0 + 65536;
                }
                calls.push(Call { nr, regs, ok });
            }
            Some("S") => {
                let op = w.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                let arg = w.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                sysctl_ops.push((op, arg));
            }
            Some("U") => upath = String::from(w.next().unwrap_or("")),
            Some("A") => uname = String::from(w.next().unwrap_or("")),
            _ => {}
        }
    }
    // A child that ends while the heap is full (exit at the full heap, its wait too).
    let exiter = spawn("/bin/sleep", &["sleep", "4000"], 0, STDIO);
    if chan_send(CTRL, b"ready", 0) != 0 {
        return 7;
    }
    // Until the kernel says the heap is full (W1: no reservation after the wake) – or the gate
    // already refuses wait_many itself.
    let _ = wait_many(&[(CTRL, W_READABLE)], 30_000);
    // Make sure: a gated probe is refused.
    let mut full = false;
    for _ in 0..2500 {
        let d = dup(1);
        if d == ERROR_OUT_OF_MEMORY {
            full = true;
            break;
        }
        if d >= 0 {
            close(d as u64);
        }
        sleep_ms(2);
    }

    let mut o = Out::new();
    let (mut tested, mut refused) = (0u64, 0u64);
    let mut bad = Out::new();
    let mut skipped = Out::new();
    if full {
        for c in &calls {
            if !c.ok {
                skipped.s(" ");
                skipped.num(c.nr);
                continue;
            }
            tested += 1;
            let r = syscall6(c.nr, c.regs[0], c.regs[1], c.regs[2], c.regs[3], c.regs[4], c.regs[5]);
            let good = if c.nr == SYS_BRK { r as u64 == brk0 } else { r == ERROR_OUT_OF_MEMORY };
            if good {
                refused += 1;
            } else {
                bad.s(" ");
                bad.num(c.nr);
                bad.s("=");
                bad.num(r as u64);
            }
        }
        for &(op, arg) in &sysctl_ops {
            tested += 1;
            let r = sysctl(SYSH, op, arg, 1);
            if r == ERROR_OUT_OF_MEMORY {
                refused += 1;
            } else {
                bad.s(" sysctl:");
                bad.num(op);
            }
        }
        if !upath.is_empty() {
            tested += 1;
            if unlink(&upath) == ERROR_OUT_OF_MEMORY {
                refused += 1;
            } else {
                bad.s(" unlink");
            }
        }
        if !uname.is_empty() && mtdir >= 0 {
            tested += 1;
            if unlinkat(mtdir as u64, &uname) == ERROR_OUT_OF_MEMORY {
                refused += 1;
            } else {
                bad.s(" unlinkat");
            }
        }
    }

    // Bounded calls at the full heap: they must work.
    let mut bb = Out::new();
    let mut bounded = 0u64;
    if full {
        let mut check = |what: &str, okv: bool, bb: &mut Out| {
            bounded += 1;
            if !okv {
                bb.s(" ");
                bb.s(what);
            }
        };
        check("close", extra < 0 || close(extra as u64) == 0, &mut bb);
        check("seek", seek(file, 0, SEEK_SET) >= 0, &mut bb);
        check("munmap", area == 0 || munmap(area, 4096) == 0, &mut bb);
        check("kill", sleeper <= 0 || kill(sleeper as u64) == 0, &mut bb);
        check("wait-killed", sleeper <= 0 || wait(sleeper as u64, 0).is_ok(), &mut bb);
        check("wait-exit", exiter <= 0 || matches!(wait(exiter as u64, 0), Ok((_, 0))), &mut bb);
        check("unlink-ramfs", unlink("/tmp/mt2-unlink") == 0, &mut bb);
        // sysctl sync is gated (its text may need a pipe page); an unknown action is bounded:
        // refused for what it is, not for the heap.
        check("sysctl-unknown", sysctl(SYSH, 99, 0, 1) == ERROR_INVALID_ARGUMENT, &mut bb);
        if irq >= 0 {
            check("irq_read", irq_read(irq as u64) != ERROR_OUT_OF_MEMORY, &mut bb);
        }
        if info(SCREENH).is_some() {
            check("screen_present", syscall6(SYS_SCREEN_PRESENT, SCREENH, 0, 0, 0, 0, 0) != ERROR_OUT_OF_MEMORY, &mut bb);
            check("screen_event", syscall6(SYS_SCREEN_EVENT, SCREENH, 0, 0, 0, 0, 0) != ERROR_OUT_OF_MEMORY, &mut bb);
        }
    }
    // Done (close is bounded): the kernel frees the heap.
    close(DONE);

    o.s(if full { "full=yes" } else { "full=no" });
    o.s(" tested=");
    o.num(tested);
    o.s(" refused=");
    o.num(refused);
    o.s(" bounded=");
    o.num(bounded);
    o.s(" device=");
    o.s(if dev >= 0 { "yes" } else { "no" });
    o.s(" bad=[");
    o.s(core::str::from_utf8(bad.bytes()).unwrap_or("?"));
    o.s(" ] skipped=[");
    o.s(core::str::from_utf8(skipped.bytes()).unwrap_or("?"));
    o.s(" ] bounded_bad=[");
    o.s(core::str::from_utf8(bb.bytes()).unwrap_or("?"));
    o.s(" ]");
    if !send_when_free(CTRL, o.bytes()) {
        return 8;
    }
    0
}

fn write_file(path: &str) -> bool {
    let f = open(path, O_WRITE | O_CREATE | O_TRUNC);
    if f < 0 {
        return false;
    }
    let ok = write(f as u64, b"unlink me") > 0;
    close(f as u64);
    ok
}

fn writer(i: u64, start: u64, mount: &str) -> i32 {
    let mut name = String::from(mount);
    name.push_str("/w");
    name.push_str(&alloc::format!("{}", i));
    let fd = again(|| open(&name, O_WRITE | O_CREATE | O_TRUNC));
    if fd < 0 {
        return 250;
    }
    while uptime_ms() < start {
        sleep_ms(1);
    }
    let (mut ok, mut refused) = (0i32, 0i32);
    for _ in 0..12 {
        let _ = seek(fd as u64, 0, SEEK_SET);
        match write(fd as u64, piece()) {
            r if r == PIECE as i64 => ok += 1,
            r if r == ERROR_OUT_OF_MEMORY => refused += 1,
            _ => return 250,
        }
    }
    ok * 13 + refused
}

fn killme(path: &str) -> i32 {
    let fd = open(path, O_WRITE | O_CREATE | O_TRUNC);
    if fd < 0 {
        return 3;
    }
    loop {
        let _ = seek(fd as u64, 0, SEEK_SET);
        let _ = write(fd as u64, piece());
    }
}

/// Repeats `f` while the heap gate refuses it (a thousand programs start at once; a refusal is
/// a "try again", not the end) – at most ~10 s.
fn again(mut f: impl FnMut() -> i64) -> i64 {
    for _ in 0..2000 {
        let r = f();
        if r != ERROR_OUT_OF_MEMORY {
            return r;
        }
        sleep_ms(5);
    }
    ERROR_OUT_OF_MEMORY
}

fn pipe_again() -> Option<(u64, u64)> {
    let mut p = None;
    let r = again(|| match pipe() {
        Ok(x) => {
            p = Some(x);
            0
        }
        Err(e) => e,
    });
    if r == 0 { p } else { None }
}

fn chan_again() -> Option<(u64, u64)> {
    let mut p = None;
    let r = again(|| match channel_create() {
        Ok(x) => {
            p = Some(x);
            0
        }
        Err(e) => e,
    });
    if r == 0 { p } else { None }
}

fn waiter(kind: &str) -> i32 {
    let mut buf = [0u8; 64];
    match kind {
        "pr" => {
            let Some((r, _w)) = pipe_again() else { return 10 };
            let _ = again(|| read(r, &mut buf));
            11
        }
        "pw" => {
            let Some((_r, w)) = pipe_again() else { return 12 };
            let chunk = [7u8; 4096];
            loop {
                if again(|| write(w, &chunk)) < 0 {
                    return 13;
                }
            }
        }
        "cr" => {
            let Some((a, _b)) = chan_again() else { return 14 };
            let mut ri = RecvInfo { len: 0, handles: 0, sender: 0 };
            let _ = again(|| chan_recv(a, &mut buf, 0, &mut ri));
            15
        }
        "cs" => {
            let Some((a, _b)) = chan_again() else { return 16 };
            loop {
                if again(|| chan_send(a, b"x", 0)) != 0 {
                    return 17;
                }
            }
        }
        "wm" => {
            let Some((r, _w)) = pipe_again() else { return 18 };
            let _ = again(|| match wait_many(&[(r, W_READABLE)], FOREVER) {
                Ok(m) => m as i64,
                Err(e) => e,
            });
            19
        }
        "rk" => {
            let _ = again(|| match readkey("") {
                Ok(_) => 0,
                Err(e) => e,
            });
            20
        }
        _ => 21,
    }
}

fn alive(path: &str) -> i32 {
    let fd = open(path, O_WRITE | O_CREATE | O_TRUNC);
    if fd < 0 {
        println!("memtest2: alive: open {}: {}", path, error_name(fd));
        return 1;
    }
    let n = write(fd as u64, piece());
    close(fd as u64);
    if n != PIECE as i64 {
        println!("memtest2: alive: write returned {}", n);
        return 1;
    }
    let pid = spawn("/bin/hello", &["hello"], 0, STDIO);
    if pid <= 0 {
        println!("memtest2: alive: spawn /bin/hello: {}", error_name(pid));
        return 1;
    }
    match wait(pid as u64, 0) {
        Ok((_, 0)) => 0,
        other => {
            println!("memtest2: alive: hello ended {:?}", other);
            1
        }
    }
}

fn w1(case: &str) -> i32 {
    let timeout = match case {
        "timeout" => 300,
        _ => FOREVER,
    };
    let mask = match wait_many(&[(3, W_READABLE)], timeout) {
        Ok(m) => m,
        Err(e) => {
            println!("memtest2: w1 {}: wait_many {}", case, error_name(e));
            return 3;
        }
    };
    let mut o = Out::new();
    o.s("mask=");
    o.num(mask);
    if !send_when_free(3, o.bytes()) {
        return 4;
    }
    0
}
