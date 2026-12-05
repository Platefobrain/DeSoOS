// The client side of "gui 1.0" (proto.rs, docs/gui/PROTOCOL.md) and simple drawing into a
// window's own buffer.
//
//     let mut g = Gui::connect()?;                  // svc connect gui, version checked
//     let mut w = g.create(320, 200, "Hello")?;     // a buffer of our own, shared read-only
//     w.fill(0, 0, 320, 200, 0x00_20_20_20);
//     w.text(8, 8, "Hello", 0x00_FF_FF_FF);          // also pixel, line, rect, circle, text_scaled
//     g.damage(&w, 0, 0, 320, 200);                 // "this part changed"
//     loop { match g.next(FOREVER)? { … } }          // the window's events
//
// Pixels are BGRX (u32 0x00RRGGBB).  The program draws only into its own buffer; windowd reads
// it when it composes the desktop.  Events that arrive while waiting for an answer are kept (up
// to 64) and returned by next() in order.  When more come, the oldest movement goes first; if
// there is none, the oldest event goes and next() returns RELEASED for its window before the
// rest (as windowd does when its channel to the program is full) – the program then treats
// every key and button as up, so nothing stays "pressed" because its release was lost.

use core::marker::PhantomData;

use libdeso::*;

use crate::font;
use crate::proto::{self, Event};

/// How long a request waits for windowd's answer.
pub const ANSWER_MS: u64 = 5000;
const QUEUE: usize = 64;

pub struct Gui {
    pub ch: u64,
    events: Events,
}

/// The events kept while waiting for an answer.
pub struct Events {
    queue: [Option<Event>; QUEUE],
    head: usize,
    len: usize,
    /// Windows whose event was dropped: RELEASED owed (first).
    lost: [u16; QUEUE],
    nlost: usize,
}

fn window_of(e: &Event) -> Option<u16> {
    match *e {
        Event::Created { id, .. }
        | Event::Key { id, .. }
        | Event::Button { id, .. }
        | Event::Motion { id, .. }
        | Event::Wheel { id, .. }
        | Event::Focus { id, .. }
        | Event::CloseRequest { id }
        | Event::Frame { id }
        | Event::Released { id } => Some(id),
        Event::Error { .. } => None,
    }
}

impl Events {
    pub const fn new() -> Events {
        Events { queue: [None; QUEUE], head: 0, len: 0, lost: [0; QUEUE], nlost: 0 }
    }

    pub fn len(&self) -> usize {
        self.len + self.nlost
    }

    fn at(&self, i: usize) -> &Option<Event> {
        &self.queue[(self.head + i) % QUEUE]
    }

    /// Removes the i-th kept event (the later ones move up).
    fn remove(&mut self, i: usize) -> Option<Event> {
        let e = self.queue[(self.head + i) % QUEUE].take();
        for j in i..self.len - 1 {
            self.queue[(self.head + j) % QUEUE] = self.queue[(self.head + j + 1) % QUEUE].take();
        }
        self.len -= 1;
        e
    }

    pub fn push(&mut self, e: Event) {
        if self.len == QUEUE {
            let motion = (0..self.len).find(|&i| matches!(self.at(i), Some(Event::Motion { .. })));
            match motion {
                Some(i) => {
                    self.remove(i);
                }
                None => {
                    let old = self.remove(0);
                    if let Some(id) = old.as_ref().and_then(window_of) {
                        if !self.lost[..self.nlost].contains(&id) && self.nlost < QUEUE {
                            self.lost[self.nlost] = id;
                            self.nlost += 1;
                        }
                    }
                }
            }
        }
        self.queue[(self.head + self.len) % QUEUE] = Some(e);
        self.len += 1;
    }

    pub fn pop(&mut self) -> Option<Event> {
        if self.nlost > 0 {
            let id = self.lost[0];
            self.lost.copy_within(1..self.nlost, 0);
            self.nlost -= 1;
            return Some(Event::Released { id });
        }
        if self.len == 0 {
            return None;
        }
        let e = self.queue[self.head].take();
        self.head = (self.head + 1) % QUEUE;
        self.len -= 1;
        e
    }
}

