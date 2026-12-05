// desogui::proto – the protocol "gui 1.0" between programs and the window service (windowd) –
// the numbers both sides use (windowd takes them from here too).  Every message is one channel message, little-endian; the byte-by-byte description
// is docs/gui/PROTOCOL.md.  Pure code: no system calls.
//
// A program connects with `svc connect gui`; "version" (text) answers "gui 1.0".  Then:
//
//   program -> windowd                       windowd -> program
//   CREATE  w, h, title + one SHM handle     CREATED id, x, y   (or ERROR)
//   DAMAGE  id, x, y, w, h                   FRAME id           (the change is on the screen)
//   TITLE   id, title                        FOCUS id, yes / no
//   CLOSE   id                               KEY, BUTTON, MOTION, WHEEL  (only to the focused /
//                                            pointed-at window), RELEASED id (treat every key as
//                                            released), CLOSE_REQUEST id (the cross), ERROR

pub const VERSION_REQUEST: &[u8] = b"version";
pub const VERSION_ANSWER: &[u8] = b"gui 1.0";
/// Internal, without a promise: windowd's state as text (tests, diagnostics).
pub const STATUS_REQUEST: &[u8] = b"status";

// Program -> windowd.
pub const CREATE: u8 = 1;
pub const DAMAGE: u8 = 2;
pub const TITLE: u8 = 3;
pub const CLOSE: u8 = 4;

// windowd -> program.
pub const CREATED: u8 = 0x81;
pub const KEY: u8 = 0x82;
pub const BUTTON: u8 = 0x83;
pub const MOTION: u8 = 0x84;
pub const FOCUS: u8 = 0x85;
pub const CLOSE_REQUEST: u8 = 0x86;
pub const FRAME: u8 = 0x87;
pub const RELEASED: u8 = 0x88;
pub const WHEEL: u8 = 0x89;
pub const ERROR: u8 = 0xFF;

// Limits.
/// Window content: 32 … the screen's size in each direction.
pub const MIN_SIDE: u32 = 32;
/// The largest side a program may ask for (windowd also refuses more than the screen).
pub const MAX_SIDE: u32 = 32767;
pub const MAX_TITLE: usize = 31;
pub const WINDOWS_PER_CLIENT: usize = 8;
pub const WINDOWS_TOTAL: usize = 64;
pub const BYTES_PER_CLIENT: u64 = 64 << 20;
/// Bad messages after which windowd closes the connection.
pub const BAD_LIMIT: u32 = 16;

// Errors in ERROR (i16, the ABI's ERROR_* values).
pub const E_INVALID_ARGUMENT: i16 = -22;
pub const E_TOO_MANY: i16 = -24;
pub const E_NOT_FOUND: i16 = -2;
pub const E_NO_SPACE: i16 = -28;
pub const E_INVALID_HANDLE: i16 = -9;

/// The size of a window buffer: w × h × 4 bytes (BGRX8888, stride w × 4), rounded up to 4 KiB
/// – what shm_create gives; windowd refuses any other size.
/// The buffer of a w × h window: w·h·4 bytes rounded up to 4 KiB (None if that overflows).
pub fn buffer_bytes(w: u32, h: u32) -> Option<u64> {
    (w as u64).checked_mul(h as u64)?.checked_mul(4)?.checked_add(4095).map(|b| b & !4095)
}

pub fn put_u16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

