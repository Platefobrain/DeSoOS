// Test of the service manager in init.  The kernel runs it via
// `init test /bin/svctest` (init with HW_ROOT, svctest instead of the shell, with the svc
// channel in slot 3).  Checks: svc channel rights, the service list (edu and echo
// are running), talking to echo by name, restart after a crash (new pid, restart
// counter), edu through the manager (PING, factorial), restarting edud after kill,
// unknown service -> ERROR_CLOSED, a bad request does not break init, the shell passes
// slot 3 to programs (`sh -c services`), 5 crashes in less than 10 min -> "broken".
// Supervision (svc 1.1, the heartbeat): `services start` of a broken echo; a hung echo (alive,
// deaf) restarted by itself, a slow one (3 s) not; a late answer and an answer with a handle do
// not count and break nothing; stop (echo ends by itself) and stop of a hung echo (killed after
// 3 s); stop and start at once never give a second instance; desolib's listen_recv against a
// copy of echod of our own (good and bad pulses, no handle left behind); 5 hang cycles (the 5th
// -> broken); a client gone before the answer to its stop; start / stop refused on the program
// channel; a hung netd comes back by itself and answers again.
// Result: "svctest: N checks OK, ..." and exit code 0.
#![no_std]
#![no_main]

#[macro_use]
#[allow(unused_imports)]
extern crate desolib;
#[allow(unused_imports)]
use desolib as deso;
#[path = "../lib/edu_proto.rs"]
mod edu_proto;

use deso::*;
use edu_proto::*;

entry!(main);

macro_rules! check {
    ($n:ident, $cond:expr, $($msg:tt)*) => {
        $n += 1;
        if !$cond {
            println!("svctest: FAIL check {}: {}", $n, format_args!($($msg)*));
            return 1;
        }
    };
}

/// Service state from init's list: (state, pid, restarts).
fn status(name: &str) -> Option<([u8; 16], usize, u64, u64)> {
    let mut buf = [0u8; 2048];
    let n = svc_list(&mut buf).ok()?;
    let text = core::str::from_utf8(&buf[..n]).ok()?;
    for line in text.lines() {
        let (head, _) = line.rsplit_once(" (")?;
        let (head, restarts) = head.rsplit_once(" restarts ")?;
        let (head, pid) = head.rsplit_once(" pid ")?;
        let (nm, state) = head.split_once(' ')?;
        if nm == name {
            let mut s = [0u8; 16];
            let l = state.len().min(16);
            s[..l].copy_from_slice(&state.as_bytes()[..l]);
            return Some((s, l, pid.parse().ok()?, restarts.parse().ok()?));
        }
    }
    None
}

fn state_is(name: &str, want: &str) -> Option<(u64, u64)> {
    let (s, l, pid, restarts) = status(name)?;
    if &s[..l] == want.as_bytes() { Some((pid, restarts)) } else { None }
}

/// Waits (up to `ms`) until the service is in state `want` and satisfies `cond`.
fn wait_state(name: &str, want: &str, ms: u64, cond: impl Fn(u64, u64) -> bool) -> Option<(u64, u64)> {
    let t0 = uptime_ms();
    loop {
        if let Some((pid, r)) = state_is(name, want) {
            if cond(pid, r) {
                return Some((pid, r));
            }
        }
        if uptime_ms() - t0 > ms {
            return None;
        }
        sleep_ms(10);
    }
}

fn echo(c: u64, data: &[u8], out: &mut [u8]) -> Result<usize, i64> {
    let r = chan_send(c, data, 0);
    if r != 0 {
        return Err(r);
    }
    let mut info = RecvInfo::default();
    let r = chan_recv(c, out, 0, &mut info);
    if r < 0 { Err(r) } else { Ok(r as usize) }
}

fn edu_call(c: u64, op: u32, arg: u64) -> Result<(i32, u64), i64> {
    let mut req = [0u8; 64];
    let n = request(op, arg, &[], &mut req);
    let r = chan_send(c, &req[..n], 0);
    if r != 0 {
        return Err(r);
    }
    let mut msg = [0u8; MSG_MAX];
    let mut info = RecvInfo::default();
    let r = chan_recv(c, &mut msg, 0, &mut info);
    if r < HDR as i64 {
        return Err(if r < 0 { r } else { -5 });
    }
    Ok((u32_at(&msg, 0) as i32, u64_at(&msg, 8)))
}

