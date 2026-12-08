// screentest – SCREEN TEST from a program: the SCREEN handle and its two calls (screen_info,
// screen_present).  Run by the kernel's SCREEN TEST as `init test /bin/screentest <case>`;
// init gives it a SCREEN copy in slot 9 (GUI_SCREEN), as it gives one to the window service.
//
//   screentest rights   the copy: kind SCREEN, rights WRITE and RECV (no DUP, no TRANSFER);
//                       handle_dup, spawn_ex and chan_send of it refused (ERROR_ACCESS_DENIED);
//                       screen_present with a channel in place of SCREEN or of the buffer –
//                       ERROR_INVALID_HANDLE; screen_info with 15 bytes of room – refused, with
//                       NULL – ERROR_INVALID_ADDRESS.  Prints the screen:
//                       "screentest info: WxH format F flags G"
//                       then (the console is shown) one present of a whole-screen buffer –
//                       SCREEN_HIDDEN, the copy owns the screen after it:
//                       "screentest rights: K checks ok"
//   screentest draw     the pattern (pattern() below – red is always 0x81, a value no console
//                       color has) in a whole-screen buffer; presents it while the console is
//                       shown (SCREEN_HIDDEN), creates /tmp/screen-hidden, waits for the GUI
//                       (the kernel presses Ctrl+Alt+F2), presents it (0), a rectangle past
//                       the corner (clipped, 0), one past the screen (0, nothing); then the
//                       refusals, each with another pattern that must never reach the screen:
//                       a buffer one page too small, a rectangle past 2^32, the buffer without
//                       MAP_READ; creates /tmp/screen-drawn, waits for /tmp/screen-go and
//                       presents the whole screen in a loop until killed (the kernel switches
//                       back and forth 200 times, then kills it)
//   screentest again    after the owner was killed: one present (SCREEN_HIDDEN, not
//                       ERROR_BUSY) – this copy owns the screen: "screentest again: ok"
//   screentest events   the GUI input through the handle: wait_many on SCREEN (the copy owns
//                       the screen after it), creates /tmp/screen-owned, then reads every event
//                       (wait_many + screen_event, 16 bytes too few – refused) and prints one
//                       line each – "ev <kind> <flags> <code> <ch> <dx> <dy> <wheel> <buttons>"
//                       – until Escape is pressed: "screentest events: N events"
#![no_std]
#![no_main]

#[macro_use]
#[allow(unused_imports)]
extern crate libdeso;
#[allow(unused_imports)]
use libdeso as deso;

use deso::*;

entry!(main);

const SCR: u64 = GUI_SCREEN;

/// The test pattern (BGRX): red 0x81, green = x, blue = y; the unused byte is junk the kernel
/// must not copy.
fn pattern(x: u32, y: u32) -> u32 {
    0xA5_81_00_00 | ((x & 0xFF) << 8) | (y & 0xFF)
}

/// A pattern that must never reach the screen (red 0x42).
fn wrong(x: u32, y: u32) -> u32 {
    0x00_42_00_00 | ((y & 0xFF) << 8) | (x & 0xFF)
}

fn fail(what: &str, got: i64) -> i32 {
    println!("screentest: FAIL {}: {} ({})", what, got, if got < 0 { strerror(got) } else { "" });
    1
}

/// A buffer of `bytes` (a shm handle) filled with `f` for a `w`-wide screen.
fn buffer(bytes: u64, w: u32, f: fn(u32, u32) -> u32) -> Result<u64, i64> {
    let h = shm_create(bytes);
    if h < 0 {
        return Err(h);
    }
    let h = h as u64;
    let addr = shm_map(h, PROT_READ | PROT_WRITE)?;
    let px = unsafe { core::slice::from_raw_parts_mut(addr as *mut u32, (bytes / 4) as usize) };
    for (i, p) in px.iter_mut().enumerate() {
        *p = f(i as u32 % w, i as u32 / w);
    }
    let _ = munmap(addr, shm_size(h) as u64);
    Ok(h)
}

fn wait_file(path: &str, ms: u64) -> bool {
    let end = uptime_ms() + ms;
    while stat(path).is_err() {
        if uptime_ms() > end {
            return false;
        }
        sleep_ms(2);
    }
    true
}

fn touch(path: &str) {
    let f = open(path, O_WRITE | O_CREATE | O_TRUNC);
    if f >= 0 {
        close(f as u64);
    }
}

