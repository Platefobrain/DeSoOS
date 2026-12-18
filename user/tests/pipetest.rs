// Pipe test – read / write, end of data, ERROR_CLOSED, data larger
// than the buffer (64 KiB) through `cat` in a child, child output through a pipe; the
// kernel's 4 KiB chunks (edges inside writes and reads, a full pipe in small writes, the only
// chunk used again), two writers on one pipe at once, throughput.
// Result: "pipetest: N checks OK pipe_kbs=K" and exit code 0, or an error description and code 1.
// Children (run by the test itself): `pipetest writer0|writer1` – 1 MiB to stdout, `pipetest
// sink` – reads stdin to its end, checks the pattern, exits 0.
#![no_std]
#![no_main]

extern crate alloc;

#[macro_use]
#[allow(unused_imports)]
extern crate libdeso;
#[allow(unused_imports)]
use libdeso as deso;

use alloc::vec::Vec;
use deso::*;

entry!(main);

const PATH: &str = "/pipetest.tmp";
const BIG: usize = 200 * 1024;

macro_rules! check {
    ($n:ident, $cond:expr, $($msg:tt)*) => {
        $n += 1;
        if !$cond {
            println!("pipetest: FAIL check {}: {}", $n, format_args!($($msg)*));
            unlink(PATH);
            return 1;
        }
    };
}

/// Everything from the descriptor until end of data.
fn drain(fd: u64) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let r = read(fd, &mut buf);
        if r <= 0 {
            return out;
        }
        out.extend_from_slice(&buf[..r as usize]);
    }
}

/// Two writers: 1 MiB each – 256 KiB in writes of 1 – 100 B (both append to the same last
/// chunk), the rest 1 – 6000 B; writer k's bytes are k·128 + seq % 128.
const WRITER_BYTES: usize = 1024 * 1024;
/// Through a pipe to `pipetest sink` for the throughput.
const SINK_BYTES: usize = 8 * 1024 * 1024;

/// A small deterministic generator (sizes of writes).
fn next(x: &mut u32) -> u32 {
    *x ^= *x << 13;
    *x ^= *x >> 17;
    *x ^= *x << 5;
    *x
}

fn writer(k: u8) -> i32 {
    let mut seq: usize = 0;
    let mut rnd: u32 = 0x9E37_79B9 ^ (k as u32 + 1);
    let mut b = [0u8; 6000];
    while seq < WRITER_BYTES {
        let top = if seq < 256 * 1024 { 100 } else { 6000 };
        let len = ((next(&mut rnd) % top) as usize + 1).min(WRITER_BYTES - seq);
        for (j, x) in b[..len].iter_mut().enumerate() {
            *x = k * 128 + ((seq + j) % 128) as u8;
        }
        let mut off = 0;
        while off < len {
            let r = write(1, &b[off..len]);
            if r <= 0 {
                return 2;
            }
            off += r as usize;
        }
        seq += len;
    }
    0
}

fn sink() -> i32 {
    let mut buf = [0u8; 4096];
    let mut pos = 0usize;
    loop {
        let r = read(0, &mut buf);
        if r <= 0 {
            break;
        }
        for (j, b) in buf[..r as usize].iter().enumerate() {
            if *b != ((pos + j) % 251) as u8 {
                return 3;
            }
        }
        pos += r as usize;
    }
    if pos == SINK_BYTES { 0 } else { 4 }
}

