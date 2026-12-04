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
    pub fn pixels(&mut self) -> &mut [u32] {
        unsafe { core::slice::from_raw_parts_mut(self.addr as *mut u32, (self.w * self.h) as usize) }
    }

    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32) {
        let (x0, y0) = (x.max(0), y.max(0));
        let (x1, y1) = ((x + w).min(self.w as i32), (y + h).min(self.h as i32));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = self.w as usize;
        let px = self.pixels();
        for yy in y0..y1 {
            px[yy as usize * stride + x0 as usize..yy as usize * stride + x1 as usize].fill(c);
        }
    }

    pub fn pixel(&mut self, x: i32, y: i32, c: u32) {
        if x >= 0 && y >= 0 && (x as u32) < self.w && (y as u32) < self.h {
            let i = y as usize * self.w as usize + x as usize;
            self.pixels()[i] = c;
        }
    }

    /// A line (Bresenham).
    pub fn line(&mut self, mut x0: i32, mut y0: i32, x1: i32, y1: i32, c: u32) {
        let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
        let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
        let mut err = dx + dy;
        loop {
            self.pixel(x0, y0, c);
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }

    /// The outline of a rectangle, one pixel wide.
    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        self.fill(x, y, w, 1, c);
        self.fill(x, y + h - 1, w, 1, c);
        self.fill(x, y, 1, h, c);
        self.fill(x + w - 1, y, 1, h, c);
    }

    /// A circle around (cx, cy) with radius r: its outline (midpoint algorithm), or filled.
    pub fn circle(&mut self, cx: i32, cy: i32, r: i32, c: u32, filled: bool) {
        if r < 0 {
            return;
        }
        let (mut x, mut y, mut err) = (r, 0, 1 - r);
        while x >= y {
            if filled {
                self.fill(cx - x, cy + y, 2 * x + 1, 1, c);
                self.fill(cx - x, cy - y, 2 * x + 1, 1, c);
                self.fill(cx - y, cy + x, 2 * y + 1, 1, c);
                self.fill(cx - y, cy - x, 2 * y + 1, 1, c);
            } else {
                for (px, py) in [(x, y), (y, x), (-y, x), (-x, y), (-x, -y), (-y, -x), (y, -x), (x, -y)] {
                    self.pixel(cx + px, cy + py, c);
                }
            }
            y += 1;
            if err < 0 {
                err += 2 * y + 1;
            } else {
                x -= 1;
                err += 2 * (y - x) + 1;
            }
        }
    }

    /// Text with every font pixel a k × k square (k = 2: 16 × 32 a character); the width drawn.
    pub fn text_scaled(&mut self, x: i32, y: i32, s: &str, c: u32, k: i32) -> i32 {
        let k = k.max(1);
        let mut cx = x;
        for ch in s.chars() {
            let g = font::glyph(ch);
            for (dy, bits) in g.iter().enumerate() {
                for dx in 0..font::WIDTH as i32 {
                    if bits & (0x80 >> dx) != 0 {
                        self.fill(cx + dx * k, y + dy as i32 * k, k, k, c);
                    }
                }
            }
            cx += font::WIDTH as i32 * k;
        }
        cx - x
    }

    /// Text in the DeSo Console font (8 × 16); returns the width drawn.
    pub fn text(&mut self, x: i32, y: i32, s: &str, c: u32) -> i32 {
        let mut cx = x;
        for ch in s.chars() {
            let g = font::glyph(ch);
            for (dy, bits) in g.iter().enumerate() {
                for dx in 0..font::WIDTH as i32 {
                    if bits & (0x80 >> dx) != 0 {
                        self.pixel(cx + dx, y + dy as i32, c);
                    }
                }
            }
            cx += font::WIDTH as i32;
        }
        cx - x
    }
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
