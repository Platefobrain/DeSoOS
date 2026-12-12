// ramfs – an in-memory file system (heap).  Mounted as "/".
//
// Node tree: directory = name -> node map, file = 64 KiB chunks (appending never
// copies the whole file – with one Vec every 4 KiB write reallocated and copied it:
// a 10 MiB download wrote ~13 GB through memcpy).  A chunk holds only the bytes written into
// it so far; the rest of the file reads as zeros (a hole) – a `seek` far and a write of a few
// bytes, or a truncate upwards, allocates nothing for the gap (it did: 609 KiB of zeros in one
// 22-byte `write` from sysfuzz, beyond the write's heap quota).
// Everything disappears on reboot – persistent data lives on /disk (FAT32).
//
// Sealed nodes (`seal`, used once at boot for the trusted CA store /etc/certs/roots, its
// directory and /etc): a sealed file cannot be written, truncated, replaced or removed; a
// sealed directory gets no new entry and loses none; a directory holding anything sealed
// cannot be removed.  The VFS adds: no open for writing, no rename and no mount over
// such a node.  Every process – and the kernel's own shell – gets FsError::Immutable; there
// is no unsealing.
//
// ramfs runs concurrently (the VFS calls it holding FS_LOCK for
// reading only – `ConcurrentFs`).  Its own locks:
//   * the tree (directories) – `KRwLock`: lookups take it for reading, structural
//     changes (create / mkdir / remove) for writing – briefly;
//     it is a `RwSpinLock` (spinning) – the sections last µs, while sleeping and
//     waking up cost more (hundreds of thousands of waits under stress).
//     File locks must NOT be taken under the tree (Mutex – sleeps): read_dir and
//     stats collect the files' Arcs and read them after releasing the tree.  No
//     nested reads (writer preference = deadlock).
//   * file contents – a separate `Mutex` per file (Arc): copying
//     data (e.g. a 70 KB program on exec) without holding the tree.
// Order: FS_LOCK -> tree -> file.  A file removed during a read
// lives on as long as the reader holds the Arc.
// A reader–writer VFS lock alone was not enough – hundreds of thousands of writes
// (mkdir/echo/rm in /stN) stalled the readers (exec from /bin) for minutes.
// Now readers of /bin and writers of /stN do not get in each other's way.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::UnsafeCell;

use super::{split_parent, ConcurrentFs, DirEntry, FileSystem, FileType, FsError, FsStats, Metadata, Result};
use crate::drivers::rtc::{self, DateTime};
use crate::sched::spin::RwSpinLock;
use crate::sched::sync::Mutex;

struct FileInner {
    /// Data in chunks: chunk i covers bytes i·CHUNK..(i+1)·CHUNK of the file (the last one up
    /// to `len`) and stores only the part up to its last written byte – anything past it
    /// within `len` is zero.  A chunk's capacity grows by doubling up to CHUNK.
    chunks: Vec<Vec<u8>>,
    len: usize,
    modified: DateTime,
}

const CHUNK: usize = 64 * 1024;

/// Limit on ramfs data.  Files live on the kernel heap (64 MiB) –
/// without a limit a single program could fill the heap by writing files (or by `seek` far
/// + writing 1 byte) and the kernel would crash on the next allocation.  Above the limit:
/// ERROR_NO_SPACE.
pub const RAMFS_MAX: u64 = 24 * 1024 * 1024;

/// What a file or directory costs the kernel heap besides its data (the node, its entry
/// in the parent's map, the name's allocation) – counted in RAMFS_MAX together with the
/// name, so empty files and directories cannot fill the heap either (measured: ~400 B
/// per empty file with a short name).
const NODE_COST: u64 = 384;

fn node_cost(name: &str) -> u64 {
    NODE_COST + name.len() as u64
}

/// Takes `n` bytes of the ramfs limit – ERROR_NO_SPACE above it.
fn charge(n: u64) -> Result<()> {
    use core::sync::atomic::Ordering::SeqCst;
    RAMFS_BYTES.fetch_update(SeqCst, SeqCst, |u| u.checked_add(n).filter(|&t| t <= RAMFS_MAX)).map(|_| ()).map_err(|_| FsError::NoSpace)
}

