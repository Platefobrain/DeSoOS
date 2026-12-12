// RAMFS HOST TEST – ramfs file data (kernel/fs/ramfs_data.rs: chunks with holes, the very file
// ramfs.rs includes) compiled for the build host and checked against a plain Vec model:
//   1/4  chunk edges, one case each: a write at a chunk's first and last byte, across two chunks,
//        into a chunk that is still a hole, at the very end; a truncate inside a chunk and a grow
//        back (zeros, never the old bytes), a truncate to 0 and to exactly a chunk edge
//   2/4  20 000 random writes / truncates / reads (fixed seed – every run the same), every read
//        and the whole file equal to the model after every step
//   3/4  storage: growing a file stores nothing; a write stores at most its bytes plus the zeros
//        before them inside their chunks (a 22-byte write at 600 000: under 64 KiB)
//   4/4  is tests/ramfshost.sh: broken copies (stale bytes after a truncate, a hole read without
//        zeros, a grow that fills the gap) must each fail
//
//   RAMFS_DATA=<file> rustc --edition=2024 tests/ramfshost.rs     (tests/ramfshost.sh does it)
extern crate alloc;

include!(env!("RAMFS_DATA"));

fn line(k: u32, what: &str, ok: bool, fails: &mut u32) {
    if ok {
        println!("[RAMFS HOST TEST] {}/4 {} PASS", k, what);
    } else {
        println!("[RAMFS HOST TEST] {}/4 {} FAIL", k, what);
        *fails += 1;
    }
}

/// The file and its model side by side.
struct Pair {
    f: FileData,
    m: Vec<u8>,
}

impl Pair {
    fn new() -> Self {
        Pair { f: FileData::default(), m: Vec::new() }
    }

    /// A write as ramfs.rs does it: 0 bytes change nothing, whatever the offset.
    fn write(&mut self, off: usize, b: &[u8]) {
        if b.is_empty() {
            return;
        }
        let end = off + b.len();
        if self.f.len < end {
            self.f.grow(end).expect("grow");
            self.m.resize(end, 0);
        }
        self.f.write_at(off, b).expect("write_at");
        self.m[off..end].copy_from_slice(b);
    }

    fn set_len(&mut self, n: usize) {
        if n > self.f.len {
            self.f.grow(n).expect("grow");
        } else {
            self.f.shrink(n);
        }
        self.m.resize(n, 0);
    }

    /// The whole file and reads at the given places equal to the model.
    fn same(&self, probes: &[(usize, usize)]) -> bool {
        if self.f.len != self.m.len() || self.f.to_vec().ok().as_deref() != Some(&self.m[..]) {
            return false;
        }
        probes.iter().all(|&(off, n)| {
            let mut buf = vec![0xeeu8; n];
            let got = self.f.read_at(off, &mut buf);
            let want = if off >= self.m.len() { 0 } else { n.min(self.m.len() - off) };
            got == want && (got == 0 || buf[..got] == self.m[off..off + got])
        })
    }

    fn stored(&self) -> usize {
        self.f.chunks.iter().map(|c| c.capacity()).sum()
    }
}

fn pattern(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed) | 1).collect()
}

