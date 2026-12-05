// guitest – GUI TEST from a program: windowd through "gui 1.0" (desogui, the SDK's window library).  Run by the
// kernel's GUI TEST as `init testgui /bin/guitest main` (init starts windowd too); the kernel
// shows the GUI, moves the mouse, presses keys and reads the screen, guitest drives the windows
// and logs every event it gets.  The two talk through files in /tmp: the kernel creates
// /tmp/gui-pN ("do part N"), guitest answers /tmp/gui-dN ("done").
//
//   1 (at the start)  windows A (red) and B (green), 200 × 150, B over A, both drawn and FRAME
//                     back: "guitest windows A <id> <x> <y> B <id> <x> <y>"
//   5                 a child (`guitest child`) opens window C (blue) and draws it again and again;
//                     /tmp/gui-child when it is on the screen; on /tmp/gui-kill guitest kills the
//                     child – windowd must drop C: "guitest killed: windows 2"
//   6                 a second connection: a buffer of the wrong size, 31 px, the reserved byte not
//                     0 (CREATE, DAMAGE), more than the screen, a damage past 2^15, another
//                     connection's window, the 9th window, a foreign handle – each refused with
//                     ERROR; 31 px and sides past 32767 refused by the library itself; then 16 bad
//                     messages – the connection is closed; the first connection still works:
//                     "guitest bad: N refusals, closed"; the library's full event queue:
//                     "guitest queue: ok"; the drawing functions on a window in memory (radius 0,
//                     a corner, i32::MIN / i32::MAX everywhere): "guitest draw: ok"
//   7                 (the kernel kills windowd) the connection gives ERROR_CLOSED, a new windowd
//                     takes connections: "guitest restart: closed, windows 0 cursor X Y focus 0"
//   8                 windowd's cursor after the kernel's huge movements: "guitest cursor X Y"
//                     (asked again whenever /tmp/gui-p8 is there and /tmp/gui-d8 is not)
//   9                 window D (1200 × 700): 20 small squares drawn and damaged one by one – at most
//                     16 rectangles in a frame; then the whole window – one full redraw:
//                     "guitest damage: D <x> <y> rects R full F"
//   11                guitest stops reading (/tmp/gui-r11) while the kernel sends 200 key events, reads
//                     again on /tmp/gui-f11 – keys were dropped, RELEASED came:
//                     "guitest lost: keys N released N windowd_released N"
//   12                /bin/clock started (its stdout is ours: "clock: window …"); the kernel clicks
//                     its cross: "guitest clock: exit <status> windows <N>"
//   10                the end: "guitest events: A buttons N keys N motions N, B buttons N keys N"
//
//   guitest child     the child of part 5
#![no_std]
#![no_main]

#[macro_use]
#[allow(unused_imports)]
extern crate libdeso;
#[allow(unused_imports)]
use libdeso as deso;

use deso::*;

use desogui as gui;
use desogui::proto;
use desogui::{Canvas, Event, Gui, Window};

entry!(main);

const RED: u32 = 0x00_C0_00_00;
const GREEN: u32 = 0x00_00_C0_00;
const BLUE: u32 = 0x00_00_00_C0;
const YELLOW: u32 = 0x00_E0_E0_00;

fn touch(path: &str) {
    let f = open(path, O_WRITE | O_CREATE | O_TRUNC);
    if f >= 0 {
        close(f as u64);
    }
}

fn exists(path: &str) -> bool {
    stat(path).is_ok()
}

fn fail(what: &str, e: i64) -> i32 {
    println!("guitest: FAIL {}: {} ({})", what, e, if e < 0 { strerror(e) } else { "" });
    1
}

/// Waits for FRAME of window `id` (other events are counted by `log`).
fn wait_frame(g: &mut Gui, id: u16, log: &mut Log) -> bool {
    let end = uptime_ms() + 5000;
    while uptime_ms() < end {
        match g.next(200) {
            Ok(Some(Event::Frame { id: f })) if f == id => return true,
            Ok(Some(e)) => log.add(&e),
            Ok(None) => {}
            Err(_) => return false,
        }
    }
    false
}

