# Sound

DeSo OS plays sound through `/bin/audiod`, a driver for HD Audio controllers that runs in Ring 3 as a service
(`audio0`, `audio1`…), like `netd` for network cards and `usbd` for USB controllers. The kernel only hands it the
controller (registers, an MSI interrupt, DMA buffers in the device's IOMMU domain) and takes it back when audiod ends
– it knows nothing about sound.

State (v0.89.0): the driver (controller, codecs, one output stream, the headphone jack) and the protocol for programs
– "audio 1.0", byte by byte in [`PROTOCOL.md`](PROTOCOL.md) – with `tone`, `play` and `volume`, tested in QEMU and on
the test laptop (its codec plays through the speaker and the headphones; a graphics card's HDMI audio is "no
driver"). Headphones plugged in switch the speakers off (v0.89.0 – in QEMU only its logic can be tested; see
"Headphones").

```
tone 440          a 440 Hz tone for 1 s
tone 1000 250     1000 Hz for 250 ms
play /usb0/a.wav  a WAV file: PCM, 48000 Hz, 2 channels, 16 bits (anything else is refused, saying what it is;
                  so is a cut file, data that is not whole frames and a chunk past the RIFF length)
```

## Who does what

| Part | Where | What it does |
|---|---|---|
| kernel | `kernel/userspace/device.rs` | gives a service the claimed controller (`dev_map`, `irq_bind` – MSI only, `dma_alloc`); when the service ends: MSI off, bus mastering off, the IOMMU domain blocked, only then the buffers freed |
| init | `user/etc/services/audio.svc` | every PCI device of class 040300 (HD Audio) gets its own audiod, at most 2 (`audio0`, `audio1`); restarts it after a crash; exit code 78 – "no driver", not restarted |
| audiod | `user/drivers/audiod.rs` | the controller and its codecs: reset, command rings, the analog outputs, the output stream, the programs ("audio 1.0"), the volume |
| programs | `user/bin/tone.rs`, `user/bin/play.rs`, `user/bin/volume.rs`, `user/lib/sound.rs` | connect to the first service that answers `audio 1.0`, OPEN, DATA with flow control, DRAIN; `volume` sends only VOLUME (or asks for the status) |

## What audiod does at start

1. **Reset first.** Whatever a previous driver left running (a killed audiod, the firmware) is stopped: every stream
   RUN = 0, the command rings stopped, then the controller reset (CRST 0 → 1). Afterwards the codecs announce
   themselves (STATESTS).
2. **Command rings** CORB (commands to codecs) and RIRB (their answers), 256 entries each, in one DMA page with the
   BDL. One command at a time, its answer awaited (100 ms at most); an unsolicited response (a codec's announcement,
bit 4 of the entry's extended word) that arrives meanwhile is kept for the jack, never taken for the answer. The response
   flag (RIRBSTS, enabled by RIRBCTL's response-interrupt bit – the interrupt itself stays off) is cleared after every
   answer: the controller delivers the next response only then. Commands that got no answer are counted and printed;
   when no codec answers at all, audiod exits with an error (init restarts it) – not "no driver".
3. **The analog outputs.** In every audio function group of every codec: pins that can drive a speaker, headphones or
   a line output and are connected (the pin's default configuration from the firmware), and behind each pin the
   converter (DAC) – directly or through mixers / selectors, up to 5 nodes. Digital pins and converters (HDMI /
   DisplayPort audio) are skipped. Order: speakers, line outputs, headphones; at most 4 outputs.
4. **No analog output** (a graphics card's display audio): `no analog output ... - no driver`, the controller back
   in reset, exit 78 – init shows "no driver" and does not restart it.
5. **Each output is turned on:** every node powered up (D0), its amplifiers set to 0 dB and unmuted, selectors routed,
   the pin's output enabled (with the headphone amplifier on a headphone pin, EAPD – the external amplifier – where the
   pin has it), the converter set to 48 kHz / 16 bits / 2 channels and to stream 1. All outputs play the same stream;
   a headphone jack decides which of them are switched on (step 8).
6. **BDL check of its own:** `bdl_check` on 9 lists it must refuse (empty, 33 entries, a zero length, a length or an
   address not aligned to 128, an entry outside the buffer or running past it, entries not adding up, a stream over
   256 KiB) and one it must accept – a failure stops audiod (`BDL check FAILED`), before any list reaches the
   controller.
7. **Stream check:** one output stream over silence, 4 periods of 4 KiB (1024 frames, ~21 ms each), until 8 periods
   are done (3 s at most) – the BDL, the DMA through the IOMMU, the position and the interrupt all work, or audiod
   says which did not and exits.
8. **Jack check of its own** (before the stream check): `route` (which outputs play) on 5 made-up sets of outputs,
   `rirb_entry` (an answer or an announcement) on 4 made-up RIRB entries and `jack_state` (plugged, empty or not
   read) on 4 made-up sets of jack reads – `jack check: 13 cases OK`, or `jack check FAILED` and exit 10. Then, after the stream check, the headphone jack (next section).

What it prints – from the test run in QEMU (TCG, 2026-12-05); the codec and output lines are not in the test log,
so those two show only their shape (the IDs and node numbers depend on the codec):

```
audio0: HD Audio 8086:2668 version 1.0, 4 output / 4 input streams, codecs 0b0001, 64-bit DMA, MSI
audio0: codec 0 VVVV:DDDD, 1 analog output(s)
audio0: output line out = pin 0xNN <- converter 0xNN (2 nodes)
audio0: BDL check: 9 bad lists refused, a good one accepted
audio0: jack check: 13 cases OK
audio0: stream check: 8 periods of 1024 frames in 155 ms, 8 interrupts (MSI) - OK
```

(8 periods of 1024 frames at 48 kHz are 171 ms of sound; the controller reports a period once it has read it from
memory, which runs ahead of what is played.)

## Playing

One program at a time (a second one gets `ERROR(busy)`). Its frames go into audiod's own queue (the program's
`buffer`, up to 256 KiB) and from there into a ring of 8 periods of 512 frames (~10.7 ms each) in the controller's
DMA buffer: the program never touches the controller's memory. Each period the controller finished (MSI, or found
by reading the position) is counted and filled again – about 75 ms of sound is always ahead. Which periods are
finished comes from the controller's position register (LPIB) once it has moved; until then every buffer completion
(BCIS) counts as one period – some controllers (QEMU's among them) leave LPIB at 0 and wait for BCIS to be cleared
before they go on, so that count is exact. The position (frames
of the program's data taken) goes to the program in POSITION messages, never through shared memory; it is a u64
added with an overflow check, so it never wraps or goes back. The stream starts once 16 KiB are queued (or on DRAIN)
and stops by itself when the program's data is all played; a program that closes its connection – or ends – stops
it at once.

## Volume

VOLUME 0–100 goes onto the output amplifier of every converter in use: the amplifier says how many steps it has and
which one is 0 dB (its offset); 100 is that 0 dB step, 1–99 the steps below it in proportion (rounded, never louder
for a smaller number), 0 mutes (or, without a mute bit, the lowest step). Never above 0 dB. VOLUME_SET answers what was
really set – with several converters the lowest of them, never louder than any output (on an amplifier with only on /
off it is 0 or 100). The volume stays for the service's life (a new
audiod starts at 100). From the shell: `volume` shows it, `volume N` sets it – one program at a time, so not while
another one plays.

## Headphones

A pin counts as a headphone jack that detects plugs when its device is headphones, its capabilities have "presence
detect", its default configuration says "jack" (not a fixed device) and does not say "no presence detect". On the test
laptop that is pin 0x21 (the speaker 0x14 is fixed and detects nothing); QEMU's codec has none – there nothing below
happens and every output plays, as before.

- **What switches:** while something is plugged into such a jack the speakers' pins have their output off; line outputs
  and the headphones stay on. Only the output bits of the pin control (OUT, and HP on a headphone pin) are changed – the
  pin's other bits are read first and kept; EAPD and the amplifiers are not touched. The decision is one function
  without hardware, `route`.
- **How a change is noticed** – as Linux and Windows do it, with the codec's own announcements (unsolicited responses):
  GCTL.UNSOL on (read back), SET_UNSOLICITED_ENABLE on the jack pin with a tag, INTCTL.CIE – the RIRB interrupt (MSI)
  wakes audiod also when nothing plays; otherwise it sleeps. An announcement says only that something changed: the jack
  is read (GET_PIN_SENSE) 100 ms after the last one (a plug going in slowly), and the pins are switched if the state is
  new. A jack that does not answer (100 ms) is not "unplugged": nothing is switched, the last state stays, and it is
  read again 100 ms later, 3 times in a row at most (`jackunread=` counts them); not read at start – taken as empty. After waking, RIRBSTS is cleared first and then the entries up to the write pointer are read – a new one either
  is read or raises the interrupt again; at most 4 rounds per wake-up. A RIRB overflow is counted (once) and the jack
  is read again.
- **Without MSI** the RIRB is looked at every 250 ms (one register, no command to the codec); when the controller does
  not keep GCTL.UNSOL, the pin cannot announce or does not answer SET_UNSOLICITED_ENABLE (announcements are then
  switched off again), the jack itself is read every 250 ms. Every OPEN reads the jack once
  more, so a lost announcement never outlives the next playback.
- **At start:** the jack read and the pins switched, then announcements on, then the jack read once more:
  `audio1: headphones jack 0x21: empty - output: speaker (events)`; a change: `audio1: headphones plugged in - output:
  headphones`. At the end (and after any failure once announcements were on) they are switched off on every pin that may
  have them – a pin is noted before its command goes out – and GCTL.UNSOL goes off, then the reset as before.
- **Seen from the shell:** `volume` adds the output (`(speaker)`, `(headphones)`), `volume -v` prints the status line:
  `jack=`, `output=`, `jackmode=events|polling|sense`, `jackevents=` (announcements received), `pins=14:00,21:c0` (each
  pin's control as read from the codec).

QEMU's codec answers neither GET_PIN_SENSE nor SET_UNSOLICITED_ENABLE and never announces anything: AUDIO TEST checks
only the logic (`route`, `rirb_entry`, the two mutants) and that nothing changed without a jack. That the codec's
announcements arrive and the speaker goes off is checked only on the test laptop.

## Interrupts

MSI when the controller has it (`irq_bind`); the kernel does not give Ring 3 drivers INTx (line) interrupts, so a
controller without MSI is driven by **polling**: audiod reads the stream status every 5 ms. Which one is used is in
the first line (`MSI` / `no MSI - polling`) and in the stream check line (with polling: 0 interrupts); `tests/test.sh`
starts QEMU once with `intel-hda,msi=off` to test it. Every event reads the controller's
interrupt status and clears the stream's (SDnSTS); a FIFO or descriptor error stops the check with its name.

## DMA and the BDL

Every buffer the controller touches comes from `dma_alloc` – the kernel maps it, and only it, in the controller's
IOMMU domain: one 4 KiB page for the CORB (1 KiB), the BDL (32 entries · 16 B) and the RIRB (2 KiB), and one 256 KiB
buffer for stream data. audiod never gives the controller any other address.

Before a BDL is written, `bdl_check` checks it: 1–32 entries; every entry inside the stream buffer, length > 0,
address and length aligned to 128 bytes; together exactly the stream size, which is a multiple of one frame (4 bytes)
and at most 256 KiB. A list that fails is never programmed.

## When audiod ends

- **Ordinary end** (its connection channel closed, no program connected): every output stream stopped (RUN = 0 and read back),
  the rings stopped, the controller put into reset – then exit.
- **Killed or crashed:** the kernel takes the controller away in a fixed order: MSI off, bus mastering off (read
  back), the IOMMU domain blocked and the stop confirmed by the IOMMU – only then the DMA pages go back (a stop the
  IOMMU does not confirm: the device and its pages are quarantined for good). init starts a new audiod, which resets
  the controller before anything else and says so when it finds a stream left running: `audio0: 1 stream(s) left
  running by the previous driver - stopped, controller reset`. The program that was playing gets `ERROR_CLOSED`.

## Compared with other systems

| | Driver | Where |
|---|---|---|
| Linux | `snd-hda-intel` (controller) + `snd-hda-codec-realtek` etc. (codecs), ALSA | kernel |
| Windows | `HDAudBus.sys` (controller) + function drivers, `audiodg.exe` for mixing | kernel + a user process |
| Redox | `ihdad` | user space – the closest to DeSo OS |
| DeSo OS | `audiod` | user space; the kernel knows only "a PCI device with DMA" |

## Tests

- **AUDIO TEST** (`kernel/tests/audio.rs`, `tests/test.sh`): QEMU has `-device intel-hda` with `-device
  hda-output` (00:0a.0, MSI) and a wav backend (`logs/test-audio.wav`, 48 kHz stereo). The kernel runs `init test
  /bin/audiotest`: init starts `audio0` – reset, the output, the BDL check, the jack check, the stream check with MSI;
  then audiotest (`user/tests/audiotest.rs`) drives "audio 1.0": the version and status (no jack followed, every pin's
  output on); `volume -v`; every refusal of the table in PROTOCOL.md and a
  second program; the volume (100 = the amplifier's 0 dB, 50 below it, 0 muted, 101 refused) and the `volume` command
  through the shell (`volume 40`, shown back, `volume 101` refused, `volume 100`); `tone 1000 1000` through
  the shell (48000 frames played); reserved bytes not 0 and DRAIN / VOLUME / POSITION not 4 bytes refused; `play` with
  a good file, a 44100 Hz file, a file that is not WAV, a cut file, data that is not whole frames and a chunk past the
  RIFF length (all five refused before anything is played); a program that
  closes while it plays (the controller's RUN bit is 0 afterwards); `kill audio0` while it plays (the program gets
  `ERROR_CLOSED`, the new audiod reports and resets the stream left running); 16 bad messages close a connection
  (part 1). After init ends: the controller free, bus mastering off, the MSI vector and every DMA frame back (part 2).
- **AUDIO TEST without MSI** (`tests/test.sh`, after the first start, `logs/test-audio-nomsi.log`): QEMU with
  `intel-hda,msi=off` and only AUDIO TEST (phase `audio`); audiod must say `no MSI - polling`, its stream check
  `0 interrupts (polling)`, and pass every check of audiotest the same way.
- **AUDIO WAV TEST** (`tests/audio-wav.py`, run by `tests/test.sh` after the first start): in the recording, the
  tone is 1000 Hz ±1 % (rising zero crossings), 1000 ms ±5 %, both channels equal, no near-silent run over 1 ms inside
  it – an underrun would leave a hole.
- **Mutants** (`tests/audio-mutants.sh`, `DESO_AUDIO_MUTANT`, short QEMU starts with only AUDIO TEST): `nobdlcheck`
  (every BDL accepted), `nostop` (the stream runs on when its program goes), `nowrap` (the position does not follow the
  ring's wrap), `rawvolume` (the volume sent to the amplifier as it is, above 0 dB), `nocrst` (a controller out of
  reset trusted as it is), `nojackmute` (the speakers play with headphones in), `unsolanswer` (an announcement taken
  for a command's answer), `timeoutempty` (a jack that does not answer taken as empty) – each must fail AUDIO TEST with its own line. In these starts audiotest runs twice: once to
  warm up (kernel structures used for the first time right after boot), then the counted run with the leak check.

## Limits

- output only (no microphones), one program at a time (no mixing), 48 kHz / 16 bits / stereo only (`play` refuses
  other WAV files – no conversion)
- the volume is the service's, not a program's (`volume` sets it); no mute key
- headphones: only the speakers are switched off (no choice, no line-out switching); the codec's announcements are
  tested only on the test laptop (QEMU has no jack); a microphone in a headset jack is not looked at
- the firmware's pin configuration is trusted; codec-specific fixes (extra codec registers, GPIO) are not applied yet –
  the test laptop's codec needs none; other machines may
- no INTx: a controller without MSI is polled every 5 ms
