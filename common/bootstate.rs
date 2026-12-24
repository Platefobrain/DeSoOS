// The A/B start state – /EFI/DESO/STATE on the boot partition ("DeSo boot").
//
// One file of 8 KiB: two copies of 4096 bytes (bytes 0–4095 and 4096–8191), each in its own
// 4 KiB block of the disk (the partition's FAT32 has 4 KiB clusters and its data area on a
// 4 KiB boundary – checked by the kernel before it writes).  The file is made once (the
// installer, tools/mkusb.py) and afterwards only overwritten in place, one copy at a time.
//
// A copy (little endian):
//   0   magic "DESOSTAT"
//   8   version u32 = 1
//   12  zero u32
//   16  generation u64
//   24  active slot u8 (1 = A, 2 = B)
//   25  trial slot u8 (0 = none, else the other slot)
//   26  trial started u8 (0 / 1)
//   27  slot A state u8, 28 slot B state u8 (1 good, 2 bad, 3 being written)
//   29 … 4091 zero
//   4092 CRC-32 (IEEE, as zlib) of bytes 0 … 4091
// A copy is valid when all of that holds and the active slot is good.  The current state is
// the valid copy with the greater generation; a write always goes to the other copy, with the
// generation + 1, and is flushed before anything relies on it.
//
// Shared by the selector (boot/dssel.rs), the kernel (kernel/bootab.rs) and its tests; the same
// format in Python: tools/mkusb.py.  No allocation, no std.

pub const COPY: usize = 4096;
pub const FILE: usize = 2 * COPY;
pub const MAGIC: &[u8; 8] = b"DESOSTAT";
pub const VERSION: u32 = 1;

pub const SLOT_A: u8 = 1;
pub const SLOT_B: u8 = 2;

pub const GOOD: u8 = 1;
pub const BAD: u8 = 2;
pub const WRITING: u8 = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct State {
    pub generation: u64,
    pub active: u8,
    pub trial: u8,
    pub started: bool,
    /// Index 0 = slot A, 1 = slot B.
    pub slots: [u8; 2],
}

pub const fn other(slot: u8) -> u8 {
    if slot == SLOT_A { SLOT_B } else { SLOT_A }
}

pub fn slot_name(slot: u8) -> &'static str {
    match slot {
        SLOT_A => "A",
        SLOT_B => "B",
        _ => "-",
    }
}

pub fn state_name(s: u8) -> &'static str {
    match s {
        GOOD => "good",
        BAD => "bad",
        WRITING => "writing",
        _ => "?",
    }
}

impl State {
    /// The state of a fresh installation: A active, both slots good, no trial.
    pub const fn fresh() -> State {
        State { generation: 1, active: SLOT_A, trial: 0, started: false, slots: [GOOD, GOOD] }
    }

    pub fn slot(&self, slot: u8) -> u8 {
        self.slots[(slot - 1) as usize]
    }

    pub fn set_slot(&mut self, slot: u8, s: u8) {
        self.slots[(slot - 1) as usize] = s;
    }

    fn sane(&self) -> bool {
        let slot_ok = |s: u8| s == SLOT_A || s == SLOT_B;
        let state_ok = |s: u8| s == GOOD || s == BAD || s == WRITING;
        slot_ok(self.active)
            && (self.trial == 0 || self.trial == other(self.active))
            && (self.trial != 0 || !self.started)
            && state_ok(self.slots[0])
            && state_ok(self.slots[1])
            && self.slot(self.active) == GOOD
            && (self.trial == 0 || self.slot(self.trial) == GOOD)
    }

    /// One copy, `COPY` bytes.
    pub fn encode(&self, out: &mut [u8; COPY]) {
        out.fill(0);
        out[0..8].copy_from_slice(MAGIC);
        out[8..12].copy_from_slice(&VERSION.to_le_bytes());
        out[16..24].copy_from_slice(&self.generation.to_le_bytes());
        out[24] = self.active;
        out[25] = self.trial;
        out[26] = self.started as u8;
        out[27] = self.slots[0];
        out[28] = self.slots[1];
        let c = crc32(&out[..COPY - 4]);
        out[COPY - 4..].copy_from_slice(&c.to_le_bytes());
    }

