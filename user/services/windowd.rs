// windowd – the window service: the desktop of the GUI, in Ring 3.  Started by init (manifest
// gui.svc, `grant screen`); programs connect with `svc connect gui` and speak "gui 1.0"
// (desogui::proto – sdk/desogui/src/proto.rs, docs/gui/PROTOCOL.md).
//
// Handles: 1 console, 4 connection channel (a message from init = one client's channel end),
// 9 SCREEN (its own copy – the kernel copies what windowd presents to the framebuffer, and
// gives it the keys and the mouse while the GUI is shown; docs/gui/README.md).
//
// * windowd draws the whole desktop into its own buffer (ordinary SHM, BGRX8888, the screen's
//   size): the background, the windows bottom to top (a frame, a title bar with the title, a
//   close cross, the content copied from the program's buffer – mapped read-only), the cursor
//   on top.  Only what changed is drawn again and presented: up to 16 rectangles a frame,
//   overlapping ones joined, the 17th joined to the nearest; when they cover more than half
//   the screen – the whole screen once.
// * Input: keys go to the focused window only; a button press focuses and raises the window
//   under the cursor (the title bar drags it, the cross asks the program to close); movement
//   goes only to the window under the cursor.  While a button pressed in a window is held, every
//   button and movement goes to that window (other presses too, wherever the cursor is) until
//   all buttons are up.  The cursor is drawn by windowd and kept on the screen.
// * Programs: 8 windows each, 64 in all, 64 MiB of buffers each; a bad message is answered with
//   ERROR, the 16th closes the connection.  A program that ends (its channel closes) loses its
//   windows; windowd never waits for a program (a full channel drops the event; a dropped key
//   or button is followed by RELEASED to the program's windows as soon as there is room).
// * windowd ends – init starts a new one: a clean desktop (nothing of the old one is kept;
//   the kernel shows the console while there is none).
//
// The heartbeat from init is answered by libdeso's listen_recv; "stop" from init ends it (code 0,
// the console comes back).
// Exit codes: 78 – no screen (no SCREEN handle, no framebuffer – not restarted); 1 – the screen
// is owned by another handle; 2 – no memory for the desktop.
#![no_std]
#![no_main]

#[macro_use]
#[allow(unused_imports)]
extern crate libdeso;
#[allow(unused_imports)]
use libdeso as deso;

use deso::*;

use desogui::{font, proto, theme};

entry!(main);

const LISTEN: u64 = 4;
const SCR: u64 = GUI_SCREEN;
const MAX_CLIENTS: usize = WAIT_MAX - 2;
const MAX_RECTS: usize = 16;

// The look.
const TITLE_H: i32 = 20;
const BORDER: i32 = 1;
// The colours: desogui::theme (those of decodesoft.pl – a forum heading: a dark bar with a 5 px
// mark on its left).  The mark is blue on the focused window, grey on the others; the cross is
// the bar's colour, and under the cursor it turns DANGER (red) with a white X.
const C_BACKGROUND: u32 = theme::BACKGROUND;
const C_FRAME: u32 = theme::FRAME;
const C_TITLE: u32 = theme::TITLE_BAR;
const C_MARK_FOCUSED: u32 = theme::ACCENT;
const C_MARK: u32 = theme::BORDER;
const C_TITLE_TEXT_FOCUSED: u32 = theme::TEXT_DIM;
const C_TITLE_TEXT: u32 = theme::TEXT_MUTED;
const C_CLOSE_HOT: u32 = theme::DANGER;
const C_CLOSE_HOT_X: u32 = theme::TEXT;
const MARK_W: i32 = 5;
const CLOSE_SIZE: i32 = 16;

/// The cursor: 12 × 19, 'X' black, 'o' white.
const CURSOR: [&[u8; 12]; 19] = [
    b"X...........",
    b"XX..........",
    b"XoX.........",
    b"XooX........",
    b"XoooX.......",
    b"XooooX......",
    b"XoooooX.....",
    b"XooooooX....",
    b"XoooooooX...",
    b"XooooooooX..",
    b"XoooooooooX.",
    b"XooooooXXXXX",
    b"XoooXooX....",
    b"XooX.XooX...",
    b"XoX..XooX...",
    b"XX....XooX..",
    b"X.....XooX..",
    b".......XoX..",
    b"........X...",
];
const CURSOR_W: i32 = 12;
const CURSOR_H: i32 = 19;

#[derive(Clone, Copy, Default)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Rect {
    fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }
    fn empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    fn right(&self) -> i32 {
        self.x + self.w
    }
    fn bottom(&self) -> i32 {
        self.y + self.h
    }
    fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
    fn intersect(&self, o: &Rect) -> Rect {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }
    fn union(&self, o: &Rect) -> Rect {
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = self.right().max(o.right());
        let y1 = self.bottom().max(o.bottom());
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }
    fn touches(&self, o: &Rect) -> bool {
        self.x <= o.right() && o.x <= self.right() && self.y <= o.bottom() && o.y <= self.bottom()
    }
    fn area(&self) -> i64 {
        if self.empty() { 0 } else { self.w as i64 * self.h as i64 }
    }
}

