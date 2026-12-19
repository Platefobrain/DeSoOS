# The DeSo OS SDK – a program from zero to `/disk/bin`

The directory `sdk/` is the whole SDK: the program library `desolib`, its linker script, the window library
`desogui`, two templates and one script, `deso-build.sh`. Copy it anywhere – it needs nothing else from the DeSo OS repository and nothing from the
network. What a program may rely on (the system calls, handles, constants, the loader): [README.md](README.md).

| Path in `sdk/` | What |
|---|---|
| `deso-build.sh` | `new DIR` – a new program from the template (`new DIR --window` – from the window template); `build FILE.rs` – the program |
| `template/main.rs` | the template: prints a greeting with the ABI version and its arguments |
| `template/window.rs` | the window template: a window with text, a rectangle and a circle, counts clicks; the cross or Escape closes it (`--once`: ends after the first frame) |
| `desogui/src/` | the window library (v0.87, desogui 0.1): `Gui`, `Window`, `Event`, `proto` ("gui 1.0"), `font` (DeSo Console) – [docs/gui/](../gui/README.md) |
| `desolib/src/` | the library (`abi.rs` – the ABI constants, generated from `abi/abi.toml` in the repository; never edited by hand) |
| `desolib/link.ld` | the linker script: a static ELF at 0x400000, W^X segments, the ABI note in its own `PT_NOTE` |

## What it needs (Linux Mint / Ubuntu)

```
curl https://sh.rustup.rs -sSf | sh
rustup target add x86_64-unknown-none
sudo apt install binutils
```

`rustc` 1.85 or newer (edition 2024), the `x86_64-unknown-none` target, `objcopy` and `readelf`. No cargo project and
no packages: `deso-build.sh` calls `rustc` itself. The library is compiled from `desolib/` with the same `rustc`
as the program every time, so any `rustc` that builds it fits – the system's ABI is its system calls, not Rust's
own ABI (a program built with another compiler than the system runs the same).

## A program

```
cp -r sdk ~/deso-sdk            # in the DeSo OS repository
~/deso-sdk/deso-build.sh new ~/programs/witaj2
~/deso-sdk/deso-build.sh build ~/programs/witaj2/main.rs
```

The result is `~/programs/witaj2/build/witaj2` (about 17 KB) – the name comes from the file, or from its directory
for `main.rs` (`-n NAME` gives another; 1–32 characters `a-z 0-9 _ -`; `-o DIR` another output directory).
`witaj2.full` next to it keeps the symbols (for `objdump`). The script refuses a program that is not a static ELF, has
an interpreter (`PT_INTERP` – DeSo OS has no dynamic loader) or has no ABI note for the library's ABI version (1.2), and the paths of the SDK and of the program do not end up in the
file (`--remap-path-prefix`).

The program is `no_std` Rust with `desolib`:

```rust
#![no_std]
#![no_main]

#[macro_use]
extern crate desolib;
use desolib as deso;

entry!(main);

fn main(args: deso::Args) -> i32 {
    println!("Hello from {}", args.get(0).unwrap_or("?"));
    0
}
```

`main` gets the arguments and returns the exit code; a panic prints "panic: …" and ends the program with 101 (the
whole start contract: [STARTUP.md](STARTUP.md); the services a program talks to: [SERVICES.md](SERVICES.md)). Everything of the library is at the crate root: `deso::open`,
`deso::read`, `deso::spawn`, `deso::ERROR_NOT_FOUND`, … (modules `sys`, `errors`, `handles`, `fs`, `chan`, `svc`,
`net`, `time`, `dev`, `screen` – ABI 1.1, only for the window service). `Vec` / `String` with `extern crate alloc;` – the library has the allocator. There is no `std`.

Replacing a file safely (ABI 1.2):

```rust
// The old contents or the new, whole, whatever happens in between – atomic on DeSoFS; refused elsewhere.
match deso::write_atomic("/disk/settings.txt", b"volume=30\n") {
    Ok(()) => {}
    Err(deso::ERROR_NOT_SUPPORTED) => println!("not a DeSoFS volume - use write for a plain write"),
    Err(e) => println!("not saved: {}", deso::strerror(e)),
}
```

`write_atomic(path, data)` (and `write_atomic_at(dir, name, data)` through a directory handle with READ and WRITE)
writes a temporary file `.~<16 hex>.dsotmp` next to the target and renames it over the target in one transaction:
**atomic on DeSoFS; refused elsewhere** – on FAT32 and the RAM file system `ERROR_NOT_SUPPORTED`, the temporary file
removed and the target untouched. The error is always the first one; `write_atomic_report` returns `AtomicError {
error, temp_left }` – `temp_left` when the temporary file could not be removed either (the next read-write mount of the
volume removes it – unless the directory is deeper than 64 levels: there it stays until removed or moved up). `deso::rename(from, to)` / `renameat` move or rename in one step on the same file system
(`ERROR_NOT_SUPPORTED` across file systems and on FAT32 / ramfs – copy then, as `mv` does; a 1.1 system answers
`ERROR_NOT_IMPLEMENTED`).

## A program with a window

```
~/deso-sdk/deso-build.sh new ~/programs/okno --window
~/deso-sdk/deso-build.sh build ~/programs/okno/main.rs
```

