// SCREEN TEST – the screen for the GUI (screen.rs): the SCREEN handle, screen_info,
// screen_present, the console / GUI switch (Ctrl+Alt+F1 / F2), the console coming back when
// the owner dies – only in builds with --cfg selftest.
//
//   1. the handles: the root (init's) never presents (ERROR_NOT_PERMITTED); init's copy for
//      `init test /bin/screentest rights` – kind SCREEN, WRITE only, cannot be copied, passed
//      to a child or sent; screen_info's size = the framebuffer's; the gate (a channel in place
//      of SCREEN or of the buffer); the first present while the console is shown – nothing
//      on the screen, the copy owns it; a DMA buffer refused (ERROR_ACCESS_DENIED)
//   2. drawing (`screentest draw`): a present while the console is shown changes no pixel;
//      Ctrl+Alt+F2 (through input::handle_key, the path of PS/2 and usbd) shows the GUI; the
//      pattern on the screen pixel for pixel (format converted, the unused byte not copied),
//      a rectangle past the corner clipped; a buffer one page too small, a rectangle past
//      2^32, a buffer without MAP_READ – refused, not one of their pixels on the screen;
//      a second copy while the owner lives – ERROR_BUSY; a kernel log line while the GUI is
//      shown writes no pixel
//   3. the switch while the owner presents the whole screen in a loop: first the console
//      held busy for 80 ms (as while it redraws the whole screen on a slow machine) – the
//      presents go on, the owner lives (present never waits for the console); then 200 times Ctrl+Alt+F1
//      then Ctrl+Alt+F2 – after every switch to the console not one pixel of the GUI (checked
//      right away and again 2 ms later: nothing of the GUI after the console was drawn)
//      Then 20 times Ctrl+Alt+F1 from the QEMU monitor (sendkey – a real keyboard: usb-kbd
//      through usbd, or PS/2) while the copying goes on – the console every time, no hang
//   4. the owner killed – the console comes back by itself (drawn anew, no pixel of the GUI),
//      nobody owns the screen; Ctrl+Alt+F2 without an owner stays on the console;
//      `screentest again` – a new copy owns the screen (not ERROR_BUSY)
//   5. the GUI input queue's rules (guiinput.rs, driven directly): 1000 movements merge into
//      one event (the sums exact); movement – button – movement stays three events; movement
//      and the wheel fill only 192 slots (the next dropped), keys and buttons take the 64
//      reserved; a press that found the queue full – its repeats and its release never come;
//      a delivered key's release still fits the reserve; a release that finds even the
//      reserve full – SYNC first, the pending keys gone, no lone release, a key held through
//      it gives no release, the next press comes normally; autorepeat flagged; a release of a
//      key pressed while the console was shown – nothing; HIDDEN empties the queue
//   6. the input through the handle (`screentest events`): wait_many makes the copy the
//      owner, Ctrl+Alt+F2 – SHOWN first; a key (HID usage, character), a button, movement
//      with the button held, its release and the wheel – in order, in the window service's
//      directions, none in the console's queue; movement from the QEMU monitor (mouse_move –
//      the PS/2 mouse, or usb-mouse through usbd); the root cannot read (ERROR_NOT_PERMITTED)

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
            serial_println!("[SCREEN TEST] FAIL: {}", format_args!($($msg)*));
            cleanup();
            return;
        }
    };
}

fn wait_for(ms: u64, cond: impl Fn() -> bool) -> bool {
    let end = ticks() + ms;
    while !cond() {
        if ticks() > end {
            return false;
        }
        crate::time::sleep_ms(1);
    }
    true
}

fn finish(id: TaskId, ms: u64) -> Option<(ExitKind, String)> {
    if !wait_for(ms, || sched::task_info(id).is_none()) {
        let _ = sched::request_exit(id);
        return None;
    }
    let kind = exit_info(id)?.kind;
    Some((kind, String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned()))
}

