// libdeso::svc – The service manager (init): connecting to services, narrowed channels, the service list,
// starting / stopping services, and the service side of a connection channel (`listen_recv`).

#[allow(unused_imports)]
use crate::*;

/// How long the requests to the service manager below wait for init (ms).  Init answers at
/// once; past this the call gives ERROR_TIMED_OUT and the program goes on – init itself is
/// neither told nor killed (docs/abi/SERVICES.md).
pub(crate) const SVC_TIMEOUT_MS: u64 = 5000;

/// How long `svc_stop` waits for its answer (ms): init answers when the service has ended – up to
/// 3 s for the service to end by itself, 5 s after a kill, and for a disk service its sync first
/// (bounded by the USB request limits, up to about 30 s).  A limit chosen for the expected run,
/// not a guarantee: past it the call gives ERROR_TIMED_OUT and init finishes the stopping anyway
/// (`svc_list` then shows how it ended).
pub(crate) const SVC_STOP_TIMEOUT_MS: u64 = 45_000;

/// Sends one request with its handles, waiting for room in the queue until `deadline`
/// (uptime ms): a full queue of a manager that stopped answering must not hold the
/// caller forever.  On any error the handles stay with the caller.
pub(crate) fn send_until(c: u64, msg: &[u8], hs: &[u64], deadline: u64) -> i64 {
    loop {
        let r = chan_send_h(c, msg, hs, CHAN_NONBLOCK);
        if r != ERROR_WOULD_BLOCK {
            return r;
        }
        if uptime_ms() >= deadline {
            return ERROR_TIMED_OUT;
        }
        sleep_ms(10);
    }
}

/// Sends `msg` with a new reply channel to init and waits for one answer until
/// `SVC_TIMEOUT_MS` has passed.  Ok(reply end) when an answer is waiting on it (or the other
/// side closed it – the caller's receive then reports ERROR_CLOSED); Err otherwise (the reply
/// end is closed: a late answer lands in a closed channel and is dropped).
fn ask(svc: u64, msg: &[u8]) -> Result<u64, i64> {
    ask_for(svc, msg, SVC_TIMEOUT_MS)
}

/// `ask` with its own limit (ms).
#[allow(unexpected_cfgs)]
fn ask_for(svc: u64, msg: &[u8], limit_ms: u64) -> Result<u64, i64> {
    let deadline = uptime_ms().saturating_add(limit_ms);
    let (mine, theirs) = channel_create()?;
    let r = send_until(svc, msg, &[theirs], deadline);
    if r != 0 {
        close(mine);
        close(theirs);
        return Err(r);
    }
    let left = deadline.saturating_sub(uptime_ms()).max(1);
    // Mutant (tests/reliability-mutants.sh): practically no limit.  (The SDK builds this file
    // without that cfg declared – the allow on `ask` keeps it quiet there.)
    #[cfg(reliab_mutant = "nolimit")]
    let left = 3_600_000;
    match wait_many(&[(mine, W_READABLE)], left) {
        Ok(0) => {
            close(mine);
            Err(ERROR_TIMED_OUT)
        }
        Ok(_) => Ok(mine),
        Err(e) => {
            close(mine);
            Err(e)
        }
    }
}

/// Connects to a service by name (e.g. "edu") – returns a channel end for
/// talking to the service.  Unknown / not running service: the channel is closed by
/// init, the first operation on it gives ERROR_CLOSED.  Waits for init only while its queue is
/// full, at most `SVC_TIMEOUT_MS` (ERROR_TIMED_OUT).
pub fn svc_connect(name: &str) -> Result<u64, i64> {
    svc_connect_via(SVC, name)
}

/// `svc_connect` through another service channel (e.g. a narrowed one).
pub fn svc_connect_via(svc: u64, name: &str) -> Result<u64, i64> {
    let mut msg = [0u8; 64];
    let p = b"connect ";
    if p.len() + name.len() > msg.len() {
        return Err(-22);
    }
    msg[..p.len()].copy_from_slice(p);
    msg[p.len()..p.len() + name.len()].copy_from_slice(name.as_bytes());
    let (mine, theirs) = channel_create()?;
    let r = send_until(svc, &msg[..p.len() + name.len()], &[theirs], uptime_ms().saturating_add(SVC_TIMEOUT_MS));
    if r != 0 {
        close(mine);
        close(theirs);
        return Err(r);
    }
    Ok(mine)
}