/// `sh -c <cmd>` with output into a pipe; with or without the svc channel in slot 3.
fn shell_cmd(cmd: &str, with_svc: bool, out: &mut [u8]) -> (u64, usize) {
    let Ok((r, w)) = pipe() else { return (99, 0) };
    shell_cmd_map(cmd, if with_svc { &[(SVC, 3)] } else { &[] }, r, w, out)
}

/// `sh -c <cmd>` with extra handles `extra` (e.g. SYSCTL in slot 4).
fn shell_cmd_with(cmd: &str, extra: &[(u64, u64)], out: &mut [u8]) -> (u64, usize) {
    let Ok((r, w)) = pipe() else { return (99, 0) };
    shell_cmd_map(cmd, extra, r, w, out)
}

fn shell_cmd_map(cmd: &str, extra: &[(u64, u64)], r: u64, w: u64, out: &mut [u8]) -> (u64, usize) {
    let mut map = [(0u64, 0u64), (w, 1), (w, 2), (0, 0), (0, 0)];
    for (i, &e) in extra.iter().enumerate().take(2) {
        map[3 + i] = e;
    }
    let pid = spawn_ex("/bin/sh", &["sh", "-c", cmd], &map[..3 + extra.len().min(2)], 0);
    close(w);
    if pid <= 0 {
        close(r);
        return (98, 0);
    }
    let mut n = 0;
    while n < out.len() {
        let k = read(r, &mut out[n..]);
        if k <= 0 {
            break;
        }
        n += k as usize;
    }
    close(r);
    let st = wait(pid as u64, 0).map(|(_, s)| s).unwrap_or(97);
    (st, n)
}

/// `svctest hangecho` (UPDATE TEST, step "hung"): echo is made to hang at once, then nothing for
/// 16 s – longer than init's 10 s of stable services, shorter than the 18 s after which the
/// heartbeat declares a service with `heartbeat 6` dead: all that time init sees it "running".
/// `svctest hangafter` (step "okretry"): the same, but only once /tmp/hang-now exists (the kernel
/// makes it right after init's first attempt to confirm the start).
fn hang_echo(after: bool) -> i32 {
    let mut out = [0u8; MSG_MAX];
    if wait_state("echo", "running", 5000, |p, _| p != 0).is_none() {
        println!("svctest: echo is not running");
        return 1;
    }
    let t = uptime_ms();
    while after && stat("/tmp/hang-now").is_err() {
        if uptime_ms() - t > 60_000 {
            println!("svctest: no /tmp/hang-now after 60 s");
            return 1;
        }
        sleep_ms(20);
    }
    let c = svc_connect("echo").unwrap_or(0);
    let hangs = matches!(echo(c, b"hang", &mut out), Ok(7)) && &out[..7] == b"hanging";
    println!("svctest: echo {}", if hangs { "hangs" } else { "did not take the order to hang" });
    sleep_ms(16_000);
    if hangs { 0 } else { 1 }
}

