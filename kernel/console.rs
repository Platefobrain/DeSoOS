// Kernel console.
//
// Output: all text goes to the serial port (terminal) and – after `init()` – to
// the framebuffer console.  All logs (`serial_println!`) pass through here,
// so they are also visible on the QEMU screen.
//
// Input: PS/2 keyboard (events from `input`) and bytes from the serial port
// (typing in a terminal).  Both sources are converted into a common `Key`.
// From serial we understand UTF-8 and the sequences ESC[A/B/C/D/H/F/3~ (arrows,
// Home, End, Delete), 0x7F/0x08 = Backspace, CR = Enter.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::arch::x86_64::interrupts::without_interrupts;
use crate::bootinfo::BootInfo;
use crate::drivers::fbcon::FbConsole;
use crate::drivers::serial;
use crate::input::{self, KeyCode};
use crate::sched::sync::WaitQueue;
use crate::serial_println;

static mut FB: Option<FbConsole> = None;
static FB_ADDRESS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// Columns of the screen console (0 = none).
static FB_COLS: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
// The framebuffer console is in the middle of drawing (e.g. an exception mid-way) –
// then we write to serial only.
static FB_BUSY: AtomicBool = AtomicBool::new(false);

/// Which CPU is drawing (number + 1) – the same CPU in the middle of drawing
/// (exception) gets None, another CPU waits briefly (the BKL used to guarantee
/// that only one CPU draws; now a process `write` runs without the BKL).
static FB_OWNER: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

fn with_fb<R>(f: impl FnOnce(&mut FbConsole) -> R) -> Option<R> {
    without_interrupts(|| {
        let me = crate::arch::x86_64::cpu::id() as u32 + 1;
        if FB_OWNER.load(Ordering::Relaxed) == me {
            return None;
        }
        let start = crate::arch::x86_64::clock::stamp();
        let mut n: u32 = 0;
        while FB_BUSY.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
            n = n.wrapping_add(1);
            if n % 64 == 0 {
                crate::arch::x86_64::tlb::poll_from_wait();
            }
            if n % 1024 == 0 && crate::arch::x86_64::clock::elapsed_us(start) > 50_000 {
                return None; // someone is in the middle of drawing – serial only
            }
        }
        FB_OWNER.store(me, Ordering::Relaxed);
        let result = unsafe { (*core::ptr::addr_of_mut!(FB)).as_mut().map(f) };
        FB_OWNER.store(0, Ordering::Relaxed);
        FB_BUSY.store(false, Ordering::Release);
        result
    })
}

/// Starts the framebuffer console (requires the heap and paging).
pub fn init(boot: &BootInfo) -> bool {
    if boot.framebuffer_addr == 0 || boot.width == 0 || boot.height == 0 {
        serial_println!("[CON] No framebuffer – console on serial only");
        return false;
    }

    let wc_pages = crate::memory::map_write_combining(boot.framebuffer_addr, boot.framebuffer_size);

    // The CPU sees the framebuffer through the direct map (WC set above).
    let Some(fb) = FbConsole::new(
        crate::memory::phys_to_virt(boot.framebuffer_addr),
        boot.width as usize,
        boot.height as usize,
        boot.stride as usize,
        boot.pixel_format,
    ) else {
        serial_println!(
            "[CON] Unsupported framebuffer (format {}) – console on serial only",
            boot.pixel_format
        );
        return false;
    };
    let (cols, rows) = (fb.cols, fb.rows);
    FB_ADDRESS.store(boot.framebuffer_addr, Ordering::Relaxed);
    FB_COLS.store(cols, Ordering::Relaxed);
    without_interrupts(|| unsafe {
        *core::ptr::addr_of_mut!(FB) = Some(fb);
    });

    serial_println!(
        "[CON] Framebuffer console {}x{} px at {:#x} -> {}x{} chars, {} ({} x 2 MiB write-combining)",
        boot.width,
        boot.height,
        boot.framebuffer_addr,
        cols,
        rows,
        if boot.pixel_format == 1 { "BGR" } else { "RGB" },
        wc_pages
    );
    true
}

/// Physical address of the framebuffer (0 = no screen console).
#[allow(dead_code)]
pub fn fb_address() -> u64 {
    FB_ADDRESS.load(Ordering::Relaxed)
}

