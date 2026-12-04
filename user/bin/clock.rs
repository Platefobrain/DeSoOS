// clock – a clock in a window: the first program for the GUI (docs/gui/).  `clock` (or `clock &`
// to keep the shell), then Ctrl+Alt+F2 shows it.
//
// A round face with hour marks and three hands, below it the time and the date (UTC – the system
// keeps no time zone) and how long the system has been up.  Without a plausible wall clock
// (`time` says why) the face and the time show the uptime and the date line says "time not set".
// Drawn again every second: the whole window into its own buffer, then one damage; the next
// drawing waits for FRAME (windowd has read the buffer), so no half-drawn clock is ever shown.
//
// The cross, Escape or q closes it (exit 0).  The window service ending closes it too (exit 2:
// a new windowd starts clean – run clock again).  At the start it prints
// "clock: window <id> <x> <y> <w> <h>" (where windowd put the content; GUI TEST reads it).
#![no_std]
#![no_main]

#[macro_use]
#[allow(unused_imports)]
extern crate libdeso;
#[allow(unused_imports)]
use libdeso as deso;

use deso::*;

#[path = "../lib/guiproto.rs"]
mod proto;
#[path = "../../kernel/drivers/font.rs"]
mod font;
#[path = "../lib/gui.rs"]
mod gui;

use gui::{Gui, Window};
use proto::Event;

entry!(main);

const W: i32 = 240;
const H: i32 = 320;
/// The face: centre and radius.
const CX: i32 = 120;
const CY: i32 = 120;
const R: i32 = 100;

const C_BACK: u32 = 0x00_28_38_48;
const C_FACE: u32 = 0x00_F0_F0_E8;
const C_RIM: u32 = 0x00_30_30_30;
const C_HAND: u32 = 0x00_20_20_20;
const C_SECOND: u32 = 0x00_C0_30_30;
const C_TEXT: u32 = 0x00_FF_FF_FF;
const C_DIM: u32 = 0x00_A0_B0_C0;

/// sin(6° · i) · 1024 for the 60 positions of a hand (cos(i) = sin(i + 15)).
const SIN: [i32; 60] = [
    0, 107, 213, 316, 416, 512, 602, 685, 761, 828, 887, 935, 974, 1002, 1018, 1024, 1018, 1002, 974, 935, 887, 828, 761, 685, 602, 512, 416, 316, 213, 107, 0, -107, -213,
    -316, -416, -512, -602, -685, -761, -828, -887, -935, -974, -1002, -1018, -1024, -1018, -1002, -974, -935, -887, -828, -761, -685, -602, -512, -416, -316, -213, -107,
];

/// The point `len` px from the centre towards position `i` (0 = 12 o'clock, clockwise).
fn towards(i: usize, len: i32) -> (i32, i32) {
    let i = i % 60;
    (CX + SIN[i] * len / 1024, CY - SIN[(i + 15) % 60] * len / 1024)
}

/// A hand `width` px wide (lines side by side).
fn hand(w: &mut Window, i: usize, len: i32, width: i32, c: u32) {
    let (x, y) = towards(i, len);
    for d in -(width / 2)..=(width / 2) {
        // Mostly vertical hands get side-by-side lines in x, mostly horizontal ones in y.
        if (x - CX).abs() < (y - CY).abs() {
            w.line(CX + d, CY, x + d, y, c);
        } else {
            w.line(CX, CY + d, x, y + d, c);
        }
    }
}

/// "HH:MM:SS" of seconds within a day.
fn hms(secs: u64, out: &mut [u8; 8]) -> &str {
    let (h, m, s) = ((secs / 3600) % 24, (secs / 60) % 60, secs % 60);
    for (k, v) in [h, m, s].iter().enumerate() {
        out[k * 3] = b'0' + (v / 10) as u8;
        out[k * 3 + 1] = b'0' + (v % 10) as u8;
        if k < 2 {
            out[k * 3 + 2] = b':';
        }
    }
    core::str::from_utf8(out).unwrap_or("")
}