/// A narrowed service channel from init (for a sandboxed program's slot 3): it
/// opens only network connections – `tokens` "net" (client: connect, resolve,
/// ping), plus "listen" (servers) and / or "udp" (UDP sockets).  No other services, no administrator
/// requests (DNS server, DHCP renew).  A narrowed channel can only narrow further.
/// No answer within `SVC_TIMEOUT_MS`: ERROR_TIMED_OUT.
pub fn svc_narrow(tokens: &str) -> Result<u64, i64> {
    svc_narrow_via(SVC, tokens)
}

/// `svc_narrow` through another service channel (narrowing a narrowed one).
pub fn svc_narrow_via(svc: u64, tokens: &str) -> Result<u64, i64> {
    let mut msg = [0u8; 64];
    let p = b"narrow ";
    if p.len() + tokens.len() > msg.len() {
        return Err(-22);
    }
    msg[..p.len()].copy_from_slice(p);
    msg[p.len()..p.len() + tokens.len()].copy_from_slice(tokens.as_bytes());
    let mine = ask(svc, &msg[..p.len() + tokens.len()])?;
    let mut buf = [0u8; 64];
    let mut hs = [0u64; 1];
    let mut info = RecvInfo::default();
    let r = chan_recv_h(mine, &mut buf, &mut hs, CHAN_NONBLOCK, &mut info);
    close(mine);
    if r < 0 {
        return Err(r);
    }
    if info.handles != 1 {
        return Err(-13);
    }
    Ok(hs[0])
}

/// Service list from init (lines "name state pid N restarts N (program)")
/// into `buf`; returns the length.  No answer within `SVC_TIMEOUT_MS`: ERROR_TIMED_OUT.
pub fn svc_list(buf: &mut [u8]) -> Result<usize, i64> {
    let mine = ask(SVC, b"list")?;
    let mut msg = [0u8; MSG_MAX];
    let mut info = RecvInfo::default();
    let r = chan_recv(mine, &mut msg, CHAN_NONBLOCK, &mut info);
    close(mine);
    if r < 0 {
        return Err(r);
    }
    let n = (r as usize).min(buf.len());
    buf[..n].copy_from_slice(&msg[..n]);
    Ok(n)
}

/// Ends a service through init ("kill <name>"; init restarts it by its rules) –
/// the answer: "killed <name> (pid N)", "not allowed", "no such service" or
/// "not running" (into `buf`).  Only with the shell's own service channel.  No answer within
/// `SVC_TIMEOUT_MS`: ERROR_TIMED_OUT (the service is not touched by the library).
pub fn svc_kill<'a>(name: &str, buf: &'a mut [u8]) -> Result<&'a str, i64> {
    svc_kill_via(SVC, name, buf)
}

/// `svc_kill` through another service channel (the program channel: refused).
pub fn svc_kill_via<'a>(svc: u64, name: &str, buf: &'a mut [u8]) -> Result<&'a str, i64> {
    let mut msg = [0u8; 64];
    let p = b"kill ";
    if p.len() + name.len() > msg.len() {
        return Err(ERROR_INVALID_ARGUMENT);
    }
    msg[..p.len()].copy_from_slice(p);
    msg[p.len()..p.len() + name.len()].copy_from_slice(name.as_bytes());
    let mine = ask(svc, &msg[..p.len() + name.len()])?;
    let mut info = RecvInfo::default();
    let r = chan_recv(mine, buf, CHAN_NONBLOCK, &mut info);
    close(mine);
    if r < 0 {
        return Err(r);
    }
    Ok(core::str::from_utf8(&buf[..r as usize]).unwrap_or(""))
}

/// One request "<verb> <name>" through `svc` and its text answer into `buf`, waiting up to
/// `limit_ms` for it.
fn admin<'a>(svc: u64, verb: &[u8], name: &str, buf: &'a mut [u8], limit_ms: u64) -> Result<&'a str, i64> {
    let mut msg = [0u8; 64];
    if verb.len() + 1 + name.len() > msg.len() {
        return Err(ERROR_INVALID_ARGUMENT);
    }
    msg[..verb.len()].copy_from_slice(verb);
    msg[verb.len()] = b' ';
    let n = verb.len() + 1 + name.len();
    msg[verb.len() + 1..n].copy_from_slice(name.as_bytes());
    let mine = ask_for(svc, &msg[..n], limit_ms)?;
    let mut info = RecvInfo::default();
    let r = chan_recv(mine, buf, CHAN_NONBLOCK, &mut info);
    close(mine);
    if r < 0 {
        return Err(r);
    }
    Ok(core::str::from_utf8(&buf[..r as usize]).unwrap_or(""))
}