#[derive(Clone, Copy)]
struct Win {
    used: bool,
    id: u16,
    client: usize,
    /// The content's place on the screen.
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    title: [u8; proto::MAX_TITLE],
    tlen: usize,
    /// The program's buffer, mapped read-only.
    pixels: u64,
    bytes: u64,
    /// A DAMAGE waits for its FRAME.
    frame: bool,
}

impl Win {
    const EMPTY: Win = Win { used: false, id: 0, client: 0, x: 0, y: 0, w: 0, h: 0, title: [0; proto::MAX_TITLE], tlen: 0, pixels: 0, bytes: 0, frame: false };
    fn content(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }
    fn outer(&self) -> Rect {
        Rect::new(self.x - BORDER, self.y - TITLE_H - BORDER, self.w + 2 * BORDER, self.h + TITLE_H + 2 * BORDER)
    }
    fn title_bar(&self) -> Rect {
        Rect::new(self.x, self.y - TITLE_H, self.w, TITLE_H)
    }
    fn close_box(&self) -> Rect {
        Rect::new(self.x + self.w - CLOSE_SIZE - 2, self.y - TITLE_H + 2, CLOSE_SIZE, CLOSE_SIZE)
    }
}

#[derive(Clone, Copy)]
struct Client {
    ch: u64,
    bad: u32,
    windows: usize,
    bytes: u64,
    /// A key or a button could not be sent: RELEASED owed to its windows.
    lost: bool,
}

struct Desk {
    w: i32,
    h: i32,
    /// The desktop buffer (SHM) and its mapping.
    buf: u64,
    px: u64,
    wins: [Win; proto::WINDOWS_TOTAL],
    /// Window slots bottom to top.
    order: [usize; proto::WINDOWS_TOTAL],
    n: usize,
    clients: [Client; MAX_CLIENTS],
    nclients: usize,
    next_id: u16,
    placed: u32,
    focus: Option<usize>,
    cursor: (i32, i32),
    buttons: u8,
    /// The window a press went to: every button and movement goes there until all buttons are up.
    captured: Option<usize>,
    /// Dragging a window by its title bar: the slot and where the cursor was.
    drag: Option<usize>,
    /// The window whose close cross is under the cursor (drawn red).
    hot: Option<usize>,
    shown: bool,
    rects: [Rect; MAX_RECTS],
    nrects: usize,
    full: bool,
    // Counters (status).
    frames: u64,
    last_rects: usize,
    last_full: bool,
    dropped: u64,
    released_sent: u64,
    bad_total: u64,
}

fn send(ch: u64, msg: &[u8], d: &mut Desk) -> bool {
    if chan_send(ch, msg, CHAN_NONBLOCK) < 0 {
        d.dropped += 1;
        return false;
    }
    true
}

impl Desk {
    fn screen(&self) -> Rect {
        Rect::new(0, 0, self.w, self.h)
    }

    fn pixels(&self) -> &mut [u32] {
        unsafe { core::slice::from_raw_parts_mut(self.px as *mut u32, (self.w * self.h) as usize) }
    }

    // ------------------------------------------------------------ damage

    fn damage(&mut self, r: Rect) {
        let r = r.intersect(&self.screen());
        if r.empty() || self.full {
            return;
        }
        let mut r = r;
        // Join every rectangle it touches (until none is left).
        let mut i = 0;
        while i < self.nrects {
            if self.rects[i].touches(&r) {
                r = r.union(&self.rects[i]);
                self.nrects -= 1;
                self.rects[i] = self.rects[self.nrects];
                i = 0;
                continue;
            }
            i += 1;
        }
        if self.nrects == MAX_RECTS {
            // The 17th: joined with the one it grows the least.
            let mut best = 0;
            let mut grow = i64::MAX;
            for (k, o) in self.rects.iter().enumerate() {
                let g = o.union(&r).area() - o.area();
                if g < grow {
                    grow = g;
                    best = k;
                }
            }
            r = r.union(&self.rects[best]);
            self.nrects -= 1;
            self.rects[best] = self.rects[self.nrects];
            return self.damage(r);
        }
        self.rects[self.nrects] = r;
        self.nrects += 1;
        let sum: i64 = self.rects[..self.nrects].iter().map(|r| r.area()).sum();
        if sum * 2 > self.screen().area() {
            self.full = true;
            self.nrects = 0;
        }
    }

    fn damage_all(&mut self) {
        self.full = true;
        self.nrects = 0;
    }

