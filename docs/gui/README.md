# The GUI

DeSo OS has a graphical desktop since v0.86. The console is still there: **Ctrl+Alt+F2** shows the desktop,
**Ctrl+Alt+F1** the console, at any time. The desktop runs as an ordinary service, `windowd` – if it hangs or
dies, the console comes back and the system keeps working; init starts a new `windowd` with a clean desktop.

| Document | What |
|---|---|
| this file | how it works, in plain words; what a program does to get a window; the limits |
| [`PROTOCOL.md`](PROTOCOL.md) | "gui 1.0" byte by byte – what a program sends to `windowd` and gets back |
| [`../abi/SYSCALLS.md`](../abi/SYSCALLS.md) | the kernel's side (ABI 1.1): `SYS_SCREEN_INFO`, `SYS_SCREEN_PRESENT`, `SYS_SCREEN_EVENT` |

## Who does what

```
 program A            program B              each in its own process
   │ its own buffer     │ its own buffer     ← each draws only in its own memory
   │ channel "gui"      │ channel "gui"
   ▼                    ▼
 ┌──────────────────────────────────────┐
 │ windowd (Ring 3, a service of init)  │  reads the programs' buffers (read-only),
 │ windows, order, focus, the cursor,   │  composes the desktop in a buffer of its own
 │ moving windows, composing            │
 └──────────────┬───────────────────────┘
                │ "copy this rectangle to the screen"     ▲ keys, mouse (only while the GUI is shown)
                ▼                                         │
      KERNEL: the screen, Ctrl+Alt+F1 / F2, the input – nothing else
```

On the everyday level: the kernel is the owner of a shop window. `windowd` arranges the goods in the back room (its own
buffer) and asks the owner to put a part of it in the window (`screen_present`). When the owner shows the console
(Ctrl+Alt+F1), `windowd` can ask as much as it likes – nothing of it reaches the window. Programs never touch the
window or each other's goods: each paints on its own sheet, and `windowd` only looks at the sheets.

- **The kernel** keeps the framebuffer (nobody else maps it), switches between the console and the GUI, and gives the
  keys and the mouse to `windowd` while the GUI is shown. Only one handle can draw: init's service with
  `grant screen` gets a copy of the SCREEN handle; init itself cannot draw with its root; a copy cannot be passed on.
  The first copy that draws, reads or waits owns the screen until it ends.
- **`windowd`** (`user/services/windowd.rs`, manifest `user/etc/services/gui.svc`) draws the desktop: a background, the
  windows bottom to top (a frame, a title bar with the title and a close cross, the content), a software cursor on
  top. It sends the kernel only what changed – up to 16 rectangles a frame; when they cover more than half the screen,
  the whole screen once.
- **A program** gets a window with `svc connect gui` (**desogui**, the SDK's window library – `sdk/desogui`, does it
  all; `deso-build.sh new DIR --window` starts a program with a window from `sdk/template/window.rs`): it makes a buffer of its own,
  draws into it, and tells `windowd` "this rectangle changed" (`damage`); `frame` comes back when it is on the screen.
  A window's size and number are only read (`width()`, `height()`, `id()`) and a canvas in memory
  (`Canvas::in_memory`) cannot outlive its buffer, so a program without `unsafe` cannot reach past a buffer.
  Drawing in desogui: `fill`, `pixel`, `line`, `rect`, `circle` (outline or filled), `text` and `text_scaled` (the
  DeSo Console font, 8 × 16, or every pixel a k × k square). They take any `i32`: everything is clipped to the window
  first and worked out in 64-bit (lines: 128-bit) integers, so a huge circle or a line far outside costs no more than
  one across the window, and a clipped line lights exactly the pixels the whole line would.

## Trying it

```
clock &          (in the shell – a clock in a window; & keeps the shell free)
Ctrl+Alt+F2      the desktop: drag the window by its title bar, click into it
Ctrl+Alt+F1      back to the console
```

`/bin/clock` (`user/bin/clock.rs`) is the first program for the GUI and a short example of one: a round face with
three hands, the time and the date (UTC – the system keeps no time zone; without a plausible clock it shows the uptime
and "time not set") and the uptime, drawn again every second. The cross, Escape or `q` closes it.

![The desktop with the clock window (QEMU, 1280 × 800)](../images/desktop.png)

In QEMU's window the host usually takes Ctrl+Alt+F1 / F2 for itself: send them from QEMU's monitor instead (View →
compatmonitor0, `sendkey ctrl-alt-f2`, back with View → VGA); `screendump /home/USER/deso.ppm` there saves what DeSo
shows.

## Input

