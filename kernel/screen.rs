// The screen for the graphical user interface – the SCREEN handle and screen_present.
// Design: docs/ARCHITECTURE.md, "Screen (SCREEN)"; the plan of the window service windowd.
//
// * The framebuffer stays the kernel's: nobody else maps it.  The window service draws the
//   whole desktop into an ordinary shared-memory buffer of its own and asks the kernel to copy
//   a rectangle of it to the screen (screen_present).  The kernel copies only while the GUI is
//   shown – while the console is shown a present changes nothing, so a hung or hostile service
//   cannot paint over the console, and there is no mapping to take back.
// * Which is shown – the console or the GUI – is switched by Ctrl+Alt+F1 / Ctrl+Alt+F2.  The
//   key may be seen in an interrupt (PS/2) or in usbd's input_inject: there it only records
//   the wish and wakes the `screen-switch` kernel task, which does the switch under the screen
//   lock.  An interrupt never waits for code it interrupted.
// * The screen lock is a sleeping lock, never taken in an interrupt; a present holds it from
//   checking the mode to the end of its copy, a switch holds it while it changes the mode and
//   redraws the console – so nothing of the GUI lands on the screen after the console was
//   drawn.  The copy runs with interrupts enabled (the mouse, the clock and a panic's halt
//   interrupt still arrive).
// * SCREEN handles: the kernel creates one for init (the root).  The root itself never
//   presents (ERROR_NOT_PERMITTED); init hands a copy to the service whose manifest says
//   `grant screen` (spawn_ex).  Every copy (spawn_ex, handle_dup) is a separate handle without
//   DUP – it cannot be copied further; there is no TRANSFER – it cannot be sent in a message.  The
//   first copy that presents becomes the owner; any other copy gets ERROR_BUSY while the owner
//   lives.  When the owner disappears (closed, or its process ended) the console comes back
//   and the next service may own the screen – a restarted service starts afresh.
// * The same handle reads the GUI input (guiinput.rs): while the GUI is shown, keys and the
//   mouse go to the owner's queue (screen_event, wait_many) instead of the console.  The
//   owner is the first copy that presents, reads or waits; a new owner starts with an empty
//   queue.
// * A kernel panic first stops the other processors (smp::halt_others), then takes the screen
//   back without the lock.
// * The framebuffer's address, size and format never change: they are read once from the
//   console at the start (init) and kept here, so present and screen_info never wait for the
//   console – it may be busy for a long time (redrawing the whole screen when it is shown
//   again), and a present that gave up then would fail a working window service.

use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};

use crate::sched::sync::{KMutex, WaitQueue};
use crate::serial_println;

/// Shown: the console (0) or the GUI (1).
const CONSOLE: u8 = 0;
const GUI: u8 = 1;
static MODE: AtomicU8 = AtomicU8::new(CONSOLE);

/// A switch asked for (NONE, CONSOLE + 1, GUI + 1) – set from any context, done by the task.
const NONE: u8 = 0;
static WISH: AtomicU8 = AtomicU8::new(NONE);
static WISH_WAIT: WaitQueue = WaitQueue::new();
/// Switches done (tests wait for the next one).
static SWITCHES: AtomicU64 = AtomicU64::new(0);
/// The switch task is taking a wish (set before it takes WISH, cleared after the switch):
/// presents wait for it instead of taking the lock first (see `present`).
static SWITCHING: AtomicBool = AtomicBool::new(false);
static SWITCH_DONE: WaitQueue = WaitQueue::new();
/// The longest a present waits for a switch (a stuck switch task must not stop the GUI).
const SWITCH_WAIT_MS: u64 = 2000;
/// Presents that waited for a switch (tests).
static PRESENTS_WAITED: AtomicU64 = AtomicU64::new(0);
static TASK: AtomicBool = AtomicBool::new(false);

/// Everything that writes to the framebuffer for the GUI or changes the mode.
static LOCK: KMutex = KMutex::new_named("screen");

/// Id of the SCREEN copy that owns the screen (0 = nobody).
static OWNER: AtomicU64 = AtomicU64::new(0);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

