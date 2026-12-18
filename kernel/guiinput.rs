// GUI input – the kernel's own queue of keyboard and mouse events for the window service.
// Design: docs/ARCHITECTURE.md, "Screen (SCREEN)"; read through the SCREEN handle
// (screen_event, wait_many) – only by the copy that owns the screen (screen.rs).
//
// While the GUI is shown, keys, mouse buttons, the wheel and mouse movement go here instead of
// to the console.  The queue never makes a producer wait (events come from the PS/2 interrupt
// and from usbd's input_inject) and is never allowed to lose a key in a way that leaves the
// window service with a key "stuck down":
//
// * 256 slots; movement and the wheel may use 192 of them – the last 64 are kept for keys and
//   mouse buttons only.  Movement merges with the event right before it if that is movement
//   with the same buttons (dx, dy added, saturated at i16); the wheel merges with a wheel event
//   right before it.  A button change is its own event, never merged.  Movement or the wheel
//   that cannot merge and finds the 192 slots taken is dropped (motion_dropped).
// * Three states per key / button: down (seen by the kernel), delivered (its press went into
//   this queue, its release not yet) and dropped (its press found the queue full).  A press of
//   a dropped key (autorepeat) is skipped; its release is skipped and clears the state – the
//   window service never gets a release without a press.  A release of a key pressed while
//   the console was shown is skipped too.
// * resync: a release of a delivered key that finds even the reserve full sets a flag (not an
//   event – it cannot fail to fit).  The pending key and button events are thrown away, no
//   key or button goes in until the flag is read; the next read returns a SYNC event first
//   ("treat every key and button as released", with the counters), and only then the kernel
//   forgets what it delivered – keys still held count as pressed before (their releases are
//   skipped).
// * SHOWN / HIDDEN – the console / GUI switch: a notice read before anything else.  Hiding
//   throws the queue and both key maps away (the window service treats every key as
//   released on HIDDEN).
//
// Event, 16 bytes little-endian: [0] kind (GUI_KEY, GUI_BUTTON, GUI_MOTION, GUI_WHEEL,
// GUI_SYNC, GUI_SHOWN, GUI_HIDDEN), [1] flags (GUI_PRESSED, GUI_REPEAT), [2..4] the key's HID
// usage (page 7) / the button's number (0 left, 1 right, 2 middle), [4..8] the key's
// character (u32, 0 none) / dx, dy (i16, right and down positive), [8..10] the modifiers
// (u16) / the wheel (i16, away from the user positive), [10] the buttons held, [12..16] the
// time (ms since boot, u32).  SYNC / SHOWN / HIDDEN: [4..8] keys dropped, [8..12] movement
// dropped (u32, saturated).

use core::sync::atomic::{AtomicU64, Ordering};

use crate::sched::spin::{level, IrqSpinLock};
use crate::userspace::waitset::Observers;

pub const EVENT_LEN: usize = 16;
pub const KEY: u8 = 1;
pub const BUTTON: u8 = 2;
pub const MOTION: u8 = 3;
pub const WHEEL: u8 = 4;
pub const SYNC: u8 = 5;
pub const SHOWN: u8 = 6;
pub const HIDDEN: u8 = 7;
pub const PRESSED: u8 = 1;
pub const REPEAT: u8 = 2;

const SLOTS: usize = 256;
/// Slots movement and the wheel may use (the rest is for keys and buttons).
const NORMAL: usize = 192;

type Ev = [u8; EVENT_LEN];

struct Queue {
    ev: [Ev; SLOTS],
    head: usize,
    len: usize,
    /// Keys (256 HID usages) and buttons (8): delivered / dropped.
    key_delivered: [u64; 4],
    key_dropped: [u64; 4],
    btn_delivered: u8,
    btn_dropped: u8,
    /// The buttons last reported by the mouse (to see changes).
    buttons: u8,
    resync: bool,
    /// SHOWN / HIDDEN waiting to be read (0 none).
    notice: u8,
    keys_dropped: u64,
    motion_dropped: u64,
}

static Q: IrqSpinLock<Queue> = IrqSpinLock::new(
    "gui-input",
    level::GUI_INPUT,
    Queue {
        ev: [[0; EVENT_LEN]; SLOTS],
        head: 0,
        len: 0,
        key_delivered: [0; 4],
        key_dropped: [0; 4],
        btn_delivered: 0,
        btn_dropped: 0,
        buttons: 0,
        resync: false,
        notice: 0,
        keys_dropped: 0,
        motion_dropped: 0,
    },
);
static OBSERVERS: Observers = Observers::new();
/// Events read and resyncs done (sysinfo screen, tests).
static READ: AtomicU64 = AtomicU64::new(0);
static RESYNCS: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u32 {
    crate::time::ticks() as u32
}

