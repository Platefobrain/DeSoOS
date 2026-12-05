# gui 1.0 – programs and the window service

The protocol between a program and `windowd` (the constants: `desogui::proto` – `sdk/desogui/src/proto.rs`; a client:
the rest of desogui, the SDK's window library – `sdk/desogui`).
Like every service protocol it has its own version ([`../abi/SERVICES.md`](../abi/SERVICES.md)): within 1.x
`windowd` only adds; a changed message is 2.0.

## Connecting

`connect gui` on the `svc` channel (`libdeso::svc_connect("gui")`) gives the program a channel to `windowd`. Every
request and every answer is **one channel message**; numbers are little-endian; `i16` / `u16` / `u32` as named.

| Request (text) | Answer |
|---|---|
| `version` | `gui 1.0` |
| `status` | one text line – `windows N clients N cursor X Y focus ID shown 0/1 frames N rects N full 0/1 bad N dropped N released N`; internal, **no promise** (tests, diagnostics) |

## Pixels and buffers

- Always **BGRX8888**: bytes blue, green, red, unused – a `u32` `0x00RRGGBB`. The unused byte is ignored.
- A window's buffer is the program's own SHM object: **`w × h × 4` bytes, stride `w × 4`**, no padding; the object's
  size must be that rounded up to 4 KiB (what `shm_create` gives) – larger or smaller is refused.
- The program sends a handle that may only be mapped for reading (`handle_dup(shm, R_MAP_READ | R_TRANSFER)` –
  desogui does it); `windowd` maps it read-only in any case and closes the handle. The program keeps its own handle
  and mapping and draws whenever it likes.

## Program → windowd

| Message | Bytes | Meaning |
|---|---|---|
| CREATE | `[1, 0, w u16, h u16, n u8, title (n bytes UTF-8, n ≤ 31)]` + **one SHM handle** | a window `w × h` (32 … the screen's size in each direction) |
| DAMAGE | `[2, 0, id u16, x i16, y i16, w u16, h u16]` (12 bytes) | this rectangle of the window changed (window coordinates; clipped to the window; an empty one changes nothing) – `FRAME` follows |
| TITLE | `[3, 0, id u16, n u8, title]` | a new title |
| CLOSE | `[4, 0, id u16]` (4 bytes) | the window goes away |

The second byte of every request is reserved and must be **0** – anything else is refused (ERROR -22), so a later
1.x can give it a meaning without old `windowd`s quietly misreading it.

## windowd → program

| Message | Bytes | When |
|---|---|---|
| CREATED | `[0x81, 0, id u16, x i16, y i16]` (8) | the answer to CREATE: the window's id and where its content is on the screen |
| KEY | `[0x82, flags, id u16, usage u16, mods u16, ch u32]` (12) | a key, to the focused window only. flags: bit 0 pressed, bit 1 autorepeat. `usage` – the USB HID usage (page 7, e.g. `A` = 4, Enter = 40, Escape = 41); `ch` – the character for the layout and modifiers (0 none); `mods` – bit 0/1 left/right Shift, 2/3 left/right Ctrl, 4 Alt, 5 AltGr, 6/7 left/right GUI, 8 Caps Lock, 9 Num Lock, 10 Scroll Lock |
| BUTTON | `[0x83, pressed, id u16, x i16, y i16, buttons u8, button u8]` (10) | a mouse button in the window's content (x, y in the window); `button` 0 left, 1 right, 2 middle; `buttons` – held now (bit 0 left, 1 right, 2 middle). **While a button pressed in a window is held, every button and every movement goes to that window** – other presses too, wherever the cursor is – until all buttons are up (like the implicit grab of X11 / Wayland and SetCapture on Windows); the window gets each press's release |
| MOTION | `[0x84, 0, id u16, x i16, y i16, buttons u8]` (9) | the cursor over the window's content (or a button held after a press in it) |
| WHEEL | `[0x89, 0, id u16, delta i16]` (6) | the wheel over the window's content; away from the user positive |
| FOCUS | `[0x85, yes, id u16]` (4) | the window got (1) / lost (0) the keyboard |
| CLOSE_REQUEST | `[0x86, 0, id u16]` (4) | the user clicked the cross – the program decides (usually CLOSE) |
| FRAME | `[0x87, 0, id u16]` (4) | the window's changes so far are on the screen (or would be, while the console is shown) |
| RELEASED | `[0x88, 0, id u16]` (4) | treat every key and button as released: the console was shown, the kernel's input queue overflowed, or a KEY / BUTTON for this program did not fit into its channel (sent to all its windows as soon as there is room) |
| ERROR | `[0xFF, op, 0, 0, code i16]` (6) | the request `op` refused; `code` an ABI `ERROR_*`: -22 invalid (sizes, lengths, the buffer's size), -24 too many windows, -28 the program's buffers over 64 MiB, -2 no such window of this connection, -9 a missing / wrong / extra handle |

## Rules

- **Limits:** 8 windows per connection, 64 in all; 64 MiB of window buffers per connection; 14 connections. More –
  ERROR, `windowd` keeps running.
- **Bad messages:** an unknown or short message, a wrong length, someone else's or a missing window id, a handle where
  none belongs – each is answered with ERROR and counted; **the 16th closes the connection** (its windows go).
- **Drawing while windowd reads:** allowed – at most one incomplete frame on the screen. A program that wants whole
  frames waits for `FRAME` before it draws the next one.
- **windowd never waits for a program:** an event that does not fit into the program's channel is dropped (the
  `dropped` counter); if it was a KEY or a BUTTON, RELEASED follows to every window of the program once its channel
  has room again (`released` counts those) – no key stays "pressed" because its release was lost.
- **desogui** keeps up to 64 events that arrive while it waits for an answer. When more come, the oldest MOTION goes
  first; with none, the oldest event goes and `next()` returns RELEASED for its window before the rest. `create()`
  refuses a side under 32 or over 32767 itself (`ERROR_INVALID_ARGUMENT`, nothing sent).
- **The end:** the program's channel closes (it ended or was killed) – its windows go, the rest of the desktop is
  drawn again. `windowd` ends – the program gets `ERROR_CLOSED`; a new `windowd` starts clean (no windows are carried
  over) – a program that wants a window again connects again.

## A program with a window (desogui)

`sdk/template/window.rs` is a whole one (`deso-build.sh new DIR --window`).

```rust
use desogui::{Event, Gui, Window};

let mut g = Gui::connect()?;                    // svc connect gui + version
let mut w = g.create(320, 200, "Hello")?;       // CREATE with a read-only handle, waits for CREATED
w.fill(0, 0, 320, 200, 0x00_20_20_20);
w.text(8, 8, "Hello", 0x00_FF_FF_FF);           // the DeSo Console font, 8 × 16 (also pixel, line, rect, circle, text_scaled)
g.damage(&w, 0, 0, 320, 200);                   // w.width(), w.height(), w.id() – read only
loop {
    match g.next(FOREVER)? {
        Some(Event::CloseRequest { .. }) => break,
        Some(Event::Key { ch, pressed: true, .. }) => { /* … */ }
        _ => {}
    }
}
g.close_window(w);
```