/// The width the line editors draw for: the screen console's columns, or 80 on serial only
/// (a serial terminal does not report its size; the serial copy of a screen-wide line wraps).
pub fn columns() -> usize {
    match FB_COLS.load(Ordering::Relaxed) {
        0 => 80,
        c => c,
    }
}

/// Size of the screen console in characters (if present).
#[allow(dead_code)]
pub fn fb_size() -> Option<(usize, usize)> {
    with_fb(|fb| (fb.cols, fb.rows))
}

/// Access to the framebuffer console (tests / diagnostics).
#[allow(dead_code)]
pub fn with_framebuffer<R>(f: impl FnOnce(&mut FbConsole) -> R) -> Option<R> {
    with_fb(f)
}

/// A panic: the other processors are stopped (smp::halt_others), so whoever was drawing
/// will never finish – the console is taken without waiting and shown again (the GUI is
/// dropped from the screen, the report goes on the console).
pub fn panic_show() {
    without_interrupts(|| {
        FB_OWNER.store(0, Ordering::Relaxed);
        FB_BUSY.store(false, Ordering::Release);
    });
    with_fb(|fb| fb.set_hidden(false));
}

struct ConsoleWriter;

/// Whether the last printed character was '\n' (a background message then starts
/// right away, otherwise on a new line).
static AT_LINE_START: AtomicBool = AtomicBool::new(true);

impl Write for ConsoleWriter {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        serial::write_str(s);
        with_fb(|fb| fb.write_bytes(s.as_bytes()));
        if let Some(last) = s.chars().last() {
            AT_LINE_START.store(last == '\n', Ordering::Relaxed);
        }
        Ok(())
    }
}

// Output lock – a whole log line at once.  With multiple CPUs (BKL
// released on tick, sections without the BKL) two messages got interleaved mid-line
// (stress: "...(int3 at 0x40019[USER] process 13 ...").  A custom lock,
// not SpinLock: we also print while holding other locks (lockdep), in panic,
// NMI and watchdog reports.  The same CPU re-enters (interrupt /
// panic while printing), and a foreign CPU waits at most ~20 ms and writes
// anyway – logging must never hang the system.  Preemption is disabled
// for the duration of the line (the tick won't switch tasks or release the BKL mid-line).
static OUT_OWNER: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
const OUT_WAIT_US: u64 = 20_000;

/// `true` = acquired (release in `out_unlock`), `false` = already ours / taken over.
fn out_lock() -> bool {
    use crate::arch::x86_64::{clock, cpu};
    cpu::preempt_disable();
    let me = cpu::id() as u32 + 1;
    if OUT_OWNER.load(Ordering::Relaxed) == me {
        return false;
    }
    let start = clock::stamp();
    let mut n: u64 = 0;
    loop {
        if OUT_OWNER.compare_exchange_weak(0, me, Ordering::Acquire, Ordering::Relaxed).is_ok() {
            return true;
        }
        core::hint::spin_loop();
        n += 1;
        if n % 64 == 0 {
            crate::arch::x86_64::tlb::poll_from_wait();
        }
        if n % 1024 == 0 && (clock::elapsed_us(start) > OUT_WAIT_US || n > 100_000_000) {
            // The owner is stuck (e.g. waiting for the BKL that we hold) – write anyway.
            OUT_OWNER.store(me, Ordering::Release);
            return true;
        }
    }
}

fn out_unlock(took: bool) {
    if took {
        let me = crate::arch::x86_64::cpu::id() as u32 + 1;
        let _ = OUT_OWNER.compare_exchange(me, 0, Ordering::Release, Ordering::Relaxed);
    }
    crate::arch::x86_64::cpu::preempt_enable();
}

pub fn print_fmt(args: core::fmt::Arguments<'_>) {
    let t = out_lock();
    let _ = ConsoleWriter.write_fmt(args);
    out_unlock(t);
}

/// Log line (`serial_println!`): text + '\n' without interjections from other CPUs.  While the shell edits a
/// line, that line goes below the message (as in `write_from_process`).
pub fn print_line(args: core::fmt::Arguments<'_>) {
    // A copy, so nothing is held while drawing; no heap and no waiting – called from panics and NMIs too.
    let mut copy = [0u8; 1024];
    let n = edited_line(&mut copy);
    let line = core::str::from_utf8(&copy[..n]).unwrap_or("");
    let t = out_lock();
    if !line.is_empty() {
        let _ = ConsoleWriter.write_str("\r\x1b[K");
        AT_LINE_START.store(true, Ordering::Relaxed);
    }
    if AT_LINE_START.load(Ordering::Relaxed) {
        screen_stamp();
    }
    let _ = ConsoleWriter.write_fmt(args);
    let _ = ConsoleWriter.write_str("\n");
    if !line.is_empty() {
        let _ = ConsoleWriter.write_str(line);
    }
    out_unlock(t);
}

