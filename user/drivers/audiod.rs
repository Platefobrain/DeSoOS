// audiod – sound service: one HD Audio controller and its codecs, started by init as
// `audio0`, `audio1`… (one per controller of PCI class 0403, user/etc/services/audio.svc).
// Design: docs/audio/README.md.
//
// What it does:
//   * resets the controller (always, before anything else – a previous audiod may have left
//     streams running), sets up the command rings (CORB / RIRB) in DMA buffers,
//   * finds the codecs and in each audio function group the analog outputs: a pin that can
//     drive a speaker, headphones or a line output, and the converter (DAC) behind it, directly
//     or through mixers / selectors – digital outputs (HDMI / DisplayPort) are skipped,
//   * a controller with no analog output at all: a message and exit code 78 – init marks the
//     service "no driver" and does not restart it,
//   * powers up and unmutes every node on the found paths, routes the selectors, turns on
//     the pins (and their external amplifier, EAPD, where the pin has one),
//   * checks its own BDL check on lists that must be refused, then runs one output stream once
//     (silence, 4 periods) to check the whole chain: the buffer descriptor list (BDL), DMA through
//     the IOMMU, the position counter and the interrupt,
//   * then serves programs over "audio 1.0" (user/lib/audio_proto.rs, docs/audio/PROTOCOL.md): one
//     at a time; their PCM data goes into audiod's own queue and from there into a ring of 8
//     periods in the DMA buffer – a program never gets the controller's memory.
//
// Interrupts: MSI when the controller has it (irq_bind); without MSI the service reads the
// stream status and position itself every few milliseconds ("polling").  Both are reported.
//
// DMA: every buffer the controller reads or writes – CORB, RIRB, BDL, stream data – comes
// from dma_alloc (the kernel maps it in the device's IOMMU domain); audiod never gives the
// controller any other address.  Every BDL is checked before it is programmed (`bdl_check`).
//
// Volume: 0-100 mapped onto the converters' output amplifier steps (100 = the amplifier's 0 dB,
// 0 = mute, or the lowest step), never above 0 dB; the answer says what was actually set.
//
// Headphones: a headphone jack that can detect a plug (pin capability "presence detect", a jack
// in the pin's default configuration, no "no presence detect" in it) switches the speakers off
// while something is plugged in and back on when it is pulled out – only the pin's output bits
// change.  The codec announces a change with an unsolicited response (an RIRB entry with bit 4
// set; with MSI the RIRB interrupt wakes the service); the state itself is read (GET_PIN_SENSE)
// 100 ms after the last announcement.  Without MSI the RIRB is looked at every 250 ms; a codec
// that cannot announce has its jack read every 250 ms.  Every OPEN reads the jack again, so a
// lost announcement never outlives the next playback.
//
// End: the connection channel closed and no clients left – the stream is stopped (RUN = 0,
// read back), the rings are stopped and the controller is put into reset before exit.  A
// killed audiod does none of that; the kernel takes the device away (MSI off, bus mastering
// off, the IOMMU domain blocked, only then the buffers freed) and the next audiod resets the
// controller first.
//
// Handles (from init): 1 console, 3 the claimed controller, 4 connection channel.
#![no_std]
#![no_main]

#[macro_use]
#[allow(unused_imports)]
extern crate desolib;
#[allow(unused_imports)]
use desolib as deso;

#[path = "../lib/audio_proto.rs"]
#[allow(dead_code)]
mod audio_proto;

use audio_proto as ap;
use deso::*;

entry!(main);

const DEV: u64 = 3;
const LISTEN: u64 = 4;
/// Exit code for "no driver for this device" – init does not restart the service.
const EXIT_NO_DRIVER: i32 = 78;

// Controller registers (memory BAR 0).
const GCAP: u64 = 0x00;
const VMIN: u64 = 0x02;
const VMAJ: u64 = 0x03;
const GCTL: u64 = 0x08;
const STATESTS: u64 = 0x0E;
const INTCTL: u64 = 0x20;
const INTSTS: u64 = 0x24;
const CORBLBASE: u64 = 0x40;
const CORBUBASE: u64 = 0x44;
const CORBWP: u64 = 0x48;
const CORBRP: u64 = 0x4A;
const CORBCTL: u64 = 0x4C;
const CORBSIZE: u64 = 0x4E;
const RIRBLBASE: u64 = 0x50;
const RIRBUBASE: u64 = 0x54;
const RIRBWP: u64 = 0x58;
const RINTCNT: u64 = 0x5A;
const RIRBCTL: u64 = 0x5C;
const RIRBSTS: u64 = 0x5D;
const RIRBSIZE: u64 = 0x5E;
/// Stream descriptors: input streams first, then output, then bidirectional; 0x20 bytes each.
const SD_BASE: u64 = 0x80;
const SD_SIZE: u64 = 0x20;
const SD_CTL: u64 = 0x00;
const SD_STS: u64 = 0x03;
const SD_LPIB: u64 = 0x04;
const SD_CBL: u64 = 0x08;
const SD_LVI: u64 = 0x0C;
const SD_FMT: u64 = 0x12;
const SD_BDPL: u64 = 0x18;
const SD_BDPU: u64 = 0x1C;

const GCTL_CRST: u32 = 1 << 0;
/// GCTL: accept unsolicited responses from the codecs.
const GCTL_UNSOL: u32 = 1 << 8;
const INT_GIE: u32 = 1 << 31;
/// INTCTL: controller interrupt – RIRB responses (and with them unsolicited ones).
const INT_CIE: u32 = 1 << 30;
const CORB_RUN: u8 = 1 << 1;
const RIRB_DMAEN: u8 = 1 << 1;
/// RIRBCTL: a response sets RIRBSTS.RINTFL.  Without it some controllers never set the flag, so
/// clearing it never lets them deliver the next response (the interrupt itself stays off – INTCTL.CIE).
const RIRB_RINTCTL: u8 = 1 << 0;
const RIRBSTS_CLEAR: u8 = 0x05;
/// RIRBSTS: the RIRB overflowed – responses were lost.
const RIRBSTS_OVERRUN: u8 = 1 << 2;
/// An RIRB entry's extended word: an unsolicited response (bits 3:0 – the codec).
const RIRB_UNSOL: u32 = 1 << 4;
const SD_CTL_SRST: u32 = 1 << 0;
const SD_CTL_RUN: u32 = 1 << 1;
const SD_CTL_IOCE: u32 = 1 << 2;
/// SDnSTS: buffer completion, FIFO error, descriptor error (write 1 to clear).
const SD_STS_BCIS: u8 = 1 << 2;
const SD_STS_FIFOE: u8 = 1 << 3;
const SD_STS_DESE: u8 = 1 << 4;
const SD_STS_ALL: u8 = SD_STS_BCIS | SD_STS_FIFOE | SD_STS_DESE;

// Codec verbs (12-bit verb with an 8-bit payload, or 4-bit verb with a 16-bit payload).
const V_GET_PARAM: u32 = 0xF00;
const V_GET_CONN: u32 = 0xF02;
const V_GET_CONFIG: u32 = 0xF1C;
const V_GET_PIN: u32 = 0xF07;
const V_GET_SENSE: u32 = 0xF09;
const V_SET_UNSOL: u32 = 0x708;
const V_SET_SELECT: u32 = 0x701;
const V_SET_POWER: u32 = 0x705;
const V_SET_STREAM: u32 = 0x706;
const V_SET_PIN: u32 = 0x707;
const V_SET_EAPD: u32 = 0x70C;
const V4_SET_FORMAT: u32 = 0x2;
const V4_SET_AMP: u32 = 0x3;
// Parameters (V_GET_PARAM).
const P_VENDOR: u32 = 0x00;
const P_NODES: u32 = 0x04;
const P_FG_TYPE: u32 = 0x05;
const P_WIDGET: u32 = 0x09;
const P_PIN_CAP: u32 = 0x0C;
const P_IN_AMP: u32 = 0x0D;
const P_CONN_LEN: u32 = 0x0E;
const P_OUT_AMP: u32 = 0x12;

// Widget types (bits 23:20 of the widget capabilities).
const W_OUTPUT: u32 = 0;
const W_MIXER: u32 = 2;
const W_SELECTOR: u32 = 3;
const W_PIN: u32 = 4;
// Widget capability bits.
const WC_IN_AMP: u32 = 1 << 1;
const WC_OUT_AMP: u32 = 1 << 2;
const WC_AMP_OVERRIDE: u32 = 1 << 3;
const WC_CONN_LIST: u32 = 1 << 8;
const WC_DIGITAL: u32 = 1 << 9;
const WC_UNSOL: u32 = 1 << 7;
// Pin capability bits.
const PC_PRESENCE: u32 = 1 << 2;
const PC_OUTPUT: u32 = 1 << 4;
const PC_EAPD: u32 = 1 << 16;
// Pin widget control.
const PIN_OUT: u32 = 0x40;
const PIN_HP: u32 = 0x80;
/// GET_PIN_SENSE: something is plugged in.
const SENSE_PRESENT: u32 = 1 << 31;

// Default configuration of a pin: connectivity (31:30) and device (23:20).
const CONN_JACK: u32 = 0;
const CONN_NONE: u32 = 1;
/// Default configuration, misc field (bits 11:8), bit 0: the jack cannot detect a plug.
const MISC_NO_PRESENCE: u32 = 1 << 8;
const DEV_LINE_OUT: u32 = 0;
const DEV_SPEAKER: u32 = 1;
const DEV_HP_OUT: u32 = 2;

/// Stream format: 48 kHz, 16 bits, 2 channels (the only one audiod plays).
const FMT_48K_S16_2CH: u16 = 0x0011;
/// Stream tag of the output stream (1..15; 0 means "no stream" to a converter).
const STREAM_TAG: u32 = 1;

