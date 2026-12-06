// play – plays a WAV file on the first sound service that answers ("audio 1.0", audiod):
//   play FILE.wav
// Only PCM, 48000 Hz, 2 channels, 16 bits (S16_LE) – anything else is refused with what the file
// has (no conversion yet); so is a file that is cut or whose chunks do not fit its RIFF length.  Exit 0 when everything was played, 1 no sound service / busy, 2 a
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
/// Every chunk must lie inside the RIFF length, the data must be whole frames (4 bytes) and the
/// file must really hold all of it – a cut file is refused before anything is played.
fn header(fd: u64, path: &str) -> Result<u64, ()> {
    let mut h = [0u8; 12];
    if !read_full(fd, &mut h) || &h[0..4] != b"RIFF" || &h[8..12] != b"WAVE" {
        eprintln!("play: {}: not a WAV file (RIFF / WAVE)", path);
        return Err(());
    }
    // Where the RIFF data ends (from the start of the file) and where the next chunk starts.
    let end = 8 + u32_at(&h, 4) as u64;
    let mut pos = 12u64;
    let mut fmt_ok = false;
    for _ in 0..64 {
        let mut c = [0u8; 8];
        if pos + 8 > end || !read_full(fd, &mut c) {
            break;
        }
        let len = u32_at(&c, 4) as u64;
        let name = core::str::from_utf8(&c[0..4]).unwrap_or("????");
        if pos + 8 + len > end {
            eprintln!("play: {}: the {:?} chunk ({} bytes) goes past the end of the RIFF data ({} bytes)", path, name, len, end);
            return Err(());
        }
        let next = pos + 8 + len + (len & 1);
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
        } else if &c[0..4] == b"data" {
            if !fmt_ok {
                eprintln!("play: {}: the data comes before the format (fmt chunk)", path);
                return Err(());
            }
            if len % 4 != 0 {
                eprintln!("play: {}: the data ({} bytes) is not a whole number of frames (4 bytes each)", path, len);
                return Err(());
            }
            let size = seek(fd, 0, SEEK_END);
            if size < 0 || seek(fd, (pos + 8) as i64, SEEK_SET) < 0 {
                eprintln!("play: {}: cannot seek in the file", path);
                return Err(());
            }
            if (size as u64) < pos + 8 + len {
                eprintln!("play: {}: the file is cut: the data chunk says {} bytes, the file has {}", path, len, (size as u64).saturating_sub(pos + 8));
                return Err(());
            }
            return Ok(len);
        }
        if seek(fd, next as i64, SEEK_SET) < 0 {
            break;
        }
        pos = next;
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
    let mut left = len;
    let mut buf = [0u8; audio_proto::DATA_MAX];
    while left > 0 {
        let want = left.min(audio_proto::DATA_MAX as u64) as usize;
        if !read_full(fd, &mut buf[..want]) {
            // The file was checked whole: it changed or cannot be read now.
            eprintln!("play: {}: the file ended {} bytes early or could not be read", path, left);
            close(fd);
            close(chan);
            return 2;
        }
        if let Err(e) = c.write(&buf[..want]) {
            eprintln!("play: audio{}: {}", n, strerror(e));
            return 3;
        }
        left -= want as u64;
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