fn bit(map: &[u64; 4], k: u8) -> bool {
    map[(k / 64) as usize] & (1 << (k % 64)) != 0
}

fn set(map: &mut [u64; 4], k: u8, on: bool) {
    if on {
        map[(k / 64) as usize] |= 1 << (k % 64);
    } else {
        map[(k / 64) as usize] &= !(1 << (k % 64));
    }
}

impl Queue {
    fn at(&mut self, i: usize) -> &mut Ev {
        let k = (self.head + i) % SLOTS;
        &mut self.ev[k]
    }

    fn push(&mut self, e: Ev) {
        let k = (self.head + self.len) % SLOTS;
        self.ev[k] = e;
        self.len += 1;
    }

    /// A key or a button: any free slot (the reserve too).
    fn push_important(&mut self, e: Ev) -> bool {
        if self.len >= SLOTS {
            return false;
        }
        self.push(e);
        true
    }

    /// Movement / the wheel: merged with the event right before it, or one of the 192 slots.
    fn push_motion(&mut self, e: Ev) -> bool {
        if self.len > 0 {
            let last = self.len - 1;
            let l = self.at(last);
            let same = l[0] == e[0] && (e[0] == WHEEL || l[10] == e[10]);
            if same {
                for off in [4usize, 6, 8] {
                    let a = i16::from_le_bytes([l[off], l[off + 1]]);
                    let b = i16::from_le_bytes([e[off], e[off + 1]]);
                    l[off..off + 2].copy_from_slice(&a.saturating_add(b).to_le_bytes());
                }
                l[12..16].copy_from_slice(&e[12..16]);
                return true;
            }
        }
        if self.len >= NORMAL {
            self.motion_dropped += 1;
            return false;
        }
        self.push(e);
        true
    }

    /// resync: the pending keys and buttons thrown away (movement kept, in order).
    fn purge_keys(&mut self) {
        let mut kept = 0;
        for i in 0..self.len {
            let e = *self.at(i);
            if e[0] != KEY && e[0] != BUTTON {
                *self.at(kept) = e;
                kept += 1;
            }
        }
        self.len = kept;
    }

    fn clear_maps(&mut self) {
        self.key_delivered = [0; 4];
        self.key_dropped = [0; 4];
        self.btn_delivered = 0;
        self.btn_dropped = 0;
    }

    fn counters(&self, kind: u8) -> Ev {
        let mut e = [0u8; EVENT_LEN];
        e[0] = kind;
        e[4..8].copy_from_slice(&(self.keys_dropped.min(u32::MAX as u64) as u32).to_le_bytes());
        e[8..12].copy_from_slice(&(self.motion_dropped.min(u32::MAX as u64) as u32).to_le_bytes());
        e[12..16].copy_from_slice(&now_ms().to_le_bytes());
        e
    }

    /// A press / release of key `k` (or button `k` with `button`).  Returns whether the queue
    /// changed.
    fn key_or_button(&mut self, button: bool, k: u8, pressed: bool, e: Ev) -> bool {
        let (delivered, dropped) = if button {
            (self.btn_delivered & (1 << k) != 0, self.btn_dropped & (1 << k) != 0)
        } else {
            (bit(&self.key_delivered, k), bit(&self.key_dropped, k))
        };
        let mark = |q: &mut Queue, delivered_now: Option<bool>, dropped_now: Option<bool>| {
            if button {
                if let Some(d) = delivered_now {
                    q.btn_delivered = if d { q.btn_delivered | 1 << k } else { q.btn_delivered & !(1 << k) };
                }
                if let Some(d) = dropped_now {
                    q.btn_dropped = if d { q.btn_dropped | 1 << k } else { q.btn_dropped & !(1 << k) };
                }
            } else {
                if let Some(d) = delivered_now {
                    set(&mut q.key_delivered, k, d);
                }
                if let Some(d) = dropped_now {
                    set(&mut q.key_dropped, k, d);
                }
            }
        };
        if pressed {
            if self.resync || dropped {
                // Until the SYNC is read nothing goes in; a dropped key's repeats stay out.
                self.keys_dropped += 1;
                return false;
            }
            let mut e = e;
            if delivered {
                e[1] |= REPEAT;
            }
            if self.push_important(e) {
                mark(self, Some(true), None);
                true
            } else {
                mark(self, None, Some(true));
                self.keys_dropped += 1;
                false
            }
        } else {
            if dropped {
                mark(self, None, Some(false));
                return false;
            }
            if !delivered || self.resync {
                return false;
            }
            if self.push_important(e) {
                mark(self, Some(false), None);
                true
            } else {
                // Not even the reserve: the window service is told to forget every key.
                self.keys_dropped += 1;
                self.resync = true;
                self.purge_keys();
                RESYNCS.fetch_add(1, Ordering::Relaxed);
                true
            }
        }
    }
}