/// The edited line into `to`: its length, 0 – none (or it cannot be asked for here, or is too long).
fn edited_line(to: &mut [u8]) -> usize {
    if cfg!(install_mutant = "promptlost") {
        return 0;
    }
    match INPUT_LINE.try_lock().as_deref() {
        Some(Some(l)) if l.len() <= to.len() => {
            to[..l.len()].copy_from_slice(l.as_bytes());
            l.len()
        }
        _ => 0,
    }
}

/// On the screen only, before a kernel line: the time since the timer started, in seconds
/// with milliseconds, e.g. `[15.728] ` – how long each step of the start took, readable on a machine with no
/// serial port.  The serial copy (the log the tests read) stays without it.  No heap: called
/// from panics and watchdog reports too.
fn screen_stamp() {
    struct Buf {
        b: [u8; 24],
        n: usize,
    }
    impl Write for Buf {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let end = (self.n + s.len()).min(self.b.len());
            self.b[self.n..end].copy_from_slice(&s.as_bytes()[..end - self.n]);
            self.n = end;
            Ok(())
        }
    }
    let mut buf = Buf { b: [0; 24], n: 0 };
    let ms = crate::time::uptime_ms();
    let _ = write!(buf, "[{}.{:03}] ", ms / 1000, ms % 1000);
    with_fb(|fb| fb.write_bytes(&buf.b[..buf.n]));
}

#[allow(dead_code)]
pub fn write_str(s: &str) {
    let t = out_lock();
    let _ = ConsoleWriter.write_str(s);
    out_unlock(t);
}

// --- Background messages vs. the line being edited in the shell ---

/// The line the shell is currently editing (ready text to draw: prompt +
/// typed text + cursor position).  None = the shell is not waiting for keys.
/// SpinLock (not a sleeping Mutex) – `write` reads it without the BKL.
static INPUT_LINE: crate::sched::spin::IrqSpinLock<Option<alloc::string::String>> =
    crate::sched::spin::IrqSpinLock::new("input-line", crate::sched::spin::level::OUTPUT, None);

/// Shell: sets / clears the edited line (before and after waiting for a key).
pub fn set_input_line(line: Option<alloc::string::String>) {
    *INPUT_LINE.lock() = line;
}

/// INSTALL TEST: `f` while this CPU holds the edited line.
#[cfg(selftest)]
pub fn test_line_locked(f: impl FnOnce()) {
    let mut g = INPUT_LINE.lock();
    *g = Some(alloc::string::String::from("never shown"));
    f();
    *g = None;
}

/// Shell, before it waits for a key: sets the edited line, and draws it again if a message came between the
/// moment it was printed and now (the cursor is at the start of an empty line then).
pub fn wait_with_line(line: Option<alloc::string::String>) {
    let text = line.clone();
    set_input_line(line);
    if let Some(l) = text.filter(|l| !l.is_empty()) {
        let t = out_lock();
        if AT_LINE_START.load(Ordering::Relaxed) && !cfg!(install_mutant = "promptlost") {
            let _ = ConsoleWriter.write_str(&l);
        }
        out_unlock(t);
    }
}

/// Text of a background message: if the shell is editing a line – clear it, print
/// the message and redraw the prompt with the typed text (like readline).
pub fn compose_async(message: &str, line: Option<&str>) -> alloc::string::String {
    let mut s = alloc::string::String::new();
    if line.is_some() {
        s.push_str("\r\x1b[K");
    }
    s.push_str(message);
    s.push('\n');
    if let Some(l) = line {
        s.push_str(l);
    }
    s
}

/// Process output (write to fd 1/2).  When the shell happens to be editing a line
/// (process running in the background) – like a background message: line redrawn below the text.
pub fn write_from_process(text: &str) {
    let line = INPUT_LINE.lock().clone();
    match line {
        None => write_str(text),
        Some(l) => {
            let mut s = alloc::string::String::from("\r\x1b[K");
            s.push_str(text);
            if !text.ends_with('\n') {
                s.push('\n');
            }
            s.push_str(&l);
            write_str(&s);
        }
    }
}