/// Starts a stopped or broken service ("start <name>", svc 1.1; the counters of failures start
/// from zero) – the answer: "started <name> (pid N)", "already running" (also while init waits to
/// restart it, or for the old process to end), "stopping", "no device", "no driver", "no such
/// service" or "not allowed" (into `buf`).  Only with the shell's own service channel.  No answer
/// within `SVC_TIMEOUT_MS`: ERROR_TIMED_OUT.  A manager of svc 1.0 answers "unknown request".
pub fn svc_start<'a>(name: &str, buf: &'a mut [u8]) -> Result<&'a str, i64> {
    svc_start_via(SVC, name, buf)
}

/// `svc_start` through another service channel (the program channel: refused).
pub fn svc_start_via<'a>(svc: u64, name: &str, buf: &'a mut [u8]) -> Result<&'a str, i64> {
    admin(svc, b"start", name, buf, SVC_TIMEOUT_MS)
}

/// Stops a service ("stop <name>", svc 1.1): init tells it to end ("stop" on its connection
/// channel; a disk service is synced first), kills it after 3 s, and answers when it has ended:
/// "stopped <name> (exited in N ms)", "stopped <name> (killed after 3 s)", "stop <name> failed:
/// pid N did not end after kill" (it stays "stopping"), "stopping", "not running", "no such
/// service" or "not allowed".  A stopped service is not restarted until `svc_start`.  Waits up to
/// `SVC_STOP_TIMEOUT_MS` (45 s – a limit for the expected run, not a guarantee): ERROR_TIMED_OUT.
pub fn svc_stop<'a>(name: &str, buf: &'a mut [u8]) -> Result<&'a str, i64> {
    svc_stop_via(SVC, name, buf)
}

/// `svc_stop` through another service channel (the program channel: refused).
pub fn svc_stop_via<'a>(svc: u64, name: &str, buf: &'a mut [u8]) -> Result<&'a str, i64> {
    admin(svc, b"stop", name, buf, SVC_STOP_TIMEOUT_MS)
}

/// What came on a service's connection channel (`listen_recv`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Listen {
    /// A new client: the message's length in `msg` and the client's channel end.
    Client(usize, u64),
    /// Init stops the service ("stop", svc 1.1): end now (after your own cleanup).
    Stop,
    /// The connection channel is closed (init ended): no new clients – keep serving the ones
    /// you have (a disk service waits for the kernel to unmount its disks).
    Closed,
    /// Nothing for the service (the queue is empty, or only heartbeat questions and messages that
    /// were dropped came).
    Nothing,
}

/// The service side of the connection channel (slot 4): one receive like `chan_recv_h` with
/// CHAN_NONBLOCK, but init's heartbeat is answered here, so a service never sees it:
///   * "ping N" (N: 1-20 digits) with exactly one handle – "pong N" is sent on that handle and the
///     handle closed (whatever the send gives), then the next message is read;
///   * a heartbeat text ("ping" or "ping <anything>") that is not exactly that, or comes with 0
///     or 2+ handles – every handle closed, no answer, the next message is read;
///   * "stop" without a handle – `Listen::Stop`;
///   * a message with exactly one handle – `Listen::Client`;
///   * anything else (no handle, several handles, too long) – dropped, its handles closed.
/// Only init can send on this channel (clients get channel ends of their own), so nothing here can
/// be forged by a program.  Call it whenever the channel is readable (wait_many).
pub fn listen_recv(listen: u64, msg: &mut [u8]) -> Listen {
    // At most one queue's worth per call (MSG_QUEUE is 64) – never an endless loop.
    for _ in 0..80 {
        let mut hs = [0u64; MSG_HANDLES];
        let mut info = RecvInfo::default();
        let r = chan_recv_h(listen, msg, &mut hs, CHAN_NONBLOCK, &mut info);
        if r == ERROR_CLOSED {
            return Listen::Closed;
        }
        if r == ERROR_MESSAGE_TOO_LARGE {
            // Longer than the caller's buffer or with more handles than a message may carry:
            // taken out and dropped.
            let mut big = [0u8; MSG_MAX];
            let r2 = chan_recv_h(listen, &mut big, &mut hs, CHAN_NONBLOCK, &mut info);
            if r2 < 0 {
                return Listen::Nothing;
            }
            for &h in &hs[..info.handles as usize] {
                close(h);
            }
            continue;
        }
        if r < 0 {
            return Listen::Nothing;
        }
        let n = r as usize;
        let nh = info.handles as usize;
        let text = &msg[..n];
        if text == b"ping" || text.starts_with(b"ping ") {
            let num = &text[text.len().min(5)..];
            let ok = nh == 1 && !num.is_empty() && num.len() <= 20 && num.iter().all(|c| c.is_ascii_digit());
            if ok {
                let mut pong = [0u8; 25];
                pong[..5].copy_from_slice(b"pong ");
                pong[5..5 + num.len()].copy_from_slice(num);
                chan_send(hs[0], &pong[..5 + num.len()], CHAN_NONBLOCK);
            }
            for &h in &hs[..nh] {
                close(h);
            }
            continue;
        }
        if text == b"stop" && nh == 0 {
            return Listen::Stop;
        }
        if nh == 1 {
            return Listen::Client(n, hs[0]);
        }
        for &h in &hs[..nh] {
            close(h);
        }
    }
    Listen::Nothing
}