- Keys go **only to the focused window**. A click focuses the window under the cursor and brings it to the top.
- The title bar drags the window; the cross asks the program to close (`close_request` – the program decides).
- **The look** – that of decodesoft.pl (a forum heading), in `desogui::theme` so programs can match it: the desktop
  `BACKGROUND` #1E1E1E; a title bar `TITLE_BAR` #1B1B1B with a 5 px mark on its left – `ACCENT` #007FD0 on the focused
  window, `BORDER` #404040 on the others – and the title 10 px from the left in `TEXT_DIM` #C7C7C7 (focused) or
  `TEXT_MUTED` #808080; a subtle frame `FRAME` #2B2B2B (also the line under the title bar); a program's own background
  `PANEL` #1D1D1D (`clock` and the window template use it). The cross is the bar's colour, its X the title's; while
  the cursor is over it, it turns `DANGER` #BC2A4D with a white X (as Windows' and GNOME's do). `PANEL_DARK` #191919
  and `TEXT` #FFFFFF complete it.
- Mouse movement goes only to the window under the cursor. While a button pressed in a window is held, every button
  and every movement goes to that window – other presses too, wherever the cursor is – until all buttons are up (as
  X11 / Wayland and Windows' SetCapture do); a window never gets a release without its press.
- The cursor never leaves the screen; a single movement over 2048 px is cut.
- When keys were lost on the way (the kernel's queue full, the console shown, the program's channel full, or the
  library's own 64-event queue full), the program gets `released` – "treat every key as released" – so no key stays
  stuck down.

## When something goes wrong

| What | What happens |
|---|---|
| `windowd` hangs (alive, not answering) | Ctrl+Alt+F1 still works (the kernel does it); `kill gui` in the shell restarts it |
| `windowd` dies or is killed | the console comes back by itself; init starts a new `windowd` – no windows, no focus, the cursor in the middle; programs get `ERROR_CLOSED` and may connect again |
| a program dies while drawing | its windows disappear, the others are unchanged |
| a program sends nonsense | each bad message is refused (`error`); after 16 the connection is closed; `windowd` keeps running |
| a program stops reading | `windowd` never waits for it: events that do not fit are dropped |

## Commands

- `clock` – the clock in a window (above).
- `screen` (shell) – the screen's size, what is shown, presents, the time of a whole-screen copy, the input queue's
  counters.
- `services` – `gui` among the services (its state, restarts).

## Compared with other systems

| | Who has the screen | Who composes | A program's window | Input |
|---|---|---|---|---|
| Linux (Wayland) | the kernel (DRM/KMS), one "master" | the compositor (Mutter, KWin) | a buffer handed to the compositor | `libinput` → compositor → the focused window |
| Linux (X11) | the X server | the X server / a compositor | the X11 protocol | any program could listen to the keyboard |
| Windows | the kernel (dxgkrnl, WDDM) | DWM (`dwm.exe`) | User32 / GDI / Direct2D | win32k → the window's queue |
| Redox | `vesad` | Orbital | `orbclient` over IPC | `inputd` → Orbital → the focused window |
| **DeSo OS** | the kernel; the right to draw = one SCREEN copy for `windowd` | `windowd` | a program's own buffer + the channel "gui" | the kernel → `windowd` → the focused window |

`screen_present` is like Linux's `DRM_IOCTL_MODE_DIRTYFB` in idea ("this rectangle changed"), not its equivalent: no
planes, no page flipping, no vsync.

## Limits (v0.86)

No GPU (the firmware's framebuffer, one resolution), no vsync – moving a window may tear; no resizing, minimizing or
maximizing; no terminal in a window yet; one font (DeSo Console 8 × 16); buffers are 32-bit BGRX only; a program may
change its buffer while `windowd` reads it (at most one incomplete frame – `frame` lets it wait); the desktop is limited
to 16 MiB (`SHM_MAX` – up to about 2048 × 2048).

## Tests

SCREEN TEST (the kernel's side: the handle, drawing pixel by pixel, 200 switches during drawing, Ctrl+Alt+F1 from the
QEMU monitor, the owner killed, the input queue) and GUI TEST (`windowd` with `/bin/guitest` through `init testgui`,
checked on the real screen, 12 parts: two windows, a click, dragging, two buttons at once, a key, a program killed,
bad messages and the library's limits, `windowd` killed and restarted, the cursor at the edges, damage rectangles, keys
dropped while a program does not read, `/bin/clock` drawn, its cross red under the cursor, closed by it).
`tests/gui-mutants.sh` switches nine rules off one at a time (three in the kernel, six in `windowd`) – each must make a
test fail. `tests/README.md`
has the details.
