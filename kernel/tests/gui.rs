// GUI TEST – the window service (/bin/windowd) with a program (/bin/guitest) through the real
// init (`init testgui`), on the real screen: the kernel shows the GUI, moves the mouse, presses
// keys and reads the framebuffer; guitest opens the windows and logs what it gets (it and the
// kernel talk through /tmp/gui-pN / gui-dN) – only in builds with --cfg selftest.
//
//   1. two windows: A (red) under B (green, focused) – their contents, their overlap (B), the
//      title bars (B focused, A not), the background
//   2. a click in A's visible part: A focused and on top (the overlap now red), the button only
//      to A
//   3. A dragged by its title bar by (+100, +50): A in its new place, where it was – the
//      background, B unchanged
//   4. two buttons: the left pressed in A, the cursor over B, the right pressed and released,
//      the left released – all four to A (B gets nothing, is not raised or focused)
//   5. a key: only to A (focused)
//   6. a program killed while drawing: its window C gone from the screen (B again where C was),
//      the other windows unchanged, windowd has 2 windows
//   7. bad messages (wrong buffer size, 31 px, the reserved byte not 0, wider than the screen, a
//      damage past 2^15, another connection's window, the 9th window, a handle with CLOSE, 16
//      bad ones) – refused, the connection closed, windowd alive; the library refuses absurd
//      sizes itself, its full event queue keeps keys (RELEASED for a dropped one) and its
//      drawing is exact, clipped and quick with any numbers (i32::MIN / i32::MAX)
//   8. windowd killed: the console back by itself, guitest's connection closed, init starts a
//      new windowd – no windows, the cursor in the middle, no focus
//   9. huge movements (±5000): the cursor stays on the screen (a corner each time)
//   10. 20 small damages: every square on the screen, at most 16 rectangles a frame; a damage
//      of more than half the screen – one full redraw
//   11. guitest does not read while 200 key events come: windowd's channel to it fills, keys
//      are dropped – RELEASED comes as soon as there is room
//   12. /bin/clock (the first GUI program): its window on the screen (the background, the rim,
//      the face); its cross red under the cursor and back when the cursor leaves; a click on
//      the cross closes it – exit 0, its window gone
//   then the events guitest got: buttons and keys only to A

use alloc::string::String;
use alloc::vec::Vec;

use crate::userspace::*;
use crate::sched::{self, TaskId};
use crate::serial_println;
use crate::input::KeyCode;
use crate::screen;
use crate::time::ticks;

macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            serial_println!("[GUI TEST] FAIL: {}", format_args!($($msg)*));
            cleanup();
            return;
        }
    };
}

const RED: u32 = 0xC0_00_00;
const GREEN: u32 = 0x00_C0_00;
const BLUE: u32 = 0x00_00_C0;
const YELLOW: u32 = 0xE0_E0_00;
// windowd's look (desogui::theme – the colours of decodesoft.pl): a dark title bar with a 5 px
// mark on the left – blue on the focused window, grey on the others; the title and the X of the
// cross light grey when focused, darker when not; the cross red under the cursor.
const BACKGROUND: u32 = 0x1E_1E_1E;
const BAR: u32 = 0x1B_1B_1B;
const MARK_FOCUSED: u32 = 0x00_7F_D0;
const MARK: u32 = 0x40_40_40;
const INK: u32 = 0x80_80_80;
const CLOSE_HOT: u32 = 0xBC_2A_4D;
const TITLE_H: i32 = 20;
// /bin/clock's colours.
const CLOCK_BACK: u32 = 0x1D_1D_1D;
const CLOCK_RIM: u32 = 0x40_40_40;
const CLOCK_FACE: u32 = 0xF0_F0_E8;

fn wait_for(ms: u64, cond: impl Fn() -> bool) -> bool {
    let end = ticks() + ms;
    while !cond() {
        if ticks() > end {
            return false;
        }
        crate::time::sleep_ms(2);
    }
    true
}

fn exists(p: &str) -> bool {
    crate::fs::stat(p).is_ok()
}

fn cleanup() {
    for n in 1..=12 {
        let _ = crate::fs::remove(&alloc::format!("/tmp/gui-p{}", n));
        let _ = crate::fs::remove(&alloc::format!("/tmp/gui-d{}", n));
    }
    let _ = crate::fs::remove("/tmp/gui-child");
    let _ = crate::fs::remove("/tmp/gui-kill");
    let _ = crate::fs::remove("/tmp/gui-r11");
    let _ = crate::fs::remove("/tmp/gui-f11");
    // guitest's end ends `init testgui` (and its services) too.
    for t in sched::tasks().into_iter().filter(|t| t.name == "guitest" && t.user) {
        let _ = sched::request_exit(t.id);
    }
    if screen::gui_shown() {
        let _ = screen::switch_wait(false, 2000);
    }
}