/// The first FRAME for window `id`, then every further one until none comes for 300 ms – windowd
/// is idle and its counters belong to the last damage sent (under TCG it may compose a series
/// of damages in several frames: an early FRAME is no proof that all of them are on the screen).
fn settle_frames(g: &mut Gui, id: u16, log: &mut Log) -> bool {
    if !wait_frame(g, id, log) {
        return false;
    }
    let mut quiet = uptime_ms() + 300;
    while uptime_ms() < quiet {
        match g.next(50) {
            Ok(Some(Event::Frame { id: f })) if f == id => quiet = uptime_ms() + 300,
            Ok(Some(e)) => log.add(&e),
            Ok(None) => {}
            Err(_) => return false,
        }
    }
    true
}

#[derive(Default)]
struct Log {
    a: u16,
    b: u16,
    a_buttons: u32,
    a_keys: u32,
    a_motions: u32,
    b_buttons: u32,
    b_keys: u32,
    other: u32,
}

impl Log {
    fn add(&mut self, e: &Event) {
        match *e {
            Event::Button { id, x, y, button, pressed, .. } => {
                println!("ev button {} x {} y {} b {} pressed {}", self.name(id), x, y, button, pressed as u8);
                if id == self.a {
                    self.a_buttons += 1;
                } else if id == self.b {
                    self.b_buttons += 1;
                } else {
                    self.other += 1;
                }
            }
            Event::Key { id, usage, pressed, ch, .. } => {
                println!("ev key {} usage {} pressed {} ch {}", self.name(id), usage, pressed as u8, ch);
                if id == self.a {
                    self.a_keys += 1;
                } else if id == self.b {
                    self.b_keys += 1;
                } else {
                    self.other += 1;
                }
            }
            Event::Motion { id, .. } => {
                if id == self.a {
                    self.a_motions += 1;
                }
            }
            Event::Focus { id, yes } => println!("ev focus {} {}", self.name(id), yes as u8),
            _ => {}
        }
    }
    fn name(&self, id: u16) -> &'static str {
        if id == self.a {
            "A"
        } else if id == self.b {
            "B"
        } else {
            "?"
        }
    }
}

fn window(g: &mut Gui, w: u32, h: u32, title: &str, color: u32, log: &mut Log) -> Result<Window, i64> {
    let mut win = g.create(w, h, title)?;
    win.fill(0, 0, w as i32, h as i32, color);
    g.damage(&win, 0, 0, w as i32, h as i32);
    if !wait_frame(g, win.id(), log) {
        return Err(ERROR_TIMED_OUT);
    }
    Ok(win)
}

fn status(g: &mut Gui) -> (usize, [u8; 256]) {
    let mut b = [0u8; 256];
    let n = g.status(&mut b).unwrap_or(0);
    (n, b)
}

/// A number after `key ` in windowd's status line.
fn field(s: &[u8], key: &str) -> Option<i64> {
    let t = core::str::from_utf8(s).ok()?;
    let mut it = t.split(' ');
    while let Some(w) = it.next() {
        if w == key {
            return it.next()?.parse().ok();
        }
    }
    None
}

fn child() -> i32 {
    let Ok(mut g) = Gui::connect() else { return 1 };
    let mut log = Log::default();
    let Ok(win) = window(&mut g, 120, 100, "C", BLUE, &mut log) else { return 2 };
    println!("guitest child: C {} {} {}", win.id(), win.x(), win.y());
    touch("/tmp/gui-child");
    loop {
        g.damage(&win, 0, 0, 120, 100);
        let _ = wait_frame(&mut g, win.id(), &mut log);
        sleep_ms(5);
    }
}