fn refund(n: u64) {
    RAMFS_BYTES.fetch_sub(n, core::sync::atomic::Ordering::SeqCst);
}
static RAMFS_BYTES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Data bytes in ramfs (all files).
pub fn bytes_used() -> u64 {
    RAMFS_BYTES.load(core::sync::atomic::Ordering::Relaxed)
}

impl FileInner {
    /// Resizes the data to `new_len` – within the ramfs limit and without panicking when
    /// out of memory (try_reserve).  New bytes = 0.
    fn set_len(&mut self, new_len: usize) -> Result<()> {
        use core::sync::atomic::Ordering::SeqCst;
        let old = self.len;
        if new_len > old {
            let delta = (new_len - old) as u64;
            if RAMFS_BYTES.fetch_update(SeqCst, SeqCst, |u| u.checked_add(delta).filter(|&n| n <= RAMFS_MAX)).is_err() {
                return Err(FsError::NoSpace);
            }
            if self.grow(new_len).is_err() {
                self.shrink(old);
                RAMFS_BYTES.fetch_sub(delta, SeqCst);
                return Err(FsError::NoSpace);
            }
        } else {
            self.shrink(new_len);
            RAMFS_BYTES.fetch_sub((old - new_len) as u64, SeqCst);
        }
        Ok(())
    }

    /// Up to `new_len` (zeros – a hole, nothing stored), without the accounting.  Err = out
    /// of memory for the chunk list (24 B per 64 KiB; the caller shrinks back).
    fn grow(&mut self, new_len: usize) -> core::result::Result<(), ()> {
        let n = new_len.div_ceil(CHUNK);
        if n > self.chunks.len() {
            self.chunks.try_reserve(n - self.chunks.len()).map_err(|_| ())?;
            self.chunks.resize_with(n, Vec::new);
        }
        self.len = new_len;
        Ok(())
    }

    /// Down to `new_len`, without the accounting.
    fn shrink(&mut self, new_len: usize) {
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
    fn read_at(&self, offset: usize, buf: &mut [u8]) -> usize {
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
    fn write_at(&mut self, offset: usize, bytes: &[u8]) -> core::result::Result<(), ()> {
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

    /// The whole file in one buffer – fallible (ERROR_NO_SPACE when the heap has no
    /// block that large).
    fn to_vec(&self) -> Result<Vec<u8>> {
        let mut v = Vec::new();
        v.try_reserve_exact(self.len).map_err(|_| FsError::NoSpace)?;
        for (i, c) in self.chunks.iter().enumerate() {
            v.extend_from_slice(c);
            // The zeros after the stored part (a hole) up to the chunk's end or the file's.
            let end = ((i + 1) * CHUNK).min(self.len);
            v.resize(end, 0);
        }
        Ok(v)
    }
}

impl Drop for FileInner {
    fn drop(&mut self) {
        RAMFS_BYTES.fetch_sub(self.len as u64, core::sync::atomic::Ordering::SeqCst);
    }
}

struct FileNode {
    inner: Mutex<FileInner>,
    /// Sealed (seal): no write, truncate or removal any more – checked on every change, also
    /// through an Arc taken before the seal.
    sealed: core::sync::atomic::AtomicBool,
}

impl FileNode {
    fn is_sealed(&self) -> bool {
        self.sealed.load(core::sync::atomic::Ordering::Acquire)
    }
}

enum Node {
    File(Arc<FileNode>),
    /// `sealed`: no new entries and no entry removed (the entries' own contents are sealed
    /// separately).
    Dir { children: BTreeMap<String, Node>, modified: DateTime, sealed: bool },
}

impl Node {
    fn is_sealed(&self) -> bool {
        match self {
            Node::File(f) => f.is_sealed(),
            Node::Dir { sealed, .. } => *sealed,
        }
    }

    /// This node or something under it is sealed.
    fn holds_sealed(&self) -> bool {
        self.is_sealed()
            || match self {
                Node::File(_) => false,
                Node::Dir { children, .. } => children.values().any(Node::holds_sealed),
            }
    }
}

pub struct RamFs {
    tree: RwSpinLock,
    root: UnsafeCell<Node>,
}

// The tree only under `tree`; file data under their Mutexes.
unsafe impl Sync for RamFs {}
unsafe impl Send for RamFs {}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/') && name.len() <= 255
}

fn new_file() -> Node {
    Node::File(Arc::new(FileNode {
        inner: Mutex::new(FileInner { chunks: Vec::new(), len: 0, modified: rtc::now() }),
        sealed: core::sync::atomic::AtomicBool::new(false),
    }))
}

impl RamFs {
    pub fn new() -> Self {
        RamFs {
            tree: RwSpinLock::new("ramfs tree"),
            root: UnsafeCell::new(Node::Dir { children: BTreeMap::new(), modified: rtc::now(), sealed: false }),
        }
    }

    /// Only under `tree` (read or write).
    fn root(&self) -> &Node {
        unsafe { &*self.root.get() }
    }

    /// Only under `tree` for writing.
    #[allow(clippy::mut_from_ref)]
    fn root_mut(&self) -> &mut Node {
        unsafe { &mut *self.root.get() }
    }

    fn node<'a>(root: &'a Node, path: &str) -> Result<&'a Node> {
        let mut cur = root;
        for part in path.split('/').filter(|p| !p.is_empty()) {
            cur = match cur {
                Node::Dir { children, .. } => children.get(part).ok_or(FsError::NotFound)?,
                Node::File(_) => return Err(FsError::NotADirectory),
            };
        }
        Ok(cur)
    }

