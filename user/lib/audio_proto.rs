// The protocol "audio 1.0" between programs and the sound service (audiod) – the numbers both
// sides use (the client side for the system's programs: sound.rs).  Every message is
// one channel message, little-endian, byte 1 always 0; byte by byte in docs/audio/PROTOCOL.md.
//
// A program connects with `svc connect audio0` (or audio1 …); "version" (text) answers
// "audio 1.0".  One program at a time per controller: a second one gets ERROR(busy) and is closed.
//
//   program -> audiod                         audiod -> program
//   OPEN    format, rate (Hz), channels,      OPENED  volume, buffer (bytes), period and ring (frames)
//           buffer (bytes)
//   DATA    PCM bytes (frames of 4 bytes)     POSITION underruns, frames played, bytes taken
//   DRAIN                                     DRAINED  (the same fields – everything was played)
//   VOLUME  0-100                             VOLUME_SET requested, actual
//   POSITION (a request)                      ERROR   code, the request's type
//
// Units: format S16_LE (signed 16-bit, little-endian), interleaved L, R; rate in Hz (only
// 48000); channels 2; buffer in bytes (a multiple of 4 = one frame, 4096 … 262144); frames counted
// from OPEN (u64, never wrapping); volume in percent 0-100 (100 = no attenuation).

pub const VERSION_REQUEST: &[u8] = b"version";
pub const VERSION_ANSWER: &[u8] = b"audio 1.0";
/// Internal, without a promise: audiod's state as text (tests, diagnostics).
pub const STATUS_REQUEST: &[u8] = b"status";

// Program -> audiod.
pub const OPEN: u8 = 1;
pub const DATA: u8 = 2;
pub const DRAIN: u8 = 3;
pub const VOLUME: u8 = 4;
pub const POSITION_REQUEST: u8 = 5;

// audiod -> program.
pub const OPENED: u8 = 0x81;
pub const POSITION: u8 = 0x82;
pub const DRAINED: u8 = 0x83;
pub const VOLUME_SET: u8 = 0x84;
pub const ERROR: u8 = 0xFF;

/// OPEN's format: signed 16-bit little-endian, interleaved.
pub const FORMAT_S16_LE: u16 = 1;
pub const RATE: u32 = 48000;
pub const CHANNELS: u16 = 2;
pub const FRAME: u32 = 4;
pub const BUFFER_MIN: u32 = 4096;
pub const BUFFER_MAX: u32 = 256 * 1024;
/// DATA: a 4-byte header, then at most this many bytes (a multiple of 4).
pub const DATA_HEADER: usize = 4;
pub const DATA_MAX: usize = 4092;
/// Bad messages after which audiod closes the connection.
pub const BAD_LIMIT: u32 = 16;

/// DRAIN, VOLUME and POSITION: exactly 4 bytes.
pub const REQUEST_LEN: usize = 4;
pub const OPEN_LEN: usize = 16;
pub const OPENED_LEN: usize = 16;
pub const POSITION_LEN: usize = 24;
pub const ERROR_LEN: usize = 8;

// Errors in ERROR (i16, the ABI's ERROR_* values).
pub const E_INVALID_ARGUMENT: i16 = -22;
pub const E_NO_SPACE: i16 = -28;
pub const E_BUSY: i16 = -16;
pub const E_IO: i16 = -5;

pub fn put_u16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
pub fn put_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
pub fn put_u64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}
pub fn get_u16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
pub fn get_u32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
pub fn get_u64(b: &[u8], at: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(a)
}

pub fn open_msg(format: u16, rate: u32, channels: u16, buffer: u32) -> [u8; OPEN_LEN] {
    let mut m = [0u8; OPEN_LEN];
    m[0] = OPEN;
    put_u16(&mut m, 2, format);
    put_u32(&mut m, 4, rate);
    put_u16(&mut m, 8, channels);
    put_u32(&mut m, 12, buffer);
    m
}

pub fn error_msg(code: i16, request: u8) -> [u8; ERROR_LEN] {
    let mut m = [0u8; ERROR_LEN];
    m[0] = ERROR;
    m[2..4].copy_from_slice(&code.to_le_bytes());
    m[4] = request;
    m
}

/// POSITION / DRAINED: underruns, frames played, bytes taken out of audiod's queue.
pub fn position_msg(kind: u8, underruns: u32, frames: u64, taken: u64) -> [u8; POSITION_LEN] {
    let mut m = [0u8; POSITION_LEN];
    m[0] = kind;
    put_u32(&mut m, 4, underruns);
    put_u64(&mut m, 8, frames);
    put_u64(&mut m, 16, taken);
    m
}