static PRESENTS: AtomicU64 = AtomicU64::new(0);
static HIDDEN_PRESENTS: AtomicU64 = AtomicU64::new(0);
static LAST_COPY_US: AtomicU64 = AtomicU64::new(0);
/// The last copy of the whole screen (µs) – the number that matters on a slow framebuffer.
static FULL_COPY_US: AtomicU64 = AtomicU64::new(0);

/// The framebuffer (init): address, width, height, stride in pixels, BGR; width 0 – none.
static FB_BASE: AtomicU64 = AtomicU64::new(0);
static FB_W: AtomicU64 = AtomicU64::new(0);
static FB_H: AtomicU64 = AtomicU64::new(0);
static FB_STRIDE: AtomicU64 = AtomicU64::new(0);
static FB_BGR: AtomicBool = AtomicBool::new(false);

/// The framebuffer kept by init – without the console's lock.
fn geometry() -> Option<(*mut u32, usize, usize, usize, bool)> {
    let w = FB_W.load(Ordering::Acquire) as usize;
    if w == 0 {
        return None;
    }
    Some((FB_BASE.load(Ordering::Relaxed) as *mut u32, w, FB_H.load(Ordering::Relaxed) as usize, FB_STRIDE.load(Ordering::Relaxed) as usize, FB_BGR.load(Ordering::Relaxed)))
}

/// screen_info out-structure: width, height, format (0 BGRX, 1 RGBX), flags (bit 0 the GUI is
/// shown, bit 1 this handle owns the screen, bit 2 somebody owns it).
pub const INFO_BYTES: usize = 16;
pub const FORMAT_BGRX: u64 = 0;
pub const FORMAT_RGBX: u64 = 1;
pub const FLAG_SHOWN: u64 = 1;
pub const FLAG_OWNER: u64 = 2;
pub const FLAG_TAKEN: u64 = 4;

/// screen_present's result: 0 copied, 1 the console is shown (nothing copied).
pub const PRESENT_HIDDEN: u64 = 1;

/// A SCREEN handle (Fd::Screen).  The root is the one the kernel creates for init.
pub struct ScreenEnd {
    pub id: u64,
    pub root: bool,
}

impl ScreenEnd {
    pub fn root() -> ScreenEnd {
        ScreenEnd { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), root: true }
    }
}

impl Clone for ScreenEnd {
    /// A copy (spawn_ex) is a separate handle – never a root.
    fn clone(&self) -> ScreenEnd {
        ScreenEnd { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), root: false }
    }
}

