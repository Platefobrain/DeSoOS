// Test of the sound service.  The kernel runs it via `init test /bin/audiotest` (init with
// HW_ROOT, audiotest instead of the shell, with the svc channel in slot 3).  QEMU gives one
// HD Audio controller with an output codec (tests/test.sh), so init starts `audio0`.
// Checks "audio 1.0" (docs/audio/PROTOCOL.md): the version and audiod's status (MSI, or polling
// when the controller has no MSI – tests/test.sh starts QEMU once more with msi=off); the refusals
// (a wrong format, rate, channel count, a buffer not a multiple of 4 or too large, DATA before
// OPEN, an unknown message, a second program, DATA not a multiple of 4, more DATA than the
// buffer, reserved bytes not 0, DRAIN / VOLUME / POSITION not 4 bytes);
// the volume (100 = the amplifier's 0 dB, 50 below it, 0 = mute; what was set comes back) and
// the `volume` command (set, shown, 101 refused);
// `tone 1000 1000` through the shell (48000 frames played – tests/audio-wav.py then checks the
// sine in the recording); `play` with a good file and five it must refuse (44100 Hz, not WAV,
// cut short, data not whole frames, a chunk past the RIFF length); the stream stops when
// a program goes; `kill audio0` while it plays – the program gets ERROR_CLOSED, init restarts
// audiod, the new one answers (and reports the stream the old one left running – the kernel's
// AUDIO TEST reads that line); 16 bad messages close a connection.
// Result: "audiotest: N checks OK, ..." and exit code 0.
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

use sound::{recv, version, Client};
use audio_proto as ap;
use deso::*;

entry!(main);

macro_rules! check {
    ($n:ident, $cond:expr, $($msg:tt)*) => {
        $n += 1;
        if !$cond {
            println!("audiotest: FAIL check {}: {}", $n, format_args!($($msg)*));
            return 1;
        }
    };
}

/// Service state from init's list: (running, pid, restarts).
fn svc_state(name: &str) -> Option<(bool, u64, u64)> {
    let mut buf = [0u8; 2048];
    let n = svc_list(&mut buf).ok()?;
    let text = core::str::from_utf8(&buf[..n]).ok()?;
    for line in text.lines() {
        let (head, _) = line.rsplit_once(" (")?;
        let (head, restarts) = head.rsplit_once(" restarts ")?;
        let (head, pid) = head.rsplit_once(" pid ")?;
        let (nm, state) = head.split_once(' ')?;
        if nm == name {
            return Some((state == "running", pid.parse().ok()?, restarts.parse().ok()?));
        }
    }
    None
}

/// Waits (up to `ms`) until the service runs and satisfies `cond`.
fn wait_running(name: &str, ms: u64, cond: impl Fn(u64, u64) -> bool) -> Option<(u64, u64)> {
    let t0 = uptime_ms();
    loop {
        if let Some((true, pid, r)) = svc_state(name) {
            if cond(pid, r) {
                return Some((pid, r));
            }
        }
        if uptime_ms() - t0 > ms {
            return None;
        }
        sleep_ms(10);
    }
}

/// A connection to audio0 that answered "audio 1.0" (audiod reads connections only after its
/// own checks, so this also waits for them).
fn connect() -> Option<u64> {
    let c = svc_connect("audio0").ok()?;
    if version(c, 10_000) == Ok(true) {
        Some(c)
    } else {
        close(c);
        None
    }
}

/// audiod's "status" line.
fn status(c: u64, out: &mut [u8; 512]) -> &str {
    if chan_send(c, ap::STATUS_REQUEST, 0) != 0 {
        return "";
    }
    match recv(c, out, 3000) {
        Ok(n) => core::str::from_utf8(&out[..n]).unwrap_or("").trim_end(),
        Err(_) => "",
    }
}

/// The value of `key=` in a status line.
fn field<'a>(line: &'a str, key: &str) -> &'a str {
    line.split_whitespace().find_map(|w| w.strip_prefix(key).and_then(|r| r.strip_prefix('='))).unwrap_or("")
}