/// `init test /bin/screentest <case>` with the handles init gets at boot (SCREEN in slot 8).
fn start(case: &str) -> Option<TaskId> {
    let opts = SpawnOptions { stdin: Some(Vec::new()), capture: true, hw_root: true, sysctl: true, input: true, blk: true, settime: true, screen: true, ..SpawnOptions::default() };
    exec("/bin/init", &["init", "test", "/bin/screentest", case], "/", &opts).ok()
}

const FILES: [&str; 5] = ["/tmp/screen-hidden", "/tmp/screen-drawn", "/tmp/screen-go", "/tmp/screen-looping", "/tmp/screen-owned"];

fn cleanup() {
    for f in FILES {
        let _ = crate::fs::remove(f);
    }
    if let Some(t) = sched::tasks().into_iter().find(|t| t.name == "screentest") {
        let _ = sched::request_exit(t.id);
    }
    // Back to the console whatever happened.
    if screen::gui_shown() {
        let _ = screen::switch_wait(false, 2000);
    }
}

/// The framebuffer, read directly (the test only reads).
#[derive(Clone, Copy)]
struct Fb {
    base: usize,
    w: usize,
    h: usize,
    stride: usize,
    bgr: bool,
}

impl Fb {
    fn get() -> Option<Fb> {
        crate::console::with_framebuffer(|f| {
            let (b, w, h, s, bgr) = f.geometry();
            Fb { base: b as usize, w, h, stride: s, bgr }
        })
    }
    fn px(&self, x: usize, y: usize) -> u32 {
        // SAFETY: x < w, y < h – inside the framebuffer the console mapped.
        unsafe { core::ptr::read_volatile((self.base as *const u32).add(y * self.stride + x)) }
    }
    fn red(&self, p: u32) -> u32 {
        if self.bgr { (p >> 16) & 0xFF } else { p & 0xFF }
    }
    /// What screentest's pattern() becomes on this screen.
    fn want(&self, x: usize, y: usize) -> u32 {
        let p = 0x81_00_00 | (((x as u32) & 0xFF) << 8) | ((y as u32) & 0xFF);
        if self.bgr { p } else { ((p & 0xFF) << 16) | (p & 0xFF00) | ((p >> 16) & 0xFF) }
    }
    /// Pixels of the GUI's patterns (red 0x81 – screentest's, red 0x42 – the refused ones) in
    /// every `step`-th row.
    fn gui_pixels(&self, step: usize) -> (usize, usize) {
        let (mut gui, mut wrong) = (0, 0);
        let mut y = 0;
        while y < self.h {
            for x in 0..self.w {
                match self.red(self.px(x, y)) {
                    0x81 => gui += 1,
                    0x42 => wrong += 1,
                    _ => {}
                }
            }
            y += step;
        }
        (gui, wrong)
    }
    /// Pixels that differ from the pattern (the whole screen).
    fn mismatches(&self) -> (usize, Option<(usize, usize, u32)>) {
        let (mut n, mut first) = (0, None);
        for y in 0..self.h {
            for x in 0..self.w {
                let p = self.px(x, y);
                if p != self.want(x, y) {
                    n += 1;
                    if first.is_none() {
                        first = Some((x, y, p));
                    }
                }
            }
        }
        (n, first)
    }
}

/// Ctrl+Alt+F1 (console) / F2 (GUI) through the key path; true – the switch task did it.
/// The last press: (switches before, after, ms it took) – for a failure message.
static PRESS: [core::sync::atomic::AtomicU64; 3] = [const { core::sync::atomic::AtomicU64::new(0) }; 3];

/// The end of `init test`'s output (what screentest printed, init's lines after it).
fn output_tail(init: TaskId) -> String {
    let out = String::from_utf8_lossy(&captured_output(init).unwrap_or_default()).into_owned();
    let out = out.trim();
    let mut from = out.len().saturating_sub(400);
    while !out.is_char_boundary(from) {
        from += 1;
    }
    String::from(&out[from..])
}