    /// Draws and presents what changed; FRAME to the windows that asked.
    /// The window whose cross is under the cursor (the top window there); when it changes, both
    /// crosses are drawn again.
    fn update_hot(&mut self) {
        // The mutant `nohover` (tests/gui-mutants.sh): the cross never lights up.
        if cfg!(gui_mutant = "nohover") {
            return;
        }
        let (cx, cy) = self.cursor;
        let now = match self.drag {
            Some(_) => None,
            None => self.top_at(cx, cy).filter(|&k| self.wins[k].close_box().contains(cx, cy)),
        };
        if now != self.hot {
            for k in [self.hot, now].into_iter().flatten() {
                if self.wins[k].used {
                    let cb = self.wins[k].close_box();
                    self.damage(cb);
                }
            }
            self.hot = now;
        }
    }

    fn flush(&mut self) {
        self.update_hot();
        self.send_lost();
        if !self.full && self.nrects == 0 {
            self.send_frames();
            return;
        }
        let mut list = [Rect::default(); MAX_RECTS];
        let n = if self.full {
            list[0] = self.screen();
            1
        } else {
            list[..self.nrects].copy_from_slice(&self.rects[..self.nrects]);
            self.nrects
        };
        self.last_rects = n;
        self.last_full = self.full;
        self.full = false;
        self.nrects = 0;
        for r in &list[..n] {
            self.compose(r);
            if self.shown {
                let _ = screen_present(SCR, self.buf, r.x as u32, r.y as u32, r.w as u32, r.h as u32);
            }
        }
        self.frames += 1;
        self.send_frames();
    }

