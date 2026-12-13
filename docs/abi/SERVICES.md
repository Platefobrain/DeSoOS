# Service protocols

Ordinary programs talk to user-space services over channels ([SYSCALLS.md](SYSCALLS.md): `chan_send` /
`chan_recv`, a message of at most `MSG_MAX` bytes and `MSG_HANDLES` handles). Each service protocol here has **its
own version**, apart from the ABI: a change to netd raises "net", not the ABI, and the ELF note says nothing about
services. SERVICES TEST checks the versions and the rules below in QEMU (`[SERVICES TEST]`).

| Protocol | Version | Who serves it | How a program reaches it |
|---|---|---|---|
| `svc` – the service manager | 1.0 | init | the channel in slot 3 (`SVC`), when the starter gave one |
| `net` – the network | 1.0 | netd, one per card (`net0`, `net1`, …) | `connect net0` on the `svc` channel |
| `gui` – windows | 1.0 | windowd (v0.86) | `connect gui` on the `svc` channel – byte by byte in [`../gui/PROTOCOL.md`](../gui/PROTOCOL.md) |
| `audio` – sound | 1.0 | audiod, one per HD Audio controller (`audio0`, `audio1`, v0.88) | `connect audio0` on the `svc` channel – byte by byte in [`../audio/PROTOCOL.md`](../audio/PROTOCOL.md) |
| `time` – the clock | 1.0 | the kernel | system calls `SYS_TIME` / `SYS_TIME_BOUND` – no channel |

Internal, without a promise (they may change in any version): the shell's program channel and administration
requests (`kill`), netd's administrator requests (`set`, `dns`, `renew`, `dhcp`, `rxrestart`), the time service's
channel to netd (timekeeper), usbd / blkd, `sysctl`, edud / echod (test services).

## Versions – the rules

1. A new request `version` answers `<protocol> <major>.<minor>` – exactly that text: the protocol's name, one space,
   two decimal numbers 0–65535 without leading zeros and a dot between them (netd adds its usual `\n`).
2. Within one major version a protocol only adds: an existing request and its answer never change; new abilities
   come as new requests (the minor goes up). A changed answer is a new major.
3. A service from before `version` answers it as any unknown request (below) – a client takes that as **1.0**.
4. A client never panics on an answer: an answer that is not what the protocol says is an error of that request
   (`libdeso`: `ERROR_IO`), a channel closed half-way is `ERROR_CLOSED`, no answer within its own limit is
   `ERROR_TIMED_OUT`.

`libdeso`: `svc_version()` / `svc_version_via(svc, timeout_ms)`, `net_version(connection, timeout_ms)`,
`parse_version(answer, protocol)` – each gives `(major, minor)`.

## Client limits

A client never waits for a service without an end. `libdeso` (not the kernel – ABI 1.0 is unchanged):

| Call | Waits for | Limit | Past the limit |
|---|---|---|---|
| `svc_list`, `svc_kill`, `svc_narrow`, `svc_start` (and `_via`) | init's answer | 5 s | `ERROR_TIMED_OUT` |
| `svc_stop` (and `_via`) | init's answer, which comes when the service has ended (a disk service is synced first) | 45 s – for the expected run, not a guarantee | `ERROR_TIMED_OUT` (init finishes the stop anyway; `svc_list` shows how it ended) |
| every request to init, `svc_connect` too | room in init's queue (64 messages) | 5 s | `ERROR_TIMED_OUT` |
| `udp_open_via` | netd's answer (it resolves the name and asks ARP first) | 10 s | the text `no answer from the network service within 10 s` |
| `svc_version_via`, `net_version` | the answer | the caller's `timeout_ms` | `ERROR_TIMED_OUT` |

The reply end is closed at the limit, so a late answer lands in a closed channel and is dropped. The service is
neither told nor killed; a UDP socket netd made for a client that is gone is freed when netd finds the client's
connection closed. A service that closed its channel is still `ERROR_CLOSED` at once (no waiting), Ctrl+C still
`ERROR_INTERRUPTED`. Programs built with the frozen `sdk/compat/abi-1.0` keep that library's behaviour.

## svc 1.1 – the service manager (init)

svc 1.1 (DeSo OS v0.92) adds `start` and `stop` and the `stopping` state; everything of 1.0 is unchanged. A 1.0
manager answers `start` / `stop` with `unknown request`.

Every request is one message on the `svc` channel carrying **exactly one handle** – the channel end the answer goes
to; a message without a handle (or with more) is dropped. The `svc` end a program holds can only send (`R_SEND`,
`R_DUP`).