/// The screentest program itself (`init` is its parent: the task `start` returns).
fn drawer(init: Option<TaskId>) -> String {
    let Some(init) = init else { return String::from("no drawing program") };
    match sched::tasks().into_iter().find(|t| t.name == "screentest") {
        Some(t) => alloc::format!("screentest alive ({:?})", t.state),
        None => alloc::format!(
            "screentest gone, init {}; output {:?}",
            match sched::task_info(init) {
                Some(t) => alloc::format!("alive ({:?})", t.state),
                None => alloc::format!("ended ({:?})", exit_info(init).map(|e| e.kind)),
            },
            output_tail(init)
        ),
    }
}

/// The state behind a failed switch: the last press, the screen, the owner program.
fn state(draw: Option<TaskId>) -> String {
    use core::sync::atomic::Ordering::SeqCst;
    let drawer = drawer(draw);
    alloc::format!(
        "switches {} -> {} in {} ms (limit 2000), now {}; owner {}, GUI shown {}, switch task running {}; {}",
        PRESS[0].load(SeqCst),
        PRESS[1].load(SeqCst),
        PRESS[2].load(SeqCst),
        screen::switches(),
        screen::owner(),
        screen::gui_shown(),
        screen::task_running(),
        drawer
    )
}

fn press(gui: bool) -> bool {
    let before = screen::switches();
    let t0 = crate::arch::x86_64::clock::stamp();
    let f = if gui { KeyCode::F2 } else { KeyCode::F1 };
    crate::input::handle_key(KeyCode::LeftCtrl, true);
    crate::input::handle_key(KeyCode::LeftAlt, true);
    crate::input::handle_key(f, true);
    crate::input::handle_key(f, false);
    crate::input::handle_key(KeyCode::LeftAlt, false);
    crate::input::handle_key(KeyCode::LeftCtrl, false);
    // Nobody reads the console's key queue during the self-tests: leave it as it was.
    while crate::input::read_event().is_some() {}
    let ok = wait_for(2000, || screen::switches() != before);
    use core::sync::atomic::Ordering::SeqCst;
    PRESS[0].store(before, SeqCst);
    PRESS[1].store(screen::switches(), SeqCst);
    PRESS[2].store(crate::arch::x86_64::clock::elapsed_us(t0) / 1000, SeqCst);
    ok
}