pub fn put_i16(b: &mut [u8], at: usize, v: i16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

pub fn put_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

pub fn get_u16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

pub fn get_i16(b: &[u8], at: usize) -> i16 {
    i16::from_le_bytes([b[at], b[at + 1]])
}

pub fn get_u32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// CREATE: [1, 0, w u16, h u16, title length u8, title (UTF-8, ≤ 31 bytes)] + the buffer's handle.
pub fn create(w: u16, h: u16, title: &str, out: &mut [u8; 40]) -> usize {
    let t = title.as_bytes();
    let n = t.len().min(MAX_TITLE);
    out[0] = CREATE;
    out[1] = 0;
    put_u16(out, 2, w);
    put_u16(out, 4, h);
    out[6] = n as u8;
    out[7..7 + n].copy_from_slice(&t[..n]);
    7 + n
}

/// DAMAGE: [2, 0, id u16, x i16, y i16, w u16, h u16] – window coordinates.
pub fn damage(id: u16, x: i16, y: i16, w: u16, h: u16) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[0] = DAMAGE;
    put_u16(&mut b, 2, id);
    put_i16(&mut b, 4, x);
    put_i16(&mut b, 6, y);
    put_u16(&mut b, 8, w);
    put_u16(&mut b, 10, h);
    b
}

/// TITLE: [3, 0, id u16, length u8, title].
pub fn title(id: u16, title: &str, out: &mut [u8; 40]) -> usize {
    let t = title.as_bytes();
    let n = t.len().min(MAX_TITLE);
    out[0] = TITLE;
    out[1] = 0;
    put_u16(out, 2, id);
    out[4] = n as u8;
    out[5..5 + n].copy_from_slice(&t[..n]);
    5 + n
}

/// CLOSE: [4, 0, id u16].
pub fn close(id: u16) -> [u8; 4] {
    let mut b = [CLOSE, 0, 0, 0];
    put_u16(&mut b, 2, id);
    b
}

/// One message from windowd, decoded.  The sizes: CREATED 8, KEY 12, BUTTON 10, MOTION 9, FOCUS 4,
/// CLOSE_REQUEST 4, FRAME 4, RELEASED 4, WHEEL 6, ERROR 6.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The window, its content's place on the screen.
    Created { id: u16, x: i16, y: i16 },
    /// HID usage (page 7), pressed, autorepeat, the character (0 none), the modifiers.
    Key { id: u16, usage: u16, pressed: bool, repeat: bool, ch: u32, mods: u16 },
    /// A mouse button in the window: x, y in the window, the button (0 left, 1 right, 2 middle),
    /// pressed, the buttons held.
    Button { id: u16, x: i16, y: i16, button: u8, pressed: bool, buttons: u8 },
    Motion { id: u16, x: i16, y: i16, buttons: u8 },
    Wheel { id: u16, delta: i16 },
    Focus { id: u16, yes: bool },
    CloseRequest { id: u16 },
    Frame { id: u16 },
    Released { id: u16 },
    /// The request (its first byte) refused, with an ERROR_* value.
    Error { op: u8, code: i16 },
}

impl Event {
    pub fn parse(b: &[u8]) -> Option<Event> {
        let need = |n: usize| b.len() >= n;
        Some(match *b.first()? {
            CREATED if need(8) => Event::Created { id: get_u16(b, 2), x: get_i16(b, 4), y: get_i16(b, 6) },
            KEY if need(12) => Event::Key { id: get_u16(b, 2), usage: get_u16(b, 4), pressed: b[1] & 1 != 0, repeat: b[1] & 2 != 0, ch: get_u32(b, 8), mods: get_u16(b, 6) },
            BUTTON if need(10) => Event::Button { id: get_u16(b, 2), x: get_i16(b, 4), y: get_i16(b, 6), button: b[9], pressed: b[1] != 0, buttons: b[8] },
            MOTION if need(9) => Event::Motion { id: get_u16(b, 2), x: get_i16(b, 4), y: get_i16(b, 6), buttons: b[8] },
            WHEEL if need(6) => Event::Wheel { id: get_u16(b, 2), delta: get_i16(b, 4) },
            FOCUS if need(4) => Event::Focus { id: get_u16(b, 2), yes: b[1] != 0 },
            CLOSE_REQUEST if need(4) => Event::CloseRequest { id: get_u16(b, 2) },
            FRAME if need(4) => Event::Frame { id: get_u16(b, 2) },
            RELEASED if need(4) => Event::Released { id: get_u16(b, 2) },
            ERROR if need(6) => Event::Error { op: b[1], code: get_i16(b, 4) },
            _ => return None,
        })
    }
}
