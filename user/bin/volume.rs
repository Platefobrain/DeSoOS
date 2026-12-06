// volume – the volume of the first sound service that answers ("audio 1.0", audiod):
//   volume            shows it (0-100; 100 = the amplifier's 0 dB, 0 = muted)
//   volume N          sets it, 0-100 – the service keeps it until it is restarted
//   volume -v         the service's whole status line (diagnostics: jack, output, pins …)
// With a headphone jack that detects plugs the output that plays is shown too: (speaker) or
// (headphones) – the service switches the speakers off while headphones are plugged in.
// One program at a time talks to the service: while another one plays, it is busy.
// Exit 0 done, 1 no sound service or busy, 2 a bad argument, 3 the service refused or did not answer.
#![no_std]
#![no_main]

#[macro_use]
#[allow(unused_imports)]
extern crate libdeso;
#[allow(unused_imports)]
use libdeso as deso;
#[path = "../lib/audio_proto.rs"]
#[allow(dead_code)]
mod audio_proto;
#[path = "../lib/sound.rs"]
#[allow(dead_code)]
mod sound;

use deso::*;
use sound::{connect_any, recv, Client};

entry!(main);

/// The value of `key=` in audiod's status line.
fn field<'a>(line: &'a str, key: &str) -> &'a str {
    line.split_whitespace().find_map(|w| w.strip_prefix(key).and_then(|r| r.strip_prefix('='))).unwrap_or("")
}

/// What was asked: show, show everything, or set.
enum Want {
    Show,
    Status,
    Set(u8),
}

fn main(args: Args) -> i32 {
    let want = match (args.get(1), args.get(2)) {
        (None, _) => Want::Show,
        (Some("-v"), None) => Want::Status,
        (Some(a), None) => match a.parse::<u8>().ok().filter(|v| *v <= 100) {
            Some(v) => Want::Set(v),
            None => {
                eprintln!("usage: volume [0-100 | -v]   (100 = full, 0 = muted; -v: the service's status)");
                return 2;
            }
        },
        _ => {
            eprintln!("usage: volume [0-100 | -v]   (100 = full, 0 = muted; -v: the service's status)");
            return 2;
        }
    };
    let (chan, n) = match connect_any() {
        Ok(c) => c,
        Err(e) if e == ERROR_BUSY => {
            eprintln!("volume: the sound service is busy (another program plays)");
            return 1;
        }
        Err(_) => {
            eprintln!("volume: no sound service (see 'services': audio0, audio1)");
            return 1;
        }
    };
    let code = match want {
        Want::Set(v) => match Client::new(chan).set_volume(v) {
            Ok(actual) => {
                println!("volume: audio{} set to {}", n, actual);
                0
            }
            Err(e) => {
                eprintln!("volume: audio{}: {}", n, strerror(e));
                3
            }
        },
        Want::Show | Want::Status => {
            let mut b = [0u8; 512];
            let line = if chan_send(chan, audio_proto::STATUS_REQUEST, 0) == 0 {
                match recv(chan, &mut b, 3000) {
                    Ok(k) => core::str::from_utf8(&b[..k]).unwrap_or("").trim_end(),
                    Err(_) => "",
                }
            } else {
                ""
            };
            let v = field(line, "volume");
            let output = match field(line, "output") {
                "speaker" => " (speaker)",
                "headphones" => " (headphones)",
                _ => "",
            };
            if v.is_empty() {
                eprintln!("volume: audio{} did not say", n);
                3
            } else if matches!(want, Want::Status) {
                println!("volume: audio{} {}", n, line);
                0
            } else {
                println!("volume: audio{} {}{}{}", n, v, if field(line, "muted") == "1" { " (muted)" } else { "" }, output);
                0
            }
        }
    };
    close(chan);
    code
}