pub fn self_test() {
    serial_println!("[SCREEN TEST] Starting screen (GUI) tests...");
    crate::selftest::begin();
    cleanup();
    let Some(fb) = Fb::get() else {
        serial_println!("[SCREEN TEST] FAIL: no framebuffer");
        return;
    };
    check!(screen::task_running(), "the screen-switch task is not running");
    check!(!screen::gui_shown() && screen::owner() == 0, "the screen is not free at the start");

    // 1. The handles.
    let root = screen::ScreenEnd::root();
    let obj = crate::userspace::shm::ShmObj::new((fb.w * fb.h * 4) as u64);
    check!(obj.is_ok(), "no memory for a screen buffer");
    let obj = obj.unwrap();
    check!(screen::present(&root, &obj, 0, 0x10 | 0x10 << 32) == Err(crate::userspace::syscalls::ERROR_NOT_PERMITTED), "the root presented");
    let copy = root.clone();
    if let Ok(dma) = crate::userspace::shm::ShmObj::new_dma(4096, u64::MAX) {
        check!(screen::present(&copy, &dma, 0, 0x10 | 0x10 << 32) == Err(crate::userspace::syscalls::ERROR_ACCESS_DENIED), "a DMA buffer was taken");
    }
    check!(screen::owner() == 0, "a refused present took the screen");
    drop(copy);
    let id = start("rights");
    check!(id.is_some(), "cannot start init test /bin/screentest rights");
    let r = finish(id.unwrap(), 60_000);
    check!(r.is_some(), "screentest rights did not finish");
    let (kind, out) = r.unwrap();
    let info = alloc::format!("screentest info: {}x{} format {} flags 0", fb.w, fb.h, if fb.bgr { screen::FORMAT_BGRX } else { screen::FORMAT_RGBX });
    check!(kind == ExitKind::Exit(0) && out.contains("screentest rights:") && out.contains(&info), "screentest rights: {:?} {:?} (want {:?})", kind, out.trim(), info);
    check!(wait_for(2000, || screen::owner() == 0) && !screen::gui_shown(), "the screen still owned after screentest rights ended");
    let line = String::from(out.lines().find(|l| l.starts_with("screentest rights:")).unwrap_or("").trim());
    serial_println!("[SCREEN TEST] 1/6 handles: the root never presents, a DMA buffer refused; {}; {} PASS", info, line);

    // 2. Drawing.
    let (gui0, _) = fb.gui_pixels(1);
    check!(gui0 == 0, "{} pixels of the pattern on the screen before the test", gui0);
    let id = start("draw");
    check!(id.is_some(), "cannot start init test /bin/screentest draw");
    let id = id.unwrap();
    check!(wait_for(30_000, || crate::fs::stat("/tmp/screen-hidden").is_ok()), "screentest draw: no first present ({:?})", captured_output(id).map(|o| String::from_utf8_lossy(&o).into_owned()));
    let (gui, wrong) = fb.gui_pixels(1);
    check!(gui == 0 && wrong == 0, "a present while the console was shown changed {} pixels", gui + wrong);
    check!(screen::owner() != 0, "the first present did not take the screen");
    // A second copy while the owner lives.
    let second = screen::ScreenEnd::root().clone();
    check!(screen::present(&second, &obj, 0, 0x10 | 0x10 << 32) == Err(crate::userspace::syscalls::ERROR_BUSY), "a second copy presented while the owner lives");
    drop(second);
    check!(press(true) && screen::gui_shown(), "Ctrl+Alt+F2 did not show the GUI: {}", state(Some(id)));
    check!(wait_for(30_000, || crate::fs::stat("/tmp/screen-drawn").is_ok()), "screentest draw: not drawn ({:?})", captured_output(id).map(|o| String::from_utf8_lossy(&o).into_owned()));
    let (bad, first) = fb.mismatches();
    check!(bad == 0, "{} pixels differ from the pattern (first {:?})", bad, first);
    serial_println!("[SCREEN TEST] (this line is written while the GUI is shown - not on the screen)");
    let (bad2, first2) = fb.mismatches();
    check!(bad2 == 0, "the console wrote {} pixels while the GUI was shown (first {:?})", bad2, first2);
    let us = screen::full_copy_us();
    serial_println!(
        "[SCREEN TEST] 2/6 drawing: a present while the console is shown changed no pixel; Ctrl+Alt+F2 showed the GUI; {}x{} pixel for pixel (unused byte not copied, the corner clipped); a buffer one page too small, a rectangle past 2^32, no MAP_READ refused - none of their pixels; a second copy ERROR_BUSY; a log line wrote no pixel; whole screen {} us PASS",
        fb.w,
        fb.h,
        us
    );

    // 3. The switch while the owner presents in a loop.
    let _ = crate::fs::write_file("/tmp/screen-go", b"");
    check!(wait_for(10_000, || crate::fs::stat("/tmp/screen-looping").is_ok()), "screentest draw: no loop");
    // The console busy for 80 ms – longer than anybody waits for it (50 ms) – while the owner
    // presents: present must not need the console (a window service would fail otherwise).
    let st = sched::tasks().into_iter().find(|t| t.name == "screentest").map(|t| t.id);
    check!(st.is_some(), "screentest draw: no process ({})", drawer(Some(id)));
    let p0 = screen::presents();
    let held = crate::console::with_framebuffer(|_| {
        let t = crate::arch::x86_64::clock::stamp();
        while crate::arch::x86_64::clock::elapsed_us(t) < 80_000 {
            core::hint::spin_loop();
            crate::arch::x86_64::tlb::poll_from_wait();
        }
    });
    let p1 = screen::presents();
    crate::time::sleep_ms(20);
    check!(held.is_some(), "the console did not let the test in");
    let alive = st.and_then(sched::task_info).is_some();
    check!(
        p1 > p0 && alive && screen::owner() != 0 && screen::gui_shown(),
        "the console busy for 80 ms: presents {} -> {}, owner {}, GUI shown {}; {}",
        p0,
        p1,
        screen::owner(),
        screen::gui_shown(),
        drawer(Some(id))
    );
    let busy = p1 - p0;
    let t0 = ticks();
    let mut seen_gui = 0usize;
    for round in 0..200 {
        check!(press(false) && !screen::gui_shown(), "round {}: Ctrl+Alt+F1 did not show the console: {}", round, state(Some(id)));
        let (g, w) = fb.gui_pixels(64);
        crate::time::sleep_ms(2);
        let (g2, w2) = fb.gui_pixels(64);
        check!(g + w + g2 + w2 == 0, "round {}: {} / {} pixels of the GUI after the console was drawn", round, g + w, g2 + w2);
        check!(press(true) && screen::gui_shown(), "round {}: Ctrl+Alt+F2 did not show the GUI: {}", round, state(Some(id)));
        if round % 50 == 0 {
            crate::time::sleep_ms(20);
            seen_gui += fb.gui_pixels(64).0;
        }
    }
    check!(seen_gui > 0, "the GUI never reached the screen between the switches");
    let ms = ticks() - t0;
    // Ctrl+Alt+F1 from a real keyboard (the QEMU monitor; tests/qemu-hotplug.py).  usbd may
    // still be starting its keyboard – the first one is given 15 s.
    let mut real = 0;
    for round in 0..20 {
        check!(screen::gui_shown(), "round {}: the GUI is not shown before sendkey", round);
        let limit = if round == 0 { 15_000 } else { 3000 };
        let t = ticks();
        let mut ok = false;
        while ticks() - t < limit && !ok {
            serial_println!("[HOTPLUG] sendkey ctrl-alt-f1");
            ok = wait_for(if round == 0 { 1500 } else { limit }, || !screen::gui_shown());
        }
        check!(ok, "round {}: Ctrl+Alt+F1 from the QEMU monitor did not show the console (is qemu-hotplug.py running?)", round);
        crate::time::sleep_ms(2);
        let (g, w) = fb.gui_pixels(64);
        check!(g + w == 0, "sendkey round {}: {} pixels of the GUI after the console was drawn", round, g + w);
        real += 1;
        check!(press(true) && screen::gui_shown(), "sendkey round {}: Ctrl+Alt+F2 did not show the GUI: {}", round, state(Some(id)));
    }
    serial_println!("[SCREEN TEST] 3/6 the console busy for 80 ms: {} presents meanwhile, the owner alive; 200 switches while the owner presents the whole screen in a loop: no pixel of the GUI after the console was drawn (checked at once and 2 ms later), {} ms, {} presents waited for a switch; {} times Ctrl+Alt+F1 from the QEMU monitor during the copying - the console each time PASS", busy, ms, screen::presents_waited(), real);

    // 4. The owner killed (screentest itself – init then ends the test by itself).
    let victim = sched::tasks().into_iter().find(|t| t.name == "screentest" && t.user);
    check!(victim.as_ref().map(|t| sched::request_exit(t.id)).unwrap_or(false), "cannot kill screentest");
    check!(wait_for(5000, || screen::owner() == 0 && !screen::gui_shown()), "the console did not come back when the owner was killed (owner {}, GUI {})", screen::owner(), screen::gui_shown());
    let _ = wait_for(5000, || sched::task_info(id).is_none());
    let hidden = crate::console::with_framebuffer(|f| f.is_hidden()).unwrap_or(true);
    let (g, w) = fb.gui_pixels(1);
    check!(!hidden && g + w == 0, "the console was not drawn anew ({} pixels of the GUI, hidden {})", g + w, hidden);
    check!(press(true) && !screen::gui_shown(), "Ctrl+Alt+F2 without an owner showed the GUI");
    let id = start("again");
    check!(id.is_some(), "cannot start init test /bin/screentest again");
    let r = finish(id.unwrap(), 60_000);
    check!(r.is_some(), "screentest again did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("screentest again: ok"), "screentest again: {:?} {:?}", kind, out.trim());
    check!(wait_for(2000, || screen::owner() == 0), "the screen still owned after screentest again ended");
    serial_println!("[SCREEN TEST] 4/6 the owner killed: the console came back by itself, drawn anew; Ctrl+Alt+F2 without an owner stays on the console; a new copy owns the screen PASS");

    // 5. The queue's rules.
    if let Err(e) = queue_rules() {
        check!(false, "{}", e);
    }
    serial_println!("[SCREEN TEST] 5/6 the input queue: 1000 movements in one event; movement-button-movement three events; movement only in 192 slots, keys in the 64 reserved; a dropped press - no repeat, no release; a delivered release fits the reserve; resync - SYNC first, pending keys gone, no lone release, a held key gives no release, the next press normal; autorepeat flagged; a console-time release ignored; HIDDEN empties the queue PASS");

    // 6. The input through the handle.
    check!(screen::event(&root) == Err(crate::userspace::syscalls::ERROR_NOT_PERMITTED), "the root read an event");
    let id = start("events");
    check!(id.is_some(), "cannot start init test /bin/screentest events");
    let id = id.unwrap();
    check!(wait_for(30_000, || crate::fs::stat("/tmp/screen-owned").is_ok()), "screentest events: not the owner ({:?})", captured_output(id).map(|o| String::from_utf8_lossy(&o).into_owned()));
    check!(press(true) && screen::gui_shown(), "Ctrl+Alt+F2 did not show the GUI for screentest events");
    let console_before = crate::input::pending();
    crate::time::sleep_ms(50);
    use crate::input::{handle_key, mouse_report};
    handle_key(KeyCode::A, true);
    handle_key(KeyCode::A, false);
    mouse_report(1, 0, 0, 0);
    mouse_report(1, 5, -3, 0);
    mouse_report(0, 0, 0, 0);
    mouse_report(0, 0, 0, 2);
    crate::time::sleep_ms(50);
    let console_after = crate::input::pending();
    serial_println!("[HOTPLUG] mouse_move 7 3");
    crate::time::sleep_ms(1000);
    handle_key(KeyCode::Escape, true);
    handle_key(KeyCode::Escape, false);
    let r = finish(id, 30_000);
    check!(r.is_some(), "screentest events did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("screentest events:"), "screentest events: {:?} {:?}", kind, out.trim());
    check!(console_after == console_before, "the console's queue got {} events while the GUI was shown", console_after as i64 - console_before as i64);
    let evs: Vec<&str> = out.lines().filter(|l| l.starts_with("ev ")).map(|l| l.trim()).collect();
    let want = [
        "ev 6 0 0 0 0 0 0 0",   // SHOWN (counters 0)
        "ev 1 1 4 97 0 0 0 0",  // A pressed, 'a'
        "ev 1 0 4 0 0 0 0 0",   // A released
        "ev 2 1 0 0 0 0 0 1",   // left pressed
        "ev 3 0 0 0 5 -3 0 1",  // movement with the left held
        "ev 2 0 0 0 0 0 0 0",   // left released
        "ev 4 0 0 0 0 0 -2 0",  // wheel 2 down -> -2
    ];
    check!(evs.len() >= want.len() + 1, "screentest events: {} events {:?}", evs.len(), evs);
    for (i, w) in want.iter().enumerate() {
        check!(evs[i] == *w, "event {}: {:?}, want {:?} (all: {:?})", i, evs[i], w, evs);
    }
    // QEMU's movement: everything between the wheel and Escape.
    let (mut qx, mut qy) = (0i32, 0i32);
    for l in &evs[want.len()..] {
        let f: Vec<i32> = l.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
        if f.len() == 8 && f[0] == 3 {
            qx += f[4];
            qy += f[5];
        }
    }
    check!(qx > 0 && qy > 0, "no movement from the QEMU monitor (mouse_move 7 3): dx {} dy {} ({:?})", qx, qy, evs);
    check!(evs.last().map_or(false, |l| l.starts_with("ev 1 1 41 ")), "the last event is not Escape: {:?}", evs.last());
    check!(wait_for(2000, || screen::owner() == 0 && !screen::gui_shown()), "screentest events ended, the screen still owned or the GUI shown");
    let (_, keys_dropped, motion_dropped, read, _) = crate::guiinput::stats();
    serial_println!(
        "[SCREEN TEST] 6/6 the input through the handle: SHOWN first, key (HID usage, character), button, movement with the button held, release, wheel - in order, none in the console's queue; QEMU mouse_move: dx {} dy {}; the root cannot read; {} events read, dropped {} / {} PASS",
        qx,
        qy,
        read,
        keys_dropped,
        motion_dropped
    );
    serial_println!("[RESULT-SCREEN] ver={} size={}x{} present_full_us={} switches_ms={}", crate::shell::VERSION, fb.w, fb.h, us, ms);
    cleanup();
    crate::selftest::pass();
}

/// SCREEN TEST 5: guiinput.rs driven directly (nobody owns the screen, nothing else reads).
fn queue_rules() -> Result<(), String> {
    use crate::guiinput as g;
    use alloc::format;
    let take = || -> Vec<[u8; 16]> {
        let mut v = Vec::new();
        while let Some(e) = g::pop() {
            v.push(e);
        }
        v
    };
    let i16_at = |e: &[u8; 16], o: usize| i16::from_le_bytes([e[o], e[o + 1]]);
    if screen::owner() != 0 {
        return Err(String::from("the screen is owned - the queue test needs it free"));
    }
    g::reset();
    // 1000 movements merge.
    for _ in 0..1000 {
        g::mouse(0, 1, 2, 0);
    }
    let v = take();
    if v.len() != 1 || v[0][0] != g::MOTION || i16_at(&v[0], 4) != 1000 || i16_at(&v[0], 6) != 2000 {
        return Err(format!("1000 movements: {} events, first {:?}", v.len(), v.first()));
    }
    // Saturation at i16.
    for _ in 0..400 {
        g::mouse(0, 100, -100, 0);
    }
    let v = take();
    if v.len() != 1 || i16_at(&v[0], 4) != i16::MAX || i16_at(&v[0], 6) != i16::MIN {
        return Err(format!("saturation: {:?}", v));
    }
    // Movement – button – movement.
    g::mouse(0, 3, 0, 0);
    g::mouse(1, 0, 0, 0);
    g::mouse(1, 4, 0, 0);
    g::mouse(0, 0, 0, 0);
    let v = take();
    let kinds: Vec<u8> = v.iter().map(|e| e[0]).collect();
    if kinds != [g::MOTION, g::BUTTON, g::MOTION, g::BUTTON] || v[1][1] != g::PRESSED || v[2][10] != 1 || v[3][1] != 0 {
        return Err(format!("movement-button-movement: {:?}", v));
    }
    // 192 slots for movement / the wheel (alternating – nothing merges); then movement after
    // the last wheel event cannot merge and finds no slot – dropped; the wheel still merges
    // into the wheel event right before it (no slot needed).
    let (_, _, md0, _, _) = g::stats();
    for i in 0..192 {
        if i % 2 == 0 {
            g::mouse(0, 1, 0, 0);
        } else {
            g::mouse(0, 0, 0, 1);
        }
    }
    for _ in 0..8 {
        g::mouse(0, 1, 0, 0);
    }
    g::mouse(0, 0, 0, 5);
    let (q, _, md1, _, _) = g::stats();
    if q != 192 || md1 - md0 != 8 {
        return Err(format!("movement filled {} slots, {} dropped (want 192, 8)", q, md1 - md0));
    }
    // Keys take the reserve: B delivered, then 62 others, then A dropped (queue full at 255 +
    // B's release fits the last slot).
    let (_, kd0, _, _, _) = g::stats();
    g::key(0x05, true, 'b' as u32, 0);
    for u in 0x10..0x10 + 62u8 {
        g::key(u, true, 0, 0);
    }
    g::key(0x04, true, 'a' as u32, 0); // the 256th – fits
    let (q, _, _, _, _) = g::stats();
    if q != 256 {
        return Err(format!("keys in the reserve: {} queued (want 256)", q));
    }
    g::key(0x06, true, 'c' as u32, 0); // C: dropped
    g::key(0x06, true, 'c' as u32, 0); // its repeat: skipped
    g::mouse(0, 1, 0, 0); // movement: no room
    let (_, kd1, _, _, _) = g::stats();
    if kd1 - kd0 != 2 {
        return Err(format!("C dropped: keys_dropped +{} (want 2)", kd1 - kd0));
    }
    let v = take();
    if v.len() != 256 || v[192][0] != g::KEY || v[192][2] != 0x05 || v[255][2] != 0x04 {
        return Err(format!("the full queue: {} events", v.len()));
    }
    if v[191][0] != g::WHEEL || i16_at(&v[191], 8) != 6 {
        return Err(format!("the wheel did not merge into the full queue's last wheel event: {:?}", v[191]));
    }
    g::key(0x06, false, 0, 0); // C's release – never delivered its press: nothing
    if !take().is_empty() {
        return Err(String::from("a dropped key's release came"));
    }
    // B's release: delivered, fits.
    g::key(0x05, false, 0, 0);
    let v = take();
    if v.len() != 1 || v[0][2] != 0x05 || v[0][1] != 0 {
        return Err(format!("B's release: {:?}", v));
    }
    // A delivered and held, D delivered and held; fill everything; A's release -> resync.
    for u in 0x10..0x10 + 62u8 {
        g::key(u, false, 0, 0);
    }
    let _ = take();
    g::reset();
    g::key(0x04, true, 'a' as u32, 0);
    g::key(0x07, true, 'd' as u32, 0);
    for i in 0..190 {
        g::mouse(0, if i % 2 == 0 { 1 } else { 0 }, 0, if i % 2 == 0 { 0 } else { 1 });
    }
    for u in 0x20..0x20 + 64u8 {
        g::key(u, true, 0, 0);
    }
    let (q, _, _, _, _) = g::stats();
    if q != 256 {
        return Err(format!("before the resync: {} queued (want 256)", q));
    }
    g::key(0x04, false, 0, 0); // A's release: no room even in the reserve
    g::key(0x08, true, 0, 0); // E during the resync: refused
    let v = take();
    if v.first().map(|e| e[0]) != Some(g::SYNC) {
        return Err(format!("the first event after the resync: {:?}", v.first()));
    }
    if v.iter().skip(1).any(|e| e[0] == g::KEY || e[0] == g::BUTTON) || v.len() != 191 {
        return Err(format!("after SYNC: {} events, keys left {}", v.len(), v.iter().skip(1).filter(|e| e[0] == g::KEY).count()));
    }
    g::key(0x07, false, 0, 0); // D held through the resync: no release
    if !take().is_empty() {
        return Err(String::from("a key held through the resync gave a release"));
    }
    g::key(0x08, true, 'e' as u32, 0);
    g::key(0x08, true, 'e' as u32, 0);
    let v = take();
    if v.len() != 2 || v[0][2] != 0x08 || v[0][1] != g::PRESSED || v[1][1] != g::PRESSED | g::REPEAT {
        return Err(format!("presses after the resync: {:?}", v));
    }
    g::key(0x09, false, 0, 0); // pressed while the console was shown: nothing
    if !take().is_empty() {
        return Err(String::from("a release of a key pressed in the console came"));
    }
    // HIDDEN: the queue thrown away, the notice first.
    g::mouse(0, 1, 1, 0);
    g::hidden();
    let v = take();
    if v.len() != 1 || v[0][0] != g::HIDDEN {
        return Err(format!("after HIDDEN: {:?}", v));
    }
    g::key(0x08, false, 0, 0); // E was delivered before HIDDEN: forgotten
    if !take().is_empty() {
        return Err(String::from("a release after HIDDEN came"));
    }
    g::reset();
    Ok(())
}