// --- Foreground processes (Ctrl+C) ---

static FOREGROUND: [core::sync::atomic::AtomicU64; 16] = [const { core::sync::atomic::AtomicU64::new(0) }; 16];

/// Shell: foreground processes (Ctrl+C terminates them).
pub fn set_foreground(ids: &[u64]) {
    for (i, slot) in FOREGROUND.iter().enumerate() {
        slot.store(ids.get(i).copied().unwrap_or(0), Ordering::SeqCst);
    }
}

pub fn clear_foreground() {
    set_foreground(&[]);
}

// Foreground processes started by processes (user-space
// shell) – a stack: a shell inside a shell puts its child on top, Ctrl+C
// terminates only the topmost process (not e.g. the inner shell).
static FG_STACK: [core::sync::atomic::AtomicU64; 16] = [const { core::sync::atomic::AtomicU64::new(0) }; 16];

/// Changes of FG_STACK one at a time (all CPUs): a change reads the whole stack and writes it
/// back, so two at once could bring back an entry just removed.  Held only for those few
/// loads and stores, with interrupts off; nothing else is taken under it (no allocation).
/// Readers (Ctrl+C in the keyboard interrupt) do not take it – they see the stack before or
/// after a change, or for a moment an entry twice.
static FG_CHANGE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

fn fg_change<R>(f: impl FnOnce() -> R) -> R {
    crate::arch::x86_64::interrupts::without_interrupts(|| {
        while FG_CHANGE.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            core::hint::spin_loop();
        }
        let r = f();
        FG_CHANGE.store(false, Ordering::Release);
        r
    })
}

/// Pushes process `id` on top of the foreground stack (spawn with the FOREGROUND flag).
pub fn push_foreground(id: u64) {
    fg_change(|| {
        if let Some(slot) = FG_STACK.iter().find(|s| s.load(Ordering::SeqCst) == 0) {
            slot.store(id, Ordering::SeqCst);
        } else {
            // Stack full: replace the oldest entry (rare – 16 levels).
            for i in 0..FG_STACK.len() - 1 {
                FG_STACK[i].store(FG_STACK[i + 1].load(Ordering::SeqCst), Ordering::SeqCst);
            }
            FG_STACK[FG_STACK.len() - 1].store(id, Ordering::SeqCst);
        }
    });
}

/// Removes process `id` from the foreground (process exit / wait).
pub fn remove_foreground(id: u64) {
    if id == 0 {
        return;
    }
    fg_change(|| {
        let mut keep = [0u64; 16];
        let mut n = 0;
        for slot in FG_STACK.iter() {
            let v = slot.load(Ordering::SeqCst);
            if v != 0 && v != id {
                keep[n] = v;
                n += 1;
            }
        }
        for (slot, v) in FG_STACK.iter().zip(keep) {
            slot.store(v, Ordering::SeqCst);
        }
        for slot in FOREGROUND.iter() {
            let _ = slot.compare_exchange(id, 0, Ordering::SeqCst, Ordering::SeqCst);
        }
    });
}

/// Self-tests: takes every entry off the foreground stack (bottom first) – given back with
/// `foreground_restore`.
#[cfg(selftest)]
pub fn foreground_take() -> alloc::vec::Vec<u64> {
    let mut all = [0u64; 16];
    fg_change(|| {
        for (a, s) in all.iter_mut().zip(FG_STACK.iter()) {
            *a = s.swap(0, Ordering::SeqCst);
        }
    });
    all.into_iter().filter(|&v| v != 0).collect()
}

#[cfg(selftest)]
pub fn foreground_restore(ids: &[u64]) {
    for &id in ids {
        push_foreground(id);
    }
}

/// Process at the top of the foreground stack (0 = none).
#[allow(dead_code)]
pub fn top_foreground() -> u64 {
    FG_STACK.iter().map(|s| s.load(Ordering::SeqCst)).filter(|&v| v != 0).last().unwrap_or(0)
}

