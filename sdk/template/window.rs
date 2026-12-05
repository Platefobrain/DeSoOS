// A program with a window for DeSo OS – the SDK's window template (sdk/deso-build.sh new DIR
// --window copies it).  Build: deso-build.sh build main.rs; run on DeSo OS: copy build/<name> to
// /disk/bin, type `<name> &`, then Ctrl+Alt+F2 shows the desktop (Ctrl+Alt+F1 the console).
// The libraries: libdeso (the system) and desogui (windows – docs/gui/README.md,
// docs/gui/PROTOCOL.md).  `<name> --once` ends after the first frame is on the screen.
#![no_std]
#![no_main]

#[macro_use]
extern crate libdeso;
use libdeso as deso;

use desogui::{theme, Event, Gui, Window};

entry!(main);

const W: i32 = 320;
const H: i32 = 160;

/// `n` as decimal digits in `buf`; returns them.
fn decimal(mut n: u32, buf: &mut [u8; 10]) -> &str {
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    core::str::from_utf8(&buf[i..]).unwrap_or("?")
}

fn draw(w: &mut Window, clicks: u32) {
    // The colours of DeSo OS (desogui::theme), so the window matches the desktop.
    w.fill(0, 0, W, H, theme::PANEL);
    w.rect(4, 4, W - 8, H - 8, theme::BORDER);
    w.text_scaled(16, 20, "Hello, DeSo OS", theme::TEXT, 2);
    w.text(16, 70, "a window from the SDK (desogui)", theme::TEXT_DIM);
    let mut digits = [0u8; 10];
    w.text(16, 100, "clicks:", theme::TEXT_DIM);
    w.text(80, 100, decimal(clicks, &mut digits), theme::ACCENT);
    w.circle(W - 40, H - 40, 16, theme::DANGER, true);
}

fn main(args: deso::Args) -> i32 {
    let once = args.get(1) == Some("--once");
    let name = args.get(0).unwrap_or("window");
    let mut g = match Gui::connect() {
        Ok(g) => g,
        Err(e) => {
            println!("{}: no window service ({}) - is windowd running? (`services`)", name, deso::strerror(e));
            return 1;
        }
    };
    let mut w = match g.create(W as u32, H as u32, name) {
        Ok(w) => w,
        Err(e) => {
            println!("{}: no window ({})", name, deso::strerror(e));
            return 1;
        }
    };
    let mut clicks = 0;
    draw(&mut w, clicks);
    g.damage(&w, 0, 0, W, H);
    println!("{}: window {} {}x{} (desogui {}) - Ctrl+Alt+F2 shows it", name, w.id(), W, H, desogui::VERSION);
    loop {
        match g.next(1000) {
            Ok(Some(Event::Frame { .. })) if once => {
                println!("{}: frame on the screen - done", name);
                g.close_window(w);
                return 0;
            }
            Ok(Some(Event::Button { pressed: true, .. })) => {
                clicks += 1;
                draw(&mut w, clicks);
                g.damage(&w, 0, 0, W, H);
            }
            Ok(Some(Event::CloseRequest { .. })) | Ok(Some(Event::Key { usage: 41, pressed: true, .. })) => {
                g.close_window(w);
                return 0;
            }
            Ok(_) => {}
            Err(e) => {
                println!("{}: the window service ended ({})", name, deso::strerror(e));
                return 2;
            }
        }
    }
}
