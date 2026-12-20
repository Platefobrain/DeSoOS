// The record of a CPU's last spin-wait round (spin.rs, SPIN_REC – LOCK TEST 7's diagnostics):
// a seqlock with one writer, the record's own CPU with interrupts off (an interrupt handler
// that spins would otherwise write the same record in the middle; NMIs take no locks).
//
// No `use` and no dependencies: spin.rs includes this file with `include!` and so does the host
// test (tests/clockhost – under loom, with the protocol this file replaced as a broken copy that
// loom must catch).  The including file supplies `A64` (an atomic u64) and `SeqCst`.
//
// Every operation SeqCst – the number and the fields, writer and reader – as in the clock's
// seqlock (kernel/time/clockseq.rs): one total order, so a reader whose two reads of the number
// are equal and even read every field from one write.  (Release / Acquire on the number with
// Relaxed fields, as before, lets a reader get fields of two writes under an equal, even number
// in the memory model – x86 itself keeps stores in order, so it was never seen.)

/// Fields of a record: the name's address and length, a clock stamp, the case's generation.
pub const FIELDS: usize = 4;

pub struct SpinRec {
    /// Odd while the writer is inside.
    pub seq: A64,
    pub f: [A64; FIELDS],
}

impl SpinRec {
    /// The record's own CPU, interrupts off (the only writer).
    pub fn write(&self, v: [u64; FIELDS]) {
        self.seq.fetch_add(1, SeqCst); // open (odd)
        for (f, x) in self.f.iter().zip(v) {
            f.store(x, SeqCst);
        }
        self.seq.fetch_add(1, SeqCst); // close (even)
    }

    /// One read: the fields and whether they come from one write.
    pub fn read(&self) -> ([u64; FIELDS], bool) {
        let s0 = self.seq.load(SeqCst);
        let v: [u64; FIELDS] = core::array::from_fn(|i| self.f[i].load(SeqCst));
        let s1 = self.seq.load(SeqCst);
        (v, s0 == s1 && s0 & 1 == 0)
    }
}