// DMA layout: one page for the rings and the BDL, one buffer for stream data.
const CTL_SIZE: u64 = 4096;
const CORB_OFF: usize = 0;
const BDL_OFF: usize = 1024;
const RIRB_OFF: usize = 2048;
const RING: u16 = 256;
/// BDL entries at most, stream buffer at most (bytes).
const BDL_MAX: usize = 32;
const STREAM_MAX: u64 = 256 * 1024;
/// BDL entry: address and length aligned to 128 bytes (the controller's DMA unit).
const BDL_ALIGN: u64 = 128;

/// The self-check stream: 4 periods of 4 KiB (1024 frames, ~21 ms each), at least 8 completed.
const CHECK_PERIOD: u32 = 4096;
const CHECK_PERIODS: usize = 4;
const CHECK_WANT: u64 = 8;
const CHECK_TIMEOUT_MS: u64 = 3000;
/// Polling interval without MSI.
const POLL_MS: u64 = 5;

/// The playback ring in the DMA buffer: 8 periods of 2048 bytes (512 frames, ~10.7 ms each).
const PERIOD: usize = 2048;
const PERIODS: usize = 8;
const RING_BYTES: usize = PERIOD * PERIODS;
/// With MSI, the playback is still looked at this often (a lost interrupt is not a stall).
const PLAY_TICK_MS: u64 = 50;

/// The jack is read this long after the last announcement (a plug going in slowly).
const JACK_SETTLE_MS: u64 = 100;
/// A jack read without an answer is tried again this many times in a row.
const JACK_RETRIES: u32 = 3;
/// Without MSI (or without announcements): how often the RIRB / the jack is looked at.
const JACK_POLL_MS: u64 = 250;
/// Rounds of reading the RIRB after one wake-up; what still arrives waits for the next one.
const RIRB_ROUNDS: usize = 4;

/// At most this many codecs, nodes per function group, connections per node, output paths.
const MAX_NODES: usize = 96;
const MAX_CONN: usize = 16;
const MAX_PATHS: usize = 4;
const PATH_DEPTH: usize = 5;

#[derive(Clone, Copy)]
struct Widget {
    nid: u8,
    caps: u32,
    pin_caps: u32,
    config: u32,
    conn: [u8; MAX_CONN],
    nconn: u8,
}

impl Widget {
    const EMPTY: Widget = Widget { nid: 0, caps: 0, pin_caps: 0, config: 0, conn: [0; MAX_CONN], nconn: 0 };
    fn kind(&self) -> u32 {
        (self.caps >> 20) & 0xF
    }
    fn digital(&self) -> bool {
        self.caps & WC_DIGITAL != 0
    }
}

/// An analog output: the pin, the converter, and every node between them (pin first,
/// converter last) with the connection index each one uses to reach the next.
#[derive(Clone, Copy)]
struct Path {
    codec: u8,
    device: u32,
    /// A headphone jack that detects a plug, and whether its pin can announce a change.
    jack: bool,
    unsol: bool,
    nodes: [u8; PATH_DEPTH],
    via: [u8; PATH_DEPTH],
    len: usize,
}

impl Path {
    const EMPTY: Path = Path { codec: 0, device: 0, jack: false, unsol: false, nodes: [0; PATH_DEPTH], via: [0; PATH_DEPTH], len: 0 };
    fn pin(&self) -> u8 {
        self.nodes[0]
    }
    fn dac(&self) -> u8 {
        self.nodes[self.len - 1]
    }
}

fn device_name(dev: u32) -> &'static str {
    match dev {
        DEV_SPEAKER => "speaker",
        DEV_HP_OUT => "headphones",
        _ => "line out",
    }
}

/// One BDL entry: buffer address, length in bytes, interrupt on completion.
#[derive(Clone, Copy, PartialEq, Debug)]
struct BdlEntry {
    addr: u64,
    len: u32,
    ioc: bool,
}

/// Checks a buffer descriptor list before the controller gets it: 1..=BDL_MAX entries,
/// every entry inside the stream buffer [phys, phys + buf_len), length > 0, address and
/// length aligned to BDL_ALIGN, and together exactly `total` bytes (≤ STREAM_MAX, a multiple
/// of one frame – 4 bytes).  A list that fails is never written to the controller.
fn bdl_check(list: &[BdlEntry], phys: u64, buf_len: u64, total: u64) -> Result<(), &'static str> {
    // Mutant (tests/audio-mutants.sh): every list accepted.
    #[cfg(audio_mutant = "nobdlcheck")]
    if true {
        let _ = (list, phys, buf_len, total);
        return Ok(());
    }
    if list.is_empty() || list.len() > BDL_MAX {
        return Err("BDL: 1-32 entries");
    }
    if total == 0 || total > STREAM_MAX || total > buf_len || total % 4 != 0 {
        return Err("BDL: stream size");
    }
    let mut sum = 0u64;
    for e in list {
        let len = e.len as u64;
        if len == 0 || len % BDL_ALIGN != 0 || e.addr % BDL_ALIGN != 0 {
            return Err("BDL: entry length / alignment");
        }
        let end = e.addr.checked_add(len).ok_or("BDL: entry outside the buffer")?;
        if e.addr < phys || end > phys + buf_len {
            return Err("BDL: entry outside the buffer");
        }
        sum += len;
    }
    if sum != total {
        return Err("BDL: entries do not add up to the stream size");
    }
    Ok(())
}

/// Which outputs play: with something plugged into a headphone jack the speakers go off;
/// line outputs and headphones stay on.  `devices` – each output's device (DEV_*), `plugged` –
/// a jack that detects plugs has one.
fn route(devices: &[u32], plugged: bool) -> [bool; MAX_PATHS] {
    // Mutant (tests/audio-mutants.sh): the jack is ignored – the speakers always play.
    #[cfg(audio_mutant = "nojackmute")]
    let plugged = {
        let _ = plugged;
        false
    };
    let headphones = devices.contains(&DEV_HP_OUT);
    let mut on = [false; MAX_PATHS];
    for (k, &d) in devices.iter().enumerate().take(MAX_PATHS) {
        on[k] = !(plugged && headphones && d == DEV_SPEAKER);
    }
    on
}

/// One RIRB entry: the answer to a command (from that codec), or a codec's unsolicited
/// response – an announcement, never an answer.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Rirb {
    Answer(u8),
    Event { codec: u8, tag: u8 },
}

fn rirb_entry(resp: u32, ext: u32) -> Rirb {
    let codec = (ext & 0xF) as u8;
    // Mutant (tests/audio-mutants.sh): an announcement is taken for an answer.
    #[cfg(audio_mutant = "unsolanswer")]
    if true {
        let _ = resp;
        return Rirb::Answer(codec);
    }
    if ext & RIRB_UNSOL != 0 {
        // The tag the pin was given (SET_UNSOLICITED_ENABLE) is in bits 31:26.
        Rirb::Event { codec, tag: (resp >> 26) as u8 }
    } else {
        Rirb::Answer(codec)
    }
}

/// What the jack reads say: Some(true) – something is plugged into one, Some(false) – every one
/// answered "empty", None – one did not answer and none said "plugged" (nothing is switched).
fn jack_state(reads: &[Option<u32>]) -> Option<bool> {
    // Mutant (tests/audio-mutants.sh): a jack that did not answer is taken as empty.
    #[cfg(audio_mutant = "timeoutempty")]
    let reads: &[Option<u32>] = &[reads.first().copied().flatten().or(Some(0))];
    if reads.iter().any(|r| r.is_some_and(|v| v & SENSE_PRESENT != 0)) {
        Some(true)
    } else if reads.iter().all(|r| r.is_some()) {
        Some(false)
    } else {
        None
    }
}

/// How a headphone jack is followed.
#[derive(Clone, Copy, PartialEq)]
enum JackMode {
    /// No jack that detects plugs.
    None,
    /// Announcements, the RIRB interrupt (MSI) wakes the service.
    Events,
    /// Announcements, the RIRB looked at every JACK_POLL_MS (no MSI).
    Polling,
    /// No announcements (the pin or the controller cannot): the jack read every JACK_POLL_MS.
    Sense,
}

impl JackMode {
    fn name(self) -> &'static str {
        match self {
            JackMode::None => "none",
            JackMode::Events => "events",
            JackMode::Polling => "polling",
            JackMode::Sense => "sense",
        }
    }
}

struct Hda {
    name: &'static str,
    regs: u64,
    /// IRQ handle (MSI), or None – polling.
    irq: Option<u64>,
    ctl: u64,
    ctl_phys: u64,
    data: u64,
    data_phys: u64,
    corb_wp: u16,
    rirb_rp: u16,
    /// First output stream descriptor (= number of input streams) and how many there are.
    out_first: u64,
    outs: u64,
    irqs: u64,
    /// Codec commands that got no answer within 100 ms.
    timeouts: u64,
    /// The converters' output amplifiers (volume).
    amps: [Amp; MAX_PATHS],
    namps: usize,
    volume: u8,
    gain: u32,
    muted: bool,
    /// The analog outputs found.
    paths: [Path; MAX_PATHS],
    npaths: usize,
    jack_mode: JackMode,
    /// Something is plugged into a headphone jack (as last read).
    plugged: bool,
    /// Outputs (bit = index in `paths`) whose pin may announce: set before the command goes
    /// out, so one without an answer is still switched off at the end.
    unsol_pins: u8,
    /// GCTL.UNSOL on and INTCTL.CIE wanted.
    unsol_on: bool,
    /// Announcements received, and when the jack is read next.
    jack_events: u64,
    jack_due: Option<u64>,
    /// Jack reads that got no answer: in all, and in a row (retried JACK_RETRIES times).
    jack_unread: u64,
    jack_row: u32,
    last_poll: u64,
    /// RIRB overflows seen (each one counted once – the flag is cleared when seen).
    rirbover: u64,
}

/// A converter's output amplifier: its 0 dB step (offset) and whether it can mute.
#[derive(Clone, Copy)]
struct Amp {
    codec: u8,
    nid: u8,
    offset: u32,
    mute: bool,
}

fn deadline(ms: u64) -> u64 {
    uptime_ms().saturating_add(ms)
}