| Request (text, no `\n`) | Answer | Then |
|---|---|---|
| `version` | `svc 1.1` on the reply handle | the reply handle is closed |
| `connect NAME` | none: the handle is passed to the service `NAME` as the client's channel end (netd gets with it the text `net0 client [listen] [udp]` – the rights) | an unknown or stopped service, or a right the channel lacks: the handle is closed, the first operation on the client's end gives `ERROR_CLOSED` |
| `narrow TOKENS` | `narrowed` + one handle: a new `svc` channel that only connects to the network – `TOKENS` from `net`, `listen`, `udp`; never more than the channel asking has | the reply handle is closed; nothing to give: closed without an answer |
| `list` | lines `NAME STATE pid N restarts N (PROGRAM)\n`; a service without a heartbeat: `… (PROGRAM) heartbeat off\n` (its `running` means only that the process lives). STATE: `running`, `restarting`, `stopping`, `stopped`, `broken`, `no device`, `no driver` | the reply handle is closed |
| `kill NAME` | `killed NAME (pid N)`, `not allowed`, `no such service`, `not running` – the service is restarted by init's rules (`restarting` until its old process is gone) | the reply handle is closed |
| `start NAME` (1.1) | `started NAME (pid N)` – a `stopped` or `broken` service, its failure counters from zero; `already running` (also while init waits to restart it or for its old process to end); `stopping`; `no device`; `no driver`; `no such service`; `not allowed` | the reply handle is closed |
| `stop NAME` (1.1) | when the service has ended: `stopped NAME (exited in N ms)` or `stopped NAME (killed after 3 s)`; `stop NAME failed: pid N did not end after kill` (it stays `stopping`); at once: `stopping`, `not running`, `no such service`, `not allowed`. A stopped service is not restarted until `start` | the reply handle is closed (also when the client has gone meanwhile) |
| anything else – an unknown request, or a known one with extra words (`version 2`) | `unknown request` | the reply handle is closed; the `svc` channel stays as it was |

`kill`, `start` and `stop` only on the shell's own channel (the program channel and narrowed ones: `not allowed`);
the shell gives it to `/bin/netconfig` and `/bin/services`. Never two instances: a new process of a service starts
only after the old one has ended (init has its PID back), whatever asked for it.

A manager from before `version` (DeSo OS before v0.81) closed the reply handle without an answer for any unknown
request: `svc_version_via` takes "closed without an answer, while the `svc` channel itself is still open" as 1.0 (it
checks the channel with an empty message without a handle, which every manager drops).

Limits: a request at most 128 bytes (longer: dropped, its handles closed); init answers at once (but `stop`), so a
client's own limit of a few seconds (`svc_version`: 2 s) is plenty – except while init syncs the disks before
stopping a disk service: requests then wait in the queue (64 messages) and may time out; when init serves them, the
service is `stopping` and its connection channel closed. When init's end of the channel is gone, `chan_send` gives
`ERROR_CLOSED`.

### The connection channel – the service's side (1.1)

What init sends on a service's connection channel (slot 4) – only init can send there, so none of it can be forged
by a program:

| Message | Handles | Meaning | The service |
|---|---|---|---|
| any text (`edu`, `net0 client listen`, …) | 1 – the client's channel end | a new client | serves it |
| `ping N` (N: 1–20 decimal digits) | 1 – a reply channel for this question | the heartbeat | answers `pong N` (the same N, no handle) on it and closes it |
| `stop` | 0 | init stops the service | ends now (after its own cleanup) |

The channel closed (init ended) does not mean "stop": a service may end once it has no clients (usbd waits – the
kernel unmounts its disks first). libdeso's `listen_recv(LISTEN, &mut msg)` does all of it: it answers `ping` itself
(a heartbeat text with 0 or 2+ handles, or not exactly `ping N`: every handle closed, no answer), returns
`Listen::Client(len, end)`, `Listen::Stop`, `Listen::Closed` or `Listen::Nothing`, and drops anything else (closing
its handles). Init counts as an answer only exactly `pong N` with the current N and no handle on that question's
channel before it closed it; 3 misses in a row → the service is killed and restarted ("not answering"). The limit is
the manifest's `heartbeat` (6–600 s of init's supervision time, default 30; `off`: no questions); questions every
limit/3; misses count after the first answer or 2× limit after the start. A service that does not use `listen_recv`
must answer the same way or set `heartbeat off`.

### DMA of the services' devices

`services` (the shell's program, over `list`) prints after the table how the services' devices may use DMA – the
kernel's text `sysinfo("dma")`, not part of svc 1.x: `isolated by the IOMMU` (each claimed device reaches only its own
buffers), `NOT isolated` (no IOMMU, or `DESO_IOMMU=off` – as before v0.85) or `denied` (`DESO_IOMMU=require` without a
working IOMMU: `dma_alloc` gives `ERROR_ACCESS_DENIED`), then one line per claimed device (`DMA isolated`,
`DMA unprotected`, `DMA denied`, `failed`). The ABI does not change: `dma_alloc` could always refuse, and the address
`dma_phys` gives is still the physical one – with an IOMMU the device can use it only for that buffer.

## net 1.0 – the network (netd)

The channel end from `connect net0` is one connection. Every request is one message of text (spaces separate the
words); every answer is one message of one or more lines, each ending with `\n`. One request at a time per
connection – a request while one runs gets `netd: busy - one request at a time per connection`. A program may hold
many connections.