fn main(args: Args) -> i32 {
    if let Some(m @ ("hangecho" | "hangafter")) = args.get(1) {
        return hang_echo(m == "hangafter");
    }
    let mut n = 0;
    let mut out = [0u8; MSG_MAX];

    // 1. svc channel: send only (+ duplicate), receiving is forbidden.
    check!(n, handle_info(SVC) == Ok((KIND_CHANNEL, R_SEND | R_DUP)), "slot 3 rights: {:?}", handle_info(SVC));
    let mut info = RecvInfo::default();
    check!(n, chan_recv(SVC, &mut out, CHAN_NONBLOCK, &mut info) == ERROR_ACCESS_DENIED, "recv on the svc channel must be ERROR_ACCESS_DENIED");

    // 2. List: edu and echo are running.
    let edu0 = wait_state("edu", "running", 3000, |p, _| p != 0);
    check!(n, edu0.is_some(), "edu service not running: {:?}", status("edu").map(|s| (s.2, s.3)));
    let echo0 = wait_state("echo", "running", 3000, |p, _| p != 0);
    check!(n, echo0.is_some(), "echo service not running");
    let (edu_pid, _) = edu0.unwrap_or((0, 0));
    let (echo_pid, echo_r0) = echo0.unwrap_or((0, 0));

    // 3. Echo by name: reflection, the service pid matches the list.
    let c = svc_connect("echo");
    check!(n, c.is_ok(), "svc_connect echo: {:?}", c);
    let c = c.unwrap_or(0);
    check!(n, matches!(echo(c, b"hello service", &mut out), Ok(13)) && &out[..13] == b"hello service", "echo");
    let r = echo(c, b"pid", &mut out);
    let pid_txt = r.map(|l| core::str::from_utf8(&out[..l]).unwrap_or("").parse::<u64>().unwrap_or(0));
    check!(n, pid_txt == Ok(echo_pid), "echo pid {:?} vs list {}", pid_txt, echo_pid);
    // The manifest says `files none`: the service has no file access at all.
    let r = echo(c, b"files", &mut out);
    let txt = r.map(|l| core::str::from_utf8(&out[..l]).unwrap_or(""));
    check!(n, txt == Ok("ERROR_ACCESS_DENIED"), "echo (files none in its manifest) opening /bin/sh: {:?}", txt);
    // Nor can it be given files: a directory or a file handle sent to it over its
    // channel is refused by the kernel (the message is dropped, the service goes on).
    let d = dir_open("/", O_READ);
    let f = open("/bin/sh", O_READ);
    check!(n, d >= 0 && f >= 0, "dir_open / open for the hand-over test");
    for (what, h) in [("directory", d), ("file", f)] {
        let sent = chan_send_h(c, b"take this", &[h as u64], 0);
        let r = chan_recv(c, &mut out, 0, &mut info);
        let reply = if r > 0 { core::str::from_utf8(&out[..r as usize]).unwrap_or("") } else { "" };
        check!(n, sent == 0 && reply == "refused", "echo was handed a {} handle: sent {}, reply {:?}", what, sent, reply);
    }
    check!(n, matches!(echo(c, b"still here", &mut out), Ok(10)), "echo answers after the refused hand-overs");

    // 4. Service crash: the client gets ERROR_CLOSED, init restarts it (new pid, restarts+1).
    check!(n, chan_send(c, b"crash", 0) == 0, "send crash");
    let r = chan_recv(c, &mut out, 0, &mut info);
    check!(n, r == ERROR_CLOSED, "client of a crashed service must get ERROR_CLOSED: {}", r);
    close(c);
    let echo1 = wait_state("echo", "running", 3000, |p, r| p != echo_pid && p != 0 && r == echo_r0 + 1);
    check!(n, echo1.is_some(), "echo not restarted after crash: {:?}", status("echo").map(|s| (s.2, s.3)));
    let c = svc_connect("echo").unwrap_or(0);
    check!(n, matches!(echo(c, b"again", &mut out), Ok(5)), "restarted echo answers");
    close(c);

    // 5. edu through the service manager.
    let e = svc_connect("edu").unwrap_or(0);
    check!(n, edu_call(e, OP_PING, 0) == Ok((0, 0x010000ed)), "edu PING via svc");
    check!(n, edu_call(e, OP_FACT, 12) == Ok((0, 479001600)), "edu 12! via svc");
    // svcbench from the shell (without HW_ROOT) measures through the service from init.
    let (_st, l) = shell_cmd("svcbench", true, &mut out);
    let text = core::str::from_utf8(&out[..l]).unwrap_or("");
    check!(n, text.contains("via edud service: PING"), "svcbench from the shell: {:?}", text);

    // 6. edud killed – restart (the device comes back and the new instance claims it).
    check!(n, kill(edu_pid) == ERROR_ACCESS_DENIED, "a program killed a service it did not start (edud)");
    let mut kb = [0u8; 128];
    let r = svc_kill("edu", &mut kb);
    check!(n, matches!(r, Ok(t) if t.starts_with("killed edu")), "kill edu through init: {:?}", r);
    check!(n, matches!(edu_call(e, OP_PING, 0), Err(ERROR_CLOSED)), "client of killed edud must get ERROR_CLOSED");
    close(e);
    let edu1 = wait_state("edu", "running", 3000, |p, r| p != edu_pid && p != 0 && r == 1);
    check!(n, edu1.is_some(), "edud not restarted after kill: {:?}", status("edu").map(|s| (s.2, s.3)));
    let e = svc_connect("edu").unwrap_or(0);
    check!(n, edu_call(e, OP_FACT, 10) == Ok((0, 3628800)), "restarted edud answers");
    close(e);
    check!(n, dev_claim(HW_ROOT, bdf(0, 6, 0)) < 0, "svctest must not have HW_ROOT (slot 3 is the svc channel)");

    // 7. Unknown service -> channel closed; bad requests do not break init.
    let c = svc_connect("nope").unwrap_or(0);
    check!(n, chan_recv(c, &mut out, 0, &mut info) == ERROR_CLOSED, "unknown service must give ERROR_CLOSED");
    close(c);
    check!(n, chan_send(SVC, b"list", 0) == 0, "request without a handle is accepted (and ignored)");
    let (a, b) = channel_create().unwrap_or((0, 0));
    check!(n, chan_send_h(SVC, b"bogus", &[b], 0) == 0, "unknown request");
    let r = chan_recv(a, &mut out, 0, &mut info);
    check!(n, r > 0 && &out[..r as usize] == b"unknown request", "unknown request: init answers \"unknown request\" ({})", r);
    check!(n, chan_recv(a, &mut out, 0, &mut info) == ERROR_CLOSED, "unknown request: then the reply channel is closed by init");
    close(a);
    check!(n, state_is("echo", "running").is_some(), "init still answers after bad requests");

    // 8. The shell passes slot 3 to programs; without the channel `services` fails.
    let (st, l) = shell_cmd("services", true, &mut out);
    let text = core::str::from_utf8(&out[..l]).unwrap_or("");
    check!(n, st == 0 && text.contains("SERVICE") && text.contains("edu") && text.contains("running") && text.contains("/bin/echod"), "sh -c services: status {:#x} {:?}", st, text);
    let (_st, l) = shell_cmd("services", false, &mut out);
    let text2 = core::str::from_utf8(&out[..l]).unwrap_or("");
    check!(n, text2.contains("no service manager"), "services without slot 3: status {:#x} {:?}", _st, text2);

    // sysinfo (read-only) and SYSCTL (from init in slot 4, DUP only).
    let mut big = [0u8; 8192];
    let r = sysinfo("mem", &mut big);
    let mem_ok = matches!(r, Ok(l) if core::str::from_utf8(&big[..l]).unwrap_or("").contains("free frames"));
    check!(n, mem_ok, "sysinfo mem: {:?}", r);
    let r = sysinfo("lspci", &mut big);
    check!(n, matches!(r, Ok(l) if core::str::from_utf8(&big[..l]).unwrap_or("").contains("1234:11e8")), "sysinfo lspci: {:?}", r);
    check!(n, sysinfo("mem", &mut big[..4]) == Err(ERROR_BUFFER_TOO_SMALL), "sysinfo with a small buffer must be ERROR_BUFFER_TOO_SMALL");
    check!(n, sysinfo("mkfs 0", &mut big) == Err(ERROR_NOT_FOUND) && sysinfo("disk read 0 0", &mut big) == Err(ERROR_NOT_FOUND), "sysinfo must refuse mkfs / disk read");
    check!(n, syscall3(21, 0, 0, 0) == ERROR_NOT_IMPLEMENTED, "old kcmd (syscall 21) must be ERROR_NOT_IMPLEMENTED");
    check!(n, handle_info(SYSCTL) == Ok((KIND_SYSCTL, R_DUP)), "slot 4 SYSCTL from init: {:?}", handle_info(SYSCTL));
    check!(n, sysctl(SYSCTL, SYSCTL_SYNC, 0, 1) == 0, "sysctl sync");
    check!(n, sysctl(SYSCTL, 99, 0, 1) == ERROR_INVALID_ARGUMENT && sysctl(SYSCTL, SYSCTL_STRESS, 601, 1) == ERROR_INVALID_ARGUMENT, "sysctl: bad action / stress > 600 s must be ERROR_INVALID_ARGUMENT");
    check!(n, sysctl(SVC, SYSCTL_SYNC, 0, 1) == ERROR_INVALID_HANDLE && sysctl(60, SYSCTL_SYNC, 0, 1) == ERROR_INVALID_HANDLE, "sysctl without the SYSCTL handle must be ERROR_INVALID_HANDLE");
    let (a, b) = channel_create().unwrap_or((0, 0));
    check!(n, chan_send_h(a, b"x", &[SYSCTL], 0) == ERROR_ACCESS_DENIED && handle_info(SYSCTL).is_ok(), "SYSCTL cannot be sent in a message");
    close(a);
    close(b);
    let (_st, l) = shell_cmd("sync", true, &mut out);
    let t = core::str::from_utf8(&out[..l]).unwrap_or("");
    check!(n, t.contains("not allowed"), "shell without SYSCTL must refuse sync: {:?}", t);
    let (_st, l) = shell_cmd_with("sync", &[(SVC, 3), (SYSCTL, 4)], &mut out);
    let t = core::str::from_utf8(&out[..l]).unwrap_or("");
    check!(n, !t.contains("not allowed") && !t.contains("sync:"), "shell with SYSCTL: sync: {:?}", t);
    let (_st, l) = shell_cmd("mem", true, &mut out);
    let t = core::str::from_utf8(&out[..l]).unwrap_or("");
    check!(n, t.contains("free frames"), "sh -c mem via sysinfo: {:?}", t);

    // 9. 5 crashes in less than 10 min -> "broken", no restarts; connecting -> ERROR_CLOSED.
    //    (echo has already had 1 crash; the next delays 1, 2, 4 s.)
    let mut last = echo1.map(|x| x.0).unwrap_or(0);
    let mut crashes = 1;
    let mut broken = None;
    while crashes < 5 {
        let c = svc_connect("echo").unwrap_or(0);
        chan_send(c, b"crash", 0);
        let _ = chan_recv(c, &mut out, 0, &mut info);
        close(c);
        crashes += 1;
        if crashes == 5 {
            broken = wait_state("echo", "broken", 3000, |p, _| p == 0);
            break;
        }
        let prev = last;
        // Delays 1, 2, 4 s (the streak) – up to 10 s each under a slow emulator.
        match wait_state("echo", "running", 10_000, |p, _| p != prev && p != 0) {
            Some((p, _)) => last = p,
            None => break,
        }
    }
    check!(n, crashes == 5 && broken.is_some(), "echo broken after 5 crashes: {} crashes, {:?}", crashes, status("echo").map(|s| (s.2, s.3)));
    sleep_ms(300);
    check!(n, state_is("echo", "broken").is_some(), "broken service must not be restarted");
    let c = svc_connect("echo").unwrap_or(0);
    check!(n, chan_recv(c, &mut out, 0, &mut info) == ERROR_CLOSED, "connect to a broken service must give ERROR_CLOSED");
    close(c);

    if supervision(&mut n) != 0 {
        return 1;
    }

    println!(
        "svctest: {} checks OK, edu + echo started by init, restart after crash and kill, connect by name, 'services' via sh, broken after 5 failures, sysinfo + SYSCTL, start / stop, heartbeat (hung echo and netd back by themselves, slow echo not, late and wrong answers, bad pulses), never two instances",
        n
    );
    0
}