impl Hda {
    fn rd8(&self, r: u64) -> u8 {
        unsafe { core::ptr::read_volatile((self.regs + r) as *const u8) }
    }
    fn rd16(&self, r: u64) -> u16 {
        unsafe { core::ptr::read_volatile((self.regs + r) as *const u16) }
    }
    fn rd32(&self, r: u64) -> u32 {
        unsafe { core::ptr::read_volatile((self.regs + r) as *const u32) }
    }
    fn wr8(&self, r: u64, v: u8) {
        unsafe { core::ptr::write_volatile((self.regs + r) as *mut u8, v) }
    }
    fn wr16(&self, r: u64, v: u16) {
        unsafe { core::ptr::write_volatile((self.regs + r) as *mut u16, v) }
    }
    fn wr32(&self, r: u64, v: u32) {
        unsafe { core::ptr::write_volatile((self.regs + r) as *mut u32, v) }
    }

    /// Waits up to `ms` for `cond`: a short spin first (commands answer in microseconds),
    /// then 1 ms sleeps.
    fn wait_for(&self, ms: u64, mut cond: impl FnMut(&Hda) -> bool) -> bool {
        for _ in 0..2000 {
            if cond(self) {
                return true;
            }
            core::hint::spin_loop();
        }
        let end = deadline(ms);
        loop {
            if cond(self) {
                return true;
            }
            if uptime_ms() >= end {
                return false;
            }
            sleep_ms(1);
        }
    }

    fn sd(&self, idx: u64) -> u64 {
        SD_BASE + SD_SIZE * idx
    }

    /// Stops one stream: RUN = 0 and wait until the controller reads it back as 0.
    fn stop_stream(&self, idx: u64) -> bool {
        let sd = self.sd(idx);
        let ctl = self.rd32(sd + SD_CTL) & 0x00FF_FFFF;
        self.wr32(sd + SD_CTL, ctl & !(SD_CTL_RUN | SD_CTL_IOCE));
        self.wait_for(50, |h| h.rd32(sd + SD_CTL) & SD_CTL_RUN == 0)
    }

    /// Controller reset.  Whatever a previous driver left (running streams, rings) is
    /// stopped first, then CRST 0 -> 1; afterwards the codecs announce themselves in
    /// STATESTS.  Returns the codec mask.
    fn reset(&mut self, streams: u64, left: &mut u64) -> Result<u16, &'static str> {
        self.wr32(INTCTL, 0);
        // Mutant (tests/audio-mutants.sh): a controller already out of reset is trusted as it is.
        #[cfg(audio_mutant = "nocrst")]
        if self.rd32(GCTL) & GCTL_CRST != 0 {
            return Ok(self.rd16(STATESTS) & 0x7FFF);
        }
        if self.rd32(GCTL) & GCTL_CRST != 0 {
            for i in 0..streams {
                if self.rd32(self.sd(i) + SD_CTL) & SD_CTL_RUN != 0 {
                    *left += 1;
                }
                self.stop_stream(i);
            }
            self.wr8(CORBCTL, 0);
            self.wr8(RIRBCTL, 0);
            self.wait_for(50, |h| h.rd8(CORBCTL) & CORB_RUN == 0 && h.rd8(RIRBCTL) & RIRB_DMAEN == 0);
        }
        self.wr16(STATESTS, 0x7FFF);
        self.wr32(GCTL, self.rd32(GCTL) & !GCTL_CRST);
        if !self.wait_for(100, |h| h.rd32(GCTL) & GCTL_CRST == 0) {
            return Err(if self.rd32(GCTL) == u32::MAX {
                "controller did not enter reset - its registers read as all ones (not decoding or powered down)"
            } else {
                "controller did not enter reset"
            });
        }
        sleep_ms(1);
        self.wr32(GCTL, self.rd32(GCTL) | GCTL_CRST);
        if !self.wait_for(100, |h| h.rd32(GCTL) & GCTL_CRST != 0) {
            return Err("controller did not leave reset");
        }
        // Codecs need up to 521 µs after reset to request their address.
        sleep_ms(2);
        Ok(self.rd16(STATESTS) & 0x7FFF)
    }

    /// CORB and RIRB with 256 entries in the control page.
    fn rings(&mut self) -> Result<(), &'static str> {
        self.wr8(CORBCTL, 0);
        self.wr8(RIRBCTL, 0);
        self.wait_for(50, |h| h.rd8(CORBCTL) & CORB_RUN == 0 && h.rd8(RIRBCTL) & RIRB_DMAEN == 0);
        if self.rd8(CORBSIZE) & 0x40 == 0 || self.rd8(RIRBSIZE) & 0x40 == 0 {
            return Err("command rings of 256 entries not supported");
        }
        unsafe { core::ptr::write_bytes(self.ctl as *mut u8, 0, CTL_SIZE as usize) };
        let corb = self.ctl_phys + CORB_OFF as u64;
        let rirb = self.ctl_phys + RIRB_OFF as u64;
        self.wr8(CORBSIZE, (self.rd8(CORBSIZE) & !3) | 2);
        self.wr32(CORBLBASE, corb as u32);
        self.wr32(CORBUBASE, (corb >> 32) as u32);
        // Read pointer reset: set bit 15, wait for it, clear it.  Some controllers never
        // show the bit – then the pointer is taken as reset.
        self.wr16(CORBRP, 1 << 15);
        self.wait_for(10, |h| h.rd16(CORBRP) & (1 << 15) != 0);
        self.wr16(CORBRP, 0);
        self.wait_for(10, |h| h.rd16(CORBRP) & (1 << 15) == 0);
        self.wr16(CORBWP, 0);
        self.corb_wp = 0;
        self.wr8(RIRBSIZE, (self.rd8(RIRBSIZE) & !3) | 2);
        self.wr32(RIRBLBASE, rirb as u32);
        self.wr32(RIRBUBASE, (rirb >> 32) as u32);
        self.wr16(RIRBWP, 1 << 15);
        self.rirb_rp = 0;
        // One response per "interrupt count": the controller sets RIRBSTS.RINTFL and waits for it
        // to be cleared after each – audiod sends one command at a time and clears it after each
        // answer.  A flag a previous driver left set is cleared here first.
        self.wr16(RINTCNT, 1);
        self.wr8(RIRBSTS, RIRBSTS_CLEAR);
        self.wr8(CORBCTL, CORB_RUN);
        self.wr8(RIRBCTL, RIRB_DMAEN | RIRB_RINTCTL);
        if !self.wait_for(10, |h| h.rd8(CORBCTL) & CORB_RUN != 0 && h.rd8(RIRBCTL) & RIRB_DMAEN != 0) {
            return Err("command rings did not start");
        }
        Ok(())
    }

    /// One codec command; the answer, or None when the codec did not answer within 100 ms.
    fn cmd(&mut self, codec: u8, nid: u8, verb: u32) -> Option<u32> {
        let v = (codec as u32 & 0xF) << 28 | (nid as u32) << 20 | (verb & 0xF_FFFF);
        let wp = (self.corb_wp + 1) % RING;
        unsafe { core::ptr::write_volatile((self.ctl + CORB_OFF as u64 + wp as u64 * 4) as *mut u32, v) };
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        self.wr16(CORBWP, wp);
        self.corb_wp = wp;
        let end = deadline(100);
        let mut spins = 0u32;
        loop {
            let hw = self.rd16(RIRBWP) % RING;
            while self.rirb_rp != hw {
                self.rirb_rp = (self.rirb_rp + 1) % RING;
                let e = self.ctl + RIRB_OFF as u64 + self.rirb_rp as u64 * 8;
                let resp = unsafe { core::ptr::read_volatile(e as *const u32) };
                let ext = unsafe { core::ptr::read_volatile((e + 4) as *const u32) };
                self.ack_rirb();
                // An announcement that arrives while a command waits is kept, never taken for
                // the answer.
                match rirb_entry(resp, ext) {
                    Rirb::Answer(c) if c == codec => return Some(resp),
                    Rirb::Answer(_) => {}
                    Rirb::Event { .. } => self.note_event(),
                }
            }
            if uptime_ms() >= end {
                self.timeouts += 1;
                return None;
            }
            spins += 1;
            if spins < 2000 {
                core::hint::spin_loop();
            } else {
                sleep_ms(1);
            }
        }
    }

    fn param(&mut self, codec: u8, nid: u8, p: u32) -> u32 {
        self.cmd(codec, nid, V_GET_PARAM << 8 | p).unwrap_or(0)
    }

    /// The connection list of a node (range entries expanded, at most MAX_CONN).
    fn connections(&mut self, codec: u8, w: &mut Widget) {
        if w.caps & WC_CONN_LIST == 0 {
            return;
        }
        let lr = self.param(codec, w.nid, P_CONN_LEN);
        let long = lr & 0x80 != 0;
        let len = (lr & 0x7F) as usize;
        let per = if long { 2 } else { 4 };
        let (bits, mask, range) = if long { (16, 0xFFFF, 0x8000) } else { (8, 0xFF, 0x80) };
        let mut prev = 0u32;
        let mut i = 0;
        while i < len {
            let r = self.cmd(codec, w.nid, V_GET_CONN << 8 | i as u32).unwrap_or(0);
            for k in 0..per {
                if i + k >= len {
                    break;
                }
                let e = (r >> (k * bits)) & mask;
                let nid = e & !range & 0xFF;
                if e & range != 0 && prev != 0 && nid > prev {
                    for n in prev + 1..=nid {
                        if (w.nconn as usize) < MAX_CONN {
                            w.conn[w.nconn as usize] = n as u8;
                            w.nconn += 1;
                        }
                    }
                } else if (w.nconn as usize) < MAX_CONN {
                    w.conn[w.nconn as usize] = nid as u8;
                    w.nconn += 1;
                }
                prev = nid;
            }
            i += per;
        }
    }

    /// Amplifier capabilities of a node: its own (override bit) or the function group's.
    fn amp_caps(&mut self, codec: u8, afg: u8, w: &Widget, out: bool) -> u32 {
        let p = if out { P_OUT_AMP } else { P_IN_AMP };
        let nid = if w.caps & WC_AMP_OVERRIDE != 0 { w.nid } else { afg };
        self.param(codec, nid, p)
    }

    /// Program the controller's output stream `idx` with a checked BDL.
    fn setup_stream(&mut self, idx: u64, list: &[BdlEntry], total: u32) -> Result<(), &'static str> {
        bdl_check(list, self.data_phys, STREAM_MAX, total as u64)?;
        let sd = self.sd(idx);
        self.stop_stream(idx);
        self.wr32(sd + SD_CTL, self.rd32(sd + SD_CTL) | SD_CTL_SRST);
        if !self.wait_for(50, |h| h.rd32(sd + SD_CTL) & SD_CTL_SRST != 0) {
            return Err("stream did not enter reset");
        }
        self.wr32(sd + SD_CTL, self.rd32(sd + SD_CTL) & !SD_CTL_SRST);
        if !self.wait_for(50, |h| h.rd32(sd + SD_CTL) & SD_CTL_SRST == 0) {
            return Err("stream did not leave reset");
        }
        let bdl = self.ctl + BDL_OFF as u64;
        for (i, e) in list.iter().enumerate() {
            let p = bdl + i as u64 * 16;
            unsafe {
                core::ptr::write_volatile(p as *mut u64, e.addr);
                core::ptr::write_volatile((p + 8) as *mut u32, e.len);
                core::ptr::write_volatile((p + 12) as *mut u32, e.ioc as u32);
            }
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let bdl_phys = self.ctl_phys + BDL_OFF as u64;
        self.wr8(sd + SD_STS, SD_STS_ALL);
        self.wr32(sd + SD_CBL, total);
        self.wr16(sd + SD_LVI, (list.len() - 1) as u16);
        self.wr16(sd + SD_FMT, FMT_48K_S16_2CH);
        self.wr32(sd + SD_BDPL, bdl_phys as u32);
        self.wr32(sd + SD_BDPU, (bdl_phys >> 32) as u32);
        // Stream tag in bits 23:20 (byte 2 of SDnCTL).
        let ctl = (self.rd32(sd + SD_CTL) & 0x000F_FFFF) | STREAM_TAG << 20;
        self.wr32(sd + SD_CTL, ctl);
        Ok(())
    }

    fn start_stream(&mut self, idx: u64) {
        let sd = self.sd(idx);
        self.wr8(sd + SD_STS, SD_STS_ALL);
        self.set_intctl(Some(idx));
        let ctl = self.rd32(sd + SD_CTL) & 0x00FF_FFFF;
        self.wr32(sd + SD_CTL, ctl | SD_CTL_RUN | SD_CTL_IOCE);
    }

    /// Waits for the stream's next event (MSI, or POLL_MS without it) and returns
    /// (completed periods, errors) – the status is read and cleared every time.
    fn stream_events(&mut self, idx: u64, ms: u64) -> (u64, u8) {
        match self.irq {
            Some(irq) => {
                if wait_many(&[(irq, W_IRQ)], ms) == Ok(1) {
                    self.irqs += irq_read(irq).max(0) as u64;
                }
            }
            None => sleep_ms(POLL_MS.min(ms)),
        }
        // INTSTS shows which stream; SDnSTS is what clears it.
        let _ = self.rd32(INTSTS);
        let sd = self.sd(idx);
        let sts = self.rd8(sd + SD_STS) & SD_STS_ALL;
        if sts != 0 {
            self.wr8(sd + SD_STS, sts);
        }
        ((sts & SD_STS_BCIS != 0) as u64, sts & (SD_STS_FIFOE | SD_STS_DESE))
    }
}

