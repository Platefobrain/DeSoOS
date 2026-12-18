// Pipes – `pipe()` returns two descriptors: one for reading and one for writing.
//
// * Kernel buffer (PIPE_CAP bytes) as a ring of fixed 4 KiB chunks under an IrqSpinLock
//   (PROCESS level): taken with the BKL and without it, so a device interrupt that takes the
//   BKL must not come while it is held (ARCHITECTURE).  Under it at most 4 KiB is copied and
//   nothing is allocated, freed or grown – the chunks are made and freed outside it, and the
//   ring and the chunks are fixed-size arrays.  The length is also kept in an atomic – the
//   wait condition (checked under the scheduler lock) takes no locks.
// * read: waits until there is data; an empty pipe with no writers = end (0).
// * write: writes everything, waiting for space; with no readers – ERROR_CLOSED
//   (if nothing was written; otherwise the number of bytes written).
// * Ends (PipeEnd) are reference-counted with Arc: descriptors from dup / spawn share
//   one end; when the last one goes away the end closes (Drop) and wakes the
//   other side.  A process closes its descriptors already in exit_current (not
//   only at reap) – the reader sees end of data immediately.
// * Waiting is interrupted by kill / Ctrl+C (ERROR_INTERRUPTED).
// * A list of `wait_many` observers – woken on every change.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use super::syscalls::{ERROR_INTERRUPTED, ERROR_OUT_OF_MEMORY, ERROR_CLOSED};
use super::waitset::Observers;
use crate::sched::spin::{level, IrqSpinLock};
use crate::sched::sync::WaitQueue;

/// Buffer capacity (like PIPE_BUF in Linux: 64 KiB).
pub const PIPE_CAP: usize = 64 * 1024;

/// The most bytes copied under the pipe's lock at once (and a chunk's size).
pub const PIPE_STEP: usize = 4096;
/// Chunks in the ring: data ≤ PIPE_CAP, every chunk full but the first (partly read) and the
/// last (partly written) – 16 + 2.
const SLOTS: usize = PIPE_CAP / PIPE_STEP + 2;

/// A fixed 4 KiB chunk: the data is `data[start..end]`; written only at the end, read only
/// from the start – it cannot grow.
struct Chunk {
    data: Box<[u8; PIPE_STEP]>,
    start: u16,
    end: u16,
}

/// The pipe's bytes: a fixed ring of chunks (`head` the oldest, `count` used).  Space freed at
/// the start of a partly read chunk is not written again until the chunk is empty; an emptied
/// chunk that is the only one stays, reset to empty.
struct Ring {
    slots: [Option<Chunk>; SLOTS],
    head: usize,
    count: usize,
    len: usize,
}

impl Ring {
    fn last(&mut self) -> Option<&mut Chunk> {
        if self.count == 0 {
            return None;
        }
        self.slots[(self.head + self.count - 1) % SLOTS].as_mut()
    }
}

/// A new chunk – outside the pipe's lock (None: no memory).
fn new_chunk() -> Option<Box<[u8; PIPE_STEP]>> {
    let mut v: alloc::vec::Vec<u8> = alloc::vec::Vec::new();
    v.try_reserve_exact(PIPE_STEP).ok()?;
    v.resize(PIPE_STEP, 0);
    v.into_boxed_slice().try_into().ok()
}

/// Self-test: a writer's prepared chunk not used (another writer made room first), and a
/// write round repeated for want of a prepared chunk – the race of two writers on the last chunk.
#[cfg(selftest)]
pub static PREPARED_UNUSED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
#[cfg(selftest)]
pub static RETRIES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub struct Pipe {
    buf: IrqSpinLock<Ring>,
    len: AtomicUsize,
    readers: AtomicU32,
    writers: AtomicU32,
    /// Readers wait for data / for the writers to go away.
    readable: WaitQueue,
    /// Writers wait for space / for the readers to go away.
    writable: WaitQueue,
    /// `wait_many` on either end.
    obs: Observers,
}

/// Unread data is returned to the kbuf budget.
impl Drop for Pipe {
    fn drop(&mut self) {
        // The chunks are taken from under the lock and freed after it.
        let mut chunks: [Option<Chunk>; SLOTS] = Default::default();
        let n = {
            let mut b = self.buf.lock();
            for (d, s) in chunks.iter_mut().zip(b.slots.iter_mut()) {
                *d = s.take();
            }
            b.count = 0;
            core::mem::replace(&mut b.len, 0)
        };
        drop(chunks);
        super::kbuf::give(n as u64);
    }
}

impl Pipe {
    fn wake_readers(&self) {
        self.readable.wake_all();
        self.obs.notify();
    }

    fn wake_writers(&self) {
        self.writable.wake_all();
        self.obs.notify();
    }
}