/// Asks guitest for part `n` and waits for its answer.
fn part(n: u32, ms: u64) -> bool {
    let _ = crate::fs::write_file(&alloc::format!("/tmp/gui-p{}", n), b"");
    wait_for(ms, || exists(&alloc::format!("/tmp/gui-d{}", n)))
}

#[derive(Clone, Copy)]
struct Fb {
    base: usize,
    w: i32,
    h: i32,
    stride: usize,
    bgr: bool,
}

impl Fb {
    fn get() -> Option<Fb> {
        crate::console::with_framebuffer(|f| {
            let (b, w, h, s, bgr) = f.geometry();
            Fb { base: b as usize, w: w as i32, h: h as i32, stride: s, bgr }
        })
    }
    /// The pixel as 0xRRGGBB.
    fn at(&self, x: i32, y: i32) -> u32 {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return 0xFFFF_FFFF;
        }
        // SAFETY: inside the framebuffer the console mapped.
        let p = unsafe { core::ptr::read_volatile((self.base as *const u32).add(y as usize * self.stride + x as usize)) } & 0xFF_FFFF;
        if self.bgr { p } else { ((p & 0xFF) << 16) | (p & 0xFF00) | ((p >> 16) & 0xFF) }
    }
}

fn press(gui: bool) -> bool {
    let before = screen::switches();
    let f = if gui { KeyCode::F2 } else { KeyCode::F1 };
    crate::input::handle_key(KeyCode::LeftCtrl, true);
    crate::input::handle_key(KeyCode::LeftAlt, true);
    crate::input::handle_key(f, true);
    crate::input::handle_key(f, false);
    crate::input::handle_key(KeyCode::LeftAlt, false);
    crate::input::handle_key(KeyCode::LeftCtrl, false);
    while crate::input::read_event().is_some() {}
    wait_for(2000, || screen::switches() != before)
}

/// The mouse to (x, y) from where windowd's cursor is (tracked here).
fn move_to(cur: &mut (i32, i32), x: i32, y: i32, buttons: u8) {
    crate::input::mouse_report(buttons, x - cur.0, y - cur.1, 0);
    *cur = (x, y);
}

/// What init and guitest printed so far (live while running, the captured copy after the end).
fn output(id: TaskId) -> String {
    let b = live_output(id).or_else(|| captured_output(id)).unwrap_or_default();
    String::from_utf8_lossy(&b).into_owned()
}

/// Numbers after `key` in a line of guitest's output: "guitest windows A 1 40 60 B 2 72 92".
fn nums(line: &str) -> Vec<i64> {
    line.split_whitespace().filter_map(|w| w.trim_end_matches(',').parse().ok()).collect()
}