/// Finds the analog output paths of one audio function group.
fn find_paths(nodes: &[Widget], codec: u8, out: &mut [Path; MAX_PATHS], n: &mut usize) {
    let find = |nid: u8| nodes.iter().position(|w| w.nid == nid);
    // Speakers first, then line outputs, then headphones.
    for want in [DEV_SPEAKER, DEV_LINE_OUT, DEV_HP_OUT] {
        for w in nodes {
            if *n == MAX_PATHS {
                return;
            }
            if w.kind() != W_PIN || w.digital() || w.pin_caps & PC_OUTPUT == 0 {
                continue;
            }
            let (conn, dev) = (w.config >> 30, (w.config >> 20) & 0xF);
            if conn == CONN_NONE || dev != want {
                continue;
            }
            // Depth-first search to an analog converter through mixers / selectors.
            let mut p = Path::EMPTY;
            p.codec = codec;
            p.device = dev;
            p.jack = dev == DEV_HP_OUT && w.pin_caps & PC_PRESENCE != 0 && conn == CONN_JACK && w.config & MISC_NO_PRESENCE == 0;
            p.unsol = w.caps & WC_UNSOL != 0;
            p.nodes[0] = w.nid;
            p.len = 1;
            if dfs(nodes, &find, &mut p) {
                out[*n] = p;
                *n += 1;
            }
        }
    }
}

fn dfs(nodes: &[Widget], find: &dyn Fn(u8) -> Option<usize>, p: &mut Path) -> bool {
    let Some(i) = find(p.nodes[p.len - 1]) else { return false };
    let w = nodes[i];
    for (ci, &c) in w.conn[..w.nconn as usize].iter().enumerate() {
        let Some(j) = find(c) else { continue };
        let next = nodes[j];
        if next.digital() || p.nodes[..p.len].contains(&c) {
            continue;
        }
        match next.kind() {
            W_OUTPUT => {
                p.via[p.len - 1] = ci as u8;
                p.nodes[p.len] = c;
                p.len += 1;
                return true;
            }
            W_MIXER | W_SELECTOR if p.len + 1 < PATH_DEPTH => {
                p.via[p.len - 1] = ci as u8;
                p.nodes[p.len] = c;
                p.len += 1;
                if dfs(nodes, find, p) {
                    return true;
                }
                p.len -= 1;
            }
            _ => {}
        }
    }
    false
}

/// Powers up and unmutes every node of a path, routes it, enables the pin and points the
/// converter at the output stream.
fn setup_path(hda: &mut Hda, afg: u8, nodes: &[Widget], p: &Path) {
    let c = p.codec;
    for k in 0..p.len {
        let nid = p.nodes[k];
        let Some(w) = nodes.iter().find(|w| w.nid == nid).copied() else { continue };
        hda.cmd(c, nid, V_SET_POWER << 8);
        if w.caps & WC_OUT_AMP != 0 {
            // 0 dB (the amplifier's offset), unmuted, both channels.
            let gain = hda.amp_caps(c, afg, &w, true) & 0x7F;
            hda.cmd(c, nid, V4_SET_AMP << 16 | 0xB000 | gain);
        }
        if k + 1 < p.len {
            let via = p.via[k] as u32;
            // A pin's input amplifier belongs to recording – left alone.
            if w.caps & WC_IN_AMP != 0 && w.kind() != W_PIN {
                let gain = hda.amp_caps(c, afg, &w, false) & 0x7F;
                hda.cmd(c, nid, V4_SET_AMP << 16 | 0x7000 | via << 8 | gain);
            }
            if w.kind() != W_MIXER && w.nconn > 1 {
                hda.cmd(c, nid, V_SET_SELECT << 8 | via);
            }
        }
        if w.kind() == W_PIN {
            let ctl = if p.device == DEV_HP_OUT { PIN_OUT | PIN_HP } else { PIN_OUT };
            hda.cmd(c, nid, V_SET_PIN << 8 | ctl);
            if w.pin_caps & PC_EAPD != 0 {
                hda.cmd(c, nid, V_SET_EAPD << 8 | 0x02);
            }
        }
        if w.kind() == W_OUTPUT && w.caps & WC_OUT_AMP != 0 && hda.namps < MAX_PATHS && !hda.amps[..hda.namps].iter().any(|a| a.codec == c && a.nid == nid) {
            let caps = hda.amp_caps(c, afg, &w, true);
            hda.amps[hda.namps] = Amp { codec: c, nid, offset: caps & 0x7F, mute: caps & (1 << 31) != 0 };
            hda.namps += 1;
        }
        if w.kind() == W_OUTPUT {
            hda.cmd(c, nid, V4_SET_FORMAT << 16 | FMT_48K_S16_2CH as u32);
            hda.cmd(c, nid, V_SET_STREAM << 8 | STREAM_TAG << 4);
        }
    }
}

/// The analog outputs of every codec on the controller: (outputs found, codecs that answered).
fn enumerate(hda: &mut Hda, name: &str, codecs: u16, paths: &mut [Path; MAX_PATHS]) -> (usize, usize) {
    let mut n = 0;
    let mut answered = 0;
    for codec in 0..15u8 {
        if codecs & (1 << codec) == 0 {
            continue;
        }
        let Some(vendor) = hda.cmd(codec, 0, V_GET_PARAM << 8 | P_VENDOR) else {
            println!("{}: codec {} does not answer commands", name, codec);
            continue;
        };
        answered += 1;
        let lost0 = hda.timeouts;
        let sub = hda.param(codec, 0, P_NODES);
        let (start, count) = (((sub >> 16) & 0xFF) as u8, (sub & 0xFF) as u8);
        let before = n;
        for fg in start..start.saturating_add(count) {
            if hda.param(codec, fg, P_FG_TYPE) & 0xFF != 1 {
                continue; // not an audio function group (a modem, vendor specific)
            }
            hda.cmd(codec, fg, V_SET_POWER << 8);
            sleep_ms(1);
            let sub = hda.param(codec, fg, P_NODES);
            let (ws, wn) = (((sub >> 16) & 0xFF) as usize, (sub & 0xFF) as usize);
            let mut nodes = [Widget::EMPTY; MAX_NODES];
            let mut k = 0;
            for nid in ws..(ws + wn).min(256) {
                if k == MAX_NODES {
                    break;
                }
                let mut w = Widget::EMPTY;
                w.nid = nid as u8;
                w.caps = hda.param(codec, w.nid, P_WIDGET);
                if w.kind() == W_PIN {
                    w.pin_caps = hda.param(codec, w.nid, P_PIN_CAP);
                    w.config = hda.cmd(codec, w.nid, V_GET_CONFIG << 8).unwrap_or(0);
                }
                hda.connections(codec, &mut w);
                nodes[k] = w;
                k += 1;
            }
            let first = n;
            find_paths(&nodes[..k], codec, paths, &mut n);
            for p in &paths[first..n] {
                setup_path(hda, fg, &nodes[..k], p);
            }
        }
        let lost = hda.timeouts - lost0;
        if lost > 0 {
            println!("{}: codec {}: {} command(s) without an answer", name, codec, lost);
        }
        println!(
            "{}: codec {} {:04x}:{:04x}, {} analog output(s)",
            name,
            codec,
            vendor >> 16,
            vendor & 0xFFFF,
            n - before
        );
    }
    (n, answered)
}

