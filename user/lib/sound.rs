// sound – the programs' side of "audio 1.0" (tone, play, audiotest): connect,
// OPEN, DATA with flow control, DRAIN, VOLUME, and a sine generator.  The numbers are in
// audio_proto.rs (include both: `#[path = "../lib/audio_proto.rs"] mod audio_proto;` first).

use crate::audio_proto::*;
use libdeso::*;

/// A message from audiod (POSITION has already updated the counters when it is returned).
pub enum Reply {
    Position,
    Opened,
    Drained,
    VolumeSet(u8, u8),
    Error(i16, u8),
}

pub struct Client {
    pub chan: u64,
    pub buffer: u32,
    pub volume: u8,
    pub frames: u64,
    pub underruns: u32,
    sent: u64,
    taken: u64,
}

/// Connects to the first sound service that answers "audio 1.0" (audio0 … audio3):
/// Ok((channel, n)), or ERROR_BUSY when one answered busy, or ERROR_NOT_FOUND.
pub fn connect_any() -> Result<(u64, u8), i64> {
    let mut busy = false;
    for n in 0..4u8 {
        let mut name = *b"audio0";
        name[5] = b'0' + n;
        let Ok(c) = svc_connect(core::str::from_utf8(&name).unwrap_or("audio0")) else { continue };
        match version(c, 3000) {
            Ok(true) => return Ok((c, n)),
            Ok(false) => {}
            Err(e) => busy |= e == ERROR_BUSY,
        }
        close(c);
    }
    Err(if busy { ERROR_BUSY } else { ERROR_NOT_FOUND })
}

/// "version" on a fresh connection: Ok(true) for "audio 1.x", Err(ERROR_BUSY) when the
/// service already has a program.
pub fn version(c: u64, ms: u64) -> Result<bool, i64> {
    if chan_send(c, VERSION_REQUEST, 0) != 0 {
        return Err(ERROR_CLOSED);
    }
    let mut b = [0u8; 64];
    let n = recv(c, &mut b, ms)?;
    if n >= ERROR_LEN && b[0] == ERROR {
        let code = i16::from_le_bytes([b[2], b[3]]) as i64;
        return Err(code);
    }
    Ok(libdeso::parse_version(&b[..n], "audio").map(|(maj, _)| maj == 1).unwrap_or(false))
}

/// One message within `ms` (ERROR_TIMED_OUT, ERROR_CLOSED).
pub fn recv(c: u64, b: &mut [u8], ms: u64) -> Result<usize, i64> {
    let mut info = RecvInfo::default();
    loop {
        let r = chan_recv(c, b, CHAN_NONBLOCK, &mut info);
        if r >= 0 {
            return Ok(r as usize);
        }
        if r != ERROR_WOULD_BLOCK {
            return Err(r);
        }
        match wait_many(&[(c, W_READABLE)], ms) {
            Ok(0) => return Err(ERROR_TIMED_OUT),
            Ok(_) => {}
            Err(e) => return Err(e),
        }
    }
}

impl Client {
    /// A client on a connection that is not opened yet (VOLUME, POSITION work without OPEN).
    pub fn new(chan: u64) -> Client {
        Client { chan, buffer: 0, volume: 0, frames: 0, underruns: 0, sent: 0, taken: 0 }
    }

    /// OPEN with S16_LE / 48000 Hz / 2 channels and `buffer` bytes.
    pub fn open(chan: u64, buffer: u32) -> Result<Client, i64> {
        let mut c = Client { buffer, ..Client::new(chan) };
        let m = open_msg(FORMAT_S16_LE, RATE, CHANNELS, buffer);
        if chan_send(chan, &m, 0) != 0 {
            return Err(ERROR_CLOSED);
        }
        match c.reply(3000)? {
            Reply::Opened => Ok(c),
            Reply::Error(code, _) => Err(code as i64),
            _ => Err(ERROR_IO),
        }
    }

    /// The next message from audiod; POSITION and DRAINED update the counters first.
    pub fn reply(&mut self, ms: u64) -> Result<Reply, i64> {
        let mut b = [0u8; 64];
        let n = recv(self.chan, &mut b, ms)?;
        if n == 0 {
            return Err(ERROR_IO);
        }
        match b[0] {
            POSITION | DRAINED if n >= POSITION_LEN => {
                self.underruns = get_u32(&b, 4);
                self.frames = get_u64(&b, 8);
                self.taken = get_u64(&b, 16);
                return Ok(if b[0] == DRAINED { Reply::Drained } else { Reply::Position });
            }
            OPENED if n >= OPENED_LEN => {
                self.volume = b[2];
                self.buffer = get_u32(&b, 4);
                return Ok(Reply::Opened);
            }
            VOLUME_SET if n >= 4 => return Ok(Reply::VolumeSet(b[2], b[3])),
            ERROR if n >= ERROR_LEN => return Ok(Reply::Error(i16::from_le_bytes([b[2], b[3]]), b[4])),
            _ => return Err(ERROR_IO),
        }
    }