pub fn self_test() {
    serial_println!("[GUI TEST] Starting window service tests...");
    crate::selftest::begin();
    cleanup();
    let Some(fb) = Fb::get() else {
        serial_println!("[GUI TEST] FAIL: no framebuffer");
        return;
    };
    check!(screen::owner() == 0 && !screen::gui_shown(), "the screen is not free at the start");
    let opts = SpawnOptions { stdin: Some(Vec::new()), capture: true, hw_root: true, sysctl: true, input: true, blk: true, settime: true, screen: true, ..SpawnOptions::default() };
    let id = exec("/bin/init", &["init", "testgui", "/bin/guitest", "main"], "/", &opts);
    check!(id.is_ok(), "cannot start init testgui /bin/guitest");
    let id = id.unwrap();
    check!(wait_for(60_000, || exists("/tmp/gui-d1")), "guitest: no windows ({:?})", output(id));
    check!(screen::owner() != 0, "windowd does not own the screen");
    let out = output(id);
    let w = out.lines().find(|l| l.starts_with("guitest windows")).map(nums).unwrap_or_default();
    check!(w.len() == 6, "guitest windows: {:?}", out);
    let (ax, ay, bx, by) = (w[1] as i32, w[2] as i32, w[4] as i32, w[5] as i32);

    // 1. Two windows.
    check!(press(true) && screen::gui_shown(), "Ctrl+Alt+F2 did not show the GUI");
    check!(wait_for(3000, || fb.at(bx + 100, by + 75) == GREEN), "B's content not on the screen: {:#08x}", fb.at(bx + 100, by + 75));
    // The first picture is one copy of the whole screen, row by row (slow under TCG): its last
    // row is there when the copy is done.
    check!(wait_for(3000, || fb.at(fb.w - 3, fb.h - 3) == BACKGROUND), "the background (bottom right): {:#08x}", fb.at(fb.w - 3, fb.h - 3));
    check!(fb.at(ax + 5, ay + 5) == RED, "A's content: {:#08x}", fb.at(ax + 5, ay + 5));
    check!(fb.at(bx + 5, by + 5) == GREEN, "the overlap is not B's: {:#08x}", fb.at(bx + 5, by + 5));
    check!(fb.at(bx + 60, by - TITLE_H + 1) == BAR && fb.at(ax + 60, ay - TITLE_H + 1) == BAR, "title bars: B {:#08x} A {:#08x}", fb.at(bx + 60, by - TITLE_H + 1), fb.at(ax + 60, ay - TITLE_H + 1));
    check!(fb.at(bx + 2, by - TITLE_H + 1) == MARK_FOCUSED && fb.at(ax + 2, ay - TITLE_H + 1) == MARK, "the marks of the title bars: B {:#08x} A {:#08x}", fb.at(bx + 2, by - TITLE_H + 1), fb.at(ax + 2, ay - TITLE_H + 1));
    check!(fb.at(3, 3) == BACKGROUND, "the background (top left): {:#08x}", fb.at(3, 3));
    serial_println!("[GUI TEST] 1/12 two windows: A red under B green (focused), the overlap B's, title bars focused / not, the background PASS");

    // 2. A click in A's visible part.
    let mut cur = (fb.w / 2, fb.h / 2);
    move_to(&mut cur, ax + 10, ay + 10, 0);
    crate::input::mouse_report(1, 0, 0, 0);
    crate::input::mouse_report(0, 0, 0, 0);
    check!(wait_for(3000, || fb.at(bx + 5, by + 5) == RED), "after the click the overlap is not A's: {:#08x}", fb.at(bx + 5, by + 5));
    // B's title bar where A (now on top) does not cover it: right of A's right edge.
    let bt = (ax + 200 + 10).max(bx + 60);
    check!(bt < bx + 200, "B's title bar is all under A ({} {} {} {})", ax, ay, bx, by);
    // B's cross (its left edge under A): one pixel of its X – the unfocused title's colour.
    let (bxx, bxy) = (bx + 200 - 18 + 5, by - 18 + 5);
    check!(bxx > ax + 201, "B's cross is under A ({} {} {} {})", ax, ay, bx, by);
    check!(wait_for(3000, || fb.at(ax + 2, ay - TITLE_H + 1) == MARK_FOCUSED && fb.at(bt, by - TITLE_H + 1) == BAR && fb.at(bxx, bxy) == INK), "focus after the click: A's mark {:#08x}, B's bar {:#08x}, B's X {:#08x}", fb.at(ax + 2, ay - TITLE_H + 1), fb.at(bt, by - TITLE_H + 1), fb.at(bxx, bxy));
    serial_println!("[GUI TEST] 2/12 a click in A: A focused and on top PASS");

    // 3. Dragging A by its title bar.
    move_to(&mut cur, ax + 60, ay - 10, 0);
    crate::input::mouse_report(1, 0, 0, 0);
    move_to(&mut cur, ax + 160, ay + 40, 1);
    crate::input::mouse_report(0, 0, 0, 0);
    let (nax, nay) = (ax + 100, ay + 50);
    check!(wait_for(3000, || fb.at(nax + 190, nay + 140) == RED), "A not in its new place: {:#08x}", fb.at(nax + 190, nay + 140));
    check!(fb.at(ax + 5, ay + 5) == BACKGROUND, "where A was: {:#08x}", fb.at(ax + 5, ay + 5));
    check!(fb.at(bx + 5, by + 5) == GREEN, "B where A no longer covers it: {:#08x}", fb.at(bx + 5, by + 5));
    serial_println!("[GUI TEST] 3/12 A dragged by (+100, +50): in its new place, the background where it was, B uncovered PASS");

    // 4. Two buttons: everything to the window of the first press, until all are up.
    move_to(&mut cur, nax + 190, nay + 140, 0);
    crate::input::mouse_report(1, 0, 0, 0);
    move_to(&mut cur, bx + 5, by + 5, 1);
    crate::input::mouse_report(3, 0, 0, 0);
    crate::input::mouse_report(1, 0, 0, 0);
    crate::input::mouse_report(0, 0, 0, 0);
    crate::time::sleep_ms(200);
    check!(fb.at(nax + 2, nay - TITLE_H + 1) == MARK_FOCUSED && fb.at(bx + 2, by - TITLE_H + 1) == MARK, "the right press over B moved the focus: A {:#08x} B {:#08x}", fb.at(nax + 2, nay - TITLE_H + 1), fb.at(bx + 2, by - TITLE_H + 1));
    serial_println!("[GUI TEST] 4/12 two buttons: the right one pressed over B went to A (where the left one was pressed), B not focused (who got them: at the end) PASS");

    // 5. A key – only to A (guitest counts; checked at the end).
    crate::input::handle_key(KeyCode::K, true);
    crate::input::handle_key(KeyCode::K, false);
    crate::time::sleep_ms(100);
    serial_println!("[GUI TEST] 5/12 a key while A is focused (who got it: at the end) PASS");

    // 6. A program killed while drawing.
    let _ = crate::fs::write_file("/tmp/gui-p5", b"");
    check!(wait_for(20_000, || exists("/tmp/gui-child")), "the child's window C: {:?}", output(id));
    let c = output(id).lines().find(|l| l.starts_with("guitest child: C")).map(nums).unwrap_or_default();
    check!(c.len() == 3, "the child's line: {:?}", output(id));
    let (cx, cy) = (c[1] as i32, c[2] as i32);
    check!(wait_for(3000, || fb.at(cx + 60, cy + 50) == BLUE), "C not on the screen: {:#08x}", fb.at(cx + 60, cy + 50));
    let under = if inside(cx + 60, cy + 50, nax, nay, 200, 150) { RED } else if inside(cx + 60, cy + 50, bx, by, 200, 150) { GREEN } else { BACKGROUND };
    let _ = crate::fs::write_file("/tmp/gui-kill", b"");
    check!(wait_for(20_000, || exists("/tmp/gui-d5")), "guitest part 5: {:?}", output(id));
    check!(output(id).contains("guitest killed: windows 2"), "windowd's windows after the kill: {:?}", output(id));
    check!(wait_for(3000, || fb.at(cx + 60, cy + 50) == under), "where C was: {:#08x}, want {:#08x}", fb.at(cx + 60, cy + 50), under);
    check!(fb.at(nax + 190, nay + 140) == RED, "A changed by the kill");
    serial_println!("[GUI TEST] 6/12 a program killed while drawing: its window gone, what was under it back, the others unchanged PASS");

    // 7. Bad messages.
    check!(part(6, 30_000), "guitest part 6: {:?}", output(id));
    let line = String::from(output(id).lines().find(|l| l.starts_with("guitest bad:")).unwrap_or(""));
    check!(line.trim() == "guitest bad: 11 refusals, closed", "bad messages: {:?}", output(id));
    check!(output(id).contains("guitest queue: ok"), "the library's event queue: {:?}", output(id));
    check!(output(id).contains("guitest draw: ok"), "the library's drawing: {:?}", output(id));
    serial_println!("[GUI TEST] 7/12 {}: wrong buffer size, 31 px, byte 1 not 0, absurd sizes in the library, wider than the screen, another connection's window, the 9th window, a handle with CLOSE; a damage past 2^15 harmless; 16 bad - the connection closed, windowd alive; the library's full queue keeps keys; its drawing exact and safe with any numbers PASS", line.trim());

    // 8. windowd killed.
    let wd = sched::tasks().into_iter().find(|t| t.name == "windowd" && t.user);
    check!(wd.as_ref().map(|t| sched::request_exit(t.id)).unwrap_or(false), "cannot kill windowd");
    check!(wait_for(5000, || !screen::gui_shown()), "the console did not come back when windowd was killed");
    check!(part(7, 30_000), "guitest part 7: {:?}", output(id));
    let line = String::from(output(id).lines().find(|l| l.starts_with("guitest restart:")).unwrap_or(""));
    let want = alloc::format!("guitest restart: closed, windows 0 cursor {} {} focus 0", fb.w / 2, fb.h / 2);
    check!(line.trim() == want, "after the restart: {:?}, want {:?}", line, want);
    check!(wait_for(10_000, || screen::owner() != 0), "the new windowd does not own the screen");
    serial_println!("[GUI TEST] 8/12 windowd killed: the console back, the connection closed, a new windowd - no windows, the cursor in the middle, no focus PASS");

    // 9. The cursor stays on the screen.
    check!(press(true) && screen::gui_shown(), "Ctrl+Alt+F2 did not show the new windowd");
    crate::time::sleep_ms(50);
    crate::input::mouse_report(0, -5000, -5000, 0);
    crate::input::mouse_report(0, -5000, -5000, 0);
    crate::time::sleep_ms(100);
    check!(part(8, 10_000), "guitest part 8");
    let first = String::from(output(id).lines().find(|l| l.starts_with("guitest cursor")).unwrap_or(""));
    check!(first.trim() == "guitest cursor 0 0", "after -5000, -5000: {:?}", first);
    let _ = crate::fs::remove("/tmp/gui-p8");
    let _ = crate::fs::remove("/tmp/gui-d8");
    crate::input::mouse_report(0, 5000, 5000, 0);
    crate::input::mouse_report(0, 5000, 5000, 0);
    crate::time::sleep_ms(100);
    check!(part(8, 10_000), "guitest part 8 again");
    let last = String::from(output(id).lines().filter(|l| l.starts_with("guitest cursor")).last().unwrap_or(""));
    let want = alloc::format!("guitest cursor {} {}", fb.w - 1, fb.h - 1);
    check!(last.trim() == want, "after +5000, +5000: {:?}, want {:?}", last, want);
    serial_println!("[GUI TEST] 9/12 huge movements: the cursor in the corners (0, 0) and ({}, {}), never off the screen PASS", fb.w - 1, fb.h - 1);

    // 10. Damage rectangles.
    check!(part(9, 30_000), "guitest part 9: {:?}", output(id));
    let line = String::from(output(id).lines().find(|l| l.starts_with("guitest damage:")).unwrap_or(""));
    let n = nums(&line);
    check!(n.len() == 5, "damage: {:?}", line);
    let (dx, dy, rects, full) = (n[0] as i32, n[1] as i32, n[2], n[4]);
    check!((1..=16).contains(&rects) && full == 1, "rectangles {} (want 1-16), full {} (want 1): {:?}", rects, full, line);
    for i in 0..20 {
        let (x, y) = (dx + 20 + (i % 5) * 230 + 2, dy + 20 + (i / 5) * 160 + 2);
        check!(fb.at(x, y) == YELLOW, "square {} at ({}, {}): {:#08x}", i, x, y, fb.at(x, y));
    }
    check!(fb.at(dx + 600, dy + 350) == BLUE, "D's content: {:#08x}", fb.at(dx + 600, dy + 350));
    serial_println!("[GUI TEST] 10/12 20 small damages: every square on the screen, {} rectangle(s) in the last frame (at most 16); more than half the screen - one full redraw PASS", rects);

    // 11. Keys dropped while guitest does not read (D, its newest window, has the focus).
    let _ = crate::fs::write_file("/tmp/gui-p11", b"");
    check!(wait_for(20_000, || exists("/tmp/gui-r11")), "guitest part 11 did not start: {:?}", output(id));
    for _ in 0..100 {
        crate::input::handle_key(KeyCode::J, true);
        crate::input::handle_key(KeyCode::J, false);
    }
    while crate::input::read_event().is_some() {}
    crate::time::sleep_ms(500);
    let _ = crate::fs::write_file("/tmp/gui-f11", b"");
    check!(wait_for(20_000, || exists("/tmp/gui-d11")), "guitest part 11: {:?}", output(id));
    let line = String::from(output(id).lines().find(|l| l.starts_with("guitest lost:")).unwrap_or(""));
    let n = nums(&line);
    check!(n.len() == 3 && n[0] > 0 && n[0] < 200 && n[1] >= 1 && n[2] >= 1, "keys {:?} (want 1-199 got, RELEASED at least once): {:?}", n, line);
    serial_println!("[GUI TEST] 11/12 {}: 200 key events while the program does not read - some dropped, RELEASED once there was room PASS", line.trim());

    // 12. The clock program.
    let _ = crate::fs::write_file("/tmp/gui-p12", b"");
    check!(wait_for(30_000, || output(id).lines().any(|l| l.starts_with("clock: window"))), "clock: no window: {:?}", output(id));
    let k = output(id).lines().find(|l| l.starts_with("clock: window")).map(nums).unwrap_or_default();
    check!(k.len() == 5, "clock's line: {:?}", output(id));
    let (kx, ky, kw) = (k[1] as i32, k[2] as i32, k[3] as i32);
    check!(wait_for(5000, || fb.at(kx + 3, ky + 3) == CLOCK_BACK), "clock's background: {:#08x}", fb.at(kx + 3, ky + 3));
    check!(wait_for(3000, || fb.at(kx + 19, ky + 120) == CLOCK_RIM && fb.at(kx + 145, ky + 28) == CLOCK_FACE), "clock's face: rim {:#08x} face {:#08x}", fb.at(kx + 19, ky + 120), fb.at(kx + 145, ky + 28));
    // The cross: the title bar's colour; red under the cursor, back when the cursor leaves.  Its
    // top-left corner (kx + kw - 17, ky - 17) is clear of the X and of the cursor (drawn right
    // and below its tip at kx + kw - 10, ky - 10).
    let (qx, qy) = (kx + kw - 17, ky - 17);
    let bar = fb.at(kx + 60, ky - TITLE_H + 1);
    check!(fb.at(qx, qy) == bar && bar == BAR, "clock's cross before the cursor: {:#08x} (the title bar {:#08x})", fb.at(qx, qy), bar);
    // windowd's cursor is in the bottom right corner since part 9.
    cur = (fb.w - 1, fb.h - 1);
    move_to(&mut cur, kx + kw - 10, ky - 10, 0);
    check!(wait_for(3000, || fb.at(qx, qy) == CLOSE_HOT), "clock's cross under the cursor: {:#08x} (want {:#08x})", fb.at(qx, qy), CLOSE_HOT);
    move_to(&mut cur, kx + kw - 10, ky + 40, 0);
    check!(wait_for(3000, || fb.at(qx, qy) == bar), "clock's cross after the cursor left: {:#08x} (want {:#08x})", fb.at(qx, qy), bar);
    move_to(&mut cur, kx + kw - 10, ky - 10, 0);
    check!(wait_for(3000, || fb.at(qx, qy) == CLOSE_HOT), "clock's cross under the cursor again: {:#08x}", fb.at(qx, qy));
    crate::input::mouse_report(1, 0, 0, 0);
    crate::input::mouse_report(0, 0, 0, 0);
    check!(wait_for(20_000, || exists("/tmp/gui-d12")), "guitest part 12: {:?}", output(id));
    let line = String::from(output(id).lines().find(|l| l.starts_with("guitest clock:")).unwrap_or(""));
    check!(line.trim() == "guitest clock: exit 0 windows 1", "clock after the click on its cross: {:?} (want exit 0, D left)", line);
    check!(wait_for(3000, || fb.at(kx + 145, ky + 28) != CLOCK_FACE), "clock's window still on the screen");
    serial_println!("[GUI TEST] 12/12 /bin/clock: its window drawn (background, rim, face); its cross red under the cursor, back when it left; the cross closed it - exit 0 PASS");

    // The events guitest got.
    check!(part(10, 10_000), "guitest end: {:?}", output(id));
    let r = wait_for(20_000, || sched::task_info(id).is_none());
    let out = output(id);
    let ev = String::from(out.lines().find(|l| l.starts_with("guitest events:")).unwrap_or(""));
    let e = nums(&ev);
    check!(r && e.len() == 6, "guitest events: {:?}", out);
    // A's buttons: the click (2) and the two-button part (4); the drag by the title bar sends none.
    check!(e[0] == 6 && e[1] >= 2 && e[3] == 0 && e[4] == 0 && e[5] == 0, "buttons / keys only to A: {:?}", ev);
    check!(out.contains(" b 1 pressed 1") && out.contains(" b 1 pressed 0") && !out.contains("ev button B"), "the right button to A: {:?}", out);
    check!(out.contains("ev key A usage 14 pressed 1 ch 107"), "the key K to A: {:?}", out);
    serial_println!("[GUI TEST] events: {} - buttons and keys only to the focused / clicked window", ev.trim());
    let (q, kd, md, read, _) = crate::guiinput::stats();
    serial_println!("[RESULT-GUI] ver={} size={}x{} present_full_us={} events_read={} queued={} dropped={}/{}", crate::shell::VERSION, fb.w, fb.h, screen::full_copy_us(), read, q, kd, md);
    cleanup();
    crate::selftest::pass();
}

pub fn inside(x: i32, y: i32, rx: i32, ry: i32, w: i32, h: i32) -> bool {
    x >= rx && y >= ry && x < rx + w && y < ry + h
}