/// Runs the output stream once over silence and counts completed periods.
fn stream_check(hda: &mut Hda, name: &str) -> Result<(), &'static str> {
    let idx = hda.out_first;
    unsafe { core::ptr::write_bytes(hda.data as *mut u8, 0, (CHECK_PERIOD as usize) * CHECK_PERIODS) };
    let mut list = [BdlEntry { addr: 0, len: 0, ioc: false }; CHECK_PERIODS];
    for (i, e) in list.iter_mut().enumerate() {
        *e = BdlEntry { addr: hda.data_phys + i as u64 * CHECK_PERIOD as u64, len: CHECK_PERIOD, ioc: true };
    }
    hda.setup_stream(idx, &list, CHECK_PERIOD * CHECK_PERIODS as u32)?;
    let irqs0 = hda.irqs;
    let t0 = uptime_ms();
    hda.start_stream(idx);
    let mut periods = 0u64;
    let mut errors = 0u8;
    let end = t0 + CHECK_TIMEOUT_MS;
    while periods < CHECK_WANT && uptime_ms() < end {
        let (p, e) = hda.stream_events(idx, end.saturating_sub(uptime_ms()).max(1));
        periods += p;
        errors |= e;
    }
    let ms = uptime_ms() - t0;
    let lpib = hda.rd32(hda.sd(idx) + SD_LPIB);
    let stopped = hda.stop_stream(idx);
    hda.set_intctl(None);
    let _ = hda.stream_events(idx, 1);
    if !stopped {
        return Err("stream did not stop");
    }
    if errors != 0 {
        return Err(if errors & SD_STS_DESE != 0 { "stream descriptor error" } else { "stream FIFO error" });
    }
    if periods < CHECK_WANT {
        println!("{}: stream check: {} of {} periods in {} ms (position {})", name, periods, CHECK_WANT, ms, lpib);
        return Err("stream did not run");
    }
    let mode = if hda.irq.is_some() { "MSI" } else { "polling" };
    println!(
        "{}: stream check: {} periods of {} frames in {} ms, {} interrupts ({}) - OK",
        name,
        periods,
        CHECK_PERIOD / 4,
        ms,
        hda.irqs - irqs0,
        mode
    );
    Ok(())
}

fn main(args: Args) -> i32 {
    let name: &'static str = args.get(0).unwrap_or("audiod");
    let info = match dev_info(DEV) {
        Ok(i) => i,
        Err(e) => {
            println!("{}: no device in slot 3: {}", name, strerror(e));
            return 2;
        }
    };
    if info.class != 0x04 || info.subclass != 0x03 {
        println!("{}: device {:04x}:{:04x} is not an HD Audio controller - no driver", name, info.vendor, info.device);
        return EXIT_NO_DRIVER;
    }
    let Ok(regs) = dev_map(DEV, 0, PROT_READ | PROT_WRITE) else {
        println!("{}: cannot map the controller registers", name);
        return 3;
    };
    let mut hda = Hda { name, regs, irq: None, ctl: 0, ctl_phys: 0, data: 0, data_phys: 0, corb_wp: 0, rirb_rp: 0, out_first: 0, outs: 0, irqs: 0, timeouts: 0, amps: [Amp { codec: 0, nid: 0, offset: 0, mute: false }; MAX_PATHS], namps: 0, volume: 100, gain: 0, muted: false, paths: [Path::EMPTY; MAX_PATHS], npaths: 0, jack_mode: JackMode::None, plugged: false, unsol_pins: 0, unsol_on: false, jack_events: 0, jack_due: None, jack_unread: 0, jack_row: 0, last_poll: 0, rirbover: 0 };
    let gcap = hda.rd16(GCAP) as u64;
    let (iss, oss, bss) = ((gcap >> 8) & 0xF, (gcap >> 12) & 0xF, (gcap >> 3) & 0x1F);
    hda.out_first = iss;
    hda.outs = oss;
    let bits = if gcap & 1 != 0 { 64 } else { 32 };

    // Reset first: nothing a previous driver left running survives into this one.
    let mut left = 0u64;
    let codecs = match hda.reset(iss + oss + bss, &mut left) {
        Ok(c) => c,
        Err(e) => {
            println!("{}: {}", name, e);
            return 4;
        }
    };
    if left > 0 {
        println!("{}: {} stream(s) left running by the previous driver - stopped, controller reset", name, left);
    }
    if oss == 0 {
        println!("{}: controller {:04x}:{:04x} has no output stream - no driver", name, info.vendor, info.device);
        return EXIT_NO_DRIVER;
    }
    if codecs == 0 {
        println!("{}: controller {:04x}:{:04x}: no codec answered after reset - no driver", name, info.vendor, info.device);
        return EXIT_NO_DRIVER;
    }

    let ctl = dma_alloc(DEV, CTL_SIZE, bits);
    let data = dma_alloc(DEV, STREAM_MAX, bits);
    if ctl < 0 || data < 0 {
        println!("{}: dma_alloc failed: {} {}", name, strerror(ctl.min(0)), strerror(data.min(0)));
        return 5;
    }
    let (Ok(cp), Ok(dp)) = (dma_phys(ctl as u64), dma_phys(data as u64)) else { return 5 };
    let (Ok(cv), Ok(dv)) = (shm_map(ctl as u64, PROT_READ | PROT_WRITE), shm_map(data as u64, PROT_READ | PROT_WRITE)) else {
        return 5;
    };
    close(ctl as u64);
    close(data as u64);
    hda.ctl = cv;
    hda.ctl_phys = cp;
    hda.data = dv;
    hda.data_phys = dp;

    if info.msi || info.msix {
        let irq = irq_bind(DEV);
        if irq >= 0 {
            hda.irq = Some(irq as u64);
        } else {
            println!("{}: irq_bind failed ({}) - polling", name, strerror(irq));
        }
    }

    if let Err(e) = hda.rings() {
        println!("{}: {}", name, e);
        return 6;
    }
    println!(
        "{}: HD Audio {:04x}:{:04x} version {}.{}, {} output / {} input streams, codecs {:#06b}, {}-bit DMA, {}",
        name,
        info.vendor,
        info.device,
        hda.rd8(VMAJ),
        hda.rd8(VMIN),
        oss,
        iss,
        codecs,
        bits,
        if hda.irq.is_some() { "MSI" } else { "no MSI - polling" }
    );

    let mut paths = [Path::EMPTY; MAX_PATHS];
    let (n, answered) = enumerate(&mut hda, name, codecs, &mut paths);
    if answered == 0 {
        // Not "no driver": codecs are there (STATESTS) but the command path does not work – an
        // error, so init restarts the service and its failures are counted.
        println!("{}: no codec answers commands (CORB/RIRB)", name);
        shutdown(&mut hda);
        return 8;
    }
    if n == 0 {
        println!("{}: no analog output (only digital outputs, e.g. a display's audio) - no driver", name);
        shutdown(&mut hda);
        return EXIT_NO_DRIVER;
    }
    for p in &paths[..n] {
        println!("{}: output {} = pin {:#04x} <- converter {:#04x} ({} nodes)", name, device_name(p.device), p.pin(), p.dac(), p.len);
    }
    if hda.namps > 0 {
        hda.gain = hda.amps[0].offset;
    }
    hda.paths = paths;
    hda.npaths = n;
    match bdl_selfcheck(hda.data_phys) {
        Ok(n) => println!("{}: BDL check: {} bad lists refused, a good one accepted", name, n),
        Err(e) => {
            println!("{}: BDL check FAILED: {}", name, e);
            shutdown(&mut hda);
            return 9;
        }
    }
    match jack_selfcheck() {
        Ok(n) => println!("{}: jack check: {} cases OK", name, n),
        Err(e) => {
            println!("{}: jack check FAILED: {}", name, e);
            shutdown(&mut hda);
            return 10;
        }
    }
    if let Err(e) = stream_check(&mut hda, name) {
        println!("{}: {}", name, e);
        shutdown(&mut hda);
        return 7;
    }
    hda.jack_start();
    serve(&mut hda, name);
    shutdown(&mut hda);
    0
}

/// Checks `route`, `rirb_entry` and `jack_state` themselves on made-up outputs, RIRB entries and
/// jack reads.  Ok(cases).
fn jack_selfcheck() -> Result<usize, &'static str> {
    let routes: [(&[u32], bool, &[bool]); 5] = [
        (&[DEV_SPEAKER, DEV_HP_OUT], true, &[false, true]),
        (&[DEV_SPEAKER, DEV_HP_OUT], false, &[true, true]),
        (&[DEV_LINE_OUT], true, &[true]),
        (&[DEV_HP_OUT], true, &[true]),
        (&[DEV_SPEAKER, DEV_LINE_OUT, DEV_HP_OUT], true, &[false, true, true]),
    ];
    for (devices, plugged, want) in routes {
        if route(devices, plugged)[..devices.len()] != *want {
            return Err("route: wrong outputs");
        }
    }
    let entries: [(u32, u32, Rirb); 4] = [
        (0x1234_5678, 0x0, Rirb::Answer(0)),
        // An announcement from the codec a command is waiting for – never its answer.
        (1 << 26, RIRB_UNSOL, Rirb::Event { codec: 0, tag: 1 }),
        (63 << 26 | 0x123, RIRB_UNSOL | 2, Rirb::Event { codec: 2, tag: 63 }),
        (0x5, 0x3, Rirb::Answer(3)),
    ];
    for (resp, ext, want) in entries {
        if rirb_entry(resp, ext) != want {
            return Err("RIRB entry taken wrongly");
        }
    }
    let states: [(&[Option<u32>], Option<bool>); 4] = [
        (&[Some(SENSE_PRESENT)], Some(true)),
        (&[Some(0)], Some(false)),
        // No answer is not "unplugged": nothing may be switched.
        (&[None], None),
        (&[None, Some(SENSE_PRESENT)], Some(true)),
    ];
    for (reads, want) in states {
        if jack_state(reads) != want {
            return Err("jack state: an unanswered read taken wrongly");
        }
    }
    Ok(routes.len() + entries.len() + states.len())
}

