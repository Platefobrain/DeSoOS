// libdeso::net – The network service (netd): UDP sockets.

#[allow(unused_imports)]
use crate::*;

/// How long `udp_open_via` waits for netd's answer (ms): netd resolves the name first (DNS
/// 1 + 1 + 2 s) and asks ARP, so this is above netd's own longest path.
pub(crate) const UDP_OPEN_TIMEOUT_MS: u64 = 10_000;

/// A connected UDP socket through `svc` (SVC or a narrowed channel) to card `card`:
/// Ok(channel) – every message is one datagram (`udp_send`), every received message one
/// datagram from exactly that peer; Err(n) – netd's (or the connection's) refusal is in
/// `reply[..n]`.  No answer within `UDP_OPEN_TIMEOUT_MS`: Err with "no answer from the network
/// service within 10 s" – the connection is closed, and netd frees a socket it made for it
/// when it finds the connection closed.
pub fn udp_open_via(svc: u64, card: &str, host: &str, port: u16, reply: &mut [u8]) -> Result<u64, usize> {
    let put = |t: &[u8], reply: &mut [u8]| {
        let n = t.len().min(reply.len());
        reply[..n].copy_from_slice(&t[..n]);
        n
    };
    let Ok(c) = svc_connect_via(svc, card) else { return Err(put(b"no network service", reply)) };
    let mut req = [0u8; 300];
    let mut n = 0;
    let mut digits = [0u8; 5];
    let mut d = 5;
    let mut v = port;
    loop {
        d -= 1;
        digits[d] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    for part in [b"udp ".as_slice(), host.as_bytes(), b" ", &digits[d..]] {
        if n + part.len() > req.len() {
            close(c);
            return Err(put(b"host name too long", reply));
        }
        req[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    let deadline = uptime_ms().saturating_add(UDP_OPEN_TIMEOUT_MS);
    if crate::svc::send_until(c, &req[..n], &[], deadline) != 0 {
        close(c);
        return Err(put(b"no answer from the network service", reply));
    }
    let r = match crate::svc::answer_on(c, reply, deadline.saturating_sub(uptime_ms()).max(1)) {
        Ok(r) => r,
        Err(ERROR_TIMED_OUT) => {
            close(c);
            return Err(put(b"no answer from the network service within 10 s", reply));
        }
        Err(_) => 0,
    };
    if r == 0 {
        close(c);
        return Err(put(b"no answer from the network service", reply));
    }
    if reply[..r].starts_with(b"udp ") && reply[..r].windows(6).any(|w| w == b" from ") {
        return Ok(c);
    }
    close(c);
    Err(r)
}

/// One datagram on a UDP socket; ERROR_MESSAGE_TOO_LARGE above UDP_MAX (nothing sent).
pub fn udp_send(c: u64, data: &[u8]) -> i64 {
    if data.len() > UDP_MAX {
        return ERROR_MESSAGE_TOO_LARGE;
    }
    chan_send(c, data, 0)
}

/// The network protocol's version ("net") on a connection from `svc_connect("net0")`
/// (docs/abi/SERVICES.md): Ok((major, minor)) from "net M.N"; a netd from before `version`
/// answers "netd: unknown request …" – Ok((1, 0)).  Errors: ERROR_TIMED_OUT (no answer within
/// `timeout_ms`), ERROR_CLOSED (netd closed the connection), ERROR_IO (an answer that is not a
/// version – never a panic).  The connection stays usable after it.
pub fn net_version(c: u64, timeout_ms: u64) -> Result<(u16, u16), i64> {
    let r = chan_send(c, b"version", 0);
    if r != 0 {
        return Err(r);
    }
    let mut buf = [0u8; 512];
    let n = crate::svc::answer_on(c, &mut buf, timeout_ms)?;
    if buf[..n].starts_with(b"netd: unknown request") {
        return Ok((1, 0));
    }
    parse_version(&buf[..n], "net").ok_or(ERROR_IO)
}