`deso-build.sh` builds `desogui` next to `desolib` every time and hands both to the program; a program that does not
`use desogui` leaves it out of the file. On DeSo OS: `okno &` in the shell, then Ctrl+Alt+F2. The library:

```rust
use desogui::{Event, Gui, Window};

let mut g = Gui::connect()?;                    // the window service (windowd), "gui 1.0" checked
let mut w = g.create(320, 160, "okno")?;        // a buffer of the program's own, shared read-only
w.fill(0, 0, 320, 160, 0x00_20_30_40);          // also pixel, line, rect, circle, text, text_scaled
g.damage(&w, 0, 0, 320, 160);                   // "this part changed" – Event::Frame when it is shown
```

`desogui::theme` has the colours of DeSo OS (the desktop, panels, frames, the accent, red for closing, text) – the
window template uses them, so a program's window matches the desktop.

A window's size and number are read with `w.width()`, `w.height()`, `w.id()` – nothing about a window can be
written from outside, so the safe code of a program can never make `w.pixels()` reach past its buffer.
`Canvas::in_memory(&mut buf, w, h)` draws into a buffer of the program's own (`Window` is a `Canvas` of windowd); the
compiler keeps such a canvas from outliving the buffer. `tests/sdk-test.sh` checks that both misuses do not build.

desogui is 0.x: between DeSo OS versions it may still change (a program is then rebuilt with the new SDK); the
protocol underneath has its own version, "gui 1.0", checked when connecting ([PROTOCOL.md](../gui/PROTOCOL.md)). The
system's own GUI programs (`clock`, `windowd`) use the same library.

## Onto DeSo OS

On a stick made with `./make-usb.sh --with-disk` (an ESP DeSo OS reads, `/usb0`, and the DeSoFS volume `/disk`):

1. Copy the program onto the stick's ESP (label `DESO`). The desktop usually mounts it when the stick is plugged
   in; when it does not (`lsblk -o NAME,LABEL,MOUNTPOINT` shows no mount point for the `DESO` partition), mount it
   yourself – for a stick at `/dev/sda`:

```
udisksctl mount -b /dev/sda1
cp ~/programs/witaj2/build/witaj2 /media/$USER/DESO/
udisksctl unmount -b /dev/sda1
```

2. Start DeSo OS from the stick and in its shell:

```
mkdir /disk/bin
cp /usb0/witaj2 /disk/bin/witaj2
witaj2 one two
```

The shell finds programs in `/disk/bin` after the built-in commands and `/bin` – a program on the disk never
replaces a system command of the same name (`help` lists the programs from the disk separately). DeSo OS never
writes the ESP; updating the stick (`./make-usb.sh /media/$USER/DESO`) replaces only `BOOTX64.EFI`, the program stays
in `/disk/bin`.

The loader reads the program's ABI note before anything is mapped: a program built for ABI 1.0 runs on every DeSo
OS with ABI 1.x; one built for a newer ABI is refused – a program built with today's SDK carries 1.2, and a 1.1
system (v0.86 – v0.93) says "needs DeSo OS ABI 1.2, this system 1.1". To build for a 1.0 system use the frozen
SDK in `sdk/compat/abi-1.0`.

## Tests

`tests/sdk-test.sh` (`ACCEL=kvm` for KVM) copies `sdk/` alone into an empty temporary directory and runs it with an
empty environment (a new `HOME`, only `PATH`, working directory `/`): `new` and `build` of the template, a static
ELF with the ABI 1.2 note, no path of the repository in the program or the log and no build path in the program,
nothing written to `HOME`, the refusals (an existing directory, a bad name, no such file, not a `.rs` file); then
QEMU with a fresh DeSoFS volume and the program handed over in a fw_cfg file – SDK TEST copies it to `/disk/bin`
through the shell, runs it by name with two arguments and finds it in `help`. The same run refuses a program with an
interpreter, and builds `sdk/compat/abi-1.0/programs/compat10.rs` with **the SDK of ABI 1.0 frozen in
`sdk/compat/abi-1.0`** (its own `deso-build.sh` and `libdeso` – the library's name in ABI 1.0, never edited – `sdk/compat/abi-1.0.lock`); SDK TEST 2/3
runs it from `/disk/bin` through the real init with a network card: what a program built with the 1.0 SDK relies on
must keep working on every later system. The window template too: `new --window` twice (`sdkwindow`,
`sdkwindow2`), built with the SDK alone, run together in QEMU under `init testgui` – the first stays in the
background while the second makes its window and gets its first frame, then `kill gui` and the first notices: two
programs, two windows at once (SDK TEST 3/3); and two misuses of desogui must not build – writing a window's width,
a canvas in memory outliving its buffer (`logs/test-sdk.log`, 18 checks).

## Compared with other systems

| | SDK | Build | What a program states |
|---|---|---|---|
| Linux | headers + glibc | gcc / rustc, distribution packages | glibc symbol versions |
| Windows | Windows SDK | MSVC, a project | the subsystem version in the header |
| macOS | Xcode SDK | Xcode / clang | the minimum system version (LC_BUILD_VERSION) |
| Redox | relibc | cookbook (recipes, cargo) | – |
| **DeSo OS** | `sdk/`: `desolib` + `desogui` (windows) + templates | `deso-build.sh` – `rustc` alone, offline | the ABI note: major.minor, the loader checks it |
