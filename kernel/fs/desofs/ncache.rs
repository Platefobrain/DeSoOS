//! Name and node cache of one DeSoFS volume.
//!
//! The block cache (cache.rs) saves disk reads, but every hit still costs a SHA-256 of the
//! block, and a path is walked from the root every time: the root node, the root directory's
//! blocks, the next node, … – 17 block accesses for one small file.  This cache keeps the
//! results of that walk:
//!
//! * nodes:  node number → the node's 256 bytes exactly as in its `DSND` block;
//! * names:  (directory number, name) → (node number, type, directory block, entry offset) –
//!   the place of the entry is what `remove` and `rename` need.
//!
//! **Only the committed state.**  Entries are put in only by reading operations (their
//! transaction sees the committed state and always ends in `abort` without changes).  A
//! writing operation reads the cache but never puts anything in; every change it makes removes
//! what it touches right away (`put_node` – that node, and the names of a directory it frees;
//! `dir_insert` / `dir_remove` – all names of that directory), so the rest of the operation
//! sees its own changes from the blocks.  Removing is always safe: after a commit the missing
//! entry is read again, after an abort too – nothing left in the cache changed.
//!
//! Memory: fixed tables in 4 KiB frames taken once per mount, at the first lookup, from the
//! block caches' global budget – no kernel heap per entry, so no system call's heap quota
//! grows with the cache.  Refused (budget or frames): the volume works without it.  Every entry
//! carries a 64-bit checksum, checked on each hit – a stray write into our own copy drops the
//! entry instead of being used (not cryptographic: the bytes were checked against the disk's
//! SHA-256 when they were read).
//!
//! The cache lives in the `Volume` and is used only inside its operations, so the volume's
//! own lock (fs::Locked) protects it like the transactions – no lock of its own.

const FRAME: usize = 4096;

/// Node entries: number (0 = empty), checksum, 256 bytes of the node.
const NODE_ENTRY: usize = 8 + 8 + 256;
const NODES_PER_FRAME: usize = FRAME / NODE_ENTRY; // 15
pub const NODE_SLOTS: usize = 256;
const NODE_FRAMES: usize = NODE_SLOTS.div_ceil(NODES_PER_FRAME); // 18

/// Name entries: directory (0 = empty), checksum, node, block (u32), offset (u16), type,
/// name length, name (up to 255 bytes).
const NAME_HDR: usize = 8 + 8 + 8 + 4 + 2 + 1 + 1;
const NAME_ENTRY: usize = NAME_HDR + 255 + 1; // 288 (rounded up to 8)
const NAMES_PER_FRAME: usize = FRAME / NAME_ENTRY; // 14
pub const NAME_SLOTS: usize = 256;
const NAME_FRAMES: usize = NAME_SLOTS.div_ceil(NAMES_PER_FRAME); // 19

pub const FRAMES: usize = NODE_FRAMES + NAME_FRAMES; // 37

/// A cached directory entry: (node, type, directory block, offset of the entry).
pub type NameHit = (u64, u8, u64, usize);

#[derive(Clone, Copy, Default, Debug)]
pub struct NcStats {
    pub node_hits: u64,
    pub node_misses: u64,
    pub name_hits: u64,
    pub name_misses: u64,
    /// Entries dropped because their checksum did not match.
    pub bad: u64,
    /// Entries removed by changes (put_node, dir_insert, dir_remove, clear).
    pub inval: u64,
    /// The tables could not be taken (budget, frames, low memory) – the volume runs without.
    pub off: u64,
    /// Self-test `verify` mode: hits that differed from the walk through the blocks.
    #[cfg_attr(not(selftest), allow(dead_code))]
    pub verify_diff: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    NotTried,
    On,
    Refused,
}

pub struct NameCache {
    frames: [u64; FRAMES],
    state: State,
    node_ref: [u64; NODE_SLOTS / 64],
    name_ref: [u64; NAME_SLOTS / 64],
    node_hand: usize,
    name_hand: usize,
    pub stats: NcStats,
    /// Self-test switches: the cache off (the walk through the blocks only, m7) and every hit
    /// checked against that walk (m1).
    #[cfg(selftest)]
    pub disabled: bool,
    #[cfg(selftest)]
    pub verify: bool,
}