fn bad_messages(g: &mut Gui, log: &mut Log) -> Result<u32, (&'static str, i64)> {
    let mut g2 = Gui::connect().map_err(|e| ("second connection", e))?;
    let mut refused = 0;
    let expect_error = |g2: &mut Gui, what: &'static str, op: u8| -> Result<(), (&'static str, i64)> {
        let end = uptime_ms() + 3000;
        while uptime_ms() < end {
            match g2.next(200) {
                Ok(Some(Event::Error { op: o, .. })) if o == op => return Ok(()),
                Ok(_) => {}
                Err(e) => return Err((what, e)),
            }
        }
        Err((what, ERROR_TIMED_OUT))
    };
    // A buffer of the wrong size: one page for 100 × 100.
    let shm = shm_create(4096) as u64;
    let mut m = [0u8; 40];
    let n = proto::create(100, 100, "bad", &mut m);
    chan_send_h(g2.ch, &m[..n], &[shm], 0);
    expect_error(&mut g2, "a buffer of the wrong size", proto::CREATE)?;
    refused += 1;
    // 31 px straight to windowd (a buffer of the right size).
    let shm = shm_create(proto::buffer_bytes(31, 100).unwrap_or(0)) as u64;
    let n = proto::create(31, 100, "small", &mut m);
    chan_send_h(g2.ch, &m[..n], &[shm], 0);
    expect_error(&mut g2, "31 px", proto::CREATE)?;
    refused += 1;
    // The library refuses 31 px and sides past 32767 itself (u32::MAX: w·h·4 would overflow) –
    // nothing is sent.
    for (w, h, what) in [(31, 100, "31 px in the library"), (u32::MAX, u32::MAX, "u32::MAX in the library"), (70_000, 100, "70000 px in the library")] {
        match g2.create(w, h, "x") {
            Err(e) if e == ERROR_INVALID_ARGUMENT => refused += 1,
            r => return Err((what, r.map(|_| 0).unwrap_or_else(|e| e))),
        }
    }
    // The reserved second byte not 0: CREATE (with a good buffer) and DAMAGE refused.
    let shm = shm_create(proto::buffer_bytes(64, 64).unwrap_or(0)) as u64;
    let n = proto::create(64, 64, "flags", &mut m);
    m[1] = 1;
    chan_send_h(g2.ch, &m[..n], &[shm], 0);
    expect_error(&mut g2, "CREATE with byte 1 not 0", proto::CREATE)?;
    refused += 1;
    // More than the screen – through the library (it gets windowd's ERROR as an error).
    match g2.create(4096, 100, "wide") {
        Err(e) if e == proto::E_INVALID_ARGUMENT as i64 => refused += 1,
        r => return Err(("wider than the screen", r.map(|_| 0).unwrap_or_else(|e| e))),
    }
    // A damage far outside: clipped to nothing, no ERROR, nothing breaks; then another
    // connection's window (A of the first connection).
    let mine = g2.create(64, 64, "mine").map_err(|e| ("a window", e))?;
    g2.damage(&mine, 32767, 32767, 65535, 65535);
    chan_send(g2.ch, &proto::damage(log.a, 0, 0, 10, 10), 0);
    expect_error(&mut g2, "another connection's window", proto::DAMAGE)?;
    refused += 1;
    let mut d = proto::damage(mine.id(), 0, 0, 10, 10);
    d[1] = 0x80;
    chan_send(g2.ch, &d, 0);
    expect_error(&mut g2, "DAMAGE with byte 1 not 0", proto::DAMAGE)?;
    refused += 1;
    // The 9th window.
    let mut wins: [Option<Window>; 8] = [const { None }; 8];
    wins[0] = Some(mine);
    for slot in wins.iter_mut().skip(1) {
        *slot = Some(g2.create(32, 32, "w").map_err(|e| ("windows 2-8", e))?);
    }
    match g2.create(32, 32, "ninth") {
        Err(e) if e == proto::E_TOO_MANY as i64 => refused += 1,
        r => return Err(("the 9th window", r.map(|_| 0).unwrap_or_else(|e| e))),
    }
    for w in wins.iter_mut() {
        if let Some(w) = w.take() {
            g2.close_window(w);
        }
    }
    // A handle with a request that takes none.
    let (p, q) = channel_create().map_err(|e| ("channel", e))?;
    close(q);
    chan_send_h(g2.ch, &proto::close(1), &[p], 0);
    expect_error(&mut g2, "a handle with CLOSE", proto::CLOSE)?;
    refused += 1;
    // Unknown requests until the 16th bad message closes the connection.
    let mut closed = false;
    for _ in 0..20 {
        if chan_send(g2.ch, &[0x55, 0, 0, 0], 0) == ERROR_CLOSED {
            closed = true;
            break;
        }
        sleep_ms(5);
    }
    if !closed {
        let end = uptime_ms() + 3000;
        while uptime_ms() < end {
            if let Err(e) = g2.next(100) {
                closed = e == ERROR_CLOSED;
                break;
            }
        }
    }
    if !closed {
        return Err(("16 bad messages did not close the connection", 0));
    }
    // The first connection still works.
    let (n, b) = status(g);
    if field(&b[..n], "windows").is_none() {
        return Err(("windowd after the bad connection", 0));
    }
    Ok(refused)
}

