// play – plays a WAV file on the first sound service that answers ("audio 1.0", audiod):
//   play FILE.wav
// Only PCM, 48000 Hz, 2 channels, 16 bits (S16_LE) – anything else is refused with what the file
// has (no conversion yet).  Exit 0 when everything was played, 1 no sound service / busy, 2 a
// file that cannot be played, 3 the playback failed.
#![no_std]
#![no_main]

#[macro_use]
#[allow(unused_imports)]
extern crate libdeso;
#[allow(unused_imports)]
use libdeso as deso;
#[path = "../lib/audio_proto.rs"]
#[allow(dead_code)]
mod audio_proto;
#[path = "../lib/sound.rs"]
#[allow(dead_code)]
mod sound;

use sound::{connect_any, Client};
use deso::*;

entry!(main);

/// Reads exactly `buf.len()` bytes (false at the end of the file or on an error).
fn read_full(fd: u64, buf: &mut [u8]) -> bool {
    let mut n = 0;
    while n < buf.len() {
        let r = read(fd, &mut buf[n..]);
        if r <= 0 {
            return false;
        }
        n += r as usize;
    }
    true
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// Walks the RIFF chunks up to "data": Ok(the data's length), or the reason for a refusal.
fn header(fd: u64, path: &str) -> Result<u64, ()> {
    let mut h = [0u8; 12];
    if !read_full(fd, &mut h) || &h[0..4] != b"RIFF" || &h[8..12] != b"WAVE" {
        eprintln!("play: {}: not a WAV file (RIFF / WAVE)", path);
        return Err(());
    }
    let mut fmt_ok = false;
    for _ in 0..64 {
        let mut c = [0u8; 8];
        if !read_full(fd, &mut c) {
            break;
        }
        let len = u32_at(&c, 4) as u64;
        if &c[0..4] == b"fmt " {
            let mut f = [0u8; 16];
            if len < 16 || !read_full(fd, &mut f) {
                eprintln!("play: {}: a broken fmt chunk", path);
                return Err(());
            }
            let (format, ch, rate, bits) = (u16_at(&f, 0), u16_at(&f, 2), u32_at(&f, 4), u16_at(&f, 14));
            if format != 1 || ch != 2 || rate != 48000 || bits != 16 {
                eprintln!(
                    "play: {}: {} {} Hz, {} channel(s), {} bits - only PCM 48000 Hz, 2 channels, 16 bits (S16_LE) can be played",
                    path,
                    if format == 1 { "PCM" } else { "not PCM," },
                    rate,
                    ch,
                    bits
                );
                return Err(());
            }
            fmt_ok = true;
            let rest = len - 16 + (len & 1);
            if rest > 0 && seek(fd, rest as i64, SEEK_CUR) < 0 {
                return Err(());
            }
        } else if &c[0..4] == b"data" {
            if !fmt_ok {
                eprintln!("play: {}: the data comes before the format (fmt chunk)", path);
                return Err(());
            }
            return Ok(len);
        } else if seek(fd, (len + (len & 1)) as i64, SEEK_CUR) < 0 {
            break;
        }
    }
    eprintln!("play: {}: no data chunk", path);
    Err(())
}

fn main(args: Args) -> i32 {
    let (Some(path), None) = (args.get(1), args.get(2)) else {
        eprintln!("usage: play FILE.wav   (PCM, 48000 Hz, 2 channels, 16 bits)");
        return 2;
    };
    let fd = open(path, O_READ);
    if fd < 0 {
        eprintln!("play: {}: {}", path, strerror(fd));
        return 2;
    }
    let fd = fd as u64;
    let Ok(len) = header(fd, path) else {
        close(fd);
        return 2;
    };
    let (chan, n) = match connect_any() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("play: {}", if e == ERROR_BUSY { "the sound service is busy (another program plays)" } else { "no sound service (see 'services': audio0, audio1)" });
            close(fd);
            return 1;
        }
    };
    let mut c = match Client::open(chan, 64 * 1024) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("play: audio{}: OPEN refused: {}", n, strerror(e));
            return 3;
        }
    };
    let mut left = len & !3;
    let mut buf = [0u8; audio_proto::DATA_MAX];
    while left > 0 {
        let want = left.min(audio_proto::DATA_MAX as u64) as usize;
        let mut got = 0;
        while got < want {
            let r = read(fd, &mut buf[got..want]);
            if r <= 0 {
                break;
            }
            got += r as usize;
        }
        let got = got & !3;
        if got == 0 {
            break;
        }
        if let Err(e) = c.write(&buf[..got]) {
            eprintln!("play: audio{}: {}", n, strerror(e));
            return 3;
        }
        left -= got as u64;
    }
    close(fd);
    let secs = (len / 4) / 48000 + 1;
    if let Err(e) = c.drain(secs * 1000 + 5000) {
        eprintln!("play: audio{}: the end did not come: {}", n, strerror(e));
        return 3;
    }
    println!("play: {} on audio{}: {} frames played, {} underrun(s)", path, n, c.frames, c.underruns);
    close(chan);
    0
}