// --- Interruptible operations ---
//
// Ctrl+C stops one long operation (`desofs check` / `repair`)
// instead of ending its process.  The shell's own built-in commands run in the shell itself,
// which is not on the foreground stack, so without this Ctrl+C would not reach them.
//
// Read by the keyboard interrupt, so atomics only, one word per entry: `pid << 1 | stop`.
// The operation takes a free entry (0 -> pid << 1), Ctrl+C sets the stop bit only while the
// entry still is that pid's (compare_exchange), the end of the operation empties it – a stop
// never passes to another process or to the next operation.

static INTERRUPTIBLE: [core::sync::atomic::AtomicU64; 16] = [const { core::sync::atomic::AtomicU64::new(0) }; 16];

/// The process that last took a line from the console: an Enter from `readkey` (the user-space
/// shell's own line editor) or a line from `read(0)`.  Its process removes it when it ends;
/// process numbers never repeat.
static LINE_READER: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// The kernel shell's task (its built-in commands are stopped the same way).
static KERNEL_SHELL: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Operations started when every entry was taken (Ctrl+C not available for them) – `counters`.
pub static INTERRUPTIBLE_FULL: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn note_line_reader(pid: u64) {
    LINE_READER.store(pid, Ordering::SeqCst);
}

/// Process `pid` ends: it is no longer the line reader (only if it still is).
pub fn forget_line_reader(pid: u64) {
    let _ = LINE_READER.compare_exchange(pid, 0, Ordering::SeqCst, Ordering::SeqCst);
}

#[cfg_attr(not(selftest), allow(dead_code))]
pub fn line_reader() -> u64 {
    LINE_READER.load(Ordering::SeqCst)
}

#[cfg(selftest)]
pub fn kernel_shell() -> u64 {
    KERNEL_SHELL.load(Ordering::SeqCst)
}

pub fn set_kernel_shell(task: u64) {
    KERNEL_SHELL.store(task, Ordering::SeqCst);
}

/// An interruptible operation of task `pid`; None – every entry is taken (Ctrl+C is not
/// available for it; `kill` still is).
pub struct Interruptible {
    slot: usize,
    word: u64,
}

pub fn interruptible_begin(pid: u64) -> Option<Interruptible> {
    if pid == 0 || pid > u64::MAX >> 1 {
        return None;
    }
    let word = pid << 1;
    for (slot, e) in INTERRUPTIBLE.iter().enumerate() {
        if e.compare_exchange(0, word, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            return Some(Interruptible { slot, word });
        }
    }
    INTERRUPTIBLE_FULL.fetch_add(1, Ordering::SeqCst);
    None
}

impl Interruptible {
    /// Ctrl+C asked this operation to stop.
    pub fn stopped(&self) -> bool {
        INTERRUPTIBLE[self.slot].load(Ordering::SeqCst) == self.word | 1
    }
}

impl Drop for Interruptible {
    fn drop(&mut self) {
        INTERRUPTIBLE[self.slot].store(0, Ordering::SeqCst);
    }
}

/// Stops the interruptible operation of `pid`, if it has one; true – stopped.
fn stop_of(pid: u64) -> bool {
    if pid == 0 || pid > u64::MAX >> 1 {
        return false;
    }
    let word = pid << 1;
    INTERRUPTIBLE.iter().any(|e| e.compare_exchange(word, word | 1, Ordering::SeqCst, Ordering::SeqCst).is_ok() || e.load(Ordering::SeqCst) == word | 1)
}

/// From the keyboard / serial IRQ on Ctrl+C: returns `true` when the key was used (it goes
/// no further).  In this order:
/// 1. the top of the process stack (user-space shell's foreground child): its interruptible
///    operation is stopped (the process lives on), else the process is asked to end;
/// 2. an empty stack: the interruptible operation of the process that last took a line from
///    the console (the user-space shell running a built-in command);
/// 3. the group set by the kernel shell (`run n` = n processes); none – the kernel shell's
///    own interruptible operation.
/// A process in the background (neither the top of the stack nor the last line reader) is
/// never stopped by Ctrl+C.
pub fn interrupt_foreground() -> bool {
    let top = top_foreground();
    if top != 0 {
        if stop_of(top) || crate::sched::request_exit(top) {
            return true;
        }
    } else if stop_of(LINE_READER.load(Ordering::SeqCst)) {
        return true;
    }
    let mut any = false;
    for slot in FOREGROUND.iter() {
        let id = slot.load(Ordering::SeqCst);
        if id != 0 {
            crate::sched::request_exit(id);
            any = true;
        }
    }
    if !any && top == 0 && stop_of(KERNEL_SHELL.load(Ordering::SeqCst)) {
        return true;
    }
    any
}

