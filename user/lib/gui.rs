// gui – windows for programs: the client side of "gui 1.0" (user/lib/guiproto.rs,
// docs/gui/PROTOCOL.md) and simple drawing into a window's own buffer.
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

#![allow(dead_code)]

use crate::deso::*;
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

pub struct Window {
    pub id: u16,
    pub w: u32,
    pub h: u32,
    /// Where windowd put the content (screen coordinates).
    pub x: i16,
    pub y: i16,
    shm: u64,
    addr: u64,
    bytes: u64,
}

impl Window {
    /// A window that is only memory (no windowd): `px` must hold w × h pixels and outlive it.
    /// For drawing checks (guitest) – damage, title and close are not for it.
    pub fn in_memory(px: &mut [u32], w: u32, h: u32) -> Window {
        assert!(px.len() >= (w as usize) * (h as usize));
        Window { id: 0, w, h, x: 0, y: 0, shm: 0, addr: px.as_mut_ptr() as u64, bytes: 0 }
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        unsafe { core::slice::from_raw_parts_mut(self.addr as *mut u32, (self.w * self.h) as usize) }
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

    /// A line (Bresenham), first clipped to the window (Liang–Barsky).
    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: u32) {
        let (wmax, hmax) = (self.w as f64 - 1.0, self.h as f64 - 1.0);
        let (fx0, fy0) = (x0 as f64, y0 as f64);
        let (dx, dy) = (x1 as f64 - fx0, y1 as f64 - fy0);
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        for (p, q) in [(-dx, fx0), (dx, wmax - fx0), (-dy, fy0), (dy, hmax - fy0)] {
            if p == 0.0 {
                if q < 0.0 {
                    return; // parallel to this edge and outside it
                }
                continue;
            }
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
        // The clipped ends, rounded and kept inside (floating point may be off by a hair).
        let round = |v: f64, max: f64| -> i32 {
            let v = (v + 0.5).clamp(0.0, max + 0.49);
            v as i32
        };
        let (mut x, mut y) = (round(fx0 + t0 * dx, wmax), round(fy0 + t0 * dy, hmax));
        let (ex, ey) = (round(fx0 + t1 * dx, wmax), round(fy0 + t1 * dy, hmax));
        let (ddx, ddy) = ((ex - x).abs(), -(ey - y).abs());
        let (sx, sy) = (if x < ex { 1 } else { -1 }, if y < ey { 1 } else { -1 });
        let mut err = ddx + ddy;
        loop {
            self.pixel(x, y, c);
            if x == ex && y == ey {
                break;
            }
            let e2 = 2 * err;
            if e2 >= ddy {
                err += ddy;
                x += sx;
            }
            if e2 <= ddx {
                err += ddx;
                y += sy;
            }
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
            Ok(Some(Event::Created { id, x, y })) => Ok(Window { id, w, h, x, y, shm, addr, bytes }),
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
        let m = proto::damage(w.id, x.clamp(-32768, 32767) as i16, y.clamp(-32768, 32767) as i16, wd.clamp(0, 65535) as u16, ht.clamp(0, 65535) as u16);
        chan_send(self.ch, &m, 0)
    }

    pub fn set_title(&mut self, w: &Window, title: &str) -> i64 {
        let mut m = [0u8; 40];
        let n = proto::title(w.id, title, &mut m);
        chan_send(self.ch, &m[..n], 0)
    }

    pub fn close_window(&mut self, w: Window) -> i64 {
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