fn rights() -> i32 {
    let mut n = 0;
    match handle_info(SCR) {
        Ok((k, r)) if k == KIND_SCREEN && r == R_WRITE | R_RECV => n += 1,
        Ok((k, r)) => {
            println!("screentest: FAIL slot {}: kind {} rights {:#x} (want SCREEN, WRITE and RECV only)", SCR, k, r);
            return 1;
        }
        Err(e) => return fail("no SCREEN in slot 9", e),
    }
    let r = handle_dup(SCR, R_ALL);
    if r != ERROR_ACCESS_DENIED {
        return fail("handle_dup of the copy", r);
    }
    n += 1;
    let r = spawn_ex("/bin/hello", &["hello"], &[(1, 1), (SCR, GUI_SCREEN)], 0);
    if r != ERROR_ACCESS_DENIED {
        return fail("spawn_ex with the copy", r);
    }
    n += 1;
    let Ok((a, b)) = channel_create() else { return fail("channel_create", -1) };
    let r = chan_send_h(a, b"screen", &[SCR], 0);
    if r != ERROR_ACCESS_DENIED {
        return fail("chan_send of the copy", r);
    }
    n += 1;
    let info = match screen_info(SCR) {
        Ok(i) => i,
        Err(e) => return fail("screen_info", e),
    };
    n += 1;
    println!("screentest info: {}x{} format {} flags {}", info.width, info.height, info.format, info.flags);
    let mut small = [0u8; SCREEN_INFO_LEN];
    let r = screen_info_raw(SCR, small.as_mut_ptr() as u64, 15);
    if r != ERROR_INVALID_ARGUMENT || small != [0u8; SCREEN_INFO_LEN] {
        return fail("screen_info with 15 bytes", r);
    }
    n += 1;
    let r = screen_info_raw(SCR, 0, SCREEN_INFO_LEN as u64);
    if r != ERROR_INVALID_ADDRESS {
        return fail("screen_info into NULL", r);
    }
    n += 1;
    let buf = match buffer(info.buffer_bytes(), info.width, pattern) {
        Ok(h) => h,
        Err(e) => return fail("shm_create", e),
    };
    // A channel in place of SCREEN / of the buffer – the gate.
    if let Err(e) = screen_present(a, buf, 0, 0, 16, 16) {
        if e != ERROR_INVALID_HANDLE {
            return fail("screen_present with a channel as SCREEN", e);
        }
    } else {
        return fail("screen_present with a channel as SCREEN", 0);
    }
    n += 1;
    match screen_present(SCR, b, 0, 0, 16, 16) {
        Err(e) if e == ERROR_INVALID_HANDLE => n += 1,
        r => return fail("screen_present with a channel as the buffer", r.map(|x| x as i64).unwrap_or_else(|e| e)),
    }
    // Nobody owns the screen yet: the refusals above did not take it.
    match screen_info(SCR) {
        Ok(i) if !i.taken() && !i.owner() && !i.shown() => n += 1,
        r => return fail("flags before the first present", r.map(|i| i.flags as i64).unwrap_or_else(|e| e)),
    }
    // The console is shown: nothing copied, the copy owns the screen now.
    match screen_present(SCR, buf, 0, 0, info.width, info.height) {
        Ok(true) => n += 1,
        r => return fail("a present while the console is shown", r.map(|x| x as i64).unwrap_or_else(|e| e)),
    }
    match screen_info(SCR) {
        Ok(i) if i.taken() && i.owner() && !i.shown() => n += 1,
        r => return fail("flags after the first present", r.map(|i| i.flags as i64).unwrap_or_else(|e| e)),
    }
    println!("screentest rights: {} checks ok", n);
    0
}

