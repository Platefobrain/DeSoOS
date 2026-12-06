# "audio 1.0" – the sound protocol

How a program plays sound through the sound service `audiod` (`audio0`, `audio1`…). The numbers are in
`user/lib/audio_proto.rs` (audiod and the programs use the same file); the client side of the system's programs –
connecting, flow control, a sine generator – in `user/lib/sound.rs`. Versions follow the rules of
[`../abi/SERVICES.md`](../abi/SERVICES.md): within 1.x only additions.

## Connecting

`connect audio0` on the `svc` channel (`svc_connect("audio0")`). The channel end is the connection; one program at a
time per controller: a connection that comes while another program is connected gets `ERROR(busy, 0)` and is
closed. The text request `version` (exactly these 7 bytes) answers `audio 1.0` (no `\n`). A program looking for
sound tries `audio0`, `audio1`, … and takes the first that answers `audio 1.x` (a controller with only digital
outputs has no running service – its connection is closed).

## Units

| What | Unit |
|---|---|
| samples | **S16_LE**: signed 16-bit, little-endian, interleaved – left, right |
| rate | **Hz**; 1.0 plays only 48000 |
| channels | 2 |
| a frame | one left + one right sample = 4 bytes |
| buffer | **bytes**, a multiple of 4, 4096 … 262144 (256 KiB) – audiod's queue for this program |
| position | **frames** of the program's data the controller has taken since OPEN, u64, never wrapping |
| volume | **percent** 0–100: 100 = the amplifier's 0 dB (no attenuation), 0 = mute |

## Messages

Every message is one channel message, little-endian; byte 0 is the type, byte 1 is always 0. Every byte shown as 0
(and every byte of a field not listed) must be 0, and a message must have exactly its length – anything else is
refused, so these bytes can get a meaning later without old programs being misread.

### Program → audiod

| Type | Bytes | Fields |
|---|---|---|
| OPEN 1 | 16 | 2: format u16 (1 = S16_LE), 4: rate u32, 8: channels u16, 10: 0 u16, 12: buffer u32 |
| DATA 2 | 4 + n | n = 4 … 4092 bytes of frames (a multiple of 4), after a 4-byte header (2, 0, 0, 0) |
| DRAIN 3 | 4 | (3, 0, 0, 0): play out everything queued; DRAINED when the last frame was taken |
| VOLUME 4 | 4 | 2: volume u8 (0–100), 3: 0 – also before OPEN; it stays for the service's life |
| POSITION 5 | 4 | (5, 0, 0, 0): asks for a POSITION |

### audiod → program

| Type | Bytes | Fields |
|---|---|---|
| OPENED 0x81 | 16 | 2: volume u8, 4: buffer u32 (bytes), 8: period u32 (frames, 512), 12: ring u32 (frames, 4096) |
| POSITION 0x82 | 24 | 4: underruns u32, 8: frames u64, 16: taken u64 (bytes of DATA moved out of the queue) |
| DRAINED 0x83 | 24 | as POSITION – every frame sent before DRAIN was taken |
| VOLUME_SET 0x84 | 4 | 2: requested u8, 3: actual u8 (what the amplifier could do, 0–100) |
| ERROR 0xFF | 8 | 2: code i16 (the ABI's `ERROR_*`), 4: the type of the refused request (0 – none) |

POSITION comes on request and by itself after every period (512 frames, ~10.7 ms) in which the program's frames were
played; a POSITION that does not fit into the program's channel is dropped (the next one carries the same counters,
bigger). The position goes in a message, never through shared memory, so a program always sees one whole u64 from one
moment, and it never goes back.

## Flow control

audiod keeps a queue of `buffer` bytes for the program. A program counts what it sent; room in the queue is
`buffer − (sent − taken)` with `taken` from the last POSITION – exact, because DATA is only ever taken out in order.
DATA larger than the room is refused (`ERROR_NO_SPACE`) and dropped. The playback starts when the queue holds
`min(buffer, 16 KiB)`, or on DRAIN; it stops by itself when the program's data is all played, and starts again with
the next DATA.

Inside audiod the frames go from the queue into a ring of 8 periods of 512 frames in the controller's DMA buffer; a
period the controller finished is counted (POSITION's frames) and filled again. A period that had to be padded with
silence before DRAIN is an **underrun** (the program did not send in time) – counted, not an error.

## Refusals

| Request | Refused with | When |
|---|---|---|
| OPEN | `ERROR_INVALID_ARGUMENT` | format ≠ 1, rate ≠ 48000, channels ≠ 2, buffer not a multiple of 4 or outside 4096 … 262144, bytes 10–11 not 0, not 16 bytes, already open |
| DATA | `ERROR_INVALID_ARGUMENT` | before OPEN, header bytes 2–3 not 0, empty, not a multiple of 4, more than 4092 bytes |
| DATA | `ERROR_NO_SPACE` | more than the room in the queue |
| DRAIN | `ERROR_INVALID_ARGUMENT` | before OPEN, not 4 bytes, bytes 2–3 not 0 |
| VOLUME | `ERROR_INVALID_ARGUMENT` | more than 100, not 4 bytes, byte 3 not 0 |
| POSITION | `ERROR_INVALID_ARGUMENT` | not 4 bytes, bytes 2–3 not 0 |
| any other type, byte 1 ≠ 0, shorter than 4 bytes | `ERROR_INVALID_ARGUMENT` | |
| a second program | `ERROR_BUSY` (type 0), then the connection is closed | |
| — | `ERROR_IO` (type 0) | the controller reported a FIFO or descriptor error; the stream is stopped, the program may send again |

The 16th refused message closes the connection (as in "gui 1.0"). A program that closes its end – or ends – stops its
stream at once; the next program starts clean (the volume stays).

## A program, step by step

```
c = svc_connect("audio0")
send "version"                    -> "audio 1.0"
send OPEN S16_LE 48000 2 65536    -> OPENED volume 100, buffer 65536, period 512, ring 4096
loop: send DATA (≤ 4092 bytes) while room > 0; otherwise read POSITION (room = buffer − (sent − taken))
send DRAIN                        -> POSITION …, DRAINED frames = all sent / 4
close(c)
```

`tone` and `play` (`user/bin/`) do exactly this with `sound.rs`.

## Internal, without a promise

`status` (text) answers one line for tests and diagnostics: `audiod-status mode=msi|polling open= running= run=
frames= underruns= volume= gain=G/O muted= amps= irqs= pos=lpib|bcis lpib= periods= queued= jack=none|plugged|empty
output=all|speaker|headphones jackmode=none|events|polling|sense jackevents= jackunread= unsol= rirbover= pins=NN:CC,...` (`run`
is the controller's own RUN bit of the output stream, `gain=G/O` the first converter's amplifier step and its 0 dB
step, `pos` how finished periods are found, `lpib` the position register's last value, `queued` bytes in the queue;
`jack` – a headphone jack that detects plugs, and its state; `output` – what plays (`all` without such a jack);
`jackmode` – how the jack is followed: codec announcements woken by MSI, the RIRB looked at every 250 ms without MSI,
or the jack read every 250 ms when announcements are not possible; `jackevents` – announcements received; `jackunread` – jack reads the codec did not answer (nothing is switched
then); `unsol` –
GCTL.UNSOL read back; `rirbover` – RIRB overflows; `pins` – each output pin and its pin control as read from the
codec, in hex). `volume -v` prints it. It may change in any version.