    fn node_mut<'a>(root: &'a mut Node, path: &str) -> Result<&'a mut Node> {
        let mut cur = root;
        for part in path.split('/').filter(|p| !p.is_empty()) {
            cur = match cur {
                Node::Dir { children, .. } => children.get_mut(part).ok_or(FsError::NotFound)?,
                Node::File(_) => return Err(FsError::NotADirectory),
            };
        }
        Ok(cur)
    }

    /// The file (Arc) – the tree only for the duration of the lookup.
    fn file(&self, path: &str) -> Result<Arc<FileNode>> {
        let _t = self.tree.read();
        match Self::node(self.root(), path)? {
            Node::File(f) => Ok(f.clone()),
            Node::Dir { .. } => Err(FsError::IsADirectory),
        }
    }

    fn insert(&self, path: &str, node: Node) -> Result<()> {
        let (parent, name) = split_parent(path);
        if !valid_name(name) {
            return Err(FsError::InvalidName);
        }
        charge(node_cost(name))?;
        let _t = self.tree.write();
        let r = match Self::node_mut(self.root_mut(), parent) {
            Ok(Node::Dir { children, modified, sealed }) => {
                if children.get(name).is_some_and(Node::is_sealed) || *sealed {
                    Err(FsError::Immutable)
                } else if children.contains_key(name) {
                    Err(FsError::AlreadyExists)
                } else {
                    children.insert(String::from(name), node);
                    *modified = rtc::now();
                    Ok(())
                }
            }
            Ok(Node::File(_)) => Err(FsError::NotADirectory),
            Err(e) => Err(e),
        };
        if r.is_err() {
            refund(node_cost(name));
        }
        r
    }

    /// All files of the subtree (under `tree` – without file locks).
    fn collect_files(node: &Node, out: &mut Vec<Arc<FileNode>>) {
        match node {
            Node::File(f) => out.push(f.clone()),
            Node::Dir { children, .. } => children.values().for_each(|c| Self::collect_files(c, out)),
        }
    }

    /// The file at this path – existing or newly created (empty).
    fn file_or_create(&self, path: &str) -> Result<Arc<FileNode>> {
        match self.file(path) {
            Ok(f) => return Ok(f),
            Err(FsError::NotFound) => {}
            Err(e) => return Err(e),
        }
        match self.insert(path, new_file()) {
            Ok(()) | Err(FsError::AlreadyExists) => self.file(path),
            Err(e) => Err(e),
        }
    }
}

impl ConcurrentFs for RamFs {
    fn stat(&self, path: &str) -> Result<Metadata> {
        let f = {
            let _t = self.tree.read();
            match Self::node(self.root(), path)? {
                Node::File(f) => f.clone(),
                Node::Dir { modified, .. } => {
                    return Ok(Metadata { kind: FileType::Directory, size: 0, modified: Some(*modified) })
                }
            }
        };
        let i = f.inner.lock();
        Ok(Metadata { kind: FileType::File, size: i.len as u64, modified: Some(i.modified) })
    }

    fn read_dir(&self, path: &str) -> Result<Vec<DirEntry>> {
        self.read_dir_max(path, usize::MAX)
    }