/// Sends `m` and expects ERROR(code) for request type `req`.
fn refused(c: u64, m: &[u8], code: i16, req: u8) -> bool {
    if chan_send(c, m, 0) != 0 {
        return false;
    }
    let mut b = [0u8; 64];
    matches!(recv(c, &mut b, 3000), Ok(n) if n >= ap::ERROR_LEN && b[0] == ap::ERROR && i16::from_le_bytes([b[2], b[3]]) == code && b[4] == req)
}

/// `sh -c <cmd>` with the svc channel: (exit status, output length).
fn shell_cmd(cmd: &str, out: &mut [u8]) -> (u64, usize) {
    let Ok((r, w)) = pipe() else { return (99, 0) };
    let map = [(0u64, 0u64), (w, 1), (w, 2), (SVC, 3)];
    let pid = spawn_ex("/bin/sh", &["sh", "-c", cmd], &map, 0);
    close(w);
    if pid <= 0 {
        close(r);
        return (98, 0);
    }
    let mut n = 0;
    while n < out.len() {
        let k = read(r, &mut out[n..]);
        if k <= 0 {
            break;
        }
        n += k as usize;
    }
    close(r);
    let st = wait(pid as u64, 0).map(|(_, s)| s).unwrap_or(97);
    (st, n)
}

/// A WAV file of `frames` silent frames with the given rate / channels / bits.
fn write_wav(path: &str, rate: u32, ch: u16, bits: u16, frames: u32) -> bool {
    let data = frames * (ch as u32 * bits as u32 / 8);
    write_wav_ex(path, rate, ch, bits, 36 + data, data, data as usize)
}

/// A WAV header whose RIFF and data lengths say `riff` and `data_len`, then `bytes` bytes of
/// silence (unequal lengths make broken files).
fn write_wav_ex(path: &str, rate: u32, ch: u16, bits: u16, riff: u32, data_len: u32, bytes: usize) -> bool {
    let fd = open(path, O_WRITE | O_CREATE | O_TRUNC);
    if fd < 0 {
        return false;
    }
    let fd = fd as u64;
    let block = ch as u32 * bits as u32 / 8;
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&riff.to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes());
    h[22..24].copy_from_slice(&ch.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * block).to_le_bytes());
    h[32..34].copy_from_slice(&(block as u16).to_le_bytes());
    h[34..36].copy_from_slice(&bits.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_len.to_le_bytes());
    let mut ok = write(fd, &h) == 44;
    let zeros = [0u8; 4096];
    let mut left = bytes;
    while ok && left > 0 {
        let k = left.min(zeros.len());
        ok = write(fd, &zeros[..k]) == k as i64;
        left -= k;
    }
    close(fd);
    ok
}

/// Plays silence until audiod reports frames played (at most 5 s): the stream is running.
fn play_until_running(c: &mut Client) -> bool {
    let zeros = [0u8; ap::DATA_MAX];
    let t0 = uptime_ms();
    while c.frames == 0 && uptime_ms() - t0 < 5000 {
        if c.write(&zeros).is_err() {
            return false;
        }
    }
    c.frames > 0
}