    /// Room in audiod's queue as this client knows it: buffer − (sent − taken).
    pub fn free(&self) -> u64 {
        (self.buffer as u64).saturating_sub(self.sent.saturating_sub(self.taken))
    }

    /// Sends PCM bytes (a multiple of 4), waiting for room; ERROR_TIMED_OUT after 5 s
    /// without any room.
    pub fn write(&mut self, mut pcm: &[u8]) -> Result<(), i64> {
        let mut m = [0u8; DATA_HEADER + DATA_MAX];
        m[0] = DATA;
        while !pcm.is_empty() {
            while self.free() < FRAME as u64 {
                match self.reply(5000)? {
                    Reply::Error(code, _) => return Err(code as i64),
                    _ => {}
                }
            }
            let n = (pcm.len().min(DATA_MAX) as u64).min(self.free()) as usize & !3;
            m[DATA_HEADER..DATA_HEADER + n].copy_from_slice(&pcm[..n]);
            let r = chan_send(self.chan, &m[..DATA_HEADER + n], 0);
            if r != 0 {
                return Err(r);
            }
            self.sent += n as u64;
            pcm = &pcm[n..];
        }
        Ok(())
    }

    /// Plays out what is queued; Ok(()) once audiod says DRAINED (within `ms`).
    pub fn drain(&mut self, ms: u64) -> Result<(), i64> {
        if chan_send(self.chan, &[DRAIN, 0, 0, 0], 0) != 0 {
            return Err(ERROR_CLOSED);
        }
        loop {
            match self.reply(ms)? {
                Reply::Drained => return Ok(()),
                Reply::Error(code, _) => return Err(code as i64),
                _ => {}
            }
        }
    }

    /// VOLUME 0-100: Ok(the actual volume).
    pub fn set_volume(&mut self, v: u8) -> Result<u8, i64> {
        if chan_send(self.chan, &[VOLUME, 0, v, 0], 0) != 0 {
            return Err(ERROR_CLOSED);
        }
        loop {
            match self.reply(3000)? {
                Reply::VolumeSet(_, actual) => {
                    self.volume = actual;
                    return Ok(actual);
                }
                Reply::Error(code, _) => return Err(code as i64),
                _ => {}
            }
        }
    }
}

/// A sine tone, S16_LE stereo, from a phase accumulator and a 1024-entry table (no
/// floating point in the loop).  Amplitude: half of full scale.
pub struct Tone {
    table: [i16; 1024],
    phase: u32,
    step: u32,
}

impl Tone {
    pub fn new(hz: u32) -> Tone {
        let mut table = [0i16; 1024];
        for (i, t) in table.iter_mut().enumerate() {
            *t = (sin(i as f64 * 2.0 * core::f64::consts::PI / 1024.0) * 16384.0) as i16;
        }
        let step = ((hz as u64) << 32) / RATE as u64;
        Tone { table, phase: 0, step: step as u32 }
    }

    /// Fills `out` (a multiple of 4 bytes) with the next frames.
    pub fn fill(&mut self, out: &mut [u8]) {
        for f in out.chunks_exact_mut(4) {
            let i = (self.phase >> 22) as usize;
            let frac = ((self.phase >> 6) & 0xFFFF) as i32;
            let a = self.table[i] as i32;
            let b = self.table[(i + 1) & 1023] as i32;
            let s = (a + (((b - a) * frac) >> 16)) as i16;
            let le = s.to_le_bytes();
            f[0] = le[0];
            f[1] = le[1];
            f[2] = le[0];
            f[3] = le[1];
            self.phase = self.phase.wrapping_add(self.step);
        }
    }
}

/// sin(x) for 0 <= x < 2π: range reduction to [-π/2, π/2] and a Taylor series (core has no sin).
fn sin(mut x: f64) -> f64 {
    use core::f64::consts::PI;
    if x > PI {
        x -= 2.0 * PI;
    }
    if x > PI / 2.0 {
        x = PI - x;
    } else if x < -PI / 2.0 {
        x = -PI - x;
    }
    let x2 = x * x;
    let mut term = x;
    let mut sum = x;
    for k in 1..12 {
        term *= -x2 / ((2 * k) as f64 * (2 * k + 1) as f64);
        sum += term;
    }
    sum
}
