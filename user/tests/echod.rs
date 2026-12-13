// echod – the simplest service (no device), for testing the service manager
// in init and as a template service.  Handles: 1 = console, 4 = connection channel.
// Every client (a channel end from a message on the connection channel) gets
// back what it sent; "pid" -> the service's process number (text);
// "crash" -> the service exits with code 7 (restart test); heartbeat tests (SVC TEST): "hang" ->
// alive but never reads again, "pause N" -> reads nothing for N ms then answers "resumed",
// "latepong" / "badpong" -> the next heartbeat question is answered 1.5 periods late / with a
// handle in the answer, "pongs" -> "late <send result> bad <open|closed|none>" (closed = init
// closed the handle of the wrong answer), "handles" -> how many handles the service holds;
// "files" -> what opening
// /bin/sh gives ("ok" or the error name – a service started with `files none` in its
// manifest must get ERROR_ACCESS_DENIED).  A message the kernel refused to deliver (it
// carried a file or directory handle – a sandboxed service may not receive them) is
// answered with "refused".
// The heartbeat is answered by libdeso's listen_recv; "stop" from init ends the service at once.
// Exit: "stop", or the connection channel closed and no clients left -> code 0.
#![no_std]
#![no_main]

#[macro_use]
#[allow(unused_imports)]
extern crate libdeso;
#[allow(unused_imports)]
use libdeso as deso;

use deso::*;

entry!(main);

const LISTEN: u64 = 4;
const MAX_CLIENTS: usize = WAIT_MAX - 1;