/// A window of windowd – what `Gui::create` gives.  Its buffer lives until `close_window`.
pub type Window = Canvas<'static>;

/// Pixels to draw into: a window of windowd (`Window`, from `Gui::create`) or a buffer of the
/// program's own (`Canvas::in_memory`, borrowed for `'a` – the compiler keeps the canvas from
/// outliving it).  Every field is private: the size and the buffer are fixed when the canvas
/// is made, so `pixels()` can never reach past the buffer.
pub struct Canvas<'a> {
    id: u16,
    w: u32,
    h: u32,
    x: i16,
    y: i16,
    shm: u64,
    addr: u64,
    bytes: u64,
    _buf: PhantomData<&'a mut [u32]>,
}

impl<'a> Canvas<'a> {
    /// A canvas that is only memory (no windowd) – for drawing checks and off-screen pictures;
    /// `Gui::damage`, `set_title` and `close_window` refuse it.  None when `px` holds fewer than
    /// w × h pixels (or w × h is past `usize`).
    pub fn in_memory(px: &'a mut [u32], w: u32, h: u32) -> Option<Canvas<'a>> {
        let need = (w as usize).checked_mul(h as usize)?;
        if px.len() < need {
            return None;
        }
        Some(Canvas { id: 0, w, h, x: 0, y: 0, shm: 0, addr: px.as_mut_ptr() as u64, bytes: 0, _buf: PhantomData })
    }

    /// windowd's number of the window (0 for a canvas in memory).
    pub fn id(&self) -> u16 {
        self.id
    }

    pub fn width(&self) -> u32 {
        self.w
    }

    pub fn height(&self) -> u32 {
        self.h
    }

    /// Where windowd put the content when it made the window (screen coordinates).
    pub fn x(&self) -> i16 {
        self.x
    }

    pub fn y(&self) -> i16 {
        self.y
    }

    /// The pixels, row by row (width × height, 0x00RRGGBB).
    pub fn pixels(&mut self) -> &mut [u32] {
        // w and h are private and never change after the canvas is made; the buffer holds at
        // least w · h pixels (in_memory checked it, create sized it); w · h in usize.
        unsafe { core::slice::from_raw_parts_mut(self.addr as *mut u32, self.w as usize * self.h as usize) }
    }

    // Every drawing function takes any i32 (i32::MIN … i32::MAX): the arithmetic is done in i64,
    // everything is clipped to the window first, and the work depends on the window's size, not
    // on the numbers (a circle with a huge radius or a line far outside costs no more than one
    // across the window).

    /// [x0, x1) × [y0, y1), clipped.
    fn span(&mut self, x0: i64, y0: i64, x1: i64, y1: i64, c: u32) {
        let (x0, y0) = (x0.max(0), y0.max(0));
        let (x1, y1) = (x1.min(self.w as i64), y1.min(self.h as i64));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = self.w as usize;
        let px = self.pixels();
        for yy in y0 as usize..y1 as usize {
            px[yy * stride + x0 as usize..yy * stride + x1 as usize].fill(c);
        }
    }

    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32) {
        if w > 0 && h > 0 {
            self.span(x as i64, y as i64, x as i64 + w as i64, y as i64 + h as i64, c);
        }
    }

    pub fn pixel(&mut self, x: i32, y: i32, c: u32) {
        if x >= 0 && y >= 0 && (x as u32) < self.w && (y as u32) < self.h {
            let i = y as usize * self.w as usize + x as usize;
            self.pixels()[i] = c;
        }
    }