/// A request through a channel of our own, its answer as text (Err: the receive error).
fn ask_text(name: &str, verb: &str, out: &mut [u8]) -> Result<usize, i64> {
    let r = if verb == "start" { svc_start(name, out) } else { svc_stop(name, out) };
    r.map(|t| t.len())
}

/// Sends `msg` to echo on a fresh connection and returns its answer as text.
fn tell_echo<'a>(msg: &[u8], out: &'a mut [u8]) -> &'a str {
    let Ok(c) = svc_connect("echo") else { return "" };
    let r = echo(c, msg, out);
    close(c);
    match r {
        Ok(l) => core::str::from_utf8(&out[..l]).unwrap_or(""),
        Err(_) => "",
    }
}

/// Live echod processes (the task list: "pid\tppid\tstate\tms\tswitches\ttype\tname\tcpu" – the
/// name is the 7th field, the program's file name).
fn echod_count() -> usize {
    let mut b = [0u8; 8192];
    let n = tasks(&mut b);
    if n <= 0 {
        return 99;
    }
    let t = core::str::from_utf8(&b[..n as usize]).unwrap_or("");
    t.lines()
        .filter(|l| {
            let mut f = l.split('\t');
            let (state, kind, name) = (f.nth(2), f.nth(2), f.next());
            name == Some("echod") && kind == Some("user") && state != Some("dead")
        })
        .count()
}