fn edges() -> bool {
    let c = CHUNK;
    let probes = [(0, 3 * c), (c - 3, 6), (c, 1), (2 * c - 1, 2), (3 * c - 5, 10)];
    let mut ok = true;
    let mut check = |p: &Pair, what: &str| {
        if !p.same(&probes) {
            eprintln!("edges: {} differs", what);
            ok = false;
        }
    };
    let mut p = Pair::new();
    p.write(0, &pattern(1, 1));
    check(&p, "the first byte of chunk 0");
    p.write(c - 1, &pattern(1, 2));
    check(&p, "the last byte of chunk 0");
    p.write(c - 7, &pattern(14, 3));
    check(&p, "across chunks 0 and 1");
    p.write(2 * c + 100, &pattern(9, 4));
    check(&p, "into chunk 2 past a hole");
    p.write(3 * c - 1, &pattern(1, 5));
    check(&p, "the last byte of chunk 2");
    // Truncate inside a chunk, grow back: zeros where the old bytes were.
    p.set_len(c + 3);
    p.set_len(3 * c);
    check(&p, "truncated inside chunk 1 and grown back");
    // Truncate to exactly a chunk edge, grow and write one byte far on.
    p.set_len(c);
    p.write(2 * c + 5, &pattern(3, 6));
    check(&p, "truncated to the edge of chunk 1, a write in chunk 2");
    p.set_len(0);
    check(&p, "truncated to 0");
    p.set_len(c / 2);
    check(&p, "grown from 0 (a hole only)");
    p.write(c / 2 - 1, &pattern(2, 7));
    check(&p, "a write at the end of a hole");
    // A write of 0 bytes far past the end: length and storage unchanged.
    let (len0, stored0) = (p.f.len, p.stored());
    p.write(5 * c + 17, &[]);
    let zero_ok = p.f.len == len0 && p.stored() == stored0;
    if !zero_ok {
        eprintln!("edges: a write of 0 bytes changed the file ({} -> {} bytes, {} -> {} stored)", len0, p.f.len, stored0, p.stored());
    }
    check(&p, "a write of 0 bytes past the end");
    ok && zero_ok
}

fn random() -> bool {
    let mut p = Pair::new();
    let mut seed: u64 = 0x2b4b_f108_8fa9_a427;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    for step in 0..20_000u32 {
        match rnd(5) {
            0 | 1 => {
                let off = rnd(6 * CHUNK as u64) as usize;
                let n = rnd(CHUNK as u64 + 4096) as usize;
                p.write(off, &pattern(n, step as u8));
            }
            2 => {
                let n = rnd(7 * CHUNK as u64) as usize;
                p.set_len(n);
            }
            _ => {
                let off = rnd(7 * CHUNK as u64) as usize;
                let n = rnd(2 * CHUNK as u64) as usize;
                if !p.same(&[(off, n)]) {
                    eprintln!("random: step {} read at {} ({} bytes) differs", step, off, n);
                    return false;
                }
            }
        }
        if step % 64 == 0 && !p.same(&[]) {
            eprintln!("random: step {} the file differs", step);
            return false;
        }
    }
    p.same(&[(0, 8 * CHUNK)])
}

fn storage() -> bool {
    let mut p = Pair::new();
    p.set_len(24 * 1024 * 1024);
    let grown = p.stored();
    let mut q = Pair::new();
    q.write(600_000, &pattern(22, 9));
    let far = q.stored();
    // Each write: its bytes plus the zeros before them inside their chunks, at most.
    let mut r = Pair::new();
    let mut worst_ok = true;
    for (off, n) in [(5 * CHUNK + 1000, 64 * 1024), (7 * CHUNK - 10, 20), (0, 1), (100, 64 * 1024)] {
        let before = r.stored();
        r.write(off, &pattern(n, 3));
        let first_chunk = off / CHUNK;
        let bound = n + (off - first_chunk * CHUNK) + CHUNK; // zeros before + one doubling slack
        if r.stored() - before > bound {
            eprintln!("storage: a write of {} at {} stored {} bytes (bound {})", n, off, r.stored() - before, bound);
            worst_ok = false;
        }
    }
    if std::env::var("RAMFSHOST_VERBOSE").is_ok() {
        eprintln!("storage: grown to 24 MiB {} B, far write {} B", grown, far);
    }
    grown == 0 && far < CHUNK && worst_ok && p.same(&[(12 * 1024 * 1024, 4096)])
}

fn main() {
    let mut fails = 0;
    line(1, "chunk edges: first / last byte, across two chunks, into a hole, truncate inside a chunk and grow back (zeros), truncate to 0 and to a chunk edge, a write of 0 bytes past the end", edges(), &mut fails);
    line(2, "20000 random writes / truncates / reads equal to a plain Vec model (fixed seed)", random(), &mut fails);
    line(3, "storage: a file grown to 24 MiB stores nothing, a 22-byte write at 600000 under 64 KiB, each write within its bytes + the zeros before them in their chunks", storage(), &mut fails);
    std::process::exit(if fails == 0 { 0 } else { 1 });
}
