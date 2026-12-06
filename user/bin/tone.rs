// tone – plays a sine tone on the first sound service that answers ("audio 1.0", audiod):
//   tone HZ [ms]      20-20000 Hz, 1-60000 ms (default 1000), half of full scale, 48 kHz stereo
// Prints the frames played and the underruns; exit 0 when audiod said everything was played,
// 1 when there is no sound service or it is busy (another program plays), 2 on a bad argument,
// 3 when the playback failed.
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

use sound::{connect_any, Client, Tone};
use deso::*;

entry!(main);

fn main(args: Args) -> i32 {
    let hz = args.get(1).and_then(|a| a.parse::<u32>().ok()).filter(|h| (20..=20000).contains(h));
    let ms = match args.get(2) {
        None => Some(1000),
        Some(a) => a.parse::<u32>().ok().filter(|m| (1..=60000).contains(m)),
    };
    let (Some(hz), Some(ms), None) = (hz, ms, args.get(3)) else {
        eprintln!("usage: tone HZ [ms]   (20-20000 Hz, 1-60000 ms, default 1000)");
        return 2;
    };
    let (chan, n) = match connect_any() {
        Ok(c) => c,
        Err(e) if e == ERROR_BUSY => {
            eprintln!("tone: the sound service is busy (another program plays)");
            return 1;
        }
        Err(_) => {
            eprintln!("tone: no sound service (see 'services': audio0, audio1)");
            return 1;
        }
    };
    let mut c = match Client::open(chan, 64 * 1024) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("tone: audio{}: OPEN refused: {}", n, strerror(e));
            return 3;
        }
    };
    let total = audio_proto::RATE as u64 * ms as u64 / 1000;
    let mut tone = Tone::new(hz);
    let mut buf = [0u8; audio_proto::DATA_MAX];
    let mut left = total;
    while left > 0 {
        let frames = left.min((audio_proto::DATA_MAX / 4) as u64) as usize;
        tone.fill(&mut buf[..frames * 4]);
        if let Err(e) = c.write(&buf[..frames * 4]) {
            eprintln!("tone: audio{}: {}", n, strerror(e));
            return 3;
        }
        left -= frames as u64;
    }
    if let Err(e) = c.drain(ms as u64 + 5000) {
        eprintln!("tone: audio{}: the end of the tone did not come: {}", n, strerror(e));
        return 3;
    }
    println!("tone: {} Hz, {} ms on audio{}: {} frames played, {} underrun(s)", hz, ms, n, c.frames, c.underruns);
    close(chan);
    if c.frames == total { 0 } else { 3 }
}