    /// A line from (x0, y0) to (x1, y1), both ends included.  The pixel at each step along the
    /// longer axis is worked out directly (the midpoint rule, in 128-bit integers), so only the
    /// steps inside the window are visited: a line far outside or from i32::MIN to i32::MAX
    /// costs no more than one across the window, and a clipped line lights exactly the pixels
    /// the whole line would.
    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: u32) {
        let (x0, y0, x1, y1) = (x0 as i64, y0 as i64, x1 as i64, y1 as i64);
        let (dx, dy) = (x1 - x0, y1 - y0);
        let (w, h) = (self.w as i64, self.h as i64);
        // Along the longer axis: a = the major coordinate, b = the minor one.
        let x_major = dx.abs() >= dy.abs();
        let (a0, b0, da, db, alen) = if x_major { (x0, y0, dx, dy, w) } else { (y0, x0, dy, dx, h) };
        let n = da.abs();
        let (sa, sb) = (if da < 0 { -1 } else { 1 }, if db < 0 { -1 } else { 1 });
        // The steps k (0 ..= n) whose major coordinate a0 + sa·k lies in 0 .. alen.
        let (k_lo, k_hi) = if sa > 0 { (-a0, alen - 1 - a0) } else { (a0 - (alen - 1), a0) };
        let (k_lo, k_hi) = (k_lo.max(0), k_hi.min(n));
        let mut k = k_lo;
        while k <= k_hi {
            let a = a0 + sa * k;
            let off = if n == 0 { 0 } else { ((2 * k as i128 * db.abs() as i128 + n as i128) / (2 * n as i128)) as i64 };
            let b = b0 + sb * off;
            let (x, y) = if x_major { (a, b) } else { (b, a) };
            if x >= 0 && y >= 0 && x < w && y < h {
                self.pixel(x as i32, y as i32, c);
            }
            k += 1;
        }
    }

    /// The outline of a rectangle, one pixel wide.
    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let (x0, y0) = (x as i64, y as i64);
        let (x1, y1) = (x0 + w as i64, y0 + h as i64);
        self.span(x0, y0, x1, y0 + 1, c);
        self.span(x0, y1 - 1, x1, y1, c);
        self.span(x0, y0, x0 + 1, y1, c);
        self.span(x1 - 1, y0, x1, y1, c);
    }

    /// A circle around (cx, cy) with radius r (0 – one pixel): its outline, or filled.  Worked
    /// out row by row (and for the outline column by column too, so steep parts have no gaps)
    /// only where the window is.
    pub fn circle(&mut self, cx: i32, cy: i32, r: i32, c: u32, filled: bool) {
        if r < 0 {
            return;
        }
        let (cx, cy, r) = (cx as i64, cy as i64, r as i64);
        let (w, h) = (self.w as i64, self.h as i64);
        let rr = r * r;
        for row in (cy - r).max(0)..(cy + r + 1).min(h) {
            let dy = row - cy;
            let half = isqrt(rr - dy * dy);
            if filled {
                self.span(cx - half, row, cx + half + 1, row + 1, c);
            } else {
                self.span(cx - half, row, cx - half + 1, row + 1, c);
                self.span(cx + half, row, cx + half + 1, row + 1, c);
            }
        }
        if !filled {
            for col in (cx - r).max(0)..(cx + r + 1).min(w) {
                let dx = col - cx;
                let half = isqrt(rr - dx * dx);
                self.span(col, cy - half, col + 1, cy - half + 1, c);
                self.span(col, cy + half, col + 1, cy + half + 1, c);
            }
        }
    }

    /// Text with every font pixel a k × k square (k = 2: 16 × 32 a character; k is kept within
    /// 1 … 256); stops at the window's right edge.  Returns the width it takes (up to the edge).
    pub fn text_scaled(&mut self, x: i32, y: i32, s: &str, c: u32, k: i32) -> i32 {
        let k = k.clamp(1, 256) as i64;
        let cw = font::WIDTH as i64 * k;
        let (x0, y) = (x as i64, y as i64);
        let mut cx = x0;
        for ch in s.chars() {
            if cx >= self.w as i64 {
                break;
            }
            if cx + cw > 0 {
                let g = font::glyph(ch);
                for (dy, bits) in g.iter().enumerate() {
                    for dx in 0..font::WIDTH as i64 {
                        if bits & (0x80 >> dx) != 0 {
                            let (px, py) = (cx + dx * k, y + dy as i64 * k);
                            self.span(px, py, px + k, py + k, c);
                        }
                    }
                }
            }
            cx += cw;
        }
        (cx - x0).min(i32::MAX as i64) as i32
    }

    /// Text in the DeSo Console font (8 × 16); returns the width drawn.
    pub fn text(&mut self, x: i32, y: i32, s: &str, c: u32) -> i32 {
        self.text_scaled(x, y, s, c, 1)
    }
}