/// The version of a service protocol from its answer to `version` (docs/abi/SERVICES.md):
/// exactly "`proto` MAJOR.MINOR", one optional "\n" at the end, numbers 0-65535 without
/// leading zeros.  None for anything else.
pub fn parse_version(reply: &[u8], proto: &str) -> Option<(u16, u16)> {
    let r = reply.strip_suffix(b"\n").unwrap_or(reply);
    let rest = r.strip_prefix(proto.as_bytes())?.strip_prefix(b" ")?;
    let dot = rest.iter().position(|&c| c == b'.')?;
    let num = |d: &[u8]| -> Option<u16> {
        if d.is_empty() || d.len() > 5 || (d.len() > 1 && d[0] == b'0') || !d.iter().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let v = d.iter().fold(0u32, |a, &c| a * 10 + (c - b'0') as u32);
        u16::try_from(v).ok()
    };
    Some((num(&rest[..dot])?, num(&rest[dot + 1..])?))
}

/// One answer on `c` within `timeout_ms`: Ok(length) of a message without handles; a message
/// with handles is a bad answer (its handles are closed): ERROR_IO; no answer in time:
/// ERROR_TIMED_OUT; the other side closed: ERROR_CLOSED.
pub(crate) fn answer_on(c: u64, buf: &mut [u8], timeout_ms: u64) -> Result<usize, i64> {
    match wait_many(&[(c, W_READABLE)], timeout_ms) {
        Ok(0) => return Err(ERROR_TIMED_OUT),
        Ok(_) => {}
        Err(e) => return Err(e),
    }
    let mut hs = [0u64; MSG_HANDLES];
    let mut info = RecvInfo::default();
    let r = chan_recv_h(c, buf, &mut hs, CHAN_NONBLOCK, &mut info);
    if r < 0 {
        return Err(r);
    }
    if info.handles != 0 {
        for &h in &hs[..info.handles as usize] {
            close(h);
        }
        return Err(ERROR_IO);
    }
    Ok(r as usize)
}

/// The service manager's protocol version ("svc"): `svc_version_via(SVC, 2000)`.
pub fn svc_version() -> Result<(u16, u16), i64> {
    svc_version_via(SVC, 2000)
}

/// The service manager's protocol version through `svc` (docs/abi/SERVICES.md):
/// Ok((major, minor)) from "svc M.N"; a manager from before `version` closes the reply
/// channel without an answer (or answers "unknown request") – Ok((1, 0)), as long as the
/// service channel itself is still open.  Errors: ERROR_TIMED_OUT (no answer within
/// `timeout_ms`), ERROR_CLOSED (the service channel is closed), ERROR_IO (an answer that is
/// not a version – never a panic).
pub fn svc_version_via(svc: u64, timeout_ms: u64) -> Result<(u16, u16), i64> {
    let (mine, theirs) = channel_create()?;
    let r = chan_send_h(svc, b"version", &[theirs], 0);
    if r != 0 {
        close(mine);
        close(theirs);
        return Err(r);
    }
    let mut buf = [0u8; 256];
    let r = answer_on(mine, &mut buf, timeout_ms);
    close(mine);
    match r {
        Ok(n) if &buf[..n] == b"unknown request" => Ok((1, 0)),
        Ok(n) => parse_version(&buf[..n], "svc").ok_or(ERROR_IO),
        // Closed without an answer: an older manager – if the service channel is still there
        // (an empty message without a handle is ignored by every manager).
        Err(ERROR_CLOSED) => match chan_send(svc, &buf[..0], CHAN_NONBLOCK) {
            ERROR_CLOSED => Err(ERROR_CLOSED),
            _ => Ok((1, 0)),
        },
        Err(e) => Err(e),
    }
}