/// Steps 10–21: supervision.
fn supervision(nref: &mut u32) -> i32 {
    let mut n = *nref;
    let r = (|| -> i32 {
        let mut out = [0u8; MSG_MAX];
        let mut info = RecvInfo::default();

        // 10. `services start` of the broken echo: running again with a new pid.
        let l = ask_text("echo", "start", &mut out);
        let t = l.map(|l| core::str::from_utf8(&out[..l]).unwrap_or(""));
        check!(n, matches!(t, Ok(t) if t.starts_with("started echo (pid ")), "services start echo (broken): {:?}", t);
        let e0 = wait_state("echo", "running", 3000, |p, _| p != 0);
        check!(n, e0.is_some(), "echo not running after start");
        let (p0, _) = e0.unwrap_or((0, 0));
        check!(n, tell_echo(b"hi", &mut out) == "hi", "echo after start");

        // 11. Hung (alive, deaf): restarted by itself – limit 6 s (echo.svc), up to 30 s here.
        sleep_ms(3000); // past its first answer (the start period)
        check!(n, tell_echo(b"hang", &mut out) == "hanging", "echo did not take hang");
        let e1 = wait_state("echo", "running", 30_000, |p, _| p != p0 && p != 0);
        check!(n, e1.is_some(), "a hung echo was not restarted by the heartbeat: {:?}", status("echo").map(|s| (s.2, s.3)));
        let (p1, r1) = e1.unwrap_or((0, 0));

        // 12. Slow, not hung: 3 s without reading (limit 6 s) – same pid, same restarts.
        sleep_ms(3000);
        check!(n, tell_echo(b"pause 3000", &mut out) == "resumed", "echo pause");
        sleep_ms(4000);
        check!(n, state_is("echo", "running") == Some((p1, r1)), "a slow echo was restarted: {:?} (was pid {} restarts {})", status("echo").map(|s| (s.2, s.3)), p1, r1);

        // 13. A late answer (1.5 periods): does not count, the next question works, no kill.
        check!(n, tell_echo(b"latepong", &mut out) == "armed", "echo latepong");
        sleep_ms(8000);
        let t = tell_echo(b"pongs", &mut out);
        let late = t.strip_prefix("late ").and_then(|r| r.split(' ').next()).and_then(|v| v.parse::<i64>().ok());
        check!(n, late == Some(ERROR_CLOSED), "the late answer was not refused by a closed channel: {:?}", t);
        check!(n, state_is("echo", "running") == Some((p1, r1)), "echo killed after one late answer: {:?}", status("echo").map(|s| (s.2, s.3)));
        // 13a. An answer with a handle: no answer, the handle closed by init.
        check!(n, tell_echo(b"badpong", &mut out) == "armed", "echo badpong");
        sleep_ms(5000);
        let t = tell_echo(b"pongs", &mut out);
        check!(n, t.ends_with("bad closed"), "init did not close the handle of a wrong answer: {:?}", t);
        check!(n, state_is("echo", "running") == Some((p1, r1)), "echo killed after one wrong answer: {:?}", status("echo").map(|s| (s.2, s.3)));

        // 14. Stop: echo ends by itself; connect closed; not restarted; start again.
        let l = ask_text("echo", "stop", &mut out);
        let t = l.map(|l| core::str::from_utf8(&out[..l]).unwrap_or(""));
        check!(n, matches!(t, Ok(t) if t.starts_with("stopped echo (exited in ")), "services stop echo: {:?}", t);
        let c = svc_connect("echo").unwrap_or(0);
        check!(n, chan_recv(c, &mut out, 0, &mut info) == ERROR_CLOSED, "connect to a stopped echo");
        close(c);
        sleep_ms(2000);
        check!(n, state_is("echo", "stopped") == Some((0, r1)), "a stopped echo changed: {:?}", status("echo").map(|s| (s.2, s.3)));
        let l = ask_text("echo", "start", &mut out);
        check!(n, l.is_ok() && out.starts_with(b"started echo"), "start after stop");

        // 15. Stop of a hung echo: killed after 3 s.
        sleep_ms(1000);
        check!(n, tell_echo(b"hang", &mut out) == "hanging", "echo hang (15)");
        let l = ask_text("echo", "stop", &mut out);
        let t = l.map(|l| core::str::from_utf8(&out[..l]).unwrap_or(""));
        check!(n, t == Ok("stopped echo (killed after 3 s)"), "stop of a hung echo: {:?}", t);

        // 16. Stop and start at once: "stopping", never two instances.
        let l = ask_text("echo", "start", &mut out);
        check!(n, l.is_ok() && out.starts_with(b"started echo"), "start (16)");
        sleep_ms(1000);
        check!(n, tell_echo(b"hang", &mut out) == "hanging", "echo hang (16)");
        let (mine, theirs) = channel_create().unwrap_or((0, 0));
        check!(n, chan_send_h(SVC, b"stop echo", &[theirs], 0) == 0, "raw stop echo");
        sleep_ms(200);
        let l = ask_text("echo", "start", &mut out);
        let t = l.map(|l| core::str::from_utf8(&out[..l]).unwrap_or(""));
        check!(n, t == Ok("stopping"), "start while stopping: {:?}", t);
        let mut most = 0;
        let t0 = uptime_ms();
        let mut got = 0i64;
        while uptime_ms() - t0 < 15_000 {
            most = most.max(echod_count());
            got = chan_recv(mine, &mut out, CHAN_NONBLOCK, &mut info);
            if got != ERROR_WOULD_BLOCK {
                break;
            }
            sleep_ms(50);
        }
        close(mine);
        check!(n, got > 0 && &out[..got as usize] == b"stopped echo (killed after 3 s)", "the raw stop's answer: {}", got);
        check!(n, most == 1, "{} echod processes at once during stop and start (want exactly 1: the old one until it ends)", most);
        let l = ask_text("echo", "start", &mut out);
        check!(n, l.is_ok() && out.starts_with(b"started echo") && echod_count() == 1, "start after the stop (16): one echod");

        // 17–18. listen_recv against our own echod (we play init on its connection channel).
        let (lst, lst_srv) = channel_create().unwrap_or((0, 0));
        let pid = spawn_ex("/bin/echod", &["echod"], &[(1, 1), (lst_srv, 4)], SPAWN_NO_FILES);
        close(lst_srv);
        check!(n, pid > 0, "own echod: {}", pid);
        let pulse = |text: &[u8], k: usize| -> (i64, [i64; 2]) {
            // Sends `text` with k reply ends; returns what came on the first and whether each end
            // was closed by the service.
            let mut mine = [0u64; 2];
            let mut theirs = [0u64; 2];
            for i in 0..k {
                let (a, b) = channel_create().unwrap_or((0, 0));
                mine[i] = a;
                theirs[i] = b;
            }
            let _ = chan_send_h(lst, text, &theirs[..k], 0);
            let mut b = [0u8; 64];
            let mut inf = RecvInfo::default();
            let mut first = ERROR_TIMED_OUT;
            let mut closed = [0i64; 2];
            if k > 0 {
                first = match wait_many(&[(mine[0], W_READABLE)], 2000) {
                    Ok(0) => ERROR_TIMED_OUT,
                    _ => chan_recv(mine[0], &mut b, CHAN_NONBLOCK, &mut inf),
                };
                if first > 0 && &b[..first as usize] != b"pong 7" {
                    first = -1000;
                }
                for i in 0..k {
                    let _ = wait_many(&[(mine[i], W_READABLE)], 2000);
                    let mut r = chan_recv(mine[i], &mut b, CHAN_NONBLOCK, &mut inf);
                    if r > 0 {
                        r = chan_recv(mine[i], &mut b, CHAN_NONBLOCK, &mut inf);
                    }
                    closed[i] = r;
                    close(mine[i]);
                }
            }
            (first, closed)
        };
        let (a, cl) = pulse(b"ping 7", 1);
        check!(n, a == 6 && cl[0] == ERROR_CLOSED, "a right ping: answer {} closed {}", a, cl[0]);
        let (c0, c1) = channel_create().unwrap_or((0, 0));
        // A client first, to count the service's handles.
        check!(n, chan_send_h(lst, b"client", &[c1], 0) == 0, "own echod: client");
        let handles0 = {
            let r = echo(c0, b"handles", &mut out);
            r.ok().and_then(|l| core::str::from_utf8(&out[..l]).ok()?.parse::<u64>().ok()).unwrap_or(0)
        };
        let mut bad_ok = true;
        for round in 0..20 {
            for (text, k) in [(&b"ping 8"[..], 0usize), (&b"ping 9"[..], 2), (&b"ping"[..], 1), (&b"ping x"[..], 1), (&b"ping 123456789012345678901"[..], 1)] {
                let (a, cl) = pulse(text, k);
                let answered = a > 0;
                let all_closed = cl[..k].iter().all(|&r| r == ERROR_CLOSED);
                if answered || !all_closed {
                    println!("svctest: bad pulse {:?} with {} handles (round {}): answer {} closed {:?}", core::str::from_utf8(text).unwrap_or(""), k, round, a, &cl[..k]);
                    bad_ok = false;
                }
            }
        }
        check!(n, bad_ok, "a bad pulse was answered or left a handle open");
        let handles1 = {
            let r = echo(c0, b"handles", &mut out);
            r.ok().and_then(|l| core::str::from_utf8(&out[..l]).ok()?.parse::<u64>().ok()).unwrap_or(0)
        };
        check!(n, handles0 > 0 && handles1 == handles0, "own echod's handles after 100 bad pulses: {} -> {}", handles0, handles1);
        check!(n, matches!(echo(c0, b"still", &mut out), Ok(5)), "own echod answers after the bad pulses");
        check!(n, chan_send(lst, b"stop", 0) == 0, "stop to own echod");
        let st = wait(pid as u64, 0).map(|(_, s)| s);
        check!(n, st == Ok(0), "own echod after stop: {:?}", st);
        close(c0);
        close(lst);

        // 19. 5 hang cycles: 1–4 restart (delays 100 ms, 1, 2, 4 s), the 5th -> broken.
        let l = ask_text("echo", "stop", &mut out);
        check!(n, l.is_ok(), "stop before the cycles");
        let l = ask_text("echo", "start", &mut out);
        check!(n, l.is_ok() && out.starts_with(b"started echo"), "start before the cycles");
        let mut pid = wait_state("echo", "running", 3000, |p, _| p != 0).map(|x| x.0).unwrap_or(0);
        for cycle in 1..=5 {
            sleep_ms(2500); // past the start period's first answer
            check!(n, tell_echo(b"hang", &mut out) == "hanging", "hang (cycle {})", cycle);
            if cycle < 5 {
                let prev = pid;
                let e = wait_state("echo", "running", 40_000, |p, _| p != prev && p != 0);
                check!(n, e.is_some(), "cycle {}: echo not back: {:?}", cycle, status("echo").map(|s| (s.2, s.3)));
                pid = e.map(|x| x.0).unwrap_or(0);
                check!(n, tell_echo(b"ok", &mut out) == "ok", "cycle {}: the new echo answers", cycle);
            } else {
                let b = wait_state("echo", "broken", 40_000, |p, _| p == 0);
                check!(n, b.is_some(), "the 5th hang in less than 10 min did not make echo broken: {:?}", status("echo").map(|s| (s.2, s.3)));
            }
        }
        let l = ask_text("echo", "start", &mut out);
        check!(n, l.is_ok() && out.starts_with(b"started echo") && echod_count() == 1, "start after the cycles");

        // 19a. A client gone before the answer to its stop: echo stops all the same.
        sleep_ms(500);
        let (mine, theirs) = channel_create().unwrap_or((0, 0));
        check!(n, chan_send_h(SVC, b"stop echo", &[theirs], 0) == 0, "raw stop (19a)");
        close(mine);
        check!(n, wait_state("echo", "stopped", 10_000, |p, _| p == 0).is_some(), "echo not stopped after its client left: {:?}", status("echo").map(|s| (s.2, s.3)));
        let l = ask_text("echo", "start", &mut out);
        check!(n, l.is_ok() && out.starts_with(b"started echo"), "start (19a)");

        // 20. start / stop on the program channel (slot 5): refused.
        let r = svc_start_via(PROG_SVC, "echo", &mut out).map(|t| t == "not allowed");
        check!(n, r == Ok(true), "start on the program channel: {:?}", r);
        let r = svc_stop_via(PROG_SVC, "echo", &mut out).map(|t| t == "not allowed");
        check!(n, r == Ok(true), "stop on the program channel: {:?}", r);
        check!(n, state_is("echo", "running").is_some(), "echo after the refused requests");

        // 21. A hung netd comes back by itself, no kill from here.
        let net = wait_state("net0", "running", 10_000, |p, _| p != 0);
        check!(n, net.is_some(), "net0 not running");
        let (np, _) = net.unwrap_or((0, 0));
        let net_status = |out: &mut [u8]| -> bool {
            let Ok(c) = svc_connect("net0") else { return false };
            let ok = chan_send(c, b"status", 0) == 0 && {
                let mut inf = RecvInfo::default();
                let r = match wait_many(&[(c, W_READABLE)], 5000) {
                    Ok(0) | Err(_) => -1,
                    _ => chan_recv(c, out, CHAN_NONBLOCK, &mut inf),
                };
                r > 0 && core::str::from_utf8(&out[..r as usize]).unwrap_or("").contains("netd-status")
            };
            close(c);
            ok
        };
        check!(n, net_status(&mut out), "net0 status before the hang");
        let c = svc_connect("net0").unwrap_or(0);
        let r = echo(c, b"hang", &mut out);
        check!(n, matches!(r, Ok(l) if out[..l].starts_with(b"hanging")), "netd did not take hang: {:?}", r);
        let t0 = uptime_ms();
        let back = wait_state("net0", "running", 90_000, |p, _| p != np && p != 0);
        close(c);
        check!(n, back.is_some(), "a hung netd was not restarted by itself in 90 s: {:?}", status("net0").map(|s| (s.2, s.3)));
        let mut ok = false;
        for _ in 0..20 {
            if net_status(&mut out) {
                ok = true;
                break;
            }
            sleep_ms(500);
        }
        check!(n, ok, "the new netd does not answer status");
        println!("svctest: a hung netd came back by itself in {} ms", uptime_ms() - t0);
        0
    })();
    *nref = n;
    r
}