/// Checks `bdl_check` itself: lists it must refuse, and one it must accept.  Ok(refused).
fn bdl_selfcheck(phys: u64) -> Result<usize, &'static str> {
    let e = |off: u64, len: u32| BdlEntry { addr: phys + off, len, ioc: true };
    let many = [e(0, 128); BDL_MAX + 1];
    let bad: [(&[BdlEntry], u64, &str); 9] = [
        (&[], 128, "an empty list"),
        (&many, (BDL_MAX as u64 + 1) * 128, "33 entries"),
        (&[e(0, 0), e(0, 128)], 128, "an entry of length 0"),
        (&[e(0, 100)], 100, "a length not aligned to 128"),
        (&[e(64, 128)], 128, "an address not aligned to 128"),
        (&[e(STREAM_MAX, 128)], 128, "an entry outside the buffer"),
        (&[e(STREAM_MAX - 128, 256)], 256, "an entry running past the buffer"),
        (&[e(0, 128), e(128, 128)], 384, "entries not adding up to the stream size"),
        (&[e(0, 128), e(128, 128)], STREAM_MAX + 256, "a stream larger than 256 KiB"),
    ];
    for (list, total, what) in bad.iter() {
        if bdl_check(list, phys, STREAM_MAX, *total).is_ok() {
            return Err(what);
        }
    }
    if bdl_check(&[e(0, 4096), e(4096, 4096)], phys, STREAM_MAX, 8192).is_err() {
        return Err("a good list refused");
    }
    Ok(bad.len())
}

/// The program's PCM bytes waiting for the ring – audiod's own memory, never the controller's.
static mut QUEUE: [u8; ap::BUFFER_MAX as usize] = [0; ap::BUFFER_MAX as usize];

/// One program's playback.
struct Play {
    open: bool,
    /// The program's buffer (bytes) – the queue's size.
    cap: usize,
    head: usize,
    len: usize,
    /// The output stream runs.
    running: bool,
    /// The program's bytes in each period of the ring (the rest of a period is silence).
    data: [usize; PERIODS],
    /// The period the controller was in when last looked at.
    last: usize,
    /// The program's frames the controller has taken, bytes taken out of the queue.
    frames: u64,
    taken: u64,
    /// Periods that had to be padded with silence before DRAIN.
    underruns: u32,
    drain: bool,
    /// The position register (LPIB) has moved in this playback: periods are found from it.
    /// Until then each buffer completion (BCIS) counts as one period – some controllers leave
    /// LPIB at 0, and wait for BCIS to be cleared before they go on, so that count is exact.
    lpib_seen: bool,
    /// Periods the controller finished in this playback.
    periods: u64,
    lpib: u32,
}

impl Play {
    const fn new() -> Play {
        Play { open: false, cap: 0, head: 0, len: 0, running: false, data: [0; PERIODS], last: 0, frames: 0, taken: 0, underruns: 0, drain: false, lpib_seen: false, periods: 0, lpib: 0 }
    }

    fn queue() -> &'static mut [u8; ap::BUFFER_MAX as usize] {
        unsafe { &mut *core::ptr::addr_of_mut!(QUEUE) }
    }

    fn free(&self) -> usize {
        self.cap - self.len
    }

    fn push(&mut self, d: &[u8]) {
        let q = Self::queue();
        let mut tail = (self.head + self.len) % self.cap;
        for &b in d {
            q[tail] = b;
            tail += 1;
            if tail == self.cap {
                tail = 0;
            }
        }
        self.len += d.len();
    }

    fn pop(&mut self, out: &mut [u8]) -> usize {
        let q = Self::queue();
        let n = out.len().min(self.len);
        for o in out[..n].iter_mut() {
            *o = q[self.head];
            self.head += 1;
            if self.head == self.cap {
                self.head = 0;
            }
        }
        self.len -= n;
        n
    }

    fn ring_empty(&self) -> bool {
        self.data.iter().all(|&d| d == 0)
    }
}

impl Hda {
    /// Fills period `i` of the ring from the queue, the rest with silence.
    fn refill(&mut self, play: &mut Play, i: usize, starting: bool) {
        let dst = unsafe { core::slice::from_raw_parts_mut((self.data + (i * PERIOD) as u64) as *mut u8, PERIOD) };
        let n = play.pop(dst);
        dst[n..].fill(0);
        play.data[i] = 0;
        if n < PERIOD && !starting && !play.drain && (n > 0 || !play.ring_empty()) {
            play.underruns = play.underruns.saturating_add(1);
        }
        play.data[i] = n;
        play.taken += n as u64;
    }

    /// Starts the output stream over a ring filled from the queue.
    fn start_play(&mut self, play: &mut Play) -> Result<(), &'static str> {
        for i in 0..PERIODS {
            self.refill(play, i, true);
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut list = [BdlEntry { addr: 0, len: 0, ioc: false }; PERIODS];
        for (i, e) in list.iter_mut().enumerate() {
            *e = BdlEntry { addr: self.data_phys + (i * PERIOD) as u64, len: PERIOD as u32, ioc: true };
        }
        self.setup_stream(self.out_first, &list, RING_BYTES as u32)?;
        play.last = 0;
        play.lpib_seen = false;
        self.start_stream(self.out_first);
        play.running = true;
        Ok(())
    }

    fn stop_play(&mut self, play: &mut Play) {
        self.stop_stream(self.out_first);
        self.set_intctl(None);
        play.running = false;
    }

    /// Advances the playback: the periods the controller finished are counted and refilled.
    /// Ok((the position changed, the program's data is all played and the stream stopped)).
    fn service(&mut self, play: &mut Play) -> Result<(bool, bool), &'static str> {
        let sd = self.sd(self.out_first);
        let _ = self.rd32(INTSTS);
        let sts = self.rd8(sd + SD_STS) & SD_STS_ALL;
        if sts != 0 {
            self.wr8(sd + SD_STS, sts);
        }
        if sts & (SD_STS_FIFOE | SD_STS_DESE) != 0 {
            self.stop_play(play);
            return Err(if sts & SD_STS_DESE != 0 { "stream descriptor error" } else { "stream FIFO error" });
        }
        let lpib = self.rd32(sd + SD_LPIB);
        play.lpib = lpib;
        if lpib != 0 {
            play.lpib_seen = true;
        }
        let cur = if play.lpib_seen {
            (lpib as usize / PERIOD).min(PERIODS - 1)
        } else if sts & SD_STS_BCIS != 0 {
            (play.last + 1) % PERIODS
        } else {
            play.last
        };
        // Mutant (tests/audio-mutants.sh): the position does not follow the ring's wrap.
        #[cfg(audio_mutant = "nowrap")]
        if cur < play.last {
            play.last = cur;
        }
        let mut changed = false;
        while play.last != cur {
            let i = play.last;
            if play.data[i] > 0 {
                play.frames = play.frames.checked_add((play.data[i] / 4) as u64).ok_or("position overflow")?;
                changed = true;
            }
            self.refill(play, i, false);
            play.periods += 1;
            play.last = (i + 1) % PERIODS;
        }
        if play.len == 0 && play.ring_empty() {
            self.stop_play(play);
            return Ok((changed, true));
        }
        Ok((changed, false))
    }

    /// Volume 0-100 onto every converter's output amplifier; returns what was actually set – the
    /// lowest of them, so the answer is never louder than any output (amplifiers may have
    /// different step counts).
    fn set_volume(&mut self, v: u8) -> u8 {
        let mut actual = 100u8;
        for k in 0..self.namps {
            let a = self.amps[k];
            let gain = if v == 0 {
                0
            } else {
                #[cfg(audio_mutant = "rawvolume")]
                let g = (v as u32).min(0x7F);
                #[cfg(not(audio_mutant = "rawvolume"))]
                let g = (a.offset * v as u32 + 50) / 100;
                g
            };
            let mute = v == 0 && a.mute;
            self.cmd(a.codec, a.nid, V4_SET_AMP << 16 | 0xB000 | if mute { 0x80 } else { 0 } | gain);
            if k == 0 {
                self.gain = gain;
                self.muted = mute;
            }
            let this = if v == 0 {
                0
            } else if a.offset == 0 {
                100
            } else {
                ((gain * 100 + a.offset / 2) / a.offset).clamp(1, 100) as u8
            };
            actual = actual.min(this);
        }
        self.volume = actual;
        actual
    }
}

impl Hda {
    /// INTCTL – the only place it is set while serving: the RIRB interrupt while announcements
    /// are on, and the running stream's.
    fn set_intctl(&self, stream: Option<u64>) {
        let mut v = 0;
        if self.unsol_on && self.irq.is_some() {
            v |= INT_GIE | INT_CIE;
        }
        if let Some(i) = stream {
            v |= INT_GIE | 1 << i;
        }
        self.wr32(INTCTL, v);
    }

    /// Clears RIRBSTS; an overflow is counted (once – the flag goes with it) and every jack is
    /// read again, since an announcement may be among the lost responses.
    fn ack_rirb(&mut self) {
        if self.rd8(RIRBSTS) & RIRBSTS_OVERRUN != 0 {
            self.rirbover += 1;
            if self.jack_mode != JackMode::None {
                self.jack_due = Some(uptime_ms() + JACK_SETTLE_MS);
            }
        }
        self.wr8(RIRBSTS, RIRBSTS_CLEAR);
    }