    /// RELEASED to every window of a program that lost a key or a button (until it fits).
    fn send_lost(&mut self) {
        for ci in 0..self.nclients {
            if !self.clients[ci].lost {
                continue;
            }
            let ch = self.clients[ci].ch;
            let mut ok = true;
            for k in 0..proto::WINDOWS_TOTAL {
                if self.wins[k].used && self.wins[k].client == ci {
                    let mut m = [proto::RELEASED, 0, 0, 0];
                    proto::put_u16(&mut m, 2, self.wins[k].id);
                    if chan_send(ch, &m, CHAN_NONBLOCK) < 0 {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                self.clients[ci].lost = false;
                self.released_sent += 1;
            }
        }
    }

    fn send_frames(&mut self) {
        for k in 0..proto::WINDOWS_TOTAL {
            if self.wins[k].used && self.wins[k].frame {
                self.wins[k].frame = false;
                let mut m = [proto::FRAME, 0, 0, 0];
                proto::put_u16(&mut m, 2, self.wins[k].id);
                let ch = self.clients[self.wins[k].client].ch;
                send(ch, &m, self);
            }
        }
    }

    // ------------------------------------------------------------ drawing

    fn fill(&self, area: &Rect, r: Rect, c: u32) {
        let r = r.intersect(area);
        if r.empty() {
            return;
        }
        let px = self.pixels();
        for y in r.y..r.bottom() {
            let row = (y * self.w) as usize;
            px[row + r.x as usize..row + r.right() as usize].fill(c);
        }
    }

    fn text(&self, area: &Rect, x: i32, y: i32, s: &[u8], max_w: i32, c: u32) {
        let px = self.pixels();
        let s = core::str::from_utf8(s).unwrap_or("?");
        for (i, ch) in s.chars().enumerate() {
            let gx = x + i as i32 * font::WIDTH as i32;
            if gx + font::WIDTH as i32 > x + max_w {
                break;
            }
            let g = font::glyph(ch);
            for (dy, bits) in g.iter().enumerate() {
                let py = y + dy as i32;
                for dx in 0..font::WIDTH as i32 {
                    if bits & (0x80 >> dx) != 0 && area.contains(gx + dx, py) {
                        px[(py * self.w + gx + dx) as usize] = c;
                    }
                }
            }
        }
    }

    fn draw_window(&self, area: &Rect, k: usize) {
        let win = &self.wins[k];
        if win.outer().intersect(area).empty() {
            return;
        }
        let focused = self.focus == Some(k);
        let (mark, ink) = if focused { (C_MARK_FOCUSED, C_TITLE_TEXT_FOCUSED) } else { (C_MARK, C_TITLE_TEXT) };
        self.fill(area, win.outer(), C_FRAME);
        let bar = win.title_bar();
        self.fill(area, bar, C_TITLE);
        self.fill(area, Rect::new(bar.x, bar.y, MARK_W, TITLE_H - 1), mark);
        // A line in the frame's colour under the bar (between it and the content).
        self.fill(area, Rect::new(bar.x, bar.bottom() - 1, bar.w, 1), C_FRAME);
        self.text(area, win.x + 10, win.y - TITLE_H + 2, &win.title[..win.tlen], win.w - CLOSE_SIZE - 16, ink);
        let cb = win.close_box();
        let hot = self.hot == Some(k);
        self.fill(area, cb, if hot { C_CLOSE_HOT } else { C_TITLE });
        let x_ink = if hot { C_CLOSE_HOT_X } else { ink };
        for i in 3..CLOSE_SIZE - 3 {
            self.fill(area, Rect::new(cb.x + i, cb.y + i, 1, 1), x_ink);
            self.fill(area, Rect::new(cb.x + CLOSE_SIZE - 1 - i, cb.y + i, 1, 1), x_ink);
        }
        // The content, from the program's buffer (read-only; the unused byte is the kernel's to
        // drop when it copies).
        let r = win.content().intersect(area);
        if r.empty() {
            return;
        }
        let src = unsafe { core::slice::from_raw_parts(win.pixels as *const u32, (win.w * win.h) as usize) };
        let px = self.pixels();
        for y in r.y..r.bottom() {
            let sy = (y - win.y) as usize;
            let s0 = sy * win.w as usize + (r.x - win.x) as usize;
            let d0 = (y * self.w + r.x) as usize;
            px[d0..d0 + r.w as usize].copy_from_slice(&src[s0..s0 + r.w as usize]);
        }
    }

    fn draw_cursor(&self, area: &Rect) {
        let (cx, cy) = self.cursor;
        let px = self.pixels();
        for (dy, row) in CURSOR.iter().enumerate() {
            for (dx, &b) in row.iter().enumerate() {
                let (x, y) = (cx + dx as i32, cy + dy as i32);
                if b == b'.' || !area.contains(x, y) || !self.screen().contains(x, y) {
                    continue;
                }
                px[(y * self.w + x) as usize] = if b == b'X' { 0 } else { 0x00FF_FFFF };
            }
        }
    }

    fn compose(&self, area: &Rect) {
        self.fill(area, *area, C_BACKGROUND);
        for &k in &self.order[..self.n] {
            self.draw_window(area, k);
        }
        self.draw_cursor(area);
    }

    fn cursor_rect(&self) -> Rect {
        Rect::new(self.cursor.0, self.cursor.1, CURSOR_W, CURSOR_H)
    }

    // ------------------------------------------------------------ windows

    fn top_at(&self, x: i32, y: i32) -> Option<usize> {
        self.order[..self.n].iter().rev().copied().find(|&k| self.wins[k].outer().contains(x, y))
    }

    fn raise(&mut self, k: usize) {
        if let Some(i) = self.order[..self.n].iter().position(|&o| o == k) {
            if i + 1 != self.n {
                self.order.copy_within(i + 1..self.n, i);
                self.order[self.n - 1] = k;
                let r = self.wins[k].outer();
                self.damage(r);
            }
        }
    }

    fn set_focus(&mut self, k: Option<usize>) {
        if self.focus == k {
            return;
        }
        if let Some(old) = self.focus {
            if self.wins[old].used {
                let mut m = [proto::FOCUS, 0, 0, 0];
                proto::put_u16(&mut m, 2, self.wins[old].id);
                let ch = self.clients[self.wins[old].client].ch;
                send(ch, &m, self);
                let r = self.wins[old].title_bar();
                self.damage(r);
            }
        }
        self.focus = k;
        if let Some(new) = k {
            let mut m = [proto::FOCUS, 1, 0, 0];
            proto::put_u16(&mut m, 2, self.wins[new].id);
            let ch = self.clients[self.wins[new].client].ch;
            send(ch, &m, self);
            let r = self.wins[new].title_bar();
            self.damage(r);
        }
    }

    fn remove_window(&mut self, k: usize) {
        let win = self.wins[k];
        let _ = munmap(win.pixels, win.bytes);
        let c = &mut self.clients[win.client];
        c.windows -= 1;
        c.bytes -= win.bytes;
        self.wins[k] = Win::EMPTY;
        if let Some(i) = self.order[..self.n].iter().position(|&o| o == k) {
            self.order.copy_within(i + 1..self.n, i);
            self.n -= 1;
        }
        if self.captured == Some(k) {
            self.captured = None;
        }
        if self.drag == Some(k) {
            self.drag = None;
        }
        if self.hot == Some(k) {
            self.hot = None;
        }
        self.damage(win.outer());
        if self.focus == Some(k) {
            self.focus = None;
            let top = if self.n > 0 { Some(self.order[self.n - 1]) } else { None };
            self.set_focus(top);
        }
    }

    fn find(&self, client: usize, id: u16) -> Option<usize> {
        (0..proto::WINDOWS_TOTAL).find(|&k| self.wins[k].used && self.wins[k].client == client && self.wins[k].id == id)
    }

    fn drop_client(&mut self, ci: usize) {
        for k in 0..proto::WINDOWS_TOTAL {
            if self.wins[k].used && self.wins[k].client == ci {
                self.remove_window(k);
            }
        }
        close(self.clients[ci].ch);
        // The last client takes the freed place: its windows follow it.
        let last = self.nclients - 1;
        if ci != last {
            self.clients[ci] = self.clients[last];
            for w in self.wins.iter_mut() {
                if w.used && w.client == last {
                    w.client = ci;
                }
            }
        }
        self.nclients -= 1;
    }

    // ------------------------------------------------------------ requests

    fn error(&mut self, ci: usize, op: u8, code: i16) {
        let mut m = [proto::ERROR, op, 0, 0, 0, 0];
        proto::put_i16(&mut m, 4, code);
        let ch = self.clients[ci].ch;
        send(ch, &m, self);
    }

    /// A bad message: ERROR, and the connection closed at the 16th.  Returns false when closed.
    fn bad(&mut self, ci: usize, op: u8, code: i16) -> bool {
        self.bad_total += 1;
        self.clients[ci].bad += 1;
        self.error(ci, op, code);
        if self.clients[ci].bad >= proto::BAD_LIMIT {
            self.drop_client(ci);
            return false;
        }
        true
    }

    fn create(&mut self, ci: usize, m: &[u8], handle: Option<u64>) -> bool {
        let fail = |d: &mut Desk, code: i16| {
            if let Some(h) = handle {
                close(h);
            }
            d.bad(ci, proto::CREATE, code)
        };
        if m.len() < 7 || m.len() != 7 + m[6] as usize || m[6] as usize > proto::MAX_TITLE {
            return fail(self, proto::E_INVALID_ARGUMENT);
        }
        let (w, h) = (proto::get_u16(m, 2) as u32, proto::get_u16(m, 4) as u32);
        if w < proto::MIN_SIDE || h < proto::MIN_SIDE || w > self.w as u32 || h > self.h as u32 {
            return fail(self, proto::E_INVALID_ARGUMENT);
        }
        let Some(hb) = handle else { return fail(self, proto::E_INVALID_HANDLE) };
        if handle_info(hb).map(|(k, _)| k) != Ok(KIND_SHM) {
            return fail(self, proto::E_INVALID_HANDLE);
        }
        // w, h ≤ the screen: no overflow.
        let bytes = proto::buffer_bytes(w, h).unwrap_or(u64::MAX);
        if shm_size(hb) as u64 != bytes {
            return fail(self, proto::E_INVALID_ARGUMENT);
        }
        let c = self.clients[ci];
        if c.windows >= proto::WINDOWS_PER_CLIENT || self.n >= proto::WINDOWS_TOTAL {
            return fail(self, proto::E_TOO_MANY);
        }
        if c.bytes + bytes > proto::BYTES_PER_CLIENT {
            return fail(self, proto::E_NO_SPACE);
        }
        // Read-only: windowd never writes into a program's buffer.
        // The mutant `rwmap` (tests/gui-mutants.sh): asks to map it writable – the handle the
        // program sent has no MAP_WRITE, so the kernel refuses.
        let prot = if cfg!(gui_mutant = "rwmap") { PROT_READ | PROT_WRITE } else { PROT_READ };
        let Ok(addr) = shm_map(hb, prot) else { return fail(self, proto::E_INVALID_HANDLE) };
        close(hb);
        let Some(k) = (0..proto::WINDOWS_TOTAL).find(|&k| !self.wins[k].used) else {
            let _ = munmap(addr, bytes);
            return fail(self, proto::E_TOO_MANY);
        };
        let mut id = self.next_id;
        while id == 0 || self.wins.iter().any(|w| w.used && w.id == id) {
            id = id.wrapping_add(1);
        }
        self.next_id = id.wrapping_add(1);
        // A cascade from the top left, kept on the screen.
        let step = (self.placed % 8) as i32 * 32;
        self.placed += 1;
        let x = (40 + step).min((self.w - w as i32 - BORDER).max(BORDER));
        let y = (40 + TITLE_H + step).min((self.h - h as i32 - BORDER).max(TITLE_H + BORDER));
        let mut title = [0u8; proto::MAX_TITLE];
        let tlen = m[6] as usize;
        title[..tlen].copy_from_slice(&m[7..7 + tlen]);
        self.wins[k] = Win { used: true, id, client: ci, x, y, w: w as i32, h: h as i32, title, tlen, pixels: addr, bytes, frame: false };
        self.order[self.n] = k;
        self.n += 1;
        self.clients[ci].windows += 1;
        self.clients[ci].bytes += bytes;
        let mut r = [proto::CREATED, 0, 0, 0, 0, 0, 0, 0];
        proto::put_u16(&mut r, 2, id);
        proto::put_i16(&mut r, 4, x as i16);
        proto::put_i16(&mut r, 6, y as i16);
        let ch = self.clients[ci].ch;
        send(ch, &r, self);
        let o = self.wins[k].outer();
        self.damage(o);
        self.set_focus(Some(k));
        true
    }

    fn request(&mut self, ci: usize, m: &[u8], handle: Option<u64>) -> bool {
        if m == proto::VERSION_REQUEST {
            let ch = self.clients[ci].ch;
            send(ch, proto::VERSION_ANSWER, self);
            return true;
        }
        if m == proto::STATUS_REQUEST {
            let mut t = [0u8; 256];
            let mut o = Out { b: &mut t, n: 0 };
            let focus = self.focus.map(|k| self.wins[k].id).unwrap_or(0);
            let _ = core::fmt::Write::write_fmt(
                &mut o,
                format_args!(
                    "windows {} clients {} cursor {} {} focus {} shown {} frames {} rects {} full {} bad {} dropped {} released {}",
                    self.n, self.nclients, self.cursor.0, self.cursor.1, focus, self.shown as u8, self.frames, self.last_rects, self.last_full as u8, self.bad_total, self.dropped, self.released_sent
                ),
            );
            let n = o.n;
            let ch = self.clients[ci].ch;
            send(ch, &t[..n], self);
            return true;
        }
        let op = m.first().copied().unwrap_or(0);
        // The second byte is reserved: 0 (anything else is refused, so it can carry flags later).
        if m.len() < 2 || m[1] != 0 {
            if let Some(h) = handle {
                close(h);
            }
            return self.bad(ci, op, proto::E_INVALID_ARGUMENT);
        }
        if op != proto::CREATE {
            if let Some(h) = handle {
                close(h);
                return self.bad(ci, op, proto::E_INVALID_HANDLE);
            }
        }
        match op {
            proto::CREATE => self.create(ci, m, handle),
            proto::DAMAGE => {
                if m.len() != 12 {
                    return self.bad(ci, op, proto::E_INVALID_ARGUMENT);
                }
                let Some(k) = self.find(ci, proto::get_u16(m, 2)) else { return self.bad(ci, op, proto::E_NOT_FOUND) };
                let win = self.wins[k];
                // In the window's coordinates, clipped to it (i32 – no overflow from i16 + u16).
                let r = Rect::new(proto::get_i16(m, 4) as i32, proto::get_i16(m, 6) as i32, proto::get_u16(m, 8) as i32, proto::get_u16(m, 10) as i32)
                    .intersect(&Rect::new(0, 0, win.w, win.h));
                self.wins[k].frame = true;
                if !r.empty() {
                    self.damage(Rect::new(r.x + win.x, r.y + win.y, r.w, r.h));
                }
                true
            }
            proto::TITLE => {
                if m.len() < 5 || m.len() != 5 + m[4] as usize || m[4] as usize > proto::MAX_TITLE {
                    return self.bad(ci, op, proto::E_INVALID_ARGUMENT);
                }
                let Some(k) = self.find(ci, proto::get_u16(m, 2)) else { return self.bad(ci, op, proto::E_NOT_FOUND) };
                let n = m[4] as usize;
                self.wins[k].title = [0; proto::MAX_TITLE];
                self.wins[k].title[..n].copy_from_slice(&m[5..5 + n]);
                self.wins[k].tlen = n;
                let r = self.wins[k].title_bar();
                self.damage(r);
                true
            }
            proto::CLOSE => {
                if m.len() != 4 {
                    return self.bad(ci, op, proto::E_INVALID_ARGUMENT);
                }
                let Some(k) = self.find(ci, proto::get_u16(m, 2)) else { return self.bad(ci, op, proto::E_NOT_FOUND) };
                self.remove_window(k);
                true
            }
            _ => self.bad(ci, op, proto::E_INVALID_ARGUMENT),
        }
    }

    // ------------------------------------------------------------ input

    fn to_window(&mut self, k: usize, m: &[u8]) {
        let ci = self.wins[k].client;
        let ch = self.clients[ci].ch;
        // The mutant `nolost` (tests/gui-mutants.sh): a dropped key or button is forgotten.
        if !send(ch, m, self) && (m[0] == proto::KEY || m[0] == proto::BUTTON) && !cfg!(gui_mutant = "nolost") {
            self.clients[ci].lost = true;
        }
    }

    fn released(&mut self) {
        if let Some(k) = self.focus {
            let mut m = [proto::RELEASED, 0, 0, 0];
            proto::put_u16(&mut m, 2, self.wins[k].id);
            self.to_window(k, &m);
        }
        self.captured = None;
        self.drag = None;
        self.buttons = 0;
    }

    fn input(&mut self, e: &GuiEvent) {
        match e.kind as u64 {
            GUI_SHOWN => {
                self.shown = true;
                self.damage_all();
            }
            GUI_HIDDEN => {
                self.shown = false;
                self.released();
            }
            GUI_SYNC => self.released(),
            GUI_KEY => {
                // Only the focused window.  The mutant `keysall` (tests/gui-mutants.sh): every window.
                let all = cfg!(gui_mutant = "keysall");
                for k in 0..proto::WINDOWS_TOTAL {
                    if !(if all { self.wins[k].used } else { Some(k) == self.focus }) {
                        continue;
                    }
                    let mut m = [0u8; 12];
                    m[0] = proto::KEY;
                    m[1] = (e.pressed() as u8) | if e.flags as u64 & GUI_REPEAT != 0 { 2 } else { 0 };
                    proto::put_u16(&mut m, 2, self.wins[k].id);
                    proto::put_u16(&mut m, 4, e.code);
                    proto::put_u16(&mut m, 6, e.mods);
                    proto::put_u32(&mut m, 8, e.ch);
                    self.to_window(k, &m);
                }
            }
            GUI_MOTION => self.motion(e.dx as i32, e.dy as i32),
            GUI_BUTTON => self.button(e.code as u8, e.pressed(), e.buttons),
            GUI_WHEEL => {
                let (cx, cy) = self.cursor;
                if let Some(k) = self.top_at(cx, cy).filter(|&k| self.wins[k].content().contains(cx, cy)) {
                    let mut m = [proto::WHEEL, 0, 0, 0, 0, 0];
                    proto::put_u16(&mut m, 2, self.wins[k].id);
                    proto::put_i16(&mut m, 4, e.wheel);
                    self.to_window(k, &m);
                }
            }
            _ => {}
        }
    }

    fn motion(&mut self, dx: i32, dy: i32) {
        // A single movement past 2048 px in an axis is cut (a bad report, or a very fast mouse).
        let (dx, dy) = (dx.clamp(-2048, 2048), dy.clamp(-2048, 2048));
        let old = self.cursor;
        // The mutant `noclamp` (tests/gui-mutants.sh): the cursor may leave the screen.
        let (nx, ny) = if cfg!(gui_mutant = "noclamp") { (old.0 + dx, old.1 + dy) } else { ((old.0 + dx).clamp(0, self.w - 1), (old.1 + dy).clamp(0, self.h - 1)) };
        if (nx, ny) == old {
            return;
        }
        let before = self.cursor_rect();
        self.cursor = (nx, ny);
        self.damage(before);
        let after = self.cursor_rect();
        self.damage(after);
        if let Some(k) = self.drag {
            let o = self.wins[k].outer();
            let (mx, my) = (nx - old.0, ny - old.1);
            // The title bar stays reachable.
            let w = &mut self.wins[k];
            w.x = (w.x + mx).clamp(-(w.w - 48), self.w - 48);
            w.y = (w.y + my).clamp(TITLE_H + BORDER, self.h - 8);
            let n = self.wins[k].outer();
            self.damage(o);
            self.damage(n);
            return;
        }
        let target = match self.captured {
            Some(k) => Some(k),
            None => self.top_at(nx, ny).filter(|&k| self.wins[k].content().contains(nx, ny)),
        };
        if let Some(k) = target {
            let win = self.wins[k];
            let mut m = [0u8; 9];
            m[0] = proto::MOTION;
            proto::put_u16(&mut m, 2, win.id);
            proto::put_i16(&mut m, 4, (nx - win.x) as i16);
            proto::put_i16(&mut m, 6, (ny - win.y) as i16);
            m[8] = self.buttons;
            self.to_window(k, &m);
        }
    }

    fn button(&mut self, b: u8, pressed: bool, held: u8) {
        self.buttons = held;
        let (cx, cy) = self.cursor;
        if self.drag.is_some() {
            // Dragging: only the left button's release counts (it ends the drag).
            if b == 0 && !pressed {
                self.drag = None;
            }
            return;
        }
        // The mutant `nograb` (tests/gui-mutants.sh): a second press goes where the cursor is.
        if let Some(k) = self.captured.filter(|_| !(pressed && cfg!(gui_mutant = "nograb"))) {
            // A button is held in window k: everything goes there until all are up.
            self.send_button(k, b, pressed);
            if held == 0 {
                self.captured = None;
            }
            return;
        }
        if !pressed {
            // A release without a press seen (it was on a title bar, the background, …).
            return;
        }
        let Some(k) = self.top_at(cx, cy) else { return };
        self.raise(k);
        self.set_focus(Some(k));
        let win = self.wins[k];
        if b == 0 && win.close_box().contains(cx, cy) {
            let mut m = [proto::CLOSE_REQUEST, 0, 0, 0];
            proto::put_u16(&mut m, 2, win.id);
            self.to_window(k, &m);
            return;
        }
        if b == 0 && win.title_bar().contains(cx, cy) {
            self.drag = Some(k);
            return;
        }
        if win.content().contains(cx, cy) {
            self.captured = Some(k);
            self.send_button(k, b, true);
        }
    }

    fn send_button(&mut self, k: usize, b: u8, pressed: bool) {
        let win = self.wins[k];
        let (cx, cy) = self.cursor;
        let mut m = [0u8; 10];
        m[0] = proto::BUTTON;
        m[1] = pressed as u8;
        proto::put_u16(&mut m, 2, win.id);
        proto::put_i16(&mut m, 4, (cx - win.x) as i16);
        proto::put_i16(&mut m, 6, (cy - win.y) as i16);
        m[8] = self.buttons;
        m[9] = b;
        self.to_window(k, &m);
    }
}

/// A fixed buffer for formatted text.
struct Out<'a> {
    b: &'a mut [u8],
    n: usize,
}

impl core::fmt::Write for Out<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let k = s.len().min(self.b.len() - self.n);
        self.b[self.n..self.n + k].copy_from_slice(&s.as_bytes()[..k]);
        self.n += k;
        Ok(())
    }
}