fn main(_args: Args) -> i32 {
    let mut clients = [0u64; MAX_CLIENTS];
    let mut nclients = 0usize;
    let mut listening = true;
    let mut msg = [0u8; MSG_MAX];
    let mut info = RecvInfo::default();
    let mut test = Test::None;
    // What the late answer's send gave, and the end of the channel sent with the wrong answer.
    let mut late: i64 = 1;
    let mut bad_end: Option<u64> = None;
    loop {
        if !listening && nclients == 0 {
            return 0;
        }
        let mut list = [(0u64, 0u64); WAIT_MAX];
        let mut k = 0;
        if listening {
            list[k] = (LISTEN, W_READABLE);
            k += 1;
        }
        let first = k;
        for &c in &clients[..nclients] {
            list[k] = (c, W_READABLE);
            k += 1;
        }
        let Ok(ready) = wait_many(&list[..k], FOREVER) else { return 5 };
        if listening && ready & 1 != 0 {
            // The heartbeat is answered inside listen_recv – unless a test asked for a late or
            // a wrong answer: then the next message is taken here, by hand.
            if test != Test::None {
                let mut hs = [0u64; MSG_HANDLES];
                let r = chan_recv_h(LISTEN, &mut msg, &mut hs, CHAN_NONBLOCK, &mut info);
                if r == ERROR_CLOSED {
                    listening = false;
                } else if r >= 0 {
                    let (n, nh) = (r as usize, info.handles as usize);
                    if msg[..n].starts_with(b"ping ") && nh == 1 && n <= 25 {
                        let mut pong = [0u8; 25];
                        pong[..5].copy_from_slice(b"pong ");
                        pong[5..n].copy_from_slice(&msg[5..n]);
                        if test == Test::Late {
                            // 1.5 question periods (echo.svc: heartbeat 6 – a question every 2 s):
                            // init has given up on this question and closed its channel by then.
                            sleep_ms(3000);
                            late = chan_send(hs[0], &pong[..n], CHAN_NONBLOCK);
                        } else if let Ok((mine, theirs)) = channel_create() {
                            // The right text, but with a handle: no answer for init, which must
                            // close the handle (our end then sees ERROR_CLOSED).
                            if chan_send_h(hs[0], &pong[..n], &[theirs], CHAN_NONBLOCK) != 0 {
                                close(theirs);
                            }
                            bad_end = Some(mine);
                        }
                        close(hs[0]);
                        test = Test::None;
                    } else if &msg[..n] == b"stop" && nh == 0 {
                        return 0;
                    } else if nh == 1 && nclients < MAX_CLIENTS {
                        clients[nclients] = hs[0];
                        nclients += 1;
                    } else {
                        for &h in &hs[..nh] {
                            close(h);
                        }
                    }
                }
                continue;
            }
            match listen_recv(LISTEN, &mut msg) {
                Listen::Closed => listening = false,
                Listen::Stop => return 0,
                Listen::Client(_, h) => {
                    if nclients < MAX_CLIENTS {
                        clients[nclients] = h;
                        nclients += 1;
                    } else {
                        close(h);
                    }
                }
                Listen::Nothing => {}
            }
        }
        for j in (0..nclients).rev() {
            if ready & (1 << (first + j)) == 0 {
                continue;
            }
            let c = clients[j];
            let r = chan_recv(c, &mut msg, CHAN_NONBLOCK, &mut info);
            if r == ERROR_CLOSED {
                close(c);
                clients[j] = clients[nclients - 1];
                nclients -= 1;
                continue;
            }
            if r == ERROR_ACCESS_DENIED {
                chan_send(c, b"refused", CHAN_NONBLOCK);
                continue;
            }
            if r < 0 {
                continue;
            }
            let r = r as usize;
            if let Some(ms) = msg[..r].strip_prefix(b"pause ") {
                // Not reading anything for a while – slow, not hung (the heartbeat must wait).
                let ms = core::str::from_utf8(ms).ok().and_then(|t| t.parse::<u64>().ok()).unwrap_or(0).min(60_000);
                sleep_ms(ms);
                chan_send(c, b"resumed", CHAN_NONBLOCK);
                continue;
            }
            match &msg[..r] {
                b"crash" => return 7,
                b"hang" => {
                    // Alive but deaf: never reads again (the heartbeat test).
                    chan_send(c, b"hanging", CHAN_NONBLOCK);
                    loop {
                        sleep_ms(1000);
                    }
                }
                b"latepong" => {
                    test = Test::Late;
                    chan_send(c, b"armed", CHAN_NONBLOCK);
                }
                b"badpong" => {
                    test = Test::Bad;
                    chan_send(c, b"armed", CHAN_NONBLOCK);
                }
                b"pongs" => {
                    // "late <what its send gave> bad <open|closed|none>".
                    let bad = match bad_end {
                        None => "none",
                        Some(e) => match chan_recv(e, &mut [0u8; 8], CHAN_NONBLOCK, &mut info) {
                            ERROR_CLOSED => "closed",
                            _ => "open",
                        },
                    };
                    let mut out = [0u8; 64];
                    let mut w = Buf { b: &mut out, n: 0 };
                    let _ = core::fmt::write(&mut w, format_args!("late {} bad {}", late, bad));
                    let n = w.n;
                    chan_send(c, &out[..n], CHAN_NONBLOCK);
                }
                b"handles" => {
                    let k = (0..64u64).filter(|&h| handle_info(h).is_ok()).count();
                    let mut out = [0u8; 24];
                    let mut w = Buf { b: &mut out, n: 0 };
                    let _ = core::fmt::write(&mut w, format_args!("{}", k));
                    let n = w.n;
                    chan_send(c, &out[..n], CHAN_NONBLOCK);
                }
                b"files" => {
                    let fd = open("/bin/sh", O_READ);
                    let reply = if fd >= 0 {
                        close(fd as u64);
                        "ok"
                    } else {
                        error_name(fd)
                    };
                    chan_send(c, reply.as_bytes(), CHAN_NONBLOCK);
                }
                b"pid" => {
                    let mut out = [0u8; 24];
                    let mut n = 0;
                    let mut v = getpid();
                    let mut digits = [0u8; 20];
                    loop {
                        digits[n] = b'0' + (v % 10) as u8;
                        n += 1;
                        v /= 10;
                        if v == 0 {
                            break;
                        }
                    }
                    for i in 0..n {
                        out[i] = digits[n - 1 - i];
                    }
                    chan_send(c, &out[..n], CHAN_NONBLOCK);
                }
                _ => {
                    chan_send(c, &msg[..r], CHAN_NONBLOCK);
                }
            }
        }
    }
}

/// A heartbeat test asked for by a client.
#[derive(Clone, Copy, PartialEq)]
enum Test {
    None,
    /// Answer the next question 1.5 periods late.
    Late,
    /// Answer the next question with a handle in the answer.
    Bad,
}

/// Formatted text into a buffer (no allocation).
struct Buf<'a> {
    b: &'a mut [u8],
    n: usize,
}

impl core::fmt::Write for Buf<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let k = s.len().min(self.b.len() - self.n);
        self.b[self.n..self.n + k].copy_from_slice(&s.as_bytes()[..k]);
        self.n += k;
        Ok(())
    }
}