/// 64-bit checksum (FNV-1a over the bytes, then a final mix).
fn sum(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for &b in *p {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01B3);
        }
    }
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^ (h >> 33)
}

fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

fn put_u64(b: &mut [u8], o: usize, v: u64) {
    b[o..o + 8].copy_from_slice(&v.to_le_bytes());
}

impl NameCache {
    pub const fn new() -> NameCache {
        NameCache {
            frames: [0; FRAMES],
            state: State::NotTried,
            node_ref: [0; NODE_SLOTS / 64],
            name_ref: [0; NAME_SLOTS / 64],
            node_hand: 0,
            name_hand: 0,
            stats: NcStats { node_hits: 0, node_misses: 0, name_hits: 0, name_misses: 0, bad: 0, inval: 0, off: 0, verify_diff: 0 },
            #[cfg(selftest)]
            disabled: false,
            #[cfg(selftest)]
            verify: false,
        }
    }

    /// The tables exist (taken now on the first call after the mount – once; a refusal is
    /// kept until the volume is dropped).
    pub fn active(&mut self) -> bool {
        #[cfg(selftest)]
        if self.disabled {
            return false;
        }
        match self.state {
            State::On => true,
            State::Refused => false,
            State::NotTried => {
                self.state = if self.take() { State::On } else { State::Refused };
                if self.state == State::Refused {
                    self.stats.off += 1;
                }
                self.state == State::On
            }
        }
    }

    /// Whether the tables are held (for `desofs info`).
    pub fn held(&self) -> bool {
        self.state == State::On
    }

    /// Bytes of the global budget the tables hold (0 or all 37 frames).
    #[cfg_attr(not(selftest), allow(dead_code))]
    pub fn held_bytes(&self) -> u64 {
        if self.held() { (FRAMES * FRAME) as u64 } else { 0 }
    }

    fn take(&mut self) -> bool {
        let free = crate::memory::free_frames_approx();
        if free < crate::memory::total_frames() / 8 || free < crate::memory::user_reserve_frames() {
            return false;
        }
        if !super::cache::reserve((FRAMES * FRAME) as u64) {
            return false;
        }
        for i in 0..FRAMES {
            match crate::memory::alloc_frame() {
                Some(f) => {
                    self.frames[i] = f;
                    Self::page(f).fill(0);
                }
                None => {
                    self.give_back();
                    return false;
                }
            }
        }
        true
    }

    /// Frames and the budget back (unmount, or a take that got only some frames) – called
    /// only after a successful `reserve`.
    fn give_back(&mut self) {
        for f in self.frames.iter_mut() {
            if *f != 0 {
                crate::memory::free_frame(*f);
                *f = 0;
            }
        }
        super::cache::release((FRAMES * FRAME) as u64);
    }