/// Prints a message from another task without breaking the shell line.
/// Do not call from interrupts (lock).
pub fn print_async(args: core::fmt::Arguments<'_>) {
    let mut message = alloc::format!("{}", args);
    let line = INPUT_LINE.lock().clone();
    if line.is_none() && !AT_LINE_START.load(Ordering::Relaxed) {
        message.insert(0, '\n'); // e.g. a process interrupted in the middle of a line
    }
    write_str(&compose_async(&message, line.as_deref()));
}

/// Console as `fmt::Write` (for the shell).
pub fn writer() -> impl Write {
    ConsoleWriter
}

// --- Input ---

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Char(char),
    /// Ctrl + letter (lowercase), e.g. Ctrl('c').
    Ctrl(char),
    Enter,
    Backspace,
    Delete,
    Tab,
    Escape,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
}

/// Keyboard event -> Key (key presses only).
pub fn key_from_event(e: &input::KeyEvent) -> Option<Key> {
    if !e.pressed {
        return None;
    }
    let k = match e.key {
        KeyCode::Enter | KeyCode::KpEnter => Key::Enter,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Delete => Key::Delete,
        KeyCode::Tab => Key::Tab,
        KeyCode::Escape => Key::Escape,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        // Numeric keypad without Num Lock = navigation.
        KeyCode::Kp4 if !e.mods.num_lock() => Key::Left,
        KeyCode::Kp6 if !e.mods.num_lock() => Key::Right,
        KeyCode::Kp8 if !e.mods.num_lock() => Key::Up,
        KeyCode::Kp2 if !e.mods.num_lock() => Key::Down,
        KeyCode::Kp7 if !e.mods.num_lock() => Key::Home,
        KeyCode::Kp1 if !e.mods.num_lock() => Key::End,
        KeyCode::KpPeriod if !e.mods.num_lock() => Key::Delete,
        _ => match e.ch {
            Some(c) if (c as u32) >= 1 && (c as u32) <= 26 => Key::Ctrl((b'a' + c as u8 - 1) as char),
            Some(c) if (c as u32) >= 0x20 => Key::Char(c),
            _ => return None,
        },
    };
    Some(k)
}

/// Terminal (serial) byte decoder -> Key.
pub struct SerialDecoder {
    state: u8, // 0 = normal, 1 = after ESC, 2 = after ESC[
    param: u16,
    utf8: [u8; 4],
    utf8_len: usize,
    utf8_need: usize,
    last_cr: bool,
}

impl SerialDecoder {
    pub const fn new() -> Self {
        SerialDecoder { state: 0, param: 0, utf8: [0; 4], utf8_len: 0, utf8_need: 0, last_cr: false }
    }

    pub fn feed(&mut self, b: u8) -> Option<Key> {
        match self.state {
            1 => {
                if b == b'[' || b == b'O' {
                    self.state = 2;
                    self.param = 0;
                    return None;
                }
                self.state = 0;
                // ESC + something else: plain ESC, the character is dropped (rare)
                return Some(Key::Escape);
            }
            2 => {
                if b.is_ascii_digit() {
                    self.param = self.param.saturating_mul(10).saturating_add((b - b'0') as u16);
                    return None;
                }
                if b == b';' {
                    return None;
                }
                self.state = 0;
                return match b {
                    b'A' => Some(Key::Up),
                    b'B' => Some(Key::Down),
                    b'C' => Some(Key::Right),
                    b'D' => Some(Key::Left),
                    b'H' => Some(Key::Home),
                    b'F' => Some(Key::End),
                    b'~' => match self.param {
                        1 | 7 => Some(Key::Home),
                        4 | 8 => Some(Key::End),
                        3 => Some(Key::Delete),
                        _ => None,
                    },
                    _ => None,
                };
            }
            _ => {}
        }

        if self.utf8_need > 0 {
            if b & 0xC0 != 0x80 {
                self.utf8_need = 0;
                return Some(Key::Char('?'));
            }
            self.utf8[self.utf8_len] = b;
            self.utf8_len += 1;
            if self.utf8_len < self.utf8_need {
                return None;
            }
            self.utf8_need = 0;
            let c = core::str::from_utf8(&self.utf8[..self.utf8_len])
                .ok()
                .and_then(|s| s.chars().next())
                .unwrap_or('?');
            return Some(Key::Char(c));
        }

        let was_cr = core::mem::replace(&mut self.last_cr, false);
        match b {
            0x1B => {
                self.state = 1;
                None
            }
            b'\r' => {
                self.last_cr = true;
                Some(Key::Enter)
            }
            b'\n' => {
                // CR LF from the terminal = a single Enter
                if was_cr { None } else { Some(Key::Enter) }
            }
            0x7F | 0x08 => Some(Key::Backspace),
            b'\t' => Some(Key::Tab),
            0x01..=0x1A => Some(Key::Ctrl((b'a' + b - 1) as char)),
            0x20..=0x7E => Some(Key::Char(b as char)),
            0xC0..=0xDF | 0xE0..=0xEF | 0xF0..=0xF7 => {
                self.utf8[0] = b;
                self.utf8_len = 1;
                self.utf8_need = match b {
                    0xC0..=0xDF => 2,
                    0xE0..=0xEF => 3,
                    _ => 4,
                };
                None
            }
            _ => None,
        }
    }
}