static mut DESK: Desk = Desk {
    w: 0,
    h: 0,
    buf: 0,
    px: 0,
    wins: [Win::EMPTY; proto::WINDOWS_TOTAL],
    order: [0; proto::WINDOWS_TOTAL],
    n: 0,
    clients: [Client { ch: 0, bad: 0, windows: 0, bytes: 0, lost: false }; MAX_CLIENTS],
    nclients: 0,
    next_id: 1,
    placed: 0,
    focus: None,
    cursor: (0, 0),
    buttons: 0,
    captured: None,
    drag: None,
    hot: None,
    shown: false,
    rects: [Rect { x: 0, y: 0, w: 0, h: 0 }; MAX_RECTS],
    nrects: 0,
    full: true,
    frames: 0,
    last_rects: 0,
    last_full: false,
    dropped: 0,
    released_sent: 0,
    bad_total: 0,
};

fn main(_args: Args) -> i32 {
    let info = match screen_info(SCR) {
        Ok(i) => i,
        Err(e) => {
            println!("windowd: no screen ({}) - not started", strerror(e));
            return 78;
        }
    };
    let d = unsafe { &mut *core::ptr::addr_of_mut!(DESK) };
    d.w = info.width as i32;
    d.h = info.height as i32;
    let buf = shm_create(info.buffer_bytes());
    if buf < 0 {
        println!("windowd: no memory for a {}x{} desktop", info.width, info.height);
        return 2;
    }
    d.buf = buf as u64;
    d.px = match shm_map(d.buf, PROT_READ | PROT_WRITE) {
        Ok(a) => a,
        Err(_) => return 2,
    };
    d.cursor = (d.w / 2, d.h / 2);
    // Waiting on the handle makes this copy the screen's owner.
    if let Err(e) = wait_many(&[(SCR, W_READABLE)], 0) {
        println!("windowd: the screen is not free ({})", strerror(e));
        return 1;
    }
    d.compose(&d.screen());
    println!("windowd: {}x{} desktop ready - Ctrl+Alt+F2 shows it, Ctrl+Alt+F1 the console", d.w, d.h);
    let mut listening = true;
    let mut msg = [0u8; MSG_MAX];
    let mut rinfo = RecvInfo::default();
    loop {
        let mut list = [(0u64, 0u64); WAIT_MAX];
        list[0] = (SCR, W_READABLE);
        let mut k = 1;
        if listening {
            list[k] = (LISTEN, W_READABLE);
            k += 1;
        }
        let first = k;
        for c in &d.clients[..d.nclients] {
            // A program owed RELEASED: woken as soon as its channel has room.
            list[k] = (c.ch, W_READABLE | if c.lost { W_WRITABLE } else { 0 });
            k += 1;
        }
        let ready = match wait_many(&list[..k], FOREVER) {
            Ok(r) => r,
            Err(e) => {
                println!("windowd: wait_many: {}", strerror(e));
                return 3;
            }
        };
        if ready & 1 != 0 {
            while let Ok(Some(e)) = screen_event(SCR) {
                d.input(&e);
            }
        }
        if listening && ready & 2 != 0 {
            // listen_recv answers init's heartbeat itself.
            match listen_recv(LISTEN, &mut msg) {
                Listen::Closed => listening = false,
                // Stopped by init: ending gives the screen back to the console.
                Listen::Stop => return 0,
                Listen::Client(_, h) => {
                    if d.nclients < MAX_CLIENTS {
                        d.clients[d.nclients] = Client { ch: h, bad: 0, windows: 0, bytes: 0, lost: false };
                        d.nclients += 1;
                    } else {
                        close(h);
                    }
                }
                Listen::Nothing => {}
            }
        }
        // Clients, from the last (a dropped one is replaced by the last).
        let n = d.nclients;
        for j in (0..n).rev() {
            if ready & (1 << (first + j)) == 0 || j >= d.nclients {
                continue;
            }
            // Everything that waits, at most 64 messages a round (the others are not starved).
            for _ in 0..64 {
                let ch = d.clients[j].ch;
                let mut hs = [0u64; MSG_HANDLES];
                let r = chan_recv_h(ch, &mut msg, &mut hs, CHAN_NONBLOCK, &mut rinfo);
                if r == ERROR_WOULD_BLOCK {
                    break;
                }
                if r == ERROR_CLOSED || r < 0 && r != ERROR_ACCESS_DENIED {
                    d.drop_client(j);
                    break;
                }
                if r == ERROR_ACCESS_DENIED {
                    // A handle the kernel would not deliver (a file to a sandboxed service).
                    if !d.bad(j, 0, proto::E_INVALID_HANDLE) {
                        break;
                    }
                    continue;
                }
                let nh = rinfo.handles as usize;
                for &h in &hs[1.min(nh)..nh] {
                    close(h);
                }
                let handle = if nh >= 1 { Some(hs[0]) } else { None };
                let len = (rinfo.len as usize).min(MSG_MAX);
                if nh > 1 {
                    if let Some(h) = handle {
                        close(h);
                    }
                    if !d.bad(j, msg[0], proto::E_INVALID_HANDLE) {
                        break;
                    }
                    continue;
                }
                if !d.request(j, &msg[..len], handle) {
                    break;
                }
            }
        }
        d.flush();
    }
}