impl Drop for ScreenEnd {
    /// May run in any context (process exit, perhaps under the scheduler's locks): atomics
    /// only – the switch task sees the wish within SWITCH_POLL_MS.
    fn drop(&mut self) {
        // The mutant `noconsole` (tests/gui-mutants.sh): the console does not come back.
        if OWNER.compare_exchange(self.id, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok() && !cfg!(gui_mutant = "noconsole") {
            WISH.store(CONSOLE + 1, Ordering::SeqCst);
        }
    }
}

/// How often the switch task looks for a wish nobody woke it for (an owner's handle dropped).
const SWITCH_POLL_MS: u64 = 50;

/// Starts the switch task (after the scheduler).
pub fn init() {
    if crate::console::fb_size().is_none() {
        return;
    }
    // Nothing else draws yet: the console lets us in at once.
    let Some((base, w, h, stride, bgr)) = crate::console::with_framebuffer(|fb| fb.geometry()) else {
        serial_println!("[SCREEN] cannot read the framebuffer - no GUI on the screen");
        return;
    };
    FB_BASE.store(base as u64, Ordering::Relaxed);
    FB_H.store(h as u64, Ordering::Relaxed);
    FB_STRIDE.store(stride as u64, Ordering::Relaxed);
    FB_BGR.store(bgr, Ordering::Relaxed);
    FB_W.store(w as u64, Ordering::Release);
    if crate::sched::spawn("screen-switch", switch_task, 0).is_ok() {
        TASK.store(true, Ordering::SeqCst);
    } else {
        serial_println!("[SCREEN] cannot start the switch task - Ctrl+Alt+F1 / F2 do nothing");
    }
}

/// Ctrl+Alt+F1 (console) / Ctrl+Alt+F2 (GUI) – from the key path (an interrupt or usbd's
/// input_inject): only records the wish.  Returns true when the key was such a shortcut.
pub fn shortcut(key: crate::input::KeyCode, mods: crate::input::Modifiers) -> bool {
    if !(mods.ctrl() && mods.alt()) {
        return false;
    }
    match key {
        crate::input::KeyCode::F1 => request(CONSOLE),
        crate::input::KeyCode::F2 => request(GUI),
        _ => return false,
    }
    true
}

fn request(mode: u8) {
    WISH.store(mode + 1, Ordering::SeqCst);
    WISH_WAIT.wake_all();
}

fn switch_task(_: usize) {
    loop {
        WISH_WAIT.wait_until(|| WISH.load(Ordering::SeqCst) != NONE, Some(SWITCH_POLL_MS));
        if WISH.load(Ordering::SeqCst) == NONE {
            continue;
        }
        SWITCHING.store(true, Ordering::SeqCst);
        let wish = WISH.swap(NONE, Ordering::SeqCst);
        if wish != NONE {
            apply(wish - 1);
            SWITCHES.fetch_add(1, Ordering::SeqCst);
        }
        SWITCHING.store(false, Ordering::SeqCst);
        SWITCH_DONE.wake_all();
    }
}

/// Changes the mode under the screen lock (the switch task, or a test without the task).
fn apply(mode: u8) {
    let _g = LOCK.lock();
    if mode == GUI {
        if OWNER.load(Ordering::SeqCst) == 0 || MODE.load(Ordering::SeqCst) == GUI {
            return;
        }
        hide_console(true);
        MODE.store(GUI, Ordering::SeqCst);
        crate::guiinput::shown();
    } else {
        if MODE.load(Ordering::SeqCst) != CONSOLE {
            MODE.store(CONSOLE, Ordering::SeqCst);
            hide_console(false);
            crate::guiinput::hidden();
        }
        // Nobody owns the screen: nothing waits for the next owner.
        if OWNER.load(Ordering::SeqCst) == 0 {
            crate::guiinput::reset();
        }
    }
}

/// The console stops / starts drawing pixels (it keeps its text either way); showing it
/// redraws the whole screen from its text.
fn hide_console(hide: bool) {
    // The console is busy only for a moment (one line); try until it lets us in.
    for _ in 0..1000 {
        if crate::console::with_framebuffer(|fb| fb.set_hidden(hide)).is_some() {
            return;
        }
        crate::time::sleep_ms(1);
    }
    serial_println!("[SCREEN] the console did not let the switch in");
}

/// Whether the GUI is shown.
pub fn gui_shown() -> bool {
    MODE.load(Ordering::SeqCst) == GUI
}

/// Whether the copy `id` owns the screen / somebody does.
pub fn owner() -> u64 {
    OWNER.load(Ordering::SeqCst)
}

/// screen_info: the screen's size and format, the flags.
pub fn info(end: &ScreenEnd) -> Option<[u8; INFO_BYTES]> {
    let (w, h, bgr) = geometry().map(|g| (g.1, g.2, g.4))?;
    let owner = OWNER.load(Ordering::SeqCst);
    let mut flags = 0u64;
    if gui_shown() {
        flags |= FLAG_SHOWN;
    }
    if owner == end.id {
        flags |= FLAG_OWNER;
    }
    if owner != 0 {
        flags |= FLAG_TAKEN;
    }
    let mut out = [0u8; INFO_BYTES];
    out[0..4].copy_from_slice(&(w as u32).to_le_bytes());
    out[4..8].copy_from_slice(&(h as u32).to_le_bytes());
    out[8..12].copy_from_slice(&(if bgr { FORMAT_BGRX as u32 } else { FORMAT_RGBX as u32 }).to_le_bytes());
    out[12..16].copy_from_slice(&(flags as u32).to_le_bytes());
    Some(out)
}

/// The copy `end` owns the screen – it is the owner already, or becomes it now (the first
/// copy that presents, reads or waits).  ERROR_NOT_PERMITTED – the root; ERROR_BUSY – another
/// copy owns it.
pub fn claim(end: &ScreenEnd) -> Result<(), i64> {
    use crate::userspace::syscalls::{ERROR_BUSY, ERROR_NOT_PERMITTED};
    if end.root {
        return Err(ERROR_NOT_PERMITTED);
    }
    match OWNER.compare_exchange(0, end.id, Ordering::SeqCst, Ordering::SeqCst) {
        Ok(_) => {
            crate::guiinput::reset();
            Ok(())
        }
        Err(o) if o == end.id => Ok(()),
        Err(_) => Err(ERROR_BUSY),
    }
}

/// screen_event(screen, out, len): the next GUI input event (guiinput.rs), None – nothing
/// waiting.
pub fn event(end: &ScreenEnd) -> Result<Option<[u8; crate::guiinput::EVENT_LEN]>, i64> {
    claim(end)?;
    Ok(crate::guiinput::pop())
}

/// screen_present(screen, buf, x | y << 32, w | h << 32): copies the rectangle of the
/// caller's desktop buffer (BGRX8888, stride = screen width × 4) to the screen while the GUI
/// is shown.  Every check is done before anything is copied:
/// ERROR_NOT_PERMITTED – the root; ERROR_ACCESS_DENIED – a DMA buffer; ERROR_BUSY – another
/// copy owns the screen; ERROR_INVALID_ARGUMENT – the buffer smaller than the screen, a
/// rectangle past 2^32; ERROR_NO_DEVICE – no framebuffer.
pub fn present(end: &ScreenEnd, buf: &alloc::sync::Arc<crate::userspace::shm::ShmObj>, xy: u64, wh: u64) -> Result<u64, i64> {
    use crate::userspace::syscalls::{ERROR_ACCESS_DENIED, ERROR_INVALID_ARGUMENT, ERROR_NOT_PERMITTED, ERROR_NO_DEVICE};
    if end.root {
        return Err(ERROR_NOT_PERMITTED);
    }
    if buf.dma_phys().is_some() {
        return Err(ERROR_ACCESS_DENIED);
    }
    let Some((base, width, height, stride, bgr)) = geometry() else {
        return Err(ERROR_NO_DEVICE);
    };
    let (x, y) = (xy & 0xFFFF_FFFF, xy >> 32);
    let (w, h) = (wh & 0xFFFF_FFFF, wh >> 32);
    if x + w > u32::MAX as u64 || y + h > u32::MAX as u64 {
        return Err(ERROR_INVALID_ARGUMENT);
    }
    let (sw, sh) = (width as u64, height as u64);
    let need = sw.checked_mul(sh).and_then(|p| p.checked_mul(4)).ok_or(ERROR_INVALID_ARGUMENT)?;
    // The mutant `nosizecheck` (tests/gui-mutants.sh): a buffer smaller than the screen accepted.
    if buf.len() < need && !cfg!(gui_mutant = "nosizecheck") {
        return Err(ERROR_INVALID_ARGUMENT);
    }
    claim(end)?;
    // Clipped to the screen; empty – nothing to do.
    let x1 = (x + w).min(sw);
    let y1 = (y + h).min(sh);
    if x >= x1 || y >= y1 {
        return Ok(0);
    }
    PRESENTS.fetch_add(1, Ordering::Relaxed);
    // A switch asked for goes first. The lock lets whoever comes first in: an owner that
    // presents in a loop takes it again microseconds after letting it go, before the woken
    // switch task gets to run – so a busy machine could keep Ctrl+Alt+F1 waiting for seconds.
    if TASK.load(Ordering::SeqCst) && (WISH.load(Ordering::SeqCst) != NONE || SWITCHING.load(Ordering::SeqCst)) {
        PRESENTS_WAITED.fetch_add(1, Ordering::Relaxed);
        SWITCH_DONE.wait_until(|| WISH.load(Ordering::SeqCst) == NONE && !SWITCHING.load(Ordering::SeqCst), Some(SWITCH_WAIT_MS));
    }
    let _g = LOCK.lock();
    let hidden = MODE.load(Ordering::SeqCst) != GUI;
    if hidden {
        HIDDEN_PRESENTS.fetch_add(1, Ordering::Relaxed);
        // The mutant `presentshown` (tests/gui-mutants.sh): copied anyway (and still answered
        // "hidden") – only the pixels on the screen can tell.
        if !cfg!(gui_mutant = "presentshown") {
            return Ok(PRESENT_HIDDEN);
        }
    }
    let start = crate::arch::x86_64::clock::stamp();
    let frames = buf.frames();
    let row_bytes = (x1 - x) * 4;
    for row in y..y1 {
        // The source: this object's own frames only (never an address from the program).
        let mut src = (row * sw + x) * 4;
        let end_src = src + row_bytes;
        // SAFETY: row < height and x1 <= width – inside the framebuffer (mapped by the console).
        let mut dst = unsafe { base.add(row as usize * stride + x as usize) };
        while src < end_src {
            let page = (src / 4096) as usize;
            let off = src % 4096;
            let n = (4096 - off).min(end_src - src);
            let Some(&frame) = frames.get(page) else { break };
            let s = (crate::memory::phys_to_virt(frame) + off) as *const u32;
            for i in 0..(n / 4) as usize {
                // SAFETY: inside the frame (off + n <= 4096); dst inside the row (counted above).
                unsafe {
                    let p = core::ptr::read_volatile(s.add(i));
                    let v = if bgr { p & 0x00FF_FFFF } else { (p & 0x0000_FF00) | ((p & 0xFF) << 16) | ((p >> 16) & 0xFF) };
                    core::ptr::write_volatile(dst, v);
                    dst = dst.add(1);
                }
            }
            src += n;
        }
    }
    let us = crate::arch::x86_64::clock::elapsed_us(start);
    LAST_COPY_US.store(us, Ordering::Relaxed);
    if x == 0 && y == 0 && x1 == sw && y1 == sh {
        FULL_COPY_US.store(us, Ordering::Relaxed);
    }
    Ok(if hidden { PRESENT_HIDDEN } else { 0 })
}

/// A panic: the other processors are stopped already (smp::halt_others); the console comes
/// back without the lock (whoever held it is stopped).
pub fn panic_takeover() {
    MODE.store(CONSOLE, Ordering::SeqCst);
    crate::console::panic_show();
}

/// `sysinfo screen`.
pub fn describe() -> alloc::string::String {
    match geometry() {
        None => alloc::string::String::from("screen: none (serial console only)\n"),
        Some((_, w, h, _, bgr)) => {
            let (queued, keys, motion, read, resyncs) = crate::guiinput::stats();
            alloc::format!(
            "screen: {}x{} {}, shown: {}, owner: {}, presents: {} ({} while the console was shown), last copy {} us, whole screen {} us, switches: {}\ninput: {} queued, {} read, keys dropped {}, movement dropped {}, resyncs {}\n",
            w,
            h,
            if bgr { "BGRX" } else { "RGBX" },
            if gui_shown() { "GUI" } else { "console" },
            if owner() != 0 { "a service" } else { "none" },
            PRESENTS.load(Ordering::Relaxed),
            HIDDEN_PRESENTS.load(Ordering::Relaxed),
            LAST_COPY_US.load(Ordering::Relaxed),
            FULL_COPY_US.load(Ordering::Relaxed),
            SWITCHES.load(Ordering::Relaxed),
            queued,
            read,
            keys,
            motion,
            resyncs
        )
        }
    }
}

/// Self-test: asks for a switch and waits until the task did it (true – done).
#[cfg(selftest)]
pub fn switch_wait(gui: bool, ms: u64) -> bool {
    let before = SWITCHES.load(Ordering::SeqCst);
    request(if gui { GUI } else { CONSOLE });
    let end = crate::time::ticks() + ms;
    while SWITCHES.load(Ordering::SeqCst) == before {
        if crate::time::ticks() > end {
            return false;
        }
        crate::time::sleep_ms(1);
    }
    gui_shown() == gui
}

/// Self-test: switches done so far.
#[cfg(selftest)]
pub fn switches() -> u64 {
    SWITCHES.load(Ordering::SeqCst)
}

/// Self-test: how long the last copy of the whole screen took (µs).
#[cfg(selftest)]
pub fn full_copy_us() -> u64 {
    FULL_COPY_US.load(Ordering::Relaxed)
}

/// Self-test: presents that waited for a switch asked for.
#[cfg(selftest)]
pub fn presents_waited() -> u64 {
    PRESENTS_WAITED.load(Ordering::Relaxed)
}

/// Self-test: presents that got past their checks (they found the screen's size).
#[cfg(selftest)]
pub fn presents() -> u64 {
    PRESENTS.load(Ordering::Relaxed)
}

/// Self-test: whether the switch task runs.
#[cfg(selftest)]
pub fn task_running() -> bool {
    TASK.load(Ordering::SeqCst)
}