/// The library's event queue when it is full: the oldest movement goes first; with none, the
/// oldest event goes and RELEASED for its window comes before the rest.
fn queue_check() -> Result<(), &'static str> {
    let key = |u: u16| Event::Key { id: 5, usage: u, pressed: true, repeat: false, ch: 0, mods: 0 };
    let mut q = gui::Events::new();
    q.push(Event::Motion { id: 7, x: 0, y: 0, buttons: 0 });
    for u in 0..63 {
        q.push(key(u));
    }
    q.push(key(100));
    if q.len() != 64 {
        return Err("64 kept");
    }
    if !matches!(q.pop(), Some(Event::Key { usage: 0, .. })) {
        return Err("the movement dropped first");
    }
    q.push(key(101));
    q.push(key(102));
    if !matches!(q.pop(), Some(Event::Released { id: 5 })) {
        return Err("RELEASED first for a dropped key");
    }
    if !matches!(q.pop(), Some(Event::Key { usage: 2, .. })) {
        return Err("the rest in order after RELEASED");
    }
    let mut n = 0;
    while q.pop().is_some() {
        n += 1;
    }
    if n != 63 {
        return Err("63 left");
    }
    Ok(())
}

/// The drawing functions on a 64 × 48 window in memory: exact pixels for small cases, and any
/// i32 – i32::MIN / i32::MAX everywhere – without a hang (each call well under a second).
fn draw_check() -> Result<(), &'static str> {
    const W: usize = 64;
    const H: usize = 48;
    let mut px = [0u32; W * H];
    let count = |px: &[u32]| px.iter().filter(|&&p| p != 0).count();
    let at = |px: &[u32], x: usize, y: usize| px[y * W + x] != 0;
    let Some(mut w) = Canvas::in_memory(&mut px, W as u32, H as u32) else { return Err("in_memory refused a buffer of the right size") };
    let mut short = [0u32; 10];
    if Canvas::in_memory(&mut short, 4, 4).is_some() || Canvas::in_memory(&mut short, u32::MAX, u32::MAX).is_some() {
        return Err("in_memory took a buffer smaller than w x h");
    }
    let (min, max) = (i32::MIN, i32::MAX);
    let start = uptime_ms();

    w.circle(10, 10, 0, 1, false);
    let p = w.pixels();
    if count(p) != 1 || !at(p, 10, 10) {
        return Err("a circle of radius 0 is not one pixel");
    }
    w.fill(0, 0, W as i32, H as i32, 0);
    w.fill(-10, -10, 20, 20, 1);
    let p = w.pixels();
    if count(p) != 100 || !at(p, 9, 9) || at(p, 10, 0) {
        return Err("a rectangle half outside: not the 10 x 10 inside");
    }
    w.fill(0, 0, W as i32, H as i32, 0);
    w.circle(0, 0, 10, 1, false);
    let p = w.pixels();
    if !at(p, 10, 0) || !at(p, 0, 10) || at(p, 0, 0) || at(p, 11, 0) {
        return Err("a circle at the corner");
    }
    w.fill(0, 0, W as i32, H as i32, 0);
    // Extreme numbers: nothing outside, no overflow, no hang.
    w.fill(min, min, max, max, 1);
    w.fill(max, max, max, max, 1);
    w.rect(max - 1, 0, max, 10, 1);
    w.rect(min, min, max, max, 1);
    w.text_scaled(max, max, "far", 1, max);
    w.text_scaled(min, 0, "far", 1, min);
    w.circle(max, max, max, 1, false);
    w.circle(min, min, max, 1, true);
    w.line(max, max, max, min, 1);
    let p = w.pixels();
    if count(p) != 0 {
        return Err("a drawing far outside changed pixels");
    }
    w.circle(32, 24, max, 1, true);
    let p = w.pixels();
    if count(p) != W * H {
        return Err("a filled circle with a huge radius does not cover the window");
    }
    w.fill(0, 0, W as i32, H as i32, 0);
    w.line(min, min, max, max, 1);
    let p = w.pixels();
    if !at(p, 0, 0) || !at(p, 20, 20) || !at(p, 47, 47) || count(p) != H {
        return Err("a line from i32::MIN to i32::MAX: not the diagonal");
    }
    w.fill(0, 0, W as i32, H as i32, 0);
    w.line(5, 7, 5, 7, 1);
    w.text_scaled(0, 30, "AB", 1, 2);
    let p = w.pixels();
    if !at(p, 5, 7) || count(p) < 20 {
        return Err("a one-point line, scaled text");
    }
    if uptime_ms() - start > 2000 {
        return Err("the extreme cases took more than 2 s");
    }
    clipped_lines_check()
}

