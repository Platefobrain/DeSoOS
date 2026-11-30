// libdeso::screen – The screen for the GUI (ABI 1.1): the SCREEN handle's calls – the screen's
// size, drawing (present) and the GUI input (events).  Only the window service holds a SCREEN
// copy (init's `grant screen`); programs draw in windows instead.

#[allow(unused_imports)]
use crate::*;

/// SYS_SCREEN_INFO's answer (syscall 62).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScreenInfo {
    /// Pixels.
    pub width: u32,
    pub height: u32,
    /// SCREEN_BGRX / SCREEN_RGBX – what the screen is (the desktop buffer is always BGRX).
    pub format: u32,
    /// SCREEN_SHOWN, SCREEN_OWNER, SCREEN_TAKEN.
    pub flags: u32,
}

impl ScreenInfo {
    /// The GUI is on the screen now (not the console).
    pub fn shown(&self) -> bool {
        self.flags as u64 & SCREEN_SHOWN != 0
    }
    /// This handle owns the screen (it presented first).
    pub fn owner(&self) -> bool {
        self.flags as u64 & SCREEN_OWNER != 0
    }
    /// Some handle owns the screen.
    pub fn taken(&self) -> bool {
        self.flags as u64 & SCREEN_TAKEN != 0
    }
    /// Bytes of a desktop buffer for this screen (width × height × 4).
    pub fn buffer_bytes(&self) -> u64 {
        self.width as u64 * self.height as u64 * 4
    }
    pub fn parse(b: &[u8; SCREEN_INFO_LEN]) -> ScreenInfo {
        let at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        ScreenInfo { width: at(0), height: at(4), format: at(8), flags: at(12) }
    }
}

/// The raw call: writes into `buf` (of any length – the kernel wants at least 16).
pub fn screen_info_raw(h: u64, buf: u64, len: u64) -> i64 {
    syscall3(SYS_SCREEN_INFO, h, buf, len)
}

/// The screen's size, format and flags.
pub fn screen_info(h: u64) -> Result<ScreenInfo, i64> {
    let mut b = [0u8; SCREEN_INFO_LEN];
    let r = screen_info_raw(h, b.as_mut_ptr() as u64, b.len() as u64);
    if r < 0 {
        return Err(r);
    }
    Ok(ScreenInfo::parse(&b))
}

/// One GUI input event (syscall 64, 16 bytes – docs/abi/SYSCALLS.md, SYS_SCREEN_EVENT).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GuiEvent {
    /// GUI_KEY, GUI_BUTTON, GUI_MOTION, GUI_WHEEL, GUI_SYNC, GUI_SHOWN, GUI_HIDDEN.
    pub kind: u8,
    /// GUI_PRESSED, GUI_REPEAT.
    pub flags: u8,
    /// A key's HID usage (page 7) / a button's number (0 left, 1 right, 2 middle).
    pub code: u16,
    /// A key's character (0 none).
    pub ch: u32,
    pub dx: i16,
    pub dy: i16,
    pub wheel: i16,
    pub mods: u16,
    /// The mouse buttons held (bit 0 left, 1 right, 2 middle).
    pub buttons: u8,
    /// ms since boot.
    pub time: u32,
    /// GUI_SYNC / GUI_SHOWN / GUI_HIDDEN: keys and movement the kernel had to drop.
    pub keys_dropped: u32,
    pub motion_dropped: u32,
}

impl GuiEvent {
    pub fn pressed(&self) -> bool {
        self.flags as u64 & GUI_PRESSED != 0
    }
    pub fn parse(b: &[u8; GUI_EVENT_LEN]) -> GuiEvent {
        let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let kind = b[0];
        let notice = matches!(kind as u64, GUI_SYNC | GUI_SHOWN | GUI_HIDDEN);
        let key = kind as u64 == GUI_KEY;
        GuiEvent {
            kind,
            flags: b[1],
            code: u16_at(2),
            ch: if key { u32_at(4) } else { 0 },
            dx: if key || notice { 0 } else { u16_at(4) as i16 },
            dy: if key || notice { 0 } else { u16_at(6) as i16 },
            wheel: if key || notice { 0 } else { u16_at(8) as i16 },
            mods: if key { u16_at(8) } else { 0 },
            buttons: b[10],
            time: u32_at(12),
            keys_dropped: if notice { u32_at(4) } else { 0 },
            motion_dropped: if notice { u32_at(8) } else { 0 },
        }
    }
}

/// The raw call: writes into `buf` (the kernel wants at least 16 bytes).
pub fn screen_event_raw(h: u64, buf: u64, len: u64) -> i64 {
    syscall3(SYS_SCREEN_EVENT, h, buf, len)
}

/// The next GUI input event: Ok(None) – nothing waiting (wait_many with W_READABLE on the
/// SCREEN handle waits for one).
pub fn screen_event(h: u64) -> Result<Option<GuiEvent>, i64> {
    let mut b = [0u8; GUI_EVENT_LEN];
    let r = screen_event_raw(h, b.as_mut_ptr() as u64, b.len() as u64);
    if r == ERROR_WOULD_BLOCK {
        return Ok(None);
    }
    if r < 0 {
        return Err(r);
    }
    Ok(Some(GuiEvent::parse(&b)))
}

/// Copies the rectangle (x, y, w, h) of the desktop buffer `buf` (SHM, BGRX, stride = screen
/// width × 4) to the screen (syscall 63).  Ok(false) – copied; Ok(true) – the console is shown,
/// nothing copied (SCREEN_HIDDEN).
pub fn screen_present(h: u64, buf: u64, x: u32, y: u32, w: u32, hgt: u32) -> Result<bool, i64> {
    let r = syscall6(SYS_SCREEN_PRESENT, h, buf, x as u64 | (y as u64) << 32, w as u64 | (hgt as u64) << 32, 0, 0);
    if r < 0 {
        return Err(r);
    }
    Ok(r as u64 == SCREEN_HIDDEN)
}