    /// An announcement (from any pin – every jack is read anyway): counted, and the jacks are
    /// read JACK_SETTLE_MS after the last one.
    fn note_event(&mut self) {
        self.jack_events += 1;
        self.jack_due = Some(uptime_ms() + JACK_SETTLE_MS);
    }

    /// What waits in the RIRB with no command in flight (announcements, a late answer).  The
    /// flag is cleared before the entries are read, so one that arrives meanwhile is either
    /// read now or raises the flag (and the interrupt) again; at most RIRB_ROUNDS rounds.
    fn drain_rirb(&mut self) {
        for _ in 0..RIRB_ROUNDS {
            self.ack_rirb();
            let hw = self.rd16(RIRBWP) % RING;
            if hw == self.rirb_rp {
                break;
            }
            while self.rirb_rp != hw {
                self.rirb_rp = (self.rirb_rp + 1) % RING;
                let e = self.ctl + RIRB_OFF as u64 + self.rirb_rp as u64 * 8;
                let resp = unsafe { core::ptr::read_volatile(e as *const u32) };
                let ext = unsafe { core::ptr::read_volatile((e + 4) as *const u32) };
                if let Rirb::Event { .. } = rirb_entry(resp, ext) {
                    self.note_event();
                }
            }
        }
    }

    /// Reads every headphone jack: None – no jack detects plugs; Some(what `jack_state` makes
    /// of the answers – None when a jack did not answer).
    fn sense(&mut self) -> Option<Option<bool>> {
        let mut reads = [None; MAX_PATHS];
        let mut n = 0;
        for k in 0..self.npaths {
            let p = self.paths[k];
            if p.jack {
                reads[n] = self.cmd(p.codec, p.pin(), V_GET_SENSE << 8);
                n += 1;
            }
        }
        (n > 0).then(|| jack_state(&reads[..n]))
    }

    /// Switches the pins as `route` says; only the output bits (OUT, HP) of each pin change.
    fn apply(&mut self, plugged: bool) {
        let mut devices = [0u32; MAX_PATHS];
        for k in 0..self.npaths {
            devices[k] = self.paths[k].device;
        }
        let on = route(&devices[..self.npaths], plugged);
        for k in 0..self.npaths {
            let p = self.paths[k];
            let Some(cur) = self.cmd(p.codec, p.pin(), V_GET_PIN << 8) else { continue };
            let cur = cur & 0xFF;
            let want = if on[k] {
                cur | PIN_OUT | if p.device == DEV_HP_OUT { PIN_HP } else { 0 }
            } else {
                cur & !(PIN_OUT | PIN_HP)
            };
            if want != cur {
                self.cmd(p.codec, p.pin(), V_SET_PIN << 8 | want);
            }
        }
        self.plugged = plugged;
    }

    /// The output that plays: "all" without a jack that detects plugs.
    fn output(&self) -> &'static str {
        if self.jack_mode == JackMode::None {
            "all"
        } else if self.plugged {
            "headphones"
        } else if self.paths[..self.npaths].iter().any(|p| p.device == DEV_SPEAKER) {
            "speaker"
        } else {
            "all"
        }
    }

    /// Reads the jacks and switches the outputs if the state changed.  A jack that does not
    /// answer changes nothing – the last state read stays; it is read again JACK_SETTLE_MS later,
    /// JACK_RETRIES times in a row at most (then at the next announcement, poll or OPEN).
    fn jack_check(&mut self) {
        self.jack_due = None;
        match self.sense() {
            Some(Some(p)) => {
                self.jack_row = 0;
                if p != self.plugged {
                    self.apply(p);
                    println!("{}: headphones {} - output: {}", self.name, if p { "plugged in" } else { "unplugged" }, self.output());
                }
            }
            Some(None) => {
                self.jack_unread += 1;
                self.jack_row += 1;
                if self.jack_row <= JACK_RETRIES {
                    self.jack_due = Some(uptime_ms() + JACK_SETTLE_MS);
                }
            }
            None => {}
        }
    }

    /// Before serving: the jacks read, the outputs switched, then announcements on (GCTL.UNSOL,
    /// SET_UNSOLICITED_ENABLE on each jack pin, INTCTL.CIE with MSI) – and the jacks read once
    /// more, for a plug that went in meanwhile.
    fn jack_start(&mut self) {
        let Some(state) = self.sense() else { return };
        self.jack_mode = JackMode::Sense;
        // Not read: taken as empty (every output plays, as without a jack) and read again soon.
        if state.is_none() {
            self.jack_unread += 1;
            self.jack_row = 1;
            self.jack_due = Some(uptime_ms() + JACK_SETTLE_MS);
        }
        self.apply(state.unwrap_or(false));
        let can = (0..self.npaths).any(|k| self.paths[k].jack && self.paths[k].unsol);
        if can {
            self.wr32(GCTL, self.rd32(GCTL) | GCTL_UNSOL);
            if self.rd32(GCTL) & GCTL_UNSOL != 0 {
                let mut answered = true;
                for k in 0..self.npaths {
                    let p = self.paths[k];
                    if p.jack && p.unsol {
                        self.unsol_pins |= 1 << k;
                        answered &= self.cmd(p.codec, p.pin(), V_SET_UNSOL << 8 | 0x80 | (k as u32 + 1)).is_some();
                    }
                }
                if answered {
                    self.unsol_on = true;
                    self.jack_mode = if self.irq.is_some() { JackMode::Events } else { JackMode::Polling };
                    self.set_intctl(None);
                } else {
                    // Announcements might never come: off again everywhere, the jack is read instead.
                    println!("{}: a jack pin did not answer SET_UNSOLICITED_ENABLE - the jack is read every {} ms", self.name, JACK_POLL_MS);
                    self.jack_stop();
                }
            } else {
                println!("{}: the controller does not keep GCTL.UNSOL - the jack is read every {} ms", self.name, JACK_POLL_MS);
            }
        }
        self.last_poll = uptime_ms();
        let pin = self.paths[..self.npaths].iter().find(|p| p.jack).map(|p| p.pin()).unwrap_or(0);
        println!(
            "{}: headphones jack {:#04x}: {} - output: {} ({})",
            self.name,
            pin,
            match state {
                Some(true) => "plugged in",
                Some(false) => "empty",
                None => "not read (taken as empty)",
            },
            self.output(),
            self.jack_mode.name()
        );
        self.jack_check();
    }

    /// Announcements off on every pin that may have them, GCTL.UNSOL off.
    fn jack_stop(&mut self) {
        for k in 0..self.npaths {
            if self.unsol_pins & (1 << k) != 0 {
                let p = self.paths[k];
                self.cmd(p.codec, p.pin(), V_SET_UNSOL << 8);
            }
        }
        self.unsol_pins = 0;
        self.unsol_on = false;
        self.wr32(GCTL, self.rd32(GCTL) & !GCTL_UNSOL);
    }

    /// Serving loop's part: announcements read, the jack read when due or (without
    /// announcements) every JACK_POLL_MS.  Returns how long the loop may sleep at most.
    fn jack_tick(&mut self) -> u64 {
        if self.jack_mode == JackMode::None {
            return FOREVER;
        }
        if self.unsol_on {
            self.drain_rirb();
        }
        let now = uptime_ms();
        if self.jack_mode == JackMode::Sense && now >= self.last_poll + JACK_POLL_MS {
            self.last_poll = now;
            self.jack_check();
        }
        if self.jack_due.is_some_and(|d| now >= d) {
            self.jack_check();
        }
        let mut sleep = FOREVER;
        if matches!(self.jack_mode, JackMode::Polling | JackMode::Sense) {
            sleep = JACK_POLL_MS;
        }
        if let Some(d) = self.jack_due {
            sleep = sleep.min(d.saturating_sub(now).max(1));
        }
        sleep
    }
}

/// What a message from the program led to.
enum Act {
    Ok,
    /// A refused message (ERROR sent); BAD_LIMIT of them close the connection.
    Bad,
}

fn send(c: u64, m: &[u8]) {
    chan_send(c, m, CHAN_NONBLOCK);
}

fn refuse(c: u64, code: i16, request: u8) -> Act {
    send(c, &ap::error_msg(code, request));
    Act::Bad
}

fn position(c: u64, kind: u8, play: &Play) {
    send(c, &ap::position_msg(kind, play.underruns, play.frames, play.taken));
}