static mut SERIAL_DECODER: SerialDecoder = SerialDecoder::new();

/// Kernel heap held by the screen's scrollback (0 without a framebuffer) – `counters`.
pub fn scrollback_bytes() -> usize {
    with_fb(|fb| fb.history_bytes()).unwrap_or(0)
}

/// Scrolls the console screen (scrollback) by `lines` lines back
/// (negative = forward).  Returns the new offset (0 = live).
pub fn scroll_view(lines: isize) -> usize {
    with_fb(|fb| fb.scroll_view(lines)).unwrap_or(0)
}

/// Scrolling the screen with the keyboard (handled by the console, the shell
/// does not see these keys):
///   Shift+↑ / Shift+↓       – by 1 line,
///   Shift+PgUp / Shift+PgDn – by a whole screen (as many lines as the console has).
fn scrollback_key(e: &input::KeyEvent) -> bool {
    if !e.mods.shift() {
        return false;
    }
    let page = || fb_size().map(|(_, rows)| rows.max(1) as isize).unwrap_or(0);
    // The numeric keypad too (8/2/9/3 = ↑/↓/PgUp/PgDn) – on some
    // laptops and keyboards PgUp exists only there.
    let lines = match e.key {
        KeyCode::Up | KeyCode::Kp8 => 1,
        KeyCode::Down | KeyCode::Kp2 => -1,
        KeyCode::PageUp | KeyCode::Kp9 => page(),
        KeyCode::PageDown | KeyCode::Kp3 => -page(),
        _ => return false,
    };
    if e.pressed {
        scroll_view(lines);
    }
    true
}

/// Lines scrolled per mouse wheel "notch".
const WHEEL_LINES: isize = 3;

/// Next key from the keyboard or serial (no waiting).  Along the way it
/// handles the mouse wheel (console scrolling).
pub fn poll_key() -> Option<Key> {
    let wheel = crate::drivers::mouse::take_wheel();
    if wheel != 0 {
        // dz < 0 = wheel away from the user = up = back.
        scroll_view(-(wheel as isize) * WHEEL_LINES);
    }
    while let Some(e) = input::read_event() {
        if scrollback_key(&e) {
            continue;
        }
        if let Some(k) = key_from_event(&e) {
            return Some(k);
        }
    }
    while let Some(b) = serial::read_byte() {
        // Decoder used only from kernel code (not from IRQs).
        let d = unsafe { &mut *core::ptr::addr_of_mut!(SERIAL_DECODER) };
        if let Some(k) = d.feed(b) {
            return Some(k);
        }
    }
    None
}

/// Tasks waiting for input (keyboard, serial, mouse wheel).
pub static INPUT_WAIT: WaitQueue = WaitQueue::new();

/// From input IRQ handlers: something new arrived.
pub fn wake_input() {
    INPUT_WAIT.wake_all();
}

pub fn input_pending() -> bool {
    input::has_events() || serial::has_input() || crate::drivers::mouse::has_wheel()
}

/// Waits for a key.  The task sleeps (other tasks run), woken by a
/// keyboard / serial / mouse interrupt.  Requires interrupts enabled.
pub fn wait_key() -> Key {
    loop {
        if let Some(k) = poll_key() {
            return k;
        }
        INPUT_WAIT.wait_until(input_pending, None);
    }
}