fn changed(yes: bool) {
    if yes {
        OBSERVERS.notify();
    }
}

/// A key while the GUI is shown (input::handle_key): HID usage, press / release, its
/// character and the modifiers.
pub fn key(usage: u8, pressed: bool, ch: u32, mods: u16) {
    let mut e = [0u8; EVENT_LEN];
    e[0] = KEY;
    e[1] = if pressed { PRESSED } else { 0 };
    e[2..4].copy_from_slice(&(usage as u16).to_le_bytes());
    e[4..8].copy_from_slice(&ch.to_le_bytes());
    e[8..10].copy_from_slice(&mods.to_le_bytes());
    e[12..16].copy_from_slice(&now_ms().to_le_bytes());
    let c = {
        let mut q = Q.lock();
        e[10] = q.buttons;
        q.key_or_button(false, usage, pressed, e)
    };
    changed(c);
}

/// A mouse report while the GUI is shown: the buttons held now (bit 0 left, 1 right, 2
/// middle), movement (right / down positive) and the wheel (away from the user positive).
/// Button changes first (each its own event), then movement, then the wheel.
pub fn mouse(buttons: u8, dx: i32, dy: i32, wheel: i32) {
    let t = now_ms().to_le_bytes();
    let c = {
        let mut q = Q.lock();
        let mut c = false;
        let old = q.buttons;
        for b in 0..8u8 {
            let m = 1u8 << b;
            if (old ^ buttons) & m == 0 {
                continue;
            }
            let pressed = buttons & m != 0;
            q.buttons ^= m;
            let mut e = [0u8; EVENT_LEN];
            e[0] = BUTTON;
            e[1] = if pressed { PRESSED } else { 0 };
            e[2] = b;
            e[10] = q.buttons;
            e[12..16].copy_from_slice(&t);
            c |= q.key_or_button(true, b, pressed, e);
        }
        let clamp = |v: i32| v.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        if dx != 0 || dy != 0 {
            let mut e = [0u8; EVENT_LEN];
            e[0] = MOTION;
            e[4..6].copy_from_slice(&clamp(dx).to_le_bytes());
            e[6..8].copy_from_slice(&clamp(dy).to_le_bytes());
            e[10] = q.buttons;
            e[12..16].copy_from_slice(&t);
            c |= q.push_motion(e);
        }
        if wheel != 0 {
            let mut e = [0u8; EVENT_LEN];
            e[0] = WHEEL;
            e[8..10].copy_from_slice(&clamp(wheel).to_le_bytes());
            e[10] = q.buttons;
            e[12..16].copy_from_slice(&t);
            c |= q.push_motion(e);
        }
        c
    };
    changed(c);
}

/// The GUI was shown (the switch task).
pub fn shown() {
    {
        let mut q = Q.lock();
        q.notice = SHOWN;
    }
    changed(true);
}

/// The console was shown: the queue and the key maps thrown away, HIDDEN for the reader.
pub fn hidden() {
    {
        let mut q = Q.lock();
        q.len = 0;
        q.head = 0;
        q.clear_maps();
        q.resync = false;
        q.notice = HIDDEN;
    }
    changed(true);
}

/// A new owner (or none): nothing of the previous one is kept – an empty queue, no notice,
/// the counters from zero.
pub fn reset() {
    let mut q = Q.lock();
    q.len = 0;
    q.head = 0;
    q.clear_maps();
    q.resync = false;
    q.notice = 0;
    q.keys_dropped = 0;
    q.motion_dropped = 0;
}

/// The next event: a notice, then SYNC, then the queue.
pub fn pop() -> Option<Ev> {
    let mut q = Q.lock();
    let e = if q.notice != 0 {
        let n = q.notice;
        q.notice = 0;
        q.counters(n)
    } else if q.resync {
        q.resync = false;
        q.clear_maps();
        q.counters(SYNC)
    } else if q.len > 0 {
        let e = q.ev[q.head];
        q.head = (q.head + 1) % SLOTS;
        q.len -= 1;
        e
    } else {
        return None;
    };
    READ.fetch_add(1, Ordering::Relaxed);
    Some(e)
}

/// Whether a read would return something (wait_many).
pub fn readable() -> bool {
    let q = Q.lock();
    q.notice != 0 || q.resync || q.len > 0
}

pub fn observers() -> &'static Observers {
    &OBSERVERS
}

/// (queued, keys dropped, movement dropped, events read, resyncs) – sysinfo screen, tests.
pub fn stats() -> (usize, u64, u64, u64, u64) {
    let q = Q.lock();
    (q.len, q.keys_dropped, q.motion_dropped, READ.load(Ordering::Relaxed), RESYNCS.load(Ordering::Relaxed))
}