    pub fn decode(b: &[u8]) -> Option<State> {
        if b.len() != COPY || &b[0..8] != MAGIC {
            return None;
        }
        let word = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        if word(8) != VERSION || word(12) != 0 || word(COPY - 4) != crc32(&b[..COPY - 4]) {
            return None;
        }
        if b[29..COPY - 4].iter().any(|&x| x != 0) || b[26] > 1 {
            return None;
        }
        let mut g = [0u8; 8];
        g.copy_from_slice(&b[16..24]);
        let s = State { generation: u64::from_le_bytes(g), active: b[24], trial: b[25], started: b[26] == 1, slots: [b[27], b[28]] };
        s.sane().then_some(s)
    }
}

/// The current state of the file `f` (`FILE` bytes): (copy index, state) of the valid copy with
/// the greater generation (copy 0 when both are equal), or None when neither is valid.
pub fn current(f: &[u8]) -> Option<(usize, State)> {
    if f.len() != FILE {
        return None;
    }
    let a = State::decode(&f[..COPY]);
    let b = State::decode(&f[COPY..]);
    match (a, b) {
        (Some(x), Some(y)) => Some(if y.generation > x.generation { (1, y) } else { (0, x) }),
        (Some(x), None) => Some((0, x)),
        (None, Some(y)) => Some((1, y)),
        (None, None) => None,
    }
}

/// The next state to write after the current copy `idx`: (copy index to write, the state with
/// generation + 1).  None when the generation would overflow.
pub fn next(idx: usize, cur: &State, mut new: State) -> Option<(usize, State)> {
    new.generation = cur.generation.checked_add(1)?;
    Some((1 - idx, new))
}

/// What the selector does at one start.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Decision {
    /// A state to write (and flush) before anything is started.
    pub write: Option<State>,
    /// The slot to start once the write (if any) succeeded.
    pub first: u8,
    /// The slot to start if the write failed: never a trial.
    pub on_write_fail: u8,
    /// The slot to start if `first` cannot be loaded or returns: only a good one, never the
    /// rejected trial or one being written; 0 = none (recovery).
    pub then: u8,
}

/// The selector's rules.  `cur` = the current state (None: no valid copy).  None = recovery:
/// no slot is started (which one is bad or half written is unknown).
pub fn decide(cur: Option<State>) -> Option<Decision> {
    let s = cur?;
    let a = s.active;
    let fallback = |used: u8| {
        let o = other(used);
        if s.slot(o) == GOOD && s.trial != o { o } else if used != a { a } else { 0 }
    };
    if s.trial == 0 {
        return Some(Decision { write: None, first: a, on_write_fail: a, then: fallback(a) });
    }
    let t = s.trial;
    if !s.started {
        // The trial starts now: mark it started first, so a start that never confirms is a
        // failed trial next time.  A failed write starts the stable slot, not the trial.
        let mut n = s;
        n.started = true;
        return Some(Decision { write: Some(n), first: t, on_write_fail: a, then: a });
    }
    // The trial was started and never confirmed: rejected.
    let mut n = s;
    n.trial = 0;
    n.started = false;
    n.set_slot(t, BAD);
    Some(Decision { write: Some(n), first: a, on_write_fail: a, then: if s.slot(other(a)) == GOOD && other(a) != t { other(a) } else { 0 } })
}

/// CRC-32 (IEEE 802.3, reflected, as zlib / Python's zlib.crc32).
pub fn crc32(b: &[u8]) -> u32 {
    let mut c: u32 = 0xFFFF_FFFF;
    for &x in b {
        c ^= x as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}