    fn read_dir_max(&self, path: &str, max: usize) -> Result<Vec<DirEntry>> {
        // Under the tree only copies of names and file Arcs – sizes after releasing it
        // (the file lock sleeps).  Lists with fallible allocation (tens of thousands of
        // entries are possible).
        let mut listed: Vec<(String, core::result::Result<Arc<FileNode>, DateTime>)> = Vec::new();
        {
            let _t = self.tree.read();
            let children = match Self::node(self.root(), path)? {
                Node::Dir { children, .. } => children,
                Node::File(_) => return Err(FsError::NotADirectory),
            };
            if children.len() > max {
                return Err(FsError::TooMany);
            }
            listed.try_reserve_exact(children.len()).map_err(|_| FsError::NoSpace)?;
            for (name, node) in children.iter() {
                let mut n = String::new();
                n.try_reserve_exact(name.len()).map_err(|_| FsError::NoSpace)?;
                n.push_str(name);
                listed.push(match node {
                    Node::File(f) => (n, Ok(f.clone())),
                    Node::Dir { modified, .. } => (n, Err(*modified)),
                });
            }
        }
        let mut out = Vec::new();
        out.try_reserve_exact(listed.len()).map_err(|_| FsError::NoSpace)?;
        for (name, node) in listed {
            out.push(match node {
                Ok(f) => {
                    let i = f.inner.lock();
                    DirEntry { name, kind: FileType::File, size: i.len as u64, modified: Some(i.modified) }
                }
                Err(modified) => DirEntry { name, kind: FileType::Directory, size: 0, modified: Some(modified) },
            });
        }
        Ok(out)
    }

    fn read(&self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let f = self.file(path)?;
        let i = f.inner.lock();
        if offset >= i.len as u64 {
            return Ok(0);
        }
        Ok(i.read_at(offset as usize, buf))
    }

    fn read_all(&self, path: &str) -> Result<Vec<u8>> {
        let f = self.file(path)?;
        let i = f.inner.lock();
        i.to_vec()
    }