pub struct PipeEnd {
    pipe: Arc<Pipe>,
    pub write: bool,
}

impl Drop for PipeEnd {
    fn drop(&mut self) {
        if self.write {
            self.pipe.writers.fetch_sub(1, Ordering::SeqCst);
            self.pipe.wake_readers();
        } else {
            self.pipe.readers.fetch_sub(1, Ordering::SeqCst);
            self.pipe.wake_writers();
        }
    }
}

/// New pipe: (read end, write end).
impl PipeEnd {
    /// Identity for `dcp`: (pipe object, 1 = write end / 0 = read end).
    pub fn ident(&self) -> (u64, u64) {
        (Arc::as_ptr(&self.pipe) as u64, self.write as u64)
    }
}

pub fn new() -> (Arc<PipeEnd>, Arc<PipeEnd>) {
    let pipe = Arc::new(Pipe {
        buf: IrqSpinLock::new("pipe", level::PROCESS, Ring { slots: Default::default(), head: 0, count: 0, len: 0 }),
        len: AtomicUsize::new(0),
        readers: AtomicU32::new(1),
        writers: AtomicU32::new(1),
        readable: WaitQueue::new(),
        writable: WaitQueue::new(),
        obs: Observers::new(),
    });
    (Arc::new(PipeEnd { pipe: pipe.clone(), write: false }), Arc::new(PipeEnd { pipe, write: true }))
}

/// Whether the pipe's last chunk is full or missing (a short look under the lock).
fn last_full(p: &Pipe) -> bool {
    let mut b = p.buf.lock();
    b.last().map(|c| c.end as usize == PIPE_STEP).unwrap_or(true)
}

/// Whether the last chunk has room (a short look under the lock).
fn last_has_room(p: &Pipe) -> bool {
    let mut b = p.buf.lock();
    b.last().map(|c| (c.end as usize) < PIPE_STEP).unwrap_or(false)
}

impl PipeEnd {
    /// Read end – there is data or nobody is writing (read will not
    /// wait); write end – there is space or nobody is reading.
    pub fn ready(&self) -> bool {
        let p = &self.pipe;
        if self.write {
            p.len.load(Ordering::SeqCst) < PIPE_CAP || p.readers.load(Ordering::SeqCst) == 0
        } else {
            p.len.load(Ordering::SeqCst) > 0 || p.writers.load(Ordering::SeqCst) == 0
        }
    }

    pub fn observers(&self) -> &Observers {
        &self.pipe.obs
    }

    /// Up to `max` bytes; an empty result = end of data (nobody writes any more).  Taken in
    /// chunks of at most PIPE_STEP under the lock, copied only into room the result already
    /// has; the result grows (try_reserve) outside the lock.
    pub fn read(&self, max: usize) -> Result<Vec<u8>, i64> {
        let p = &self.pipe;
        if max == 0 {
            return Ok(Vec::new());
        }
        loop {
            if p.len.load(Ordering::SeqCst) > 0 {
                let mut out: Vec<u8> = Vec::new();
                if out.try_reserve_exact(max.min(p.len.load(Ordering::SeqCst))).is_err() {
                    return Err(ERROR_OUT_OF_MEMORY);
                }
                while out.len() < max {
                    // Room for this chunk: only what the result already has.
                    let room = out.capacity() - out.len();
                    if room == 0 {
                        let want = max.min(out.len().saturating_add(p.len.load(Ordering::SeqCst)));
                        if want <= out.len() || out.try_reserve_exact(want - out.len()).is_err() {
                            break;
                        }
                        continue;
                    }
                    let mut freed: Option<Chunk> = None;
                    let n = {
                        let mut b = p.buf.lock();
                        if b.count == 0 {
                            0
                        } else {
                            let head = b.head;
                            let only = b.count == 1;
                            let c = b.slots[head].as_mut().unwrap_or_else(|| unreachable!());
                            let n = (c.end - c.start) as usize;
                            let n = n.min(PIPE_STEP).min(max - out.len()).min(room);
                            let s = c.start as usize;
                            out.extend_from_slice(&c.data[s..s + n]);
                            c.start += n as u16;
                            if c.start == c.end {
                                if only {
                                    // The only chunk: kept, empty again.
                                    c.start = 0;
                                    c.end = 0;
                                } else {
                                    freed = b.slots[head].take();
                                    b.head = (head + 1) % SLOTS;
                                    b.count -= 1;
                                }
                            }
                            b.len -= n;
                            p.len.store(b.len, Ordering::SeqCst);
                            n
                        }
                    };
                    drop(freed);
                    if n == 0 {
                        break;
                    }
                    super::kbuf::give(n as u64);
                }
                if !out.is_empty() {
                    p.wake_writers();
                    return Ok(out);
                }
            }
            if p.writers.load(Ordering::SeqCst) == 0 {
                // The last writer may have appended just before closing.
                if p.len.load(Ordering::SeqCst) == 0 {
                    return Ok(Vec::new());
                }
                continue;
            }
            // An unbounded wait: the call's heap ticket is given back while it sleeps and
            // reserved again before the data is taken (heapgate::wait).
            super::heapgate::wait(
                &p.readable,
                || p.len.load(Ordering::SeqCst) > 0 || p.writers.load(Ordering::SeqCst) == 0 || crate::sched::should_exit(),
                None,
            )?;
            if crate::sched::should_exit() {
                return Err(ERROR_INTERRUPTED);
            }
        }
    }