    fn page(frame: u64) -> &'static mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(crate::memory::phys_to_virt(frame) as *mut u8, FRAME) }
    }

    fn node_slot(&self, i: usize) -> &'static mut [u8] {
        let p = Self::page(self.frames[i / NODES_PER_FRAME]);
        let o = (i % NODES_PER_FRAME) * NODE_ENTRY;
        &mut p[o..o + NODE_ENTRY]
    }

    fn name_slot(&self, i: usize) -> &'static mut [u8] {
        let p = Self::page(self.frames[NODE_FRAMES + i / NAMES_PER_FRAME]);
        let o = (i % NAMES_PER_FRAME) * NAME_ENTRY;
        &mut p[o..o + NAME_ENTRY]
    }

    fn node_sum(e: &[u8]) -> u64 {
        sum(&[&e[0..8], &e[16..NODE_ENTRY]])
    }

    fn name_sum(e: &[u8]) -> u64 {
        let len = e[NAME_HDR - 1] as usize;
        sum(&[&e[0..8], &e[16..NAME_HDR], &e[NAME_HDR..NAME_HDR + len]])
    }

    fn mark(bits: &mut [u64], i: usize, on: bool) {
        if on {
            bits[i / 64] |= 1 << (i % 64);
        } else {
            bits[i / 64] &= !(1 << (i % 64));
        }
    }

    fn marked(bits: &[u64], i: usize) -> bool {
        bits[i / 64] & (1 << (i % 64)) != 0
    }

    // ---------------- nodes ----------------

    fn find_node(&self, n: u64) -> Option<usize> {
        (0..NODE_SLOTS).find(|&i| u64_at(self.node_slot(i), 0) == n)
    }

    /// Node `n`'s bytes, or None (also counted as a miss when the cache is on).
    pub fn node_get(&mut self, n: u64) -> Option<[u8; 256]> {
        if n == 0 || !self.active() {
            return None;
        }
        let Some(i) = self.find_node(n) else {
            self.stats.node_misses += 1;
            return None;
        };
        let e = self.node_slot(i);
        if Self::node_sum(e) != u64_at(e, 8) {
            e.fill(0);
            self.stats.bad += 1;
            self.stats.node_misses += 1;
            return None;
        }
        Self::mark(&mut self.node_ref, i, true);
        self.stats.node_hits += 1;
        let mut b = [0u8; 256];
        b.copy_from_slice(&e[16..NODE_ENTRY]);
        Some(b)
    }

    pub fn node_put(&mut self, n: u64, node: &[u8; 256]) {
        if n == 0 || !self.active() {
            return;
        }
        let i = match self.find_node(n).or_else(|| (0..NODE_SLOTS).find(|&i| u64_at(self.node_slot(i), 0) == 0)) {
            Some(i) => i,
            None => self.node_victim(),
        };
        let e = self.node_slot(i);
        put_u64(e, 0, n);
        e[16..NODE_ENTRY].copy_from_slice(node);
        let s = Self::node_sum(e);
        put_u64(e, 8, s);
        Self::mark(&mut self.node_ref, i, true);
    }

    /// Clock: the first slot not referenced since the hand last passed it.
    fn node_victim(&mut self) -> usize {
        loop {
            let i = self.node_hand;
            self.node_hand = (i + 1) % NODE_SLOTS;
            if Self::marked(&self.node_ref, i) {
                Self::mark(&mut self.node_ref, i, false);
            } else {
                return i;
            }
        }
    }

    #[cfg_attr(fs_mutant = "ncnodeinval", allow(dead_code))]
    pub fn node_remove(&mut self, n: u64) {
        if self.state != State::On || n == 0 {
            return;
        }
        if let Some(i) = self.find_node(n) {
            self.node_slot(i).fill(0);
            Self::mark(&mut self.node_ref, i, false);
            self.stats.inval += 1;
        }
    }

    // ---------------- names ----------------

    fn find_name(&self, dir: u64, name: &[u8]) -> Option<usize> {
        (0..NAME_SLOTS).find(|&i| {
            let e = self.name_slot(i);
            u64_at(e, 0) == dir && e[NAME_HDR - 1] as usize == name.len() && &e[NAME_HDR..NAME_HDR + name.len()] == name
        })
    }

    pub fn name_get(&mut self, dir: u64, name: &[u8]) -> Option<NameHit> {
        if dir == 0 || name.len() > 255 || !self.active() {
            return None;
        }
        let Some(i) = self.find_name(dir, name) else {
            self.stats.name_misses += 1;
            return None;
        };
        let e = self.name_slot(i);
        if Self::name_sum(e) != u64_at(e, 8) {
            e.fill(0);
            self.stats.bad += 1;
            self.stats.name_misses += 1;
            return None;
        }
        Self::mark(&mut self.name_ref, i, true);
        self.stats.name_hits += 1;
        let bi = u32::from_le_bytes(e[24..28].try_into().unwrap()) as u64;
        let off = u16::from_le_bytes(e[28..30].try_into().unwrap()) as usize;
        Some((u64_at(e, 16), e[30], bi, off))
    }

    pub fn name_put(&mut self, dir: u64, name: &[u8], hit: NameHit) {
        let (node, typ, bi, off) = hit;
        if dir == 0 || name.len() > 255 || bi > u32::MAX as u64 || off > u16::MAX as usize || !self.active() {
            return;
        }
        let i = match self.find_name(dir, name).or_else(|| (0..NAME_SLOTS).find(|&i| u64_at(self.name_slot(i), 0) == 0)) {
            Some(i) => i,
            None => self.name_victim(),
        };
        let e = self.name_slot(i);
        e.fill(0);
        put_u64(e, 0, dir);
        put_u64(e, 16, node);
        e[24..28].copy_from_slice(&(bi as u32).to_le_bytes());
        e[28..30].copy_from_slice(&(off as u16).to_le_bytes());
        e[30] = typ;
        e[NAME_HDR - 1] = name.len() as u8;
        e[NAME_HDR..NAME_HDR + name.len()].copy_from_slice(name);
        let s = Self::name_sum(e);
        put_u64(e, 8, s);
        Self::mark(&mut self.name_ref, i, true);
    }

    fn name_victim(&mut self) -> usize {
        loop {
            let i = self.name_hand;
            self.name_hand = (i + 1) % NAME_SLOTS;
            if Self::marked(&self.name_ref, i) {
                Self::mark(&mut self.name_ref, i, false);
            } else {
                return i;
            }
        }
    }

    /// Every name of directory `dir` out (its blocks change, or it is freed).
    pub fn names_remove_dir(&mut self, dir: u64) {
        if self.state != State::On || dir == 0 {
            return;
        }
        for i in 0..NAME_SLOTS {
            let e = self.name_slot(i);
            if u64_at(e, 0) == dir {
                e.fill(0);
                Self::mark(&mut self.name_ref, i, false);
                self.stats.inval += 1;
            }
        }
    }

    /// Everything out (snapshot delete / restore, read-only after an error).
    pub fn clear(&mut self) {
        if self.state != State::On {
            return;
        }
        for i in 0..NODE_SLOTS {
            let e = self.node_slot(i);
            if u64_at(e, 0) != 0 {
                e.fill(0);
                self.stats.inval += 1;
            }
        }
        for i in 0..NAME_SLOTS {
            let e = self.name_slot(i);
            if u64_at(e, 0) != 0 {
                e.fill(0);
                self.stats.inval += 1;
            }
        }
        self.node_ref = [0; NODE_SLOTS / 64];
        self.name_ref = [0; NAME_SLOTS / 64];
    }

    /// Entries in use: (nodes, names).
    pub fn counts(&self) -> (usize, usize) {
        if self.state != State::On {
            return (0, 0);
        }
        (
            (0..NODE_SLOTS).filter(|&i| u64_at(self.node_slot(i), 0) != 0).count(),
            (0..NAME_SLOTS).filter(|&i| u64_at(self.name_slot(i), 0) != 0).count(),
        )
    }

    // ---------------- self-test access ----------------

    /// Every node entry: (number, bytes) – the audit (DESOFS TEST 37 m3).
    #[cfg(selftest)]
    pub fn node_entries(&self) -> alloc::vec::Vec<(u64, [u8; 256])> {
        let mut v = alloc::vec::Vec::new();
        if self.state != State::On {
            return v;
        }
        for i in 0..NODE_SLOTS {
            let e = self.node_slot(i);
            if u64_at(e, 0) != 0 {
                let mut b = [0u8; 256];
                b.copy_from_slice(&e[16..NODE_ENTRY]);
                v.push((u64_at(e, 0), b));
            }
        }
        v
    }

    /// Every name entry: (directory, name, hit).
    #[cfg(selftest)]
    pub fn name_entries(&self) -> alloc::vec::Vec<(u64, alloc::vec::Vec<u8>, NameHit)> {
        let mut v = alloc::vec::Vec::new();
        if self.state != State::On {
            return v;
        }
        for i in 0..NAME_SLOTS {
            let e = self.name_slot(i);
            if u64_at(e, 0) != 0 {
                let len = e[NAME_HDR - 1] as usize;
                let bi = u32::from_le_bytes(e[24..28].try_into().unwrap()) as u64;
                let off = u16::from_le_bytes(e[28..30].try_into().unwrap()) as usize;
                v.push((u64_at(e, 0), e[NAME_HDR..NAME_HDR + len].to_vec(), (u64_at(e, 16), e[30], bi, off)));
            }
        }
        v
    }

    /// Flips one byte of node `n`'s cached copy without fixing its checksum (m5).
    #[cfg(selftest)]
    pub fn corrupt_node(&mut self, n: u64) -> bool {
        match self.find_node(n) {
            Some(i) => {
                self.node_slot(i)[16 + 20] ^= 0x5A;
                true
            }
            None => false,
        }
    }
}

impl Drop for NameCache {
    fn drop(&mut self) {
        if self.state == State::On {
            self.give_back();
        }
    }
}
