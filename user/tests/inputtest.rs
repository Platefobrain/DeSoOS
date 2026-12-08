// Test of the INPUT handle and the input_inject syscall (USB TEST 3/4) – the
// usbd -> kernel path without hardware.  The kernel runs it with an INPUT handle; after the
// test the kernel reads the input queue and checks characters, autorepeat and modifiers.
//   1. errors: non-INPUT (ERROR_INVALID_HANDLE), no WRITE (ERROR_ACCESS_DENIED), n = 0 / 65, bad kind
//      (ERROR_INVALID_ARGUMENT – no event gets through), releasing a key that is not pressed,
//      mouse movement (kind 3) taken, kind 4 refused,
//   2. "hi" + Shift+a -> kernel: "hiA",
//   3. 'b' held for 700 ms -> kernel autorepeat (500 ms, then ~30/s),
//   4. Caps Lock -> LED state (bit 1), a second time -> off,
//   5. a child with a copy of the handle presses Shift and 'q', gets killed -> the kernel
//      releases its keys (Shift does not stick, 'q' does not repeat).
// Result: "inputtest: N checks OK".
#![no_std]
#![no_main]

#[macro_use]
#[allow(unused_imports)]
extern crate libdeso;
#[allow(unused_imports)]
use libdeso as deso;

use deso::*;

entry!(main);

const SHIFT: u8 = 0xE1;
const CAPS: u8 = 0x39;

macro_rules! check {
    ($n:ident, $cond:expr, $($msg:tt)*) => {
        $n += 1;
        if !$cond {
            println!("inputtest: FAIL check {}: {}", $n, format_args!($($msg)*));
            return 1;
        }
    };
}

fn find_input() -> Option<u64> {
    (3..16).find(|&h| handle_info(h).map(|(k, _)| k) == Ok(KIND_INPUT))
}

fn tap(h: u64, usage: u8) -> i64 {
    input_inject(h, &[key_event(usage, true), key_event(usage, false)])
}

fn main(args: Args) -> i32 {
    // Child: Shift + 'q' pressed, then waits for kill.
    if args.get(1) == Some("child") {
        let h = find_input().unwrap_or(5);
        input_inject(h, &[key_event(SHIFT, true), key_event(0x14, true)]);
        println!("inputtest-child: pressed");
        sleep_ms(10_000);
        return 0;
    }
    let mut n = 0;
    let h = find_input();
    check!(n, h.is_some(), "no INPUT handle");
    let h = h.unwrap();

    // 1. Errors.
    check!(n, input_inject(1, &[key_event(4, true)]) == ERROR_INVALID_HANDLE, "console handle -> ERROR_INVALID_HANDLE");
    let ro = handle_dup(h, 0);
    check!(n, ro >= 0 && input_inject(ro as u64, &[key_event(4, true)]) == ERROR_ACCESS_DENIED, "INPUT without WRITE -> ERROR_ACCESS_DENIED");
    close(ro as u64);
    check!(n, input_inject(h, &[]) == ERROR_INVALID_ARGUMENT, "n = 0 -> ERROR_INVALID_ARGUMENT");
    let many = [key_event(4, false); 65];
    check!(n, input_inject(h, &many) == ERROR_INVALID_ARGUMENT, "n = 65 -> ERROR_INVALID_ARGUMENT");
    check!(n, input_inject(h, &[key_event(0x07, true), [9, 0, 0, 0, 0, 0, 0, 0]]) == ERROR_INVALID_ARGUMENT, "bad kind -> ERROR_INVALID_ARGUMENT, nothing applied");
    check!(n, input_inject(h, &[key_event(0x08, false)]) >= 0, "release of a key never pressed is ignored");
    // Mouse movement (kind 3, ABI 1.1) – taken; the console shown, it moves nothing.
    check!(n, input_inject(h, &[motion_event(0, 5, -3), motion_event(0, i16::MIN, i16::MAX)]) >= 0, "mouse movement (kind 3) taken");
    check!(n, input_inject(h, &[motion_event(0, 1, 1), [4, 0, 0, 0, 0, 0, 0, 0]]) == ERROR_INVALID_ARGUMENT, "kind 4 -> ERROR_INVALID_ARGUMENT");

    // 2. "hi" + Shift+a.
    check!(n, tap(h, 0x0B) >= 0 && tap(h, 0x0C) >= 0, "h, i");
    check!(n, input_inject(h, &[key_event(SHIFT, true), key_event(0x04, true), key_event(0x04, false), key_event(SHIFT, false)]) >= 0, "Shift+a");

    // 3. Autorepeat: 'b' held for 700 ms.
    check!(n, input_inject(h, &[key_event(0x05, true)]) >= 0, "b down");
    sleep_ms(700);
    check!(n, input_inject(h, &[key_event(0x05, false)]) >= 0, "b up");

    // 4. Caps Lock -> LED.
    let on = tap(h, CAPS);
    check!(n, on >= 0 && on & 2 != 0, "Caps Lock on -> LED bit 1: {}", on);
    let off = tap(h, CAPS);
    check!(n, off >= 0 && off & 2 == 0, "Caps Lock off -> LED clear: {}", off);

    // 5. Child with a copy of the handle (separate source) – killed with Shift and 'q' pressed.
    let Ok((r, w)) = pipe() else { return 2 };
    let pid = spawn_ex("/bin/inputtest", &["inputtest", "child"], &[(w, 1), (h, 5)], 0);
    close(w);
    check!(n, pid > 0, "spawn child");
    let mut buf = [0u8; 64];
    let k = read(r, &mut buf);
    check!(n, k > 0, "child pressed keys");
    sleep_ms(100); // < 500 ms – 'q' does not repeat yet
    kill(pid as u64);
    let st = wait(pid as u64, 0);
    check!(n, matches!(st, Ok((_, s)) if s & STATUS_SIGNALED != 0), "child killed: {:?}", st);
    close(r);
    sleep_ms(700); // the tick releases the keys; 'q' must not repeat
    println!("inputtest: {} checks OK, errors, hiA, autorepeat, Caps Lock LED, keys of a killed source released", n);
    0
}