| Request | Answer |
|---|---|
| `version` | `net 1.0\n` |
| `status` | the first line `NAME: CHIP (VVVV:DDDD), MAC xx:xx:xx:xx:xx:xx, link up\|down`, then more lines for people |
| `resolve NAME` | `NAME is a.b.c.d[, a.b.c.d…] (…)\n`; any other line is a failure (its text for people) |
| `ping HOST [COUNT]` | one line per answer, as they come, a summary, then `ping-end` |
| `arp a.b.c.d` | `arp a.b.c.d is-at xx:xx:xx:xx:xx:xx in N ms` or `arp: …` |
| `tcp HOST PORT` | `connected a.b.c.d:port from a.b.c.d:port in N ms` – from then on the connection **is the socket**: every message to netd is data to send, every message from netd is received data; closing the channel closes the connection; the peer's end is `ERROR_CLOSED`; a reset or timeout sends one empty message first (data never comes as an empty message). A failure: a line starting `tcp: ` and the connection stays a request channel |
| `udp HOST PORT` (the `udp` right) | `udp a.b.c.d:port from a.b.c.d:port` – from then on every message is one datagram (at most `UDP_MAX` = 1472 bytes) to / from exactly that peer. A failure: a line starting `udp: ` |
| `listen PORT` (the `listen` right; 0 = any) | `listening on port N`; each accepted connection then comes as a message `accepted a.b.c.d:port to port N` carrying a new channel – that connection's socket (as after `tcp`) |
| anything else – an unknown request, or a known one with extra words (`status x`) | `netd: unknown request "…" (…list of requests…)\n`; the connection stays usable |
| an administrator request without the right | `netd: "set" is an administrator request - not allowed for this program\n` |

The text of lines "for people" (the rest of `status`, the reasons after `tcp: ` …) is not part of the protocol – a
program relies on the forms in the table. netd from before `version` answers it with `netd: unknown request` – 1.0.
netd closing the connection (it ended – init restarts it) is `ERROR_CLOSED` on the next operation; a client
reconnects with `connect net0`.

## audio 1.0 – sound (audiod)

A binary protocol like `gui`: OPEN (S16_LE, 48000 Hz, 2 channels, a buffer in bytes) → OPENED; DATA (frames in the
message); DRAIN → DRAINED; VOLUME 0–100 → VOLUME_SET; POSITION (frames u64); ERROR (the ABI's code). The text request
`version` answers `audio 1.0` (no `\n`); `status` is internal. One program at a time per controller – a second
connection gets ERROR(`ERROR_BUSY`) and is closed. Everything, byte by byte, with the refusals and the flow control:
[`../audio/PROTOCOL.md`](../audio/PROTOCOL.md). Tested by AUDIO TEST (`/bin/audiotest`), not SERVICES TEST.

## time 1.0 – the clock

Not a channel: `SYS_TIME` (`time_unix()` – the seconds since 1970 and whether the clock is trusted) and
`SYS_TIME_BOUND` (`time_bound()` – the lowest time the system can prove, the last known good time) are system calls
of ABI 1.0 ([SYSCALLS.md](SYSCALLS.md)). The time service (timekeeper) that sets the clock (NTS / NTP through netd) is
internal; its version is the version of these calls.

## Tests

SERVICES TEST runs `/bin/prototest` through the real init (`init test /bin/prototest`, net0 on the test card):

| Case | Expected |
|---|---|
| an old client → the new services | `list`, `connect net0`, `status` as before |
| a new client → the new services | `svc 1.1`, `net 1.0`; the connection still works after `version` |
| an unknown request | `svc`: `unknown request`, the reply handle closed, the `svc` channel alive; `net`: `netd: unknown request "bogus"`, the connection alive |
| an unknown field | `version 2` → `unknown request`; `connect net0 extra` → closed without an answer; `status extra` → `netd: unknown request`; the channels alive |
| a new client → an old service (a fake) | `svc`: the reply closed without an answer → 1.0; `net`: `netd: unknown request` → 1.0 |
| newer services (fakes) | `svc 1.7`, `net 1.3`, `2.0` read as they are – the client decides |
| garbage, `svc 01.0`, `net 1.x`, an answer with a handle | `ERROR_IO` (the handle closed), no panic |
| the service closes the channel half-way | `ERROR_CLOSED` |
| the service never answers | `ERROR_TIMED_OUT` after the client's limit |
| a manager / netd that stops answering (fakes) | `svc_narrow` / `svc_kill` `ERROR_TIMED_OUT` after 5 s, `udp_open_via` after 10 s, a full queue: `svc_connect` after 5 s; a closed one at once |
| a client closes its UDP connection | netd's socket count (`udp=` in `status`) goes back |

## Compared with other systems

| | Service protocols | Versions |
|---|---|---|
| Linux | D-Bus interfaces, sockets with their own formats | per interface (`org.foo.Bar1`), none on most sockets |
| Windows | RPC / COM interfaces | interface GUIDs; a new version = a new interface |
| Redox | schemes (`tcp:`, `udp:`) – paths and `read` / `write` | none |
| **DeSo OS** | channels + text requests (svc, net), binary messages (gui, audio), handles in messages | `version` per protocol; only additions within a major; old service = 1.0 |