    fn read_each(&self, path: &str, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<u64> {
        let f = self.file(path)?;
        let i = f.inner.lock();
        let mut buf = [0u8; 4096];
        let mut done = 0usize;
        while done < i.len {
            let n = i.read_at(done, &mut buf);
            if n == 0 {
                break;
            }
            sink(&buf[..n])?;
            done += n;
        }
        Ok(done as u64)
    }

    fn write(&self, path: &str, offset: u64, bytes: &[u8]) -> Result<usize> {
        let f = self.file(path)?;
        let mut i = f.inner.lock();
        if f.is_sealed() {
            return Err(FsError::Immutable);
        }
        // The offset from `seek` may be huge – no overflow, within the limit.
        let end = (offset as usize).checked_add(bytes.len()).ok_or(FsError::NoSpace)?;
        let old = i.len;
        if old < end {
            i.set_len(end)?;
        }
        if i.write_at(offset as usize, bytes).is_err() {
            if old < end {
                let _ = i.set_len(old);
            }
            return Err(FsError::NoSpace);
        }
        i.modified = rtc::now();
        Ok(bytes.len())
    }

    fn write_whole(&self, path: &str, bytes: &[u8]) -> Result<()> {
        let f = self.file_or_create(path)?;
        let mut i = f.inner.lock();
        if f.is_sealed() {
            return Err(FsError::Immutable);
        }
        i.set_len(0)?;
        i.set_len(bytes.len())?;
        if i.write_at(0, bytes).is_err() {
            let _ = i.set_len(0);
            return Err(FsError::NoSpace);
        }
        i.modified = rtc::now();
        Ok(())
    }

    fn append(&self, path: &str, bytes: &[u8]) -> Result<()> {
        let f = self.file_or_create(path)?;
        let mut i = f.inner.lock();
        if f.is_sealed() {
            return Err(FsError::Immutable);
        }
        let old = i.len;
        i.set_len(old.checked_add(bytes.len()).ok_or(FsError::NoSpace)?)?;
        if i.write_at(old, bytes).is_err() {
            let _ = i.set_len(old);
            return Err(FsError::NoSpace);
        }
        i.modified = rtc::now();
        Ok(())
    }

    fn truncate(&self, path: &str, size: u64) -> Result<()> {
        let f = self.file(path)?;
        let mut i = f.inner.lock();
        if f.is_sealed() {
            return Err(FsError::Immutable);
        }
        i.set_len(usize::try_from(size).map_err(|_| FsError::NoSpace)?)?;
        i.modified = rtc::now();
        Ok(())
    }

    fn create(&self, path: &str) -> Result<()> {
        self.insert(path, new_file())
    }

    fn mkdir(&self, path: &str) -> Result<()> {
        self.insert(path, Node::Dir { children: BTreeMap::new(), modified: rtc::now(), sealed: false })
    }

    fn remove(&self, path: &str) -> Result<()> {
        let (parent, name) = split_parent(path);
        if name.is_empty() {
            return Err(FsError::Busy); // "/"
        }
        // The removed node is dropped after releasing the tree (freeing the file's data).
        let _removed = {
            let _t = self.tree.write();
            let (children, modified) = match Self::node_mut(self.root_mut(), parent)? {
                Node::Dir { sealed: true, .. } => return Err(FsError::Immutable),
                Node::Dir { children, modified, .. } => (children, modified),
                Node::File(_) => return Err(FsError::NotADirectory),
            };
            match children.get(name) {
                None => return Err(FsError::NotFound),
                Some(n) if n.holds_sealed() => return Err(FsError::Immutable),
                Some(Node::Dir { children: c, .. }) if !c.is_empty() => return Err(FsError::NotEmpty),
                _ => {}
            }
            *modified = rtc::now();
            refund(node_cost(name));
            children.remove(name)
        };
        Ok(())
    }


    fn seal(&self, path: &str) -> Result<()> {
        // A file's lock (a Mutex – it may sleep) never under the tree: the tree only finds
        // the file and takes its Arc.
        let file = {
            let _t = self.tree.write();
            match Self::node_mut(self.root_mut(), path)? {
                Node::File(f) => f.clone(),
                Node::Dir { sealed, .. } => {
                    *sealed = true;
                    return Ok(());
                }
            }
        };
        // Under the file lock: a write that already holds it finishes first.
        let _i = file.inner.lock();
        file.sealed.store(true, core::sync::atomic::Ordering::Release);
        Ok(())
    }

    fn sealed(&self, path: &str) -> bool {
        let _t = self.tree.read();
        Self::node(self.root(), path).is_ok_and(Node::is_sealed)
    }

    fn protects(&self, path: &str) -> bool {
        let _t = self.tree.read();
        Self::node(self.root(), path).is_ok_and(Node::holds_sealed)
    }

    fn stats(&self) -> FsStats {
        let files = {
            let mut v = Vec::new();
            let _t = self.tree.read();
            Self::collect_files(self.root(), &mut v);
            v
        };
        let used: u64 = files.iter().map(|f| f.inner.lock().len as u64).sum();
        let free = crate::memory::free_frame_count() * 4096;
        FsStats { total_bytes: used + free, free_bytes: free }
    }
}

impl FileSystem for RamFs {
    fn kind(&self) -> &'static str {
        "ramfs"
    }

    fn source(&self) -> String {
        String::from("memory")
    }

    fn concurrent(&self) -> Option<&dyn ConcurrentFs> {
        Some(self)
    }

    fn stat(&mut self, path: &str) -> Result<Metadata> {
        ConcurrentFs::stat(self, path)
    }

    fn read_dir(&mut self, path: &str) -> Result<Vec<DirEntry>> {
        ConcurrentFs::read_dir(self, path)
    }
    fn read_dir_max(&mut self, path: &str, max: usize) -> Result<Vec<DirEntry>> {
        ConcurrentFs::read_dir_max(self, path, max)
    }

    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize> {
        ConcurrentFs::read(self, path, offset, buf)
    }

    fn write(&mut self, path: &str, offset: u64, bytes: &[u8]) -> Result<usize> {
        ConcurrentFs::write(self, path, offset, bytes)
    }

    fn truncate(&mut self, path: &str, size: u64) -> Result<()> {
        ConcurrentFs::truncate(self, path, size)
    }

    fn create(&mut self, path: &str) -> Result<()> {
        ConcurrentFs::create(self, path)
    }

    fn mkdir(&mut self, path: &str) -> Result<()> {
        ConcurrentFs::mkdir(self, path)
    }

    fn remove(&mut self, path: &str) -> Result<()> {
        ConcurrentFs::remove(self, path)
    }

    fn stats(&mut self) -> Option<FsStats> {
        Some(ConcurrentFs::stats(self))
    }

    fn sync(&mut self) -> Result<()> {
        Ok(())
    }
}