/// A reference window big enough that none of the lines below needs clipping, with the small
/// window at (REF_M, REF_M) inside it.
const REF_M: usize = 64;
const REF_W: usize = 64 + 2 * REF_M;
const REF_H: usize = 48 + 2 * REF_M;
static mut REF_PX: [u32; REF_W * REF_H] = [0; REF_W * REF_H];
static mut SMALL_PX: [u32; 64 * 48] = [0; 64 * 48];

/// Lines between points around (and a few inside) a 64 × 48 window – every edge, every corner,
/// steep, flat and diagonal: drawn clipped in the small window and unclipped in the reference;
/// within the small window the two must be exactly the same pixels.
fn clipped_lines_check() -> Result<(), &'static str> {
    const W: usize = 64;
    const H: usize = 48;
    const P: [(i32, i32); 14] = [
        (-50, -40), (30, -45), (110, -30), (120, 20), (115, 90), (32, 95), (-55, 80), (-60, 24),
        (10, -10), (70, 60), (-5, 47), (64, 0), (63, 47), (20, 20),
    ];
    let small_s = unsafe { &mut *core::ptr::addr_of_mut!(SMALL_PX) };
    let ref_s = unsafe { &mut *core::ptr::addr_of_mut!(REF_PX) };
    let (Some(mut small), Some(mut big)) = (Canvas::in_memory(small_s, W as u32, H as u32), Canvas::in_memory(ref_s, REF_W as u32, REF_H as u32)) else {
        return Err("in_memory refused a buffer of the right size");
    };
    let m = REF_M as i32;
    for i in 0..P.len() {
        for j in i + 1..P.len() {
            let ((x0, y0), (x1, y1)) = (P[i], P[j]);
            small.fill(0, 0, W as i32, H as i32, 0);
            big.fill(0, 0, REF_W as i32, REF_H as i32, 0);
            small.line(x0, y0, x1, y1, 1);
            big.line(x0 + m, y0 + m, x1 + m, y1 + m, 1);
            let s = small.pixels();
            let r = big.pixels();
            for y in 0..H {
                for x in 0..W {
                    if (s[y * W + x] != 0) != (r[(y + REF_M) * REF_W + x + REF_M] != 0) {
                        return Err("a clipped line differs from the same line drawn whole");
                    }
                }
            }
        }
    }
    Ok(())
}