fn main(_args: Args) -> i32 {
    let mut n = 0u32;
    let mut st = [0u8; 512];
    let mut out = [0u8; 2048];

    // 1. audio0 runs; "version" -> "audio 1.0"; the status: MSI, no stream.
    let a0 = wait_running("audio0", 5000, |p, _| p != 0);
    check!(n, a0.is_some(), "audio0 not running: {:?}", svc_state("audio0"));
    let (pid0, r0) = a0.unwrap_or((0, 0));
    // The first connection says exactly what went wrong (connect, the answer, how long it took).
    let t0 = uptime_ms();
    let a: Result<u64, (&str, i64)> = match svc_connect("audio0") {
        Ok(c) => match version(c, 10_000) {
            Ok(true) => Ok(c),
            Ok(false) => {
                close(c);
                Err(("an answer that is not \"audio 1.x\"", 0))
            }
            Err(e) => {
                close(c);
                Err(("version", e))
            }
        },
        Err(e) => Err(("svc_connect", e)),
    };
    let (what, e) = a.err().unwrap_or(("", 0));
    if a.is_err() {
        // What audiod is doing: its state, CPU time and switches, twice a second apart.
        for _ in 0..2 {
            let (_, k) = shell_cmd("ps", &mut out);
            for l in core::str::from_utf8(&out[..k]).unwrap_or("").lines() {
                if l.contains("PID") || l.contains("audiod") || l.contains("audio0") {
                    println!("audiotest: ps: {}", l.trim_end());
                }
            }
            sleep_ms(1000);
        }
    }
    check!(n, a.is_ok(), "audio0 does not answer \"version\" with \"audio 1.0\": {} {} after {} ms, service {:?}", what, strerror(e), uptime_ms() - t0, svc_state("audio0"));
    let a = a.unwrap_or(0);
    let s = status(a, &mut st);
    // MSI, or polling (no interrupts at all) on a controller without MSI.
    let polling = field(s, "mode") == "polling";
    check!(n, (field(s, "mode") == "msi" || (polling && field(s, "irqs") == "0")) && field(s, "run") == "0" && field(s, "open") == "0", "status at start: {:?}", s);
    // 1b. Headphones: QEMU's codec has no jack that detects plugs – nothing is followed, no
    // announcements are on (GCTL.UNSOL off), every output plays; each pin read back from the
    // codec has its output bit (0x40).
    let pins = field(s, "pins");
    let pins_out = !pins.is_empty() && pins.split(',').all(|p| p.split_once(':').and_then(|(_, c)| u8::from_str_radix(c, 16).ok()).is_some_and(|c| c & 0x40 != 0));
    check!(n, field(s, "jack") == "none" && field(s, "jackmode") == "none" && field(s, "output") == "all" && field(s, "jackevents") == "0" && field(s, "unsol") == "0" && field(s, "rirbover") == "0" && pins_out, "headphones at start (no jack expected): {:?}", s);

    // 2. Refusals before OPEN: each is ERROR(-22) naming the request.
    let bad_open = [
        ("44100 Hz", ap::open_msg(ap::FORMAT_S16_LE, 44100, 2, 65536)),
        ("1 channel", ap::open_msg(ap::FORMAT_S16_LE, 48000, 1, 65536)),
        ("format 2", ap::open_msg(2, 48000, 2, 65536)),
        ("a buffer of 4098 bytes", ap::open_msg(ap::FORMAT_S16_LE, 48000, 2, 4098)),
        ("a buffer of 300000 bytes", ap::open_msg(ap::FORMAT_S16_LE, 48000, 2, 300_000)),
    ];
    for (what, m) in bad_open.iter() {
        check!(n, refused(a, m, ap::E_INVALID_ARGUMENT, ap::OPEN), "OPEN with {} not refused", what);
    }
    check!(n, refused(a, &[ap::DATA, 0, 0, 0, 0, 0, 0, 0], ap::E_INVALID_ARGUMENT, ap::DATA), "DATA before OPEN not refused");
    check!(n, refused(a, &[9, 0, 0, 0], ap::E_INVALID_ARGUMENT, 9), "an unknown message not refused");

    // 3. A second program while one is connected: ERROR(busy), then closed.
    let b = svc_connect("audio0").unwrap_or(0);
    let mut buf = [0u8; 64];
    let first = recv(b, &mut buf, 3000);
    let busy = matches!(first, Ok(k) if k >= ap::ERROR_LEN && buf[0] == ap::ERROR && i16::from_le_bytes([buf[2], buf[3]]) == ap::E_BUSY);
    let then = recv(b, &mut buf, 3000);
    check!(n, busy && then == Err(ERROR_CLOSED), "a second program: {:?} then {:?}", first, then);
    close(b);

    // 4. Volume: 100 = the amplifier's 0 dB, 50 below it, 0 = mute; the answer is what was set.
    let mut c = Client::new(a);
    let v100 = c.set_volume(100);
    let s = status(a, &mut st);
    let (gain, offset) = field(s, "gain").split_once('/').unwrap_or(("", ""));
    check!(n, v100 == Ok(100) && !gain.is_empty() && gain == offset && field(s, "muted") == "0", "volume 100: {:?}, status {:?}", v100, s);
    let g100: u32 = gain.parse().unwrap_or(0);
    let v50 = c.set_volume(50);
    let s = status(a, &mut st);
    let g50: u32 = field(s, "gain").split_once('/').map(|g| g.0).unwrap_or("").parse().unwrap_or(u32::MAX);
    check!(n, matches!(v50, Ok(45..=55)) && g50 < g100, "volume 50: {:?}, status {:?}", v50, s);
    let v0 = c.set_volume(0);
    let s = status(a, &mut st);
    check!(n, v0 == Ok(0) && (field(s, "muted") == "1" || field(s, "gain").starts_with("0/")), "volume 0: {:?}, status {:?}", v0, s);
    check!(n, refused(a, &[ap::VOLUME, 0, 101, 0], ap::E_INVALID_ARGUMENT, ap::VOLUME), "volume 101 not refused");
    check!(n, c.set_volume(100) == Ok(100), "volume back to 100");

    // 5. OPEN with an 8 KiB buffer; DATA not a multiple of 4 and more DATA than room: refused.
    let opened = Client::open(a, 8192);
    check!(n, opened.is_ok(), "OPEN 48000 Hz, 2 channels, S16_LE, 8192 bytes: {:?}", opened.as_ref().err());
    check!(n, refused(a, &[ap::DATA, 0, 0, 0, 1, 2, 3, 4, 5, 6], ap::E_INVALID_ARGUMENT, ap::DATA), "DATA of 6 bytes not refused");
    let mut d = [0u8; ap::DATA_HEADER + ap::DATA_MAX];
    d[0] = ap::DATA;
    let sent = chan_send(a, &d, 0) == 0 && chan_send(a, &d, 0) == 0;
    check!(n, sent && refused(a, &d, ap::E_NO_SPACE, ap::DATA), "DATA past the 8 KiB buffer not refused (no room)");
    close(a);

    // 5b. Reserved bytes must be 0 and the short requests exactly 4 bytes (a new connection: the
    // refusals above count towards the 16 bad messages).
    let a = connect().unwrap_or(0);
    let mut open_res = ap::open_msg(ap::FORMAT_S16_LE, 48000, 2, 65536);
    open_res[10] = 1;
    let bad_before: [(&str, &[u8], u8); 3] = [
        ("OPEN with bytes 10-11 not 0", &open_res, ap::OPEN),
        ("VOLUME of 5 bytes", &[ap::VOLUME, 0, 50, 0, 0], ap::VOLUME),
        ("VOLUME with byte 3 not 0", &[ap::VOLUME, 0, 50, 1], ap::VOLUME),
    ];
    for (what, m, req) in bad_before.iter() {
        check!(n, refused(a, m, ap::E_INVALID_ARGUMENT, *req), "{} not refused", what);
    }
    check!(n, Client::open(a, 8192).is_ok(), "OPEN after the refused ones");
    let bad_after: [(&str, &[u8], u8); 3] = [
        ("DATA with header byte 2 not 0", &[ap::DATA, 0, 1, 0, 0, 0, 0, 0], ap::DATA),
        ("DRAIN of 5 bytes", &[ap::DRAIN, 0, 0, 0, 0], ap::DRAIN),
        ("POSITION of 8 bytes", &[ap::POSITION_REQUEST, 0, 0, 0, 0, 0, 0, 0], ap::POSITION_REQUEST),
    ];
    for (what, m, req) in bad_after.iter() {
        check!(n, refused(a, m, ap::E_INVALID_ARGUMENT, *req), "{} not refused", what);
    }
    close(a);

    // 5c. `volume` through the shell: set, shown, 101 refused, back to 100 (the tone below goes to
    // the recording at full volume).
    let (_, k) = shell_cmd("volume 40", &mut out);
    let text = core::str::from_utf8(&out[..k]).unwrap_or("").trim();
    let set = text.lines().find_map(|l| l.strip_prefix("volume: audio0 set to ")).and_then(|v| v.trim().parse::<u8>().ok());
    check!(n, matches!(set, Some(30..=50)), "volume 40: {:?}", text);
    let (_, k) = shell_cmd("volume", &mut out);
    let text = core::str::from_utf8(&out[..k]).unwrap_or("").trim();
    let shown = text.lines().find_map(|l| l.strip_prefix("volume: audio0 ")).and_then(|v| v.split_whitespace().next()).and_then(|v| v.parse::<u8>().ok());
    check!(n, shown.is_some() && shown == set && !text.contains("(speaker)") && !text.contains("(headphones)"), "volume (shown {:?}, set {:?}, no output without a jack): {:?}", shown, set, text);
    let (_, k) = shell_cmd("volume -v", &mut out);
    let text = core::str::from_utf8(&out[..k]).unwrap_or("").trim();
    check!(n, text.contains("volume: audio0 audiod-status ") && text.contains(" jackmode=none ") && text.contains(" pins="), "volume -v: {:?}", text);
    let (_, k) = shell_cmd("volume 101", &mut out);
    let text = core::str::from_utf8(&out[..k]).unwrap_or("").trim();
    check!(n, text.contains("usage: volume") && !text.contains("set to"), "volume 101 not refused: {:?}", text);
    let (_, k) = shell_cmd("volume 100", &mut out);
    let text = core::str::from_utf8(&out[..k]).unwrap_or("").trim();
    check!(n, text.contains("volume: audio0 set to 100"), "volume 100: {:?}", text);

    // 6. tone through the shell: the whole tone played (it goes to the recording).
    let (code, k) = shell_cmd("tone 1000 1000", &mut out);
    let text = core::str::from_utf8(&out[..k]).unwrap_or("").trim();
    if !text.contains("tone: 1000 Hz, 1000 ms on audio0: 48000 frames played") {
        // What audiod saw (the tone's connection is gone; a new one reads the status).
        if let Some(d) = connect() {
            println!("audiotest: after the tone: {}", status(d, &mut st));
            close(d);
        }
    }
    check!(n, code == 0 && text.contains("tone: 1000 Hz, 1000 ms on audio0: 48000 frames played"), "tone 1000 1000: sh exit {}, {:?}", code, text);
    let tone_line = text.lines().find(|l| l.starts_with("tone:")).unwrap_or("");
    let mut tl = [0u8; 128];
    let tlen = tone_line.len().min(tl.len());
    tl[..tlen].copy_from_slice(&tone_line.as_bytes()[..tlen]);
    let a = connect().unwrap_or(0);
    let s = status(a, &mut st);
    check!(n, field(s, "run") == "0" && field(s, "running") == "0", "the stream still runs after the tone: {:?}", s);

    // 7. play: a good file; a 44100 Hz file and a file that is not WAV are refused.
    close(a);
    check!(n, write_wav("/tmp/a48.wav", 48000, 2, 16, 12000) && write_wav("/tmp/a44.wav", 44100, 2, 16, 4410), "writing the test WAV files");
    let fd = open("/tmp/notwav.wav", O_WRITE | O_CREATE | O_TRUNC);
    if fd >= 0 {
        write(fd as u64, b"this is not a sound file at all, only text");
        close(fd as u64);
    }
    let (code, k) = shell_cmd("play /tmp/a48.wav", &mut out);
    let text = core::str::from_utf8(&out[..k]).unwrap_or("").trim();
    check!(n, code == 0 && text.contains("play: /tmp/a48.wav on audio0: 12000 frames played"), "play /tmp/a48.wav: sh exit {}, {:?}", code, text);
    let (code, k) = shell_cmd("play /tmp/a44.wav", &mut out);
    let text = core::str::from_utf8(&out[..k]).unwrap_or("").trim();
    check!(n, code == 0 && text.contains("44100 Hz") && text.contains("only PCM 48000 Hz") && !text.contains("frames played"), "play /tmp/a44.wav must be refused, saying why: {:?}", text);
    let (code, k) = shell_cmd("play /tmp/notwav.wav", &mut out);
    let text = core::str::from_utf8(&out[..k]).unwrap_or("").trim();
    check!(n, code == 0 && text.contains("not a WAV file") && !text.contains("frames played"), "play /tmp/notwav.wav: {:?}", text);
    // Broken files: refused before anything is played, saying why.
    check!(
        n,
        write_wav_ex("/tmp/cut.wav", 48000, 2, 16, 36 + 48000, 48000, 1000)
            && write_wav_ex("/tmp/odd.wav", 48000, 2, 16, 36 + 4002, 4002, 4002)
            && write_wav_ex("/tmp/long.wav", 48000, 2, 16, 36 + 400, 48000, 48000),
        "writing the broken WAV files"
    );
    let broken = [
        ("/tmp/cut.wav", "play /tmp/cut.wav", "the file is cut"),
        ("/tmp/odd.wav", "play /tmp/odd.wav", "not a whole number of frames"),
        ("/tmp/long.wav", "play /tmp/long.wav", "goes past the end of the RIFF data"),
    ];
    for (_, cmd, why) in broken.iter() {
        let (code, k) = shell_cmd(cmd, &mut out);
        let text = core::str::from_utf8(&out[..k]).unwrap_or("").trim();
        check!(n, code == 0 && text.contains(why) && !text.contains("frames played"), "{}: must be refused with {:?}: {:?}", cmd, why, text);
    }
    for f in ["/tmp/a48.wav", "/tmp/a44.wav", "/tmp/notwav.wav", "/tmp/cut.wav", "/tmp/odd.wav", "/tmp/long.wav"] {
        unlink(f);
    }

    // 8. A program that goes while it plays: its stream stops.
    let a = connect().unwrap_or(0);
    let mut c = match Client::open(a, 65536) {
        Ok(c) => c,
        Err(e) => {
            println!("audiotest: FAIL check {}: OPEN: {}", n + 1, strerror(e));
            return 1;
        }
    };
    check!(n, play_until_running(&mut c), "silence did not start playing (frames {})", c.frames);
    close(a);
    let a = connect().unwrap_or(0);
    let s = status(a, &mut st);
    check!(n, field(s, "run") == "0" && field(s, "open") == "0", "the stream still runs after its program closed: {:?}", s);

    // 9. kill audio0 while it plays: the program gets ERROR_CLOSED, init restarts audiod, the
    // new one (reset first) answers.
    let mut c = match Client::open(a, 65536) {
        Ok(c) => c,
        Err(e) => {
            println!("audiotest: FAIL check {}: OPEN: {}", n + 1, strerror(e));
            return 1;
        }
    };
    check!(n, play_until_running(&mut c), "silence did not start playing before the kill (frames {})", c.frames);
    let mut kb = [0u8; 128];
    let k = svc_kill("audio0", &mut kb);
    check!(n, matches!(k, Ok(t) if t.starts_with("killed audio0")), "kill audio0: {:?}", k);
    let zeros = [0u8; ap::DATA_MAX];
    let t0 = uptime_ms();
    let mut end = Ok(());
    while end.is_ok() && uptime_ms() - t0 < 5000 {
        end = c.write(&zeros);
    }
    check!(n, end == Err(ERROR_CLOSED), "the playing program after the kill: {:?}", end);
    close(a);
    let a1 = wait_running("audio0", 5000, |p, r| p != 0 && p != pid0 && r == r0 + 1);
    check!(n, a1.is_some(), "audio0 not restarted after kill: {:?}", svc_state("audio0"));
    let a = connect();
    check!(n, a.is_some(), "the restarted audio0 does not answer");
    let a = a.unwrap_or(0);
    let s = status(a, &mut st);
    check!(n, field(s, "run") == "0" && field(s, "open") == "0", "the restarted audiod's status: {:?}", s);

    // 10. 16 bad messages close the connection.
    let mut errors = 0;
    for _ in 0..ap::BAD_LIMIT {
        if refused(a, &[0x7F, 0, 0, 0], ap::E_INVALID_ARGUMENT, 0x7F) {
            errors += 1;
        }
    }
    let r = recv(a, &mut buf, 3000);
    check!(n, errors == ap::BAD_LIMIT && r == Err(ERROR_CLOSED), "16 bad messages: {} refused, then {:?}", errors, r);
    close(a);

    println!(
        "audiotest: {} checks OK ({}), {}; audio0 restarted after a kill while playing (pid {} -> {})",
        n,
        if polling { "polling" } else { "MSI" },
        core::str::from_utf8(&tl[..tlen]).unwrap_or(""),
        pid0,
        a1.map(|a| a.0).unwrap_or(0)
    );
    0
}