/// ⌊√v⌋ for 0 ≤ v < 2^62 (v < 0: 0).
fn isqrt(v: i64) -> i64 {
    if v <= 0 {
        return 0;
    }
    // Newton's method from above: never overshoots below the root, ends in a few dozen steps.
    let mut x = v;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + v / x) / 2;
    }
    x
}

impl Gui {
    /// `svc connect gui` and "version" – Err(ERROR_IO) for an answer that is not "gui 1.x".
    pub fn connect() -> Result<Gui, i64> {
        let ch = svc_connect("gui")?;
        let mut g = Gui { ch, events: Events::new() };
        let r = chan_send(ch, proto::VERSION_REQUEST, 0);
        if r < 0 {
            close(ch);
            return Err(r);
        }
        let mut b = [0u8; 64];
        let n = match g.raw_answer(&mut b, |m| m.starts_with(b"gui ")) {
            Ok(n) => n,
            Err(e) => {
                close(ch);
                return Err(e);
            }
        };
        if !b[..n].starts_with(b"gui 1.") {
            close(ch);
            return Err(ERROR_IO);
        }
        Ok(g)
    }

    /// Waits for the message `want` accepts; others are queued as events.
    fn raw_answer(&mut self, out: &mut [u8], want: impl Fn(&[u8]) -> bool) -> Result<usize, i64> {
        let end = uptime_ms() + ANSWER_MS;
        let mut b = [0u8; MSG_MAX];
        let mut info = RecvInfo::default();
        loop {
            let now = uptime_ms();
            if now >= end {
                return Err(ERROR_TIMED_OUT);
            }
            match wait_many(&[(self.ch, W_READABLE)], end - now) {
                Ok(0) => continue,
                Ok(_) => {}
                Err(e) => return Err(e),
            }
            let r = chan_recv(self.ch, &mut b, CHAN_NONBLOCK, &mut info);
            if r == ERROR_WOULD_BLOCK {
                continue;
            }
            if r < 0 {
                return Err(r);
            }
            let n = (info.len as usize).min(b.len());
            if want(&b[..n]) {
                let k = n.min(out.len());
                out[..k].copy_from_slice(&b[..k]);
                return Ok(k);
            }
            if let Some(e) = Event::parse(&b[..n]) {
                self.events.push(e);
            }
        }
    }