    /// All of `data` (waits for space); ERROR_CLOSED when nobody is reading.
    pub fn write(&self, data: &[u8]) -> Result<usize, i64> {
        let p = &self.pipe;
        let mut done = 0;
        // A chunk made outside the lock, waiting to be put in (freed when the call ends).
        let mut spare: Option<Box<[u8; PIPE_STEP]>> = None;
        while done < data.len() {
            if p.readers.load(Ordering::SeqCst) == 0 {
                return if done > 0 { Ok(done) } else { Err(ERROR_CLOSED) };
            }
            // 1. Outside the lock: a new chunk if the last one looks full (only a guess – the
            // state is looked at again under the lock).
            if spare.is_none() && p.len.load(Ordering::SeqCst) < PIPE_CAP && last_full(p) {
                match new_chunk() {
                    Some(c) => spare = Some(c),
                    None => return if done > 0 { Ok(done) } else { Err(ERROR_OUT_OF_MEMORY) },
                }
            }
            // 2. Under it: into the last chunk's room, or a new chunk into a free slot.  The
            // budget (kbuf) is taken for exactly the bytes copied, before the ring changes; a
            // refusal changes nothing.  At most PIPE_STEP copied, nothing allocated or freed.
            let (wrote, refused) = {
                let mut b = p.buf.lock();
                let room = PIPE_CAP.saturating_sub(b.len);
                let in_last = b.last().map(|c| PIPE_STEP - c.end as usize).unwrap_or(0);
                let target = if room == 0 {
                    None
                } else if in_last > 0 {
                    Some(in_last)
                } else if spare.is_some() && b.count < SLOTS {
                    Some(PIPE_STEP)
                } else {
                    None
                };
                match target {
                    None => (0, false),
                    Some(t) => {
                        let want = room.min(data.len() - done).min(t);
                        let n = super::kbuf::take_upto(want as u64) as usize;
                        if n == 0 {
                            (0, want > 0)
                        } else {
                            if in_last == 0 {
                                let at = (b.head + b.count) % SLOTS;
                                b.slots[at] = Some(Chunk { data: spare.take().unwrap_or_else(|| unreachable!()), start: 0, end: 0 });
                                b.count += 1;
                            }
                            let c = b.last().unwrap_or_else(|| unreachable!());
                            let e = c.end as usize;
                            c.data[e..e + n].copy_from_slice(&data[done..done + n]);
                            c.end += n as u16;
                            b.len += n;
                            p.len.store(b.len, Ordering::SeqCst);
                            (n, false)
                        }
                    }
                }
            };
            if refused {
                return if done > 0 { Ok(done) } else { Err(ERROR_OUT_OF_MEMORY) };
            }
            if wrote == 0 && p.len.load(Ordering::SeqCst) < PIPE_CAP && spare.is_none() {
                // Another writer filled the last chunk meanwhile: prepare a chunk and go again.
                #[cfg(selftest)]
                RETRIES.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            if wrote > 0 && spare.is_some() && last_has_room(p) {
                // Our chunk was not needed (another writer made room first): kept for the
                // next round only if useful – freed here, outside the lock.
                #[cfg(selftest)]
                PREPARED_UNUSED.fetch_add(1, Ordering::Relaxed);
                spare = None;
            }
            if wrote > 0 {
                done += wrote;
                p.wake_readers();
                continue;
            }
            // Full pipe: the ticket is given back while it waits; refused after the wake =
            // what was written so far, or ERROR_OUT_OF_MEMORY (the rest stays with the caller).
            if let Err(e) = super::heapgate::wait(
                &p.writable,
                || p.len.load(Ordering::SeqCst) < PIPE_CAP || p.readers.load(Ordering::SeqCst) == 0 || crate::sched::should_exit(),
                None,
            ) {
                return if done > 0 { Ok(done) } else { Err(e) };
            }
            if crate::sched::should_exit() {
                return if done > 0 { Ok(done) } else { Err(ERROR_INTERRUPTED) };
            }
        }
        Ok(done)
    }
}