fn main(args: Args) -> i32 {
    match args.get(1) {
        Some("writer0") => return writer(0),
        Some("writer1") => return writer(1),
        Some("sink") => return sink(),
        _ => {}
    }
    let mut n = 0;
    let mut buf = [0u8; 64];

    // 1. Write and read in a single process, end of data after close.
    let p = pipe();
    check!(n, p.is_ok(), "pipe: {:?}", p);
    let (r, w) = p.unwrap();
    check!(n, write(w, b"abc") == 3, "write");
    let got = read(r, &mut buf);
    check!(n, got == 3 && &buf[..3] == b"abc", "read: {}", got);
    check!(n, read(w, &mut buf) == ERROR_ACCESS_DENIED && write(r, b"x") == ERROR_ACCESS_DENIED, "wrong direction must be ERROR_ACCESS_DENIED (the end has no such right)");
    check!(n, seek(r, 0, SEEK_SET) == ERROR_NOT_SEEKABLE, "seek on a pipe must be ERROR_NOT_SEEKABLE");
    check!(n, write(w, b"tail") == 4 && close(w) == 0, "write + close");
    let got = read(r, &mut buf);
    check!(n, got == 4, "data written before close must arrive: {}", got);
    check!(n, read(r, &mut buf) == 0, "end of data after the writer closed");
    close(r);

    // 2. Nobody reads: ERROR_CLOSED.
    let (r, w) = pipe().unwrap();
    close(r);
    check!(n, write(w, b"lost") == ERROR_CLOSED, "write without readers must be ERROR_CLOSED");
    close(w);

    // 3. 200 KiB (more than the buffer) through `cat` in a child into a file: the writer
    // waits until cat reads.
    unlink(PATH);
    let out = open(PATH, O_WRITE | O_CREATE | O_TRUNC);
    check!(n, out >= 0, "open: {}", strerror(out));
    let (r, w) = pipe().unwrap();
    let pid = spawn("/bin/cat", &["cat"], 0, fds(r, out as u64, 2));
    check!(n, pid > 0, "spawn cat: {}", strerror(pid));
    close(r);
    close(out as u64);
    // Pattern (i % 251) in chunks – the program heap is still only 256 KiB.
    let mut chunk = [0u8; 4096];
    let mut wrote = 0usize;
    while wrote < BIG {
        let len = chunk.len().min(BIG - wrote);
        for (j, b) in chunk[..len].iter_mut().enumerate() {
            *b = ((wrote + j) % 251) as u8;
        }
        let r = write(w, &chunk[..len]);
        if r <= 0 {
            break;
        }
        wrote += r as usize;
    }
    check!(n, wrote == BIG, "write {} KiB: {}", BIG / 1024, wrote);
    close(w);
    let st = wait(pid as u64, 0);
    check!(n, matches!(st, Ok((_, 0))), "cat status {:?}", st);
    let f = open(PATH, O_READ) as u64;
    let mut pos = 0usize;
    let mut same = true;
    loop {
        let r = read(f, &mut chunk);
        if r <= 0 {
            break;
        }
        for (j, b) in chunk[..r as usize].iter().enumerate() {
            same &= *b == ((pos + j) % 251) as u8;
        }
        pos += r as usize;
    }
    close(f);
    check!(n, pos == BIG && same, "file after cat: {} bytes, content ok {}", pos, same);

    // 4. Child output through a pipe: primes 100 | (this process).
    let (r, w) = pipe().unwrap();
    let pid = spawn("/bin/primes", &["primes", "100"], 0, fds(0, w, 2));
    check!(n, pid > 0, "spawn primes: {}", strerror(pid));
    close(w);
    let text = drain(r);
    close(r);
    let st = wait(pid as u64, 0);
    let s = core::str::from_utf8(&text).unwrap_or("");
    check!(n, matches!(st, Ok((_, 0))) && s.contains("25 primes below 100"), "primes via pipe: {:?}", s);

    // 5. Reader waits for data from the child (sleep, then write).
    let (r, w) = pipe().unwrap();
    let t0 = uptime_ms();
    let pid = spawn("/bin/sh", &["sh", "-c", "sleep", "100"], 0, fds(0, w, 2));
    check!(n, pid > 0, "spawn sh");
    close(w);
    let got = read(r, &mut buf);
    let dt = uptime_ms() - t0;
    close(r);
    let _ = wait(pid as u64, 0);
    check!(n, got == 0 && dt >= 90, "reader must block until the writer exits: {} after {} ms", got, dt);

    // 6. The kernel's 4 KiB chunks: one write of 64 KiB, one read takes all of it.
    let (r, w) = pipe().unwrap();
    let mut big = alloc::vec![0u8; 64 * 1024];
    for (j, b) in big.iter_mut().enumerate() {
        *b = (j % 251) as u8;
    }
    check!(n, write(w, &big) == 64 * 1024, "one write of 64 KiB");
    let mut back = alloc::vec![0u8; 64 * 1024];
    let got = read(r, &mut back);
    check!(n, got == 64 * 1024 && back == big, "one read of 64 KiB must return all of it (in 4 KiB chunks inside): {}", got);
    // Writes of 1, 100 and 5000 B between reads of 3000 B: chunk edges inside writes and
    // reads, appends to a partly written last chunk, reads from a partly read first one.
    let sizes = [1usize, 100, 5000];
    let (mut wpos, mut rpos, mut ok) = (0usize, 0usize, true);
    for i in 0..60 {
        let len = sizes[i % 3];
        for (j, b) in big[..len].iter_mut().enumerate() {
            *b = ((wpos + j) % 251) as u8;
        }
        if write(w, &big[..len]) != len as i64 {
            ok = false;
            break;
        }
        wpos += len;
        let got = read(r, &mut back[..3000]);
        if got <= 0 {
            ok = false;
            break;
        }
        for (j, b) in back[..got as usize].iter().enumerate() {
            ok &= *b == ((rpos + j) % 251) as u8;
        }
        rpos += got as usize;
    }
    while rpos < wpos && ok {
        let got = read(r, &mut back[..3000]);
        if got <= 0 {
            break;
        }
        for (j, b) in back[..got as usize].iter().enumerate() {
            ok &= *b == ((rpos + j) % 251) as u8;
        }
        rpos += got as usize;
    }
    check!(n, ok && rpos == wpos, "small writes / 3000 B reads across chunk edges: {} written, {} read, pattern {}", wpos, rpos, ok);
    // The only chunk read to its end, then written again (used again, not made anew).
    check!(n, write(w, b"again") == 5 && read(r, &mut buf) == 5 && &buf[..5] == b"again", "the only chunk used again");
    // A full pipe in small writes takes exactly 64 KiB (18 chunks do not cut the room).
    let mut filled = 0usize;
    let small = [7u8; 77];
    while filled < 64 * 1024 {
        let len = small.len().min(64 * 1024 - filled);
        if write(w, &small[..len]) != len as i64 {
            break;
        }
        filled += len;
    }
    let got = read(r, &mut back);
    check!(n, filled == 64 * 1024 && got == 64 * 1024 && back.iter().all(|b| *b == 7), "a full pipe in 77 B writes: {} written, {} read back", filled, got);
    close(w);
    close(r);
    drop(big);
    drop(back);

    // 7. Two writers on one pipe at once (two children, stdout on the same pipe): 2 MiB in all,
    // each writer's bytes whole and in order; any interleaving is allowed.
    let (r, w) = pipe().unwrap();
    let p0 = spawn("/bin/pipetest", &["pipetest", "writer0"], 0, fds(0, w, 2));
    let p1 = spawn("/bin/pipetest", &["pipetest", "writer1"], 0, fds(0, w, 2));
    check!(n, p0 > 0 && p1 > 0, "spawn writers: {} {}", p0, p1);
    close(w);
    let mut seq = [0usize; 2];
    let mut bad = 0usize;
    let mut reads = 0u32;
    loop {
        let got = read(r, &mut chunk);
        if got <= 0 {
            break;
        }
        for b in &chunk[..got as usize] {
            let k = (*b >> 7) as usize;
            if (*b & 127) as usize != seq[k] % 128 {
                bad += 1;
            }
            seq[k] += 1;
        }
        reads += 1;
        // A slow reader after the first MiB: the pipe fills, the writers wait in turns.
        if seq[0] + seq[1] > 1024 * 1024 && reads % 16 == 0 {
            sleep_ms(1);
        }
    }
    close(r);
    let s0 = wait(p0 as u64, 0);
    let s1 = wait(p1 as u64, 0);
    check!(
        n,
        bad == 0 && seq == [WRITER_BYTES, WRITER_BYTES] && matches!(s0, Ok((_, 0))) && matches!(s1, Ok((_, 0))),
        "two writers: bytes {:?} (each {}), out of order {}, writers {:?} {:?}",
        seq,
        WRITER_BYTES,
        bad,
        s0,
        s1
    );

    // 8. Throughput: 8 MiB to `pipetest sink` (informational, no threshold).
    let (r, w) = pipe().unwrap();
    let ps = spawn("/bin/pipetest", &["pipetest", "sink"], 0, fds(r, 1, 2));
    check!(n, ps > 0, "spawn sink: {}", ps);
    close(r);
    let t0 = uptime_ms();
    let mut sent = 0usize;
    while sent < SINK_BYTES {
        for (j, b) in chunk.iter_mut().enumerate() {
            *b = ((sent + j) % 251) as u8;
        }
        let len = chunk.len().min(SINK_BYTES - sent);
        let w_ = write(w, &chunk[..len]);
        if w_ <= 0 {
            break;
        }
        sent += w_ as usize;
    }
    close(w);
    let st = wait(ps as u64, 0);
    let ms = (uptime_ms() - t0).max(1);
    check!(n, sent == SINK_BYTES && matches!(st, Ok((_, 0))), "8 MiB to sink: {} sent, sink {:?}", sent, st);
    let kbs = (SINK_BYTES as u64 / 1024) * 1000 / ms as u64;

    unlink(PATH);
    println!("pipetest: {} checks OK pipe_kbs={}", n, kbs);
    0
}