fn draw() -> i32 {
    let info = match screen_info(SCR) {
        Ok(i) => i,
        Err(e) => return fail("screen_info", e),
    };
    let (w, h) = (info.width, info.height);
    let bytes = info.buffer_bytes();
    let buf = match buffer(bytes, w, pattern) {
        Ok(b) => b,
        Err(e) => return fail("shm_create", e),
    };
    match screen_present(SCR, buf, 0, 0, w, h) {
        Ok(true) => {}
        r => return fail("a present while the console is shown", r.map(|x| x as i64).unwrap_or_else(|e| e)),
    }
    touch("/tmp/screen-hidden");
    let end = uptime_ms() + 20_000;
    while !screen_info(SCR).map(|i| i.shown()).unwrap_or(false) {
        if uptime_ms() > end {
            return fail("the GUI was never shown", 0);
        }
        sleep_ms(2);
    }
    match screen_present(SCR, buf, 0, 0, w, h) {
        Ok(false) => {}
        r => return fail("the whole screen", r.map(|x| x as i64).unwrap_or_else(|e| e)),
    }
    match screen_present(SCR, buf, w - 10, h - 10, 100, 100) {
        Ok(false) => {}
        r => return fail("a rectangle past the corner", r.map(|x| x as i64).unwrap_or_else(|e| e)),
    }
    match screen_present(SCR, buf, w, 0, 10, 10) {
        Ok(false) => {}
        r => return fail("a rectangle past the screen", r.map(|x| x as i64).unwrap_or_else(|e| e)),
    }
    // Refusals – none of these patterns may reach the screen.
    let small = match buffer(bytes - 4096, w, wrong) {
        Ok(b) => b,
        Err(e) => return fail("shm_create (small)", e),
    };
    match screen_present(SCR, small, 0, 0, w, h) {
        Err(e) if e == ERROR_INVALID_ARGUMENT => {}
        r => return fail("a buffer one page too small", r.map(|x| x as i64).unwrap_or_else(|e| e)),
    }
    let other = match buffer(bytes, w, wrong) {
        Ok(b) => b,
        Err(e) => return fail("shm_create (other)", e),
    };
    match screen_present(SCR, other, u32::MAX, 0, 1, 1) {
        Err(e) if e == ERROR_INVALID_ARGUMENT => {}
        r => return fail("a rectangle past 2^32", r.map(|x| x as i64).unwrap_or_else(|e| e)),
    }
    let ro = handle_dup(other, R_ALL & !R_MAP_READ);
    if ro < 0 {
        return fail("handle_dup of the buffer", ro);
    }
    match screen_present(SCR, ro as u64, 0, 0, w, h) {
        Err(e) if e == ERROR_ACCESS_DENIED => {}
        r => return fail("the buffer without MAP_READ", r.map(|x| x as i64).unwrap_or_else(|e| e)),
    }
    close(ro as u64);
    close(small);
    close(other);
    println!("screentest draw: drawn {}x{}, 3 refusals", w, h);
    touch("/tmp/screen-drawn");
    if !wait_file("/tmp/screen-go", 30_000) {
        return fail("no /tmp/screen-go", 0);
    }
    // Until killed: the whole screen again and again (hidden or not).
    let (mut shown, mut hidden) = (0u64, 0u64);
    loop {
        match screen_present(SCR, buf, 0, 0, w, h) {
            Ok(false) => shown += 1,
            Ok(true) => hidden += 1,
            Err(e) => return fail("a present in the loop", e),
        }
        if (shown + hidden) % 64 == 0 {
            touch("/tmp/screen-looping");
        }
    }
}

fn again() -> i32 {
    let info = match screen_info(SCR) {
        Ok(i) => i,
        Err(e) => return fail("screen_info", e),
    };
    if info.taken() {
        return fail("the screen is still owned", info.flags as i64);
    }
    let buf = match buffer(info.buffer_bytes(), info.width, pattern) {
        Ok(b) => b,
        Err(e) => return fail("shm_create", e),
    };
    match screen_present(SCR, buf, 0, 0, info.width, info.height) {
        Ok(true) => {}
        r => return fail("a present after the owner was killed", r.map(|x| x as i64).unwrap_or_else(|e| e)),
    }
    match screen_info(SCR) {
        Ok(i) if i.owner() => {}
        r => return fail("owner after the present", r.map(|i| i.flags as i64).unwrap_or_else(|e| e)),
    }
    println!("screentest again: ok");
    0
}

fn events() -> i32 {
    // Waiting on the handle makes this copy the owner (the kernel can show the GUI then).
    match wait_many(&[(SCR, W_READABLE)], 0) {
        Ok(_) => {}
        Err(e) => return fail("wait_many on SCREEN", e),
    }
    match screen_info(SCR) {
        Ok(i) if i.owner() => {}
        r => return fail("owner after wait_many", r.map(|i| i.flags as i64).unwrap_or_else(|e| e)),
    }
    let mut small = [0u8; GUI_EVENT_LEN];
    let r = screen_event_raw(SCR, small.as_mut_ptr() as u64, 15);
    if r != ERROR_INVALID_ARGUMENT {
        return fail("screen_event with 15 bytes", r);
    }
    touch("/tmp/screen-owned");
    let mut n = 0;
    let end = uptime_ms() + 60_000;
    loop {
        if uptime_ms() > end {
            return fail("no Escape within 60 s", n);
        }
        match wait_many(&[(SCR, W_READABLE)], 1000) {
            Ok(0) => continue,
            Ok(_) => {}
            Err(e) => return fail("wait_many", e),
        }
        loop {
            let e = match screen_event(SCR) {
                Ok(Some(e)) => e,
                Ok(None) => break,
                Err(e) => return fail("screen_event", e),
            };
            n += 1;
            println!("ev {} {} {} {} {} {} {} {}", e.kind, e.flags, e.code, e.ch, e.dx, e.dy, e.wheel, e.buttons);
            if e.kind as u64 == GUI_KEY && e.code == 0x29 && e.pressed() {
                println!("screentest events: {} events", n);
                return 0;
            }
        }
    }
}

fn main(args: Args) -> i32 {
    match args.get(1) {
        Some("rights") => rights(),
        Some("draw") => draw(),
        Some("again") => again(),
        Some("events") => events(),
        _ => {
            println!("usage: screentest rights | draw | again | events");
            2
        }
    }
}