    /// A window w × h (32 … the screen) with a title: its buffer (zeroed – black) is shared
    /// with windowd read-only.  Err(ERROR_INVALID_ARGUMENT) at once for a side under 32 or over
    /// 32767 (windowd refuses more than the screen).
    pub fn create(&mut self, w: u32, h: u32, title: &str) -> Result<Window, i64> {
        if w < proto::MIN_SIDE || h < proto::MIN_SIDE || w > proto::MAX_SIDE || h > proto::MAX_SIDE {
            return Err(ERROR_INVALID_ARGUMENT);
        }
        let Some(bytes) = proto::buffer_bytes(w, h) else { return Err(ERROR_INVALID_ARGUMENT) };
        let shm = shm_create(bytes);
        if shm < 0 {
            return Err(shm);
        }
        let shm = shm as u64;
        let addr = match shm_map(shm, PROT_READ | PROT_WRITE) {
            Ok(a) => a,
            Err(e) => {
                close(shm);
                return Err(e);
            }
        };
        // windowd gets a handle that can only be mapped for reading.
        let ro = handle_dup(shm, R_MAP_READ | R_TRANSFER);
        if ro < 0 {
            let _ = munmap(addr, bytes);
            close(shm);
            return Err(ro);
        }
        let mut m = [0u8; 40];
        let n = proto::create(w as u16, h as u16, title, &mut m);
        let r = chan_send_h(self.ch, &m[..n], &[ro as u64], 0);
        if r < 0 {
            close(ro as u64);
            let _ = munmap(addr, bytes);
            close(shm);
            return Err(r);
        }
        let mut b = [0u8; 16];
        let got = self.raw_answer(&mut b, |m| m.first() == Some(&proto::CREATED) || (m.first() == Some(&proto::ERROR) && m.get(1) == Some(&proto::CREATE)));
        match got.map(|n| Event::parse(&b[..n])) {
            Ok(Some(Event::Created { id, x, y })) => Ok(Canvas { id, w, h, x, y, shm, addr, bytes, _buf: PhantomData }),
            other => {
                let _ = munmap(addr, bytes);
                close(shm);
                Err(match other {
                    Ok(Some(Event::Error { code, .. })) => code as i64,
                    Err(e) => e,
                    _ => ERROR_IO,
                })
            }
        }
    }

    /// "This rectangle of the window changed" – FRAME comes when it is on the screen.
    pub fn damage(&mut self, w: &Window, x: i32, y: i32, wd: i32, ht: i32) -> i64 {
        if w.id == 0 {
            return ERROR_INVALID_ARGUMENT;
        }
        let m = proto::damage(w.id, x.clamp(-32768, 32767) as i16, y.clamp(-32768, 32767) as i16, wd.clamp(0, 65535) as u16, ht.clamp(0, 65535) as u16);
        chan_send(self.ch, &m, 0)
    }

    pub fn set_title(&mut self, w: &Window, title: &str) -> i64 {
        if w.id == 0 {
            return ERROR_INVALID_ARGUMENT;
        }
        let mut m = [0u8; 40];
        let n = proto::title(w.id, title, &mut m);
        chan_send(self.ch, &m[..n], 0)
    }

    /// Err for a canvas in memory (`ERROR_INVALID_ARGUMENT`): it is not windowd's and its
    /// buffer is the program's.
    pub fn close_window(&mut self, w: Window) -> i64 {
        if w.id == 0 || w.bytes == 0 {
            return ERROR_INVALID_ARGUMENT;
        }
        let r = chan_send(self.ch, &proto::close(w.id), 0);
        let _ = munmap(w.addr, w.bytes);
        close(w.shm);
        r
    }

    /// The next event: Ok(None) – nothing within `timeout_ms` (FOREVER: no limit);
    /// Err(ERROR_CLOSED) – windowd is gone (it restarts with a clean desktop: connect again).
    pub fn next(&mut self, timeout_ms: u64) -> Result<Option<Event>, i64> {
        if let Some(e) = self.events.pop() {
            return Ok(Some(e));
        }
        let mut b = [0u8; MSG_MAX];
        let mut info = RecvInfo::default();
        loop {
            match wait_many(&[(self.ch, W_READABLE)], timeout_ms) {
                Ok(0) => return Ok(None),
                Ok(_) => {}
                Err(e) => return Err(e),
            }
            let r = chan_recv(self.ch, &mut b, CHAN_NONBLOCK, &mut info);
            if r == ERROR_WOULD_BLOCK {
                continue;
            }
            if r < 0 {
                return Err(r);
            }
            let n = (info.len as usize).min(b.len());
            if let Some(e) = Event::parse(&b[..n]) {
                return Ok(Some(e));
            }
        }
    }

    /// windowd's state as text (internal – tests and diagnostics).
    pub fn status(&mut self, out: &mut [u8]) -> Result<usize, i64> {
        let r = chan_send(self.ch, proto::STATUS_REQUEST, 0);
        if r < 0 {
            return Err(r);
        }
        self.raw_answer(out, |m| m.starts_with(b"windows "))
    }
}
