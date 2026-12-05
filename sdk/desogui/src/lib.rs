// SPDX-License-Identifier: GPL-3.0-or-later
//
// desogui – windows for DeSo OS programs: the library of the SDK for the window service
// windowd (docs/gui/README.md, the protocol docs/gui/PROTOCOL.md).  Built next to libdeso by
// sdk/deso-build.sh (and by build.sh for the system's own programs); a program uses it with
//
//     use desogui::{Event, Gui, Window};
//
//     let mut g = Gui::connect()?;                  // svc connect gui, version checked
//     let mut w = g.create(320, 200, "Hello")?;     // a buffer of our own, shared read-only
//     w.fill(0, 0, 320, 200, 0x00_20_20_20);
//     w.text(8, 8, "Hello", 0x00_FF_FF_FF);          // also pixel, line, rect, circle, text_scaled
//     g.damage(&w, 0, 0, 320, 200);                 // "this part changed"
//     loop { match g.next(1000)? { … } }            // the window's events
//
// sdk/template/window.rs is a whole program (deso-build.sh new DIR --window).
//
//   Gui, Window, Events (window.rs)   the connection, a window and its drawing, the event queue
//   Canvas (window.rs)                what Window is made of; Canvas::in_memory draws into a
//                                     buffer of the program's own (borrowed – it cannot outlive it)
//
// Nothing about a window can be written from outside (width(), height(), id() only read), so a
// program without `unsafe` cannot make the drawing reach past a buffer.
//   Event, proto (proto.rs)           the protocol "gui 1.0" – windowd uses the same numbers
//   font (font.rs)                    DeSo Console, 8 x 16 – the kernel's console uses the same file
//   theme (theme.rs)                  the colours of DeSo OS – windowd's desktop and frames use them
//
// desogui 0.x may still change between DeSo OS versions (a program built with one is rebuilt
// for the next); the protocol underneath is versioned on its own ("gui 1.0") and checked when
// connecting.  It uses only libdeso's stable calls (svc, channels, shared memory, time).
#![no_std]

extern crate libdeso;

pub mod font;
pub mod proto;
pub mod theme;
mod window;

pub use proto::Event;
pub use window::{Canvas, Events, Gui, Window, ANSWER_MS};

/// This library's version.
pub const VERSION: &str = "0.2.1";
