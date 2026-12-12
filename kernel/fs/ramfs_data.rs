// ramfs file data – chunks with holes.  No state of its own, no kernel dependency: one source
// for ramfs.rs (`include!`) and RAMFS HOST TEST (tests/ramfshost.sh compiles it for the build
// host with tests/ramfshost.rs, against a plain Vec model – plus a broken copy that must fail).
// No `use` here (the including file has its own); full paths instead.

/// Bytes per chunk.
pub const CHUNK: usize = 64 * 1024;

/// A file's data: chunk i covers bytes i·CHUNK..(i+1)·CHUNK of the file (the last one up to
/// `len`) and stores only the part up to its last written byte – anything past it within
/// `len` is zero (a hole).  A chunk's capacity grows by doubling up to CHUNK.  No accounting
/// here (ramfs.rs counts lengths against its limit).
#[derive(Default)]
pub struct FileData {
    pub chunks: alloc::vec::Vec<alloc::vec::Vec<u8>>,
    pub len: usize,
}

impl FileData {
    /// Up to `new_len` (zeros – a hole, nothing stored), without the accounting.  Err = out
    /// of memory for the chunk list (24 B per 64 KiB; the caller shrinks back).
    pub fn grow(&mut self, new_len: usize) -> core::result::Result<(), ()> {
        let n = new_len.div_ceil(CHUNK);
        if n > self.chunks.len() {
            self.chunks.try_reserve(n - self.chunks.len()).map_err(|_| ())?;
            self.chunks.resize_with(n, alloc::vec::Vec::new);
        }
        self.len = new_len;
        Ok(())
    }

    /// Down to `new_len`, without the accounting.
    pub fn shrink(&mut self, new_len: usize) {
        if new_len >= self.len {
            return;
        }
        let keep = new_len.div_ceil(CHUNK);
        self.chunks.truncate(keep);
        if let Some(last) = self.chunks.last_mut() {
            // Only what is stored; a later grow must read zeros here, not the old bytes.
            last.truncate(new_len - (keep - 1) * CHUNK);
        }
        self.len = new_len;
    }

    /// Bytes from `offset` (within the length).
    pub fn read_at(&self, offset: usize, buf: &mut [u8]) -> usize {
        if offset >= self.len {
            return 0;
        }
        let n = buf.len().min(self.len - offset);
        let mut done = 0;
        while done < n {
            let pos = offset + done;
            let c = &self.chunks[pos / CHUNK];
            let at = pos % CHUNK;
            let k = (n - done).min(CHUNK - at);
            // Stored bytes, then zeros (a hole or the unwritten end of the chunk).
            let stored = c.len().saturating_sub(at).min(k);
            if stored > 0 {
                buf[done..done + stored].copy_from_slice(&c[at..at + stored]);
            }
            buf[done + stored..done + k].fill(0);
            done += k;
        }
        n
    }

    /// Writes bytes at `offset` (the file must already be that long): only the chunks the
    /// bytes fall in get storage – at most the bytes plus the zeros before them inside
    /// their chunks (under 2 × CHUNK for a 64 KiB write).  Err = out of memory (what was
    /// written so far stays written).
    pub fn write_at(&mut self, offset: usize, bytes: &[u8]) -> core::result::Result<(), ()> {
        let mut done = 0;
        while done < bytes.len() {
            let pos = offset + done;
            let c = &mut self.chunks[pos / CHUNK];
            let at = pos % CHUNK;
            let k = (bytes.len() - done).min(CHUNK - at);
            if c.len() < at + k {
                if c.capacity() < at + k {
                    // Double (at most CHUNK) – appends in small pieces copy little.
                    let want = (at + k).max(c.capacity() * 2).min(CHUNK);
                    c.try_reserve_exact(want - c.len()).map_err(|_| ())?;
                }
                c.resize(at + k, 0);
            }
            c[at..at + k].copy_from_slice(&bytes[done..done + k]);
            done += k;
        }
        Ok(())
    }

    /// The whole file in one buffer – Err when the heap has no block that large.
    pub fn to_vec(&self) -> core::result::Result<alloc::vec::Vec<u8>, ()> {
        let mut v = alloc::vec::Vec::new();
        v.try_reserve_exact(self.len).map_err(|_| ())?;
        for (i, c) in self.chunks.iter().enumerate() {
            v.extend_from_slice(c);
            // The zeros after the stored part (a hole) up to the chunk's end or the file's.
            let end = ((i + 1) * CHUNK).min(self.len);
            v.resize(end, 0);
        }
        Ok(v)
    }
}