fn main(args: Args) -> i32 {
    if args.get(1) == Some("child") {
        return child();
    }
    for p in 1..=10 {
        let _ = unlink(&format_path("/tmp/gui-d", p));
    }
    let mut g = match Gui::connect() {
        Ok(g) => g,
        Err(e) => return fail("connect gui", e),
    };
    let mut log = Log::default();
    let a = match window(&mut g, 200, 150, "A", RED, &mut log) {
        Ok(w) => w,
        Err(e) => return fail("window A", e),
    };
    log.a = a.id();
    let b = match window(&mut g, 200, 150, "B", GREEN, &mut log) {
        Ok(w) => w,
        Err(e) => return fail("window B", e),
    };
    log.b = b.id();
    println!("guitest windows A {} {} {} B {} {} {}", a.id(), a.x(), a.y(), b.id(), b.x(), b.y());
    touch("/tmp/gui-d1");
    let mut done = [false; 13];
    let mut closed = false;
    let end = uptime_ms() + 240_000;
    loop {
        if uptime_ms() > end {
            return fail("the kernel's parts did not come within 240 s", 0);
        }
        match g.next(20) {
            Ok(Some(e)) => log.add(&e),
            Ok(None) => {}
            Err(e) if e == ERROR_CLOSED => closed = true,
            Err(e) => return fail("events", e),
        }
        for p in 5..=12 {
            // Part 8 may be asked again (the kernel removes its files in between).
            if p == 8 && done[p] && !exists(&format_path("/tmp/gui-d", p)) {
                done[p] = false;
            }
            if done[p] || !exists(&format_path("/tmp/gui-p", p)) {
                continue;
            }
            done[p] = true;
            match p {
                5 => {
                    let _ = unlink("/tmp/gui-child");
                    let pid = spawn_ex("/bin/guitest", &["guitest", "child"], &[(1, 1), (2, 2), (3, 3)], 0);
                    if pid <= 0 {
                        return fail("spawn the child", pid);
                    }
                    let t = uptime_ms() + 10_000;
                    while !exists("/tmp/gui-kill") {
                        if uptime_ms() > t {
                            return fail("no /tmp/gui-kill", 0);
                        }
                        let _ = g.next(20).map(|e| e.map(|e| log.add(&e)));
                    }
                    kill(pid as u64);
                    let _ = wait(pid as u64, 0);
                    let t = uptime_ms() + 5000;
                    let mut wins = -1;
                    while uptime_ms() < t {
                        let (n, s) = status(&mut g);
                        wins = field(&s[..n], "windows").unwrap_or(-1);
                        if wins == 2 {
                            break;
                        }
                        sleep_ms(20);
                    }
                    println!("guitest killed: windows {}", wins);
                }
                6 => {
                    match bad_messages(&mut g, &mut log) {
                        Ok(n) => println!("guitest bad: {} refusals, closed", n),
                        Err((what, e)) => return fail(what, e),
                    }
                    match queue_check() {
                        Ok(()) => println!("guitest queue: ok"),
                        Err(what) => return fail(what, 0),
                    }
                    match draw_check() {
                        Ok(()) => println!("guitest draw: ok"),
                        Err(what) => return fail(what, 0),
                    }
                }
                7 => {
                    let t = uptime_ms() + 10_000;
                    while !closed {
                        if uptime_ms() > t {
                            return fail("the connection did not close when windowd was killed", 0);
                        }
                        match g.next(50) {
                            Err(e) if e == ERROR_CLOSED => closed = true,
                            _ => {}
                        }
                    }
                    let t = uptime_ms() + 15_000;
                    loop {
                        if let Ok(n) = Gui::connect() {
                            g = n;
                            break;
                        }
                        if uptime_ms() > t {
                            return fail("no new windowd within 15 s", 0);
                        }
                        sleep_ms(100);
                    }
                    closed = false;
                    let (n, s) = status(&mut g);
                    let t = core::str::from_utf8(&s[..n]).unwrap_or("");
                    println!(
                        "guitest restart: closed, windows {} cursor {} {} focus {}",
                        field(t.as_bytes(), "windows").unwrap_or(-1),
                        field(t.as_bytes(), "cursor").unwrap_or(-1),
                        t.split(' ').skip_while(|w| *w != "cursor").nth(2).unwrap_or("?"),
                        field(t.as_bytes(), "focus").unwrap_or(-1)
                    );
                }
                8 => {
                    let (n, s) = status(&mut g);
                    let t = core::str::from_utf8(&s[..n]).unwrap_or("");
                    println!(
                        "guitest cursor {} {}",
                        field(t.as_bytes(), "cursor").unwrap_or(-1),
                        t.split(' ').skip_while(|w| *w != "cursor").nth(2).unwrap_or("?")
                    );
                }
                9 => {
                    let mut d = match g.create(1200, 700, "D") {
                        Ok(w) => w,
                        Err(e) => return fail("window D", e),
                    };
                    d.fill(0, 0, 1200, 700, BLUE);
                    g.damage(&d, 0, 0, 1200, 700);
                    if !wait_frame(&mut g, d.id(), &mut log) {
                        return fail("D's first frame", 0);
                    }
                    // 20 squares, apart from each other.
                    for i in 0..20 {
                        let (x, y) = (20 + (i % 5) * 230, 20 + (i / 5) * 160);
                        d.fill(x, y, 6, 6, YELLOW);
                        g.damage(&d, x, y, 6, 6);
                    }
                    let _ = settle_frames(&mut g, d.id(), &mut log);
                    let (n, s) = status(&mut g);
                    let rects = field(&s[..n], "rects").unwrap_or(-1);
                    let small_full = field(&s[..n], "full").unwrap_or(-1);
                    // The whole window: more than half the screen – one full redraw.
                    g.damage(&d, 0, 0, 1200, 700);
                    let _ = settle_frames(&mut g, d.id(), &mut log);
                    let (n, s) = status(&mut g);
                    println!(
                        "guitest damage: D {} {} rects {} small_full {} full {}",
                        d.x(),
                        d.y(),
                        rects,
                        small_full,
                        field(&s[..n], "full").unwrap_or(-1)
                    );
                }
                11 => {
                    // Not reading while the kernel sends many keys: windowd's channel to us
                    // fills, keys are dropped – RELEASED must come when there is room again.
                    touch("/tmp/gui-r11");
                    let t = uptime_ms() + 20_000;
                    while !exists("/tmp/gui-f11") {
                        if uptime_ms() > t {
                            return fail("no /tmp/gui-f11", 0);
                        }
                        sleep_ms(10);
                    }
                    let (mut keys, mut released) = (0, 0);
                    let mut quiet = uptime_ms() + 1000;
                    while uptime_ms() < quiet {
                        match g.next(50) {
                            Ok(Some(Event::Key { .. })) => keys += 1,
                            Ok(Some(Event::Released { .. })) => released += 1,
                            Ok(Some(_)) => {}
                            Ok(None) => continue,
                            Err(e) => return fail("events after the flood", e),
                        }
                        quiet = uptime_ms() + 1000;
                    }
                    let (n, s) = status(&mut g);
                    println!("guitest lost: keys {} released {} windowd_released {}", keys, released, field(&s[..n], "released").unwrap_or(-1));
                }
                12 => {
                    // The clock program: the kernel checks its window and clicks its cross.
                    let pid = spawn_ex("/bin/clock", &["clock"], &[(1, 1), (2, 2), (3, 3)], 0);
                    if pid <= 0 {
                        return fail("spawn /bin/clock", pid);
                    }
                    let t = uptime_ms() + 30_000;
                    let mut code = -1i64;
                    while uptime_ms() < t {
                        let _ = g.next(20).map(|e| e.map(|e| log.add(&e)));
                        if let Ok((r, st)) = wait(pid as u64, WNOHANG) {
                            if r == pid as u64 {
                                code = st as i64;
                                break;
                            }
                        }
                    }
                    if code < 0 {
                        kill(pid as u64);
                        let _ = wait(pid as u64, 0);
                    }
                    let (n, s) = status(&mut g);
                    println!("guitest clock: exit {} windows {}", code, field(&s[..n], "windows").unwrap_or(-1));
                }
                _ => {
                    println!(
                        "guitest events: A buttons {} keys {} motions {}, B buttons {} keys {}, other {}",
                        log.a_buttons, log.a_keys, log.a_motions, log.b_buttons, log.b_keys, log.other
                    );
                    touch(&format_path("/tmp/gui-d", p));
                    return 0;
                }
            }
            touch(&format_path("/tmp/gui-d", p));
        }
    }
}

/// "/tmp/gui-p5" and the like, without the heap.
fn format_path(prefix: &str, n: usize) -> PathBuf {
    let mut p = PathBuf { b: [0; 24], n: 0 };
    let s = prefix.as_bytes();
    p.b[..s.len()].copy_from_slice(s);
    p.n = s.len();
    if n >= 10 {
        p.b[p.n] = b'0' + (n / 10) as u8;
        p.n += 1;
    }
    p.b[p.n] = b'0' + (n % 10) as u8;
    p.n += 1;
    p
}

struct PathBuf {
    b: [u8; 24],
    n: usize,
}

impl core::ops::Deref for PathBuf {
    type Target = str;
    fn deref(&self) -> &str {
        core::str::from_utf8(&self.b[..self.n]).unwrap_or("")
    }
}