/// "up 3 d 04:05:06" – how long the system has been running.
fn uptime_line(ms: u64, out: &mut [u8; 32]) -> &str {
    let secs = ms / 1000;
    let mut n = 0;
    let mut put = |b: &[u8], out: &mut [u8; 32]| {
        let k = b.len().min(32 - n);
        out[n..n + k].copy_from_slice(&b[..k]);
        n += k;
    };
    put(b"up ", out);
    let days = secs / 86400;
    if days > 0 {
        let mut d = [0u8; 20];
        let mut i = d.len();
        let mut v = days;
        while v > 0 {
            i -= 1;
            d[i] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        put(&d[i..], out);
        put(b" d ", out);
    }
    let mut t = [0u8; 8];
    let s = hms(secs % 86400, &mut t);
    put(s.as_bytes(), out);
    core::str::from_utf8(&out[..n]).unwrap_or("")
}

fn draw(w: &mut Window) {
    let now = time_unix().ok().filter(|c| c.plausible());
    let up = uptime_ms();
    // What the hands show: the wall clock (UTC), or the uptime when there is none.
    let secs = match now {
        Some(c) => c.secs,
        None => up / 1000,
    };
    w.fill(0, 0, W, H, C_BACK);
    w.circle(CX, CY, R + 2, C_RIM, true);
    w.circle(CX, CY, R, C_FACE, true);
    for i in (0..60).step_by(5) {
        let (x0, y0) = towards(i, R - if i % 15 == 0 { 16 } else { 10 });
        let (x1, y1) = towards(i, R - 2);
        w.line(x0, y0, x1, y1, C_RIM);
    }
    let day = secs % 86400;
    let (h, m, s) = ((day / 3600) as usize, ((day / 60) % 60) as usize, (day % 60) as usize);
    hand(w, (h % 12) * 5 + m / 12, R * 5 / 10, 5, C_HAND);
    hand(w, m, R * 8 / 10, 3, C_HAND);
    hand(w, s, R * 9 / 10, 1, C_SECOND);
    w.circle(CX, CY, 4, C_SECOND, true);

    let mut t = [0u8; 8];
    let text = hms(day, &mut t);
    let tw = text.len() as i32 * 16;
    w.text_scaled((W - tw) / 2, 232, text, C_TEXT, 2);
    let mut d = [0u8; 19];
    let mut line = [0u8; 32];
    let date: &str = match now {
        Some(c) => {
            let full = format_utc(c.secs, &mut d);
            let n = full.len().min(10);
            line[..n].copy_from_slice(&full.as_bytes()[..n]);
            line[n..n + 4].copy_from_slice(b" UTC");
            core::str::from_utf8(&line[..n + 4]).unwrap_or("")
        }
        None => "time not set",
    };
    w.text((W - date.len() as i32 * 8) / 2, 270, date, C_DIM);
    let mut u = [0u8; 32];
    let up = uptime_line(up, &mut u);
    w.text((W - up.len() as i32 * 8) / 2, 292, up, C_DIM);
}

fn main(_args: Args) -> i32 {
    let mut g = match Gui::connect() {
        Ok(g) => g,
        Err(e) => {
            println!("clock: no window service ({}) - is windowd running? (`services`)", strerror(e));
            return 1;
        }
    };
    let mut w = match g.create(W as u32, H as u32, "Clock") {
        Ok(w) => w,
        Err(e) => {
            println!("clock: no window ({})", strerror(e));
            return 1;
        }
    };
    println!("clock: window {} {} {} {} {} - Ctrl+Alt+F2 shows it", w.id, w.x, w.y, W, H);
    // The next drawing is due at `due` (uptime ms); after a damage windowd reads the buffer, so
    // the next drawing waits for FRAME as well – the screen never shows half a clock.
    let mut due = 0u64;
    let mut waiting_frame = false;
    loop {
        let now = uptime_ms();
        if !waiting_frame && now >= due {
            draw(&mut w);
            g.damage(&w, 0, 0, W, H);
            waiting_frame = true;
            due = (now / 1000 + 1) * 1000;
            continue;
        }
        let timeout = if waiting_frame { 1000 } else { due - now };
        match g.next(timeout) {
            Ok(None) => {}
            Ok(Some(Event::Frame { .. })) => waiting_frame = false,
            Ok(Some(Event::CloseRequest { .. })) => {
                g.close_window(w);
                return 0;
            }
            Ok(Some(Event::Key { usage, ch, pressed: true, .. })) if usage == 41 || ch == b'q' as u32 => {
                g.close_window(w);
                return 0;
            }
            Ok(Some(_)) => {}
            Err(e) => {
                println!("clock: the window service ended ({}) - run clock again", strerror(e));
                return 2;
            }
        }
    }
}