/// One message from the program.
fn handle(hda: &mut Hda, play: &mut Play, c: u64, m: &[u8]) -> Act {
    if m == ap::VERSION_REQUEST {
        send(c, ap::VERSION_ANSWER);
        return Act::Ok;
    }
    if m == ap::STATUS_REQUEST {
        status(hda, play, c);
        return Act::Ok;
    }
    if m.len() < 4 || m[1] != 0 {
        return refuse(c, ap::E_INVALID_ARGUMENT, m.first().copied().unwrap_or(0));
    }
    match m[0] {
        ap::OPEN => {
            if play.open || m.len() != ap::OPEN_LEN || m[10] != 0 || m[11] != 0 {
                return refuse(c, ap::E_INVALID_ARGUMENT, ap::OPEN);
            }
            let (fmt, rate, ch, buf) = (ap::get_u16(m, 2), ap::get_u32(m, 4), ap::get_u16(m, 8), ap::get_u32(m, 12));
            if fmt != ap::FORMAT_S16_LE || rate != ap::RATE || ch != ap::CHANNELS || buf % ap::FRAME != 0 || !(ap::BUFFER_MIN..=ap::BUFFER_MAX).contains(&buf) {
                return refuse(c, ap::E_INVALID_ARGUMENT, ap::OPEN);
            }
            // A lost announcement never outlives the next playback.
            if hda.jack_mode != JackMode::None {
                hda.jack_check();
            }
            *play = Play::new();
            play.open = true;
            play.cap = buf as usize;
            let mut r = [0u8; ap::OPENED_LEN];
            r[0] = ap::OPENED;
            r[2] = hda.volume;
            ap::put_u32(&mut r, 4, buf);
            ap::put_u32(&mut r, 8, (PERIOD / 4) as u32);
            ap::put_u32(&mut r, 12, (RING_BYTES / 4) as u32);
            send(c, &r);
            Act::Ok
        }
        ap::DATA => {
            let d = &m[ap::DATA_HEADER..];
            if !play.open || m[2] != 0 || m[3] != 0 || d.is_empty() || d.len() % 4 != 0 || d.len() > ap::DATA_MAX {
                return refuse(c, ap::E_INVALID_ARGUMENT, ap::DATA);
            }
            if d.len() > play.free() {
                return refuse(c, ap::E_NO_SPACE, ap::DATA);
            }
            play.push(d);
            if !play.running && play.len >= play.cap.min(RING_BYTES) {
                if hda.start_play(play).is_err() {
                    return refuse(c, ap::E_IO, ap::DATA);
                }
            }
            Act::Ok
        }
        ap::DRAIN => {
            if !play.open || m.len() != ap::REQUEST_LEN || m[2] != 0 || m[3] != 0 {
                return refuse(c, ap::E_INVALID_ARGUMENT, ap::DRAIN);
            }
            play.drain = true;
            if !play.running {
                if play.len == 0 {
                    play.drain = false;
                    position(c, ap::DRAINED, play);
                } else if hda.start_play(play).is_err() {
                    return refuse(c, ap::E_IO, ap::DRAIN);
                }
            }
            Act::Ok
        }
        ap::VOLUME => {
            if m.len() != ap::REQUEST_LEN || m[2] > 100 || m[3] != 0 {
                return refuse(c, ap::E_INVALID_ARGUMENT, ap::VOLUME);
            }
            let actual = hda.set_volume(m[2]);
            send(c, &[ap::VOLUME_SET, 0, m[2], actual]);
            Act::Ok
        }
        ap::POSITION_REQUEST => {
            if m.len() != ap::REQUEST_LEN || m[2] != 0 || m[3] != 0 {
                return refuse(c, ap::E_INVALID_ARGUMENT, ap::POSITION_REQUEST);
            }
            position(c, ap::POSITION, play);
            Act::Ok
        }
        t => refuse(c, ap::E_INVALID_ARGUMENT, t),
    }
}

/// "status" – internal, for tests and diagnostics.
fn status(hda: &mut Hda, play: &Play, c: u64) {
    let mut b = [0u8; 512];
    let mut pins = [0u8; 48];
    let mut po = Text { b: &mut pins, n: 0 };
    for k in 0..hda.npaths {
        let p = hda.paths[k];
        let ctl = hda.cmd(p.codec, p.pin(), V_GET_PIN << 8).unwrap_or(0) & 0xFF;
        let _ = core::fmt::write(&mut po, format_args!("{}{:02x}:{:02x}", if k > 0 { "," } else { "" }, p.pin(), ctl));
    }
    let pn = po.n;
    let pins = core::str::from_utf8(&pins[..pn]).unwrap_or("");
    let jack = match (hda.jack_mode, hda.plugged) {
        (JackMode::None, _) => "none",
        (_, true) => "plugged",
        (_, false) => "empty",
    };
    let mut o = Text { b: &mut b, n: 0 };
    let run = hda.rd32(hda.sd(hda.out_first) + SD_CTL) & SD_CTL_RUN != 0;
    let offset = if hda.namps > 0 { hda.amps[0].offset } else { 0 };
    let _ = core::fmt::write(
        &mut o,
        format_args!(
            "audiod-status mode={} open={} running={} run={} frames={} underruns={} volume={} gain={}/{} muted={} amps={} irqs={} pos={} lpib={} periods={} queued={} jack={} output={} jackmode={} jackevents={} jackunread={} unsol={} rirbover={} pins={}\n",
            if hda.irq.is_some() { "msi" } else { "polling" },
            play.open as u8,
            play.running as u8,
            run as u8,
            play.frames,
            play.underruns,
            hda.volume,
            hda.gain,
            offset,
            hda.muted as u8,
            hda.namps,
            hda.irqs,
            if play.lpib_seen { "lpib" } else { "bcis" },
            play.lpib,
            play.periods,
            play.len,
            jack,
            hda.output(),
            hda.jack_mode.name(),
            hda.jack_events,
            hda.jack_unread,
            (hda.rd32(GCTL) & GCTL_UNSOL != 0) as u8,
            hda.rirbover,
            pins
        ),
    );
    let n = o.n;
    send(c, &b[..n]);
}

struct Text<'a> {
    b: &'a mut [u8],
    n: usize,
}

impl core::fmt::Write for Text<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let k = s.len().min(self.b.len() - self.n);
        self.b[self.n..self.n + k].copy_from_slice(&s.as_bytes()[..k]);
        self.n += k;
        Ok(())
    }
}

/// The program is gone (it closed its end, or too many bad messages): its stream stops.
fn end_client(hda: &mut Hda, play: &mut Play) {
    // Mutant (tests/audio-mutants.sh): the stream is left running when the program goes.
    #[cfg(audio_mutant = "nostop")]
    {
        play.running = false;
    }
    #[cfg(not(audio_mutant = "nostop"))]
    if play.running {
        hda.stop_play(play);
    }
    let _ = &hda;
    *play = Play::new();
}

/// Serves programs until the connection channel closes and no program is left, or until "stop"
/// from init (then at once).  The heartbeat from init is answered by desolib's listen_recv.
fn serve(hda: &mut Hda, name: &str) {
    let mut play = Play::new();
    // The program's channel.  Handle 0 is a handle like any other (without MSI nothing else
    // takes it, and the first program gets it) – so "no program" is None, never 0.
    let mut client: Option<u64> = None;
    let mut bad = 0u32;
    let mut listening = true;
    // "stop" from init: the ordinary end now, a playing program or not.
    let mut stop = false;
    let mut msg = [0u8; MSG_MAX];
    let mut info = RecvInfo::default();
    let mut jack_sleep = hda.jack_tick();
    loop {
        if stop || (!listening && client.is_none()) {
            return;
        }
        let mut list = [(0u64, 0u64); 3];
        let mut k = 0;
        let li = listening.then(|| {
            list[k] = (LISTEN, W_READABLE);
            k += 1;
            k - 1
        });
        let ci = client.map(|c| {
            list[k] = (c, W_READABLE);
            k += 1;
            k - 1
        });
        // The interrupt: the stream's while it runs, the RIRB's while announcements are on.
        let ii = match (play.running || hda.unsol_on, hda.irq) {
            (true, Some(irq)) => {
                list[k] = (irq, W_IRQ);
                k += 1;
                Some(k - 1)
            }
            _ => None,
        };
        let timeout = match (play.running, hda.irq.is_some()) {
            (false, _) => FOREVER,
            (true, true) => PLAY_TICK_MS,
            (true, false) => POLL_MS,
        };
        let Ok(ready) = wait_many(&list[..k], timeout.min(jack_sleep)) else { return };
        if let (Some(i), Some(irq)) = (ii, hda.irq) {
            if ready & (1 << i) != 0 {
                hda.irqs += irq_read(irq).max(0) as u64;
            }
        }
        if play.running {
            match hda.service(&mut play) {
                Ok((changed, finished)) => {
                    if let Some(c) = client.filter(|_| changed || finished) {
                        position(c, ap::POSITION, &play);
                    }
                    if let Some(c) = client.filter(|_| finished && play.drain) {
                        play.drain = false;
                        position(c, ap::DRAINED, &play);
                    }
                }
                Err(e) => {
                    println!("{}: {}", name, e);
                    if let Some(c) = client {
                        send(c, &ap::error_msg(ap::E_IO, 0));
                    }
                }
            }
        }
        // The program's messages first: a program that just closed is gone before a new one
        // is accepted (a new one is never told "busy" by a program that has already left).
        if let (Some(i), Some(c)) = (ci, client) {
            if ready & (1 << i) != 0 {
                // Everything waiting, at most a queue's worth at once.
                for _ in 0..64 {
                    let r = chan_recv(c, &mut msg, CHAN_NONBLOCK, &mut info);
                    if r == ERROR_WOULD_BLOCK {
                        break;
                    }
                    if r < 0 {
                        end_client(hda, &mut play);
                        close(c);
                        client = None;
                        break;
                    }
                    if let Act::Bad = handle(hda, &mut play, c, &msg[..r as usize]) {
                        bad += 1;
                        if bad >= ap::BAD_LIMIT {
                            end_client(hda, &mut play);
                            close(c);
                            client = None;
                            break;
                        }
                    }
                }
            }
        }
        if li.is_some_and(|i| ready & (1 << i) != 0) {
            // listen_recv answers init's heartbeat itself.
            match listen_recv(LISTEN, &mut msg) {
                Listen::Closed => listening = false,
                Listen::Stop => {
                    listening = false;
                    stop = true;
                }
                Listen::Client(_, h) => {
                    if client.is_some() {
                        // One program at a time: the second one is told and closed.
                        send(h, &ap::error_msg(ap::E_BUSY, 0));
                        close(h);
                    } else {
                        client = Some(h);
                        bad = 0;
                        play = Play::new();
                    }
                }
                Listen::Nothing => {}
            }
        }
        jack_sleep = hda.jack_tick();
    }
}

/// Ordinary end: every output stream stopped (read back), rings stopped, controller in reset.
fn shutdown(hda: &mut Hda) {
    hda.wr32(INTCTL, 0);
    hda.jack_stop();
    for i in hda.out_first..hda.out_first + hda.outs {
        hda.stop_stream(i);
    }
    hda.wr8(CORBCTL, 0);
    hda.wr8(RIRBCTL, 0);
    hda.wait_for(50, |h| h.rd8(CORBCTL) & CORB_RUN == 0 && h.rd8(RIRBCTL) & RIRB_DMAEN == 0);
    hda.wr32(GCTL, hda.rd32(GCTL) & !GCTL_CRST);
    hda.wait_for(100, |h| h.rd32(GCTL) & GCTL_CRST == 0);
}
