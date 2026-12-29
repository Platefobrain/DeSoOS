// VFS – virtual file system.
//
// A single directory tree into which concrete file systems are "mounted":
//
//   /          ramfs (in memory; gone after a reboot)
//   /disk      FAT32 on the first disk (if it is formatted)
//
// Each file system implements `FileSystem` and gets paths relative to
// its mount point (always normalized, starting with '/').
// The VFS picks the file system by the longest matching mount point.
//
// The API here is path-based (no file descriptors) – the open file
// table belongs to processes and syscalls.

pub mod desofs;
pub mod fat32;
pub mod ramfs;

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicUsize, Ordering};

use crate::block::BlockError;
use crate::drivers::rtc::DateTime;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FsError {
    NotFound,
    NotADirectory,
    IsADirectory,
    AlreadyExists,
    NotEmpty,
    InvalidName,
    NoSpace,
    ReadOnly,
    /// Operation on a mount point (e.g. removing /disk).
    Busy,
    Unsupported,
    /// The disk has no (supported) file system.
    NoFileSystem,
    Corrupt(&'static str),
    Io(BlockError),
    /// More directory entries than the caller can take (read_dir_max).
    TooMany,
    /// A directory position (read_dir_at) that is not the start of an entry.
    BadCursor,
    /// Unmount refused: processes still use the mount point (open files,
    /// directory handles, current directories) – the number of pins.
    InUse(usize),
    /// A sealed node (the trusted CA store): nothing may change, remove, rename or cover it.
    Immutable,
    /// `/.deso` of a DeSoFS volume (the last known good time): only the kernel writes there.
    Reserved,
    /// The kernel heap gate refused the call's reservation (an unlink on DeSoFS,
    /// user/heapgate.rs) – nothing was changed.
    OutOfMemory,
}

impl From<BlockError> for FsError {
    fn from(e: BlockError) -> Self {
        match e {
            // Read-only disk (e.g. a real SSD) = read-only file system.
            BlockError::ReadOnly => FsError::ReadOnly,
            e => FsError::Io(e),
        }
    }
}

impl core::fmt::Display for FsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            FsError::NotFound => f.write_str("no such file or directory"),
            FsError::NotADirectory => f.write_str("not a directory"),
            FsError::IsADirectory => f.write_str("is a directory"),
            FsError::AlreadyExists => f.write_str("already exists"),
            FsError::NotEmpty => f.write_str("directory not empty"),
            FsError::InvalidName => f.write_str("invalid file name"),
            FsError::NoSpace => f.write_str("no space left on device"),
            FsError::ReadOnly => f.write_str("read-only file system"),
            FsError::Busy => f.write_str("mount point busy"),
            FsError::Unsupported => f.write_str("not supported"),
            FsError::NoFileSystem => f.write_str("no FAT32 file system"),
            FsError::Corrupt(what) => write!(f, "file system corrupt: {}", what),
            FsError::Io(e) => write!(f, "I/O error: {}", e),
            FsError::TooMany => f.write_str("too many directory entries"),
            FsError::BadCursor => f.write_str("invalid directory position"),
            FsError::InUse(n) => write!(f, "in use ({} open file{} / director{})", n, if *n == 1 { "" } else { "s" }, if *n == 1 { "y" } else { "ies" }),
            FsError::Immutable => f.write_str("protected (sealed) - cannot be changed"),
            FsError::Reserved => f.write_str("reserved for the system (/.deso) - only the kernel writes there"),
            FsError::OutOfMemory => f.write_str("out of kernel memory"),
        }
    }
}

pub type Result<T> = core::result::Result<T, FsError>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileType {
    File,
    Directory,
}

#[derive(Clone, Debug)]
pub struct Metadata {
    pub kind: FileType,
    pub size: u64,
    pub modified: Option<DateTime>,
}

#[derive(Clone, Debug)]
pub struct DirEntry {
    pub name: String,
    pub kind: FileType,
    pub size: u64,
    pub modified: Option<DateTime>,
}

pub struct FsStats {
    pub total_bytes: u64,
    pub free_bytes: u64,
}

/// File system interface.  Paths are relative to the mount point,
/// normalized ("/", "/a/b").
pub trait FileSystem {
    /// Type, e.g. "ramfs", "fat32".
    fn kind(&self) -> &'static str;
    /// Description for `mount` (disk, label).
    fn source(&self) -> String;
    fn stat(&mut self, path: &str) -> Result<Metadata>;
    fn read_dir(&mut self, path: &str) -> Result<Vec<DirEntry>>;
    /// At most `max` entries: a directory with more is FsError::TooMany, and the list is
    /// never built past `max` (the entry count comes from the disk).
    fn read_dir_max(&mut self, path: &str, max: usize) -> Result<Vec<DirEntry>> {
        let v = self.read_dir(path)?;
        if v.len() > max { Err(FsError::TooMany) } else { Ok(v) }
    }
    /// A directory in parts: at most `max` entries from position `cursor` (0 = start),
    /// each with its own position, and the position of the next part (None = end).  DeSoFS: a byte position in the
    /// directory (stable while the directory changes); default: an index into the list.
    fn read_dir_at(&mut self, path: &str, cursor: u64, max: usize) -> Result<DirPart> {
        dir_page(self.read_dir(path)?, cursor, max)
    }
    /// Reads from `offset`; returns the number of bytes read (0 = end of file).
    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize>;
    /// Writes from `offset` (the file grows as needed, holes are zero-filled).
    fn write(&mut self, path: &str, offset: u64, data: &[u8]) -> Result<usize>;
    /// Sets the file size (truncates or zero-extends).
    fn truncate(&mut self, path: &str, size: u64) -> Result<()>;
    /// Creates an empty file (error if it exists).
    fn create(&mut self, path: &str) -> Result<()>;
    fn mkdir(&mut self, path: &str) -> Result<()>;
    /// Removes a file or an empty directory.
    fn remove(&mut self, path: &str) -> Result<()>;
    /// Renames / moves inside this file system in one step (an existing file at `to` is
    /// replaced, an empty directory too).  Not every file system can (FsError::Unsupported).
    fn rename(&mut self, _from: &str, _to: &str) -> Result<()> {
        Err(FsError::Unsupported)
    }
    fn stats(&mut self) -> Option<FsStats>;
    /// Writes everything that is in buffers to disk.
    fn sync(&mut self) -> Result<()>;
    /// A file system with its own locks – the VFS calls it concurrently,
    /// holding FS_LOCK for reading only.  `None` (e.g. FAT32: buffers,
    /// disk reads) – every operation under FS_LOCK for writing.
    fn concurrent(&self) -> Option<&dyn ConcurrentFs> {
        None
    }
    /// Read-only file system (read-only disk) – opening for
    /// writing fails with ERROR_READ_ONLY immediately.
    fn read_only(&self) -> bool {
        false
    }
    /// The block device it lives on (None: in memory) – formatting refuses a disk that
    /// is still mounted (`mounts_of_disk`).
    fn disk(&self) -> Option<usize> {
        None
    }
    /// Runs `f` on the DeSoFS volume itself (snapshots); false – not a writable DeSoFS
    /// volume (another file system, or a snapshot view).
    fn with_desofs(&mut self, _f: &mut dyn FnMut(&mut desofs::vol::Volume)) -> bool {
        false
    }
}

/// File system operations safe to call from many tasks at once
/// (`&self` – the file system does its own locking).  `read_all`, `write_whole`,
/// `append` – whole operations are atomic (read_file / write_file / >>).
pub trait ConcurrentFs {
    fn stat(&self, path: &str) -> Result<Metadata>;
    fn read_dir(&self, path: &str) -> Result<Vec<DirEntry>>;
    /// As FileSystem::read_dir_max.
    fn read_dir_max(&self, path: &str, max: usize) -> Result<Vec<DirEntry>> {
        let v = self.read_dir(path)?;
        if v.len() > max { Err(FsError::TooMany) } else { Ok(v) }
    }
    /// As FileSystem::read_dir_at.
    fn read_dir_at(&self, path: &str, cursor: u64, max: usize) -> Result<DirPart> {
        dir_page(self.read_dir(path)?, cursor, max)
    }
    fn read(&self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize>;
    fn read_all(&self, path: &str) -> Result<Vec<u8>>;
    /// The whole file into `sink`, piece by piece (at most 4 KiB each), as one consistent
    /// read – the lock read_all holds is held throughout, but no buffer of the file's size is
    /// made.  `sink` may stop the read with an error.  Returns the size.
    fn read_each(&self, path: &str, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<u64>;
    fn write(&self, path: &str, offset: u64, data: &[u8]) -> Result<usize>;
    /// Creates a file or replaces its contents.
    fn write_whole(&self, path: &str, data: &[u8]) -> Result<()>;
    /// Appends (creates the file if missing).
    fn append(&self, path: &str, data: &[u8]) -> Result<()>;
    fn truncate(&self, path: &str, size: u64) -> Result<()>;
    fn create(&self, path: &str) -> Result<()>;
    fn mkdir(&self, path: &str) -> Result<()>;
    fn remove(&self, path: &str) -> Result<()>;
    /// As FileSystem::rename.
    fn rename(&self, _from: &str, _to: &str) -> Result<()> {
        Err(FsError::Unsupported)
    }
    fn stats(&self) -> FsStats;
    /// Seals a node (ramfs only): a file can no longer be written, truncated or removed; a
    /// directory gets no new entries and loses none.  There is no unsealing.
    fn seal(&self, _path: &str) -> Result<()> {
        Err(FsError::Unsupported)
    }
    /// The node is sealed.
    fn sealed(&self, _path: &str) -> bool {
        false
    }
    /// The node or something under it is sealed (it may not be renamed or covered by a mount).
    fn protects(&self, _path: &str) -> bool {
        false
    }
}

// ------------------------------------------------------------
// File system with its own lock (USB disk)
// ------------------------------------------------------------

/// Wraps a file system without its own locks (FAT32) in a single sleeping
/// lock – the VFS calls it like a `ConcurrentFs`, i.e. under FS_LOCK for
/// reading only.  Why: a read from a USB stick may wait for usbd up to 5 s (ublk
/// timeout); under FS_LOCK for writing the WHOLE VFS (ramfs, /bin,
/// spawn) would be stuck meanwhile.  Now only this one file system waits.  Used for USB
/// disks (block/ublk.rs); /disk and /esp – unchanged.
pub struct Locked<F: FileSystem> {
    fs: crate::sched::sync::Mutex<F>,
    /// Copies taken at mount time – `mount` and `open` do not wait for the disk lock.
    kind: &'static str,
    source: String,
    read_only: bool,
    disk: Option<usize>,
}

impl<F: FileSystem + Send> Locked<F> {
    pub fn new(fs: F) -> Self {
        let (kind, source, read_only, disk) = (fs.kind(), fs.source(), fs.read_only(), fs.disk());
        Locked { fs: crate::sched::sync::Mutex::new(fs), kind, source, read_only, disk }
    }
}

impl<F: FileSystem + Send> FileSystem for Locked<F> {
    fn kind(&self) -> &'static str {
        self.kind
    }
    fn source(&self) -> String {
        self.source.clone()
    }
    fn stat(&mut self, path: &str) -> Result<Metadata> {
        self.fs.lock().stat(path)
    }
    fn read_dir(&mut self, path: &str) -> Result<Vec<DirEntry>> {
        self.fs.lock().read_dir(path)
    }
    fn read_dir_max(&mut self, path: &str, max: usize) -> Result<Vec<DirEntry>> {
        self.fs.lock().read_dir_max(path, max)
    }
    fn read_dir_at(&mut self, path: &str, cursor: u64, max: usize) -> Result<DirPart> {
        self.fs.lock().read_dir_at(path, cursor, max)
    }
    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize> {
        self.fs.lock().read(path, offset, buf)
    }
    fn write(&mut self, path: &str, offset: u64, data: &[u8]) -> Result<usize> {
        self.fs.lock().write(path, offset, data)
    }
    fn truncate(&mut self, path: &str, size: u64) -> Result<()> {
        self.fs.lock().truncate(path, size)
    }
    fn create(&mut self, path: &str) -> Result<()> {
        self.fs.lock().create(path)
    }
    fn mkdir(&mut self, path: &str) -> Result<()> {
        self.fs.lock().mkdir(path)
    }
    fn remove(&mut self, path: &str) -> Result<()> {
        self.fs.lock().remove(path)
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        self.fs.lock().rename(from, to)
    }
    fn stats(&mut self) -> Option<FsStats> {
        self.fs.lock().stats()
    }
    fn sync(&mut self) -> Result<()> {
        self.fs.lock().sync()
    }
    fn concurrent(&self) -> Option<&dyn ConcurrentFs> {
        Some(self)
    }
    fn read_only(&self) -> bool {
        self.read_only
    }
    fn disk(&self) -> Option<usize> {
        self.disk
    }
    fn with_desofs(&mut self, f: &mut dyn FnMut(&mut desofs::vol::Volume)) -> bool {
        self.fs.lock().with_desofs(f)
    }
}

impl<F: FileSystem + Send> ConcurrentFs for Locked<F> {
    fn stat(&self, path: &str) -> Result<Metadata> {
        self.fs.lock().stat(path)
    }
    fn read_dir(&self, path: &str) -> Result<Vec<DirEntry>> {
        self.fs.lock().read_dir(path)
    }
    fn read_dir_max(&self, path: &str, max: usize) -> Result<Vec<DirEntry>> {
        self.fs.lock().read_dir_max(path, max)
    }
    fn read_dir_at(&self, path: &str, cursor: u64, max: usize) -> Result<DirPart> {
        self.fs.lock().read_dir_at(path, cursor, max)
    }
    fn read(&self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize> {
        self.fs.lock().read(path, offset, buf)
    }
    fn read_each(&self, path: &str, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<u64> {
        let mut fs = self.fs.lock();
        read_each_locked(&mut *fs, path, sink)
    }
    fn read_all(&self, path: &str) -> Result<Vec<u8>> {
        let mut fs = self.fs.lock();
        let meta = fs.stat(path)?;
        if meta.kind == FileType::Directory {
            return Err(FsError::IsADirectory);
        }
        let mut data = zeroed(meta.size)?;
        let mut done = 0;
        while done < data.len() {
            let n = fs.read(path, done as u64, &mut data[done..])?;
            if n == 0 {
                break;
            }
            done += n;
        }
        data.truncate(done);
        Ok(data)
    }
    fn write(&self, path: &str, offset: u64, data: &[u8]) -> Result<usize> {
        self.fs.lock().write(path, offset, data)
    }
    fn write_whole(&self, path: &str, data: &[u8]) -> Result<()> {
        let mut fs = self.fs.lock();
        match fs.stat(path) {
            Ok(m) if m.kind == FileType::Directory => return Err(FsError::IsADirectory),
            Ok(_) => fs.truncate(path, 0)?,
            Err(FsError::NotFound) => fs.create(path)?,
            Err(e) => return Err(e),
        }
        if !data.is_empty() {
            fs.write(path, 0, data)?;
        }
        fs.sync()
    }
    fn append(&self, path: &str, data: &[u8]) -> Result<()> {
        let mut fs = self.fs.lock();
        let end = match fs.stat(path) {
            Ok(m) if m.kind == FileType::Directory => return Err(FsError::IsADirectory),
            Ok(m) => m.size,
            Err(FsError::NotFound) => {
                fs.create(path)?;
                0
            }
            Err(e) => return Err(e),
        };
        if !data.is_empty() {
            fs.write(path, end, data)?;
        }
        fs.sync()
    }
    fn truncate(&self, path: &str, size: u64) -> Result<()> {
        self.fs.lock().truncate(path, size)
    }
    fn create(&self, path: &str) -> Result<()> {
        self.fs.lock().create(path)
    }
    fn mkdir(&self, path: &str) -> Result<()> {
        self.fs.lock().mkdir(path)
    }
    fn remove(&self, path: &str) -> Result<()> {
        self.fs.lock().remove(path)
    }
    fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.fs.lock().rename(from, to)
    }
    fn stats(&self) -> FsStats {
        self.fs.lock().stats().unwrap_or(FsStats { total_bytes: 0, free_bytes: 0 })
    }
}

// ------------------------------------------------------------
// Paths
// ------------------------------------------------------------

/// Joins `cwd` and `path` and normalizes ("." and "..", double "/").
/// The result always starts with '/' and never ends with '/' (except "/" itself).
pub fn normalize(cwd: &str, path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let full: String = if path.starts_with('/') {
        path.to_string()
    } else {
        alloc::format!("{}/{}", cwd, path)
    };
    for part in full.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    let mut out = String::from("/");
    out.push_str(&parts.join("/"));
    out
}

/// ("/a/b", "c") for "/a/b/c"; ("/", "x") for "/x".
pub fn split_parent(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(0) => ("/", &path[1..]),
        Some(i) => (&path[..i], &path[i + 1..]),
        None => ("/", path),
    }
}

// ------------------------------------------------------------
// Mount table
// ------------------------------------------------------------

struct Mount {
    path: String,
    fs: Box<dyn FileSystem>,
    /// Pins: open files, directory handles and current directories of
    /// processes on this mount.  `unmount` refuses while it is not zero.
    users: Arc<AtomicUsize>,
    /// 0 – everyone's; otherwise the only task for which this mount exists (`mount_private`).
    only: u64,
    /// Programs only read here (/esp, and "DeSo boot" while the installer looks at it): a change
    /// is refused to every process but the one whose update is running (`closed_to_me`).
    closed: bool,
}

impl Mount {
    /// For the current task this mount is there.
    fn visible(&self) -> bool {
        self.only == 0 || self.only == crate::sched::current_id() as u64
    }

    /// The current task is a program that may change nothing here.  Asked at every change, not
    /// only when a file is opened: a handle opened during an update is worth nothing after it.
    /// /esp is written by the sealed /bin/desoupdate alone, from its BOOT_UPDATE_BEGIN to its
    /// END (bootab::updating); kernel tasks (self-tests) are not programs.
    fn closed_to_me(&self) -> bool {
        #[cfg(install_mutant = "espopen")]
        return false;
        #[cfg(not(install_mutant = "espopen"))]
        {
            self.closed && crate::sched::current_process().is_some() && (self.only != 0 || !crate::bootab::updating(crate::sched::current_id()))
        }
    }
}

/// A pin on the mount a path lies on (taken when a process opens a file or a
/// directory or changes its current directory; dropped with the handle or the
/// directory).  While any pin exists the mount cannot be unmounted, so a handle
/// (which remembers a path) can never end up on another file system.
///
/// Taken under FS_LOCK for reading, checked by `unmount` under FS_LOCK for
/// writing – a pin is either visible to the unmount or taken after it (and then
/// on whatever is mounted there now).  Dropping is a plain atomic decrement (no
/// lock), so `close` and process exit never wait for the VFS.
pub struct MountPin(Option<Arc<AtomicUsize>>);

impl MountPin {
    /// No pin (a process that has not been given a directory yet).
    pub const fn none() -> Self {
        MountPin(None)
    }

    /// Pins the mount that `path` (absolute) lies on.  The root ("/") is never
    /// unmounted, so it is not counted.
    pub fn take(path: &str) -> Self {
        let _g = FS_LOCK.read();
        match find_mount(path) {
            Ok((i, _)) if mounts()[i].path != "/" => {
                let u = mounts()[i].users.clone();
                u.fetch_add(1, Ordering::SeqCst);
                MountPin(Some(u))
            }
            _ => MountPin(None),
        }
    }
}

impl Clone for MountPin {
    fn clone(&self) -> Self {
        if let Some(u) = &self.0 {
            u.fetch_add(1, Ordering::SeqCst);
        }
        MountPin(self.0.clone())
    }
}

impl Drop for MountPin {
    fn drop(&mut self) {
        if let Some(u) = self.0.take() {
            u.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// Pins on the file system mounted exactly at `path` (None – not a mount point).
#[cfg_attr(not(selftest), allow(dead_code))]
pub fn mount_users(path: &str) -> Option<usize> {
    let _g = FS_LOCK.read();
    let path = normalize("/", path);
    mounts().iter().find(|m| m.path == path).map(|m| m.users.load(Ordering::SeqCst))
}

static mut MOUNTS: Vec<Mount> = Vec::new();

/// The VFS is shared by all tasks – every operation takes
/// FS_LOCK (reentrant: write_file -> stat etc. in the same task).
/// Lock order: FS_LOCK, then the disk locks (block/mod.rs).
///
/// A readers–writer lock.  stat / read / read_dir / read_file
/// on a file system that supports it (ramfs: `*_shared`) take it for
/// reading – many at once (with a single lock it was a heavily contended
/// hotspot).  Modifications and file systems without shared reads (FAT32)
/// – for writing.  Only a writer changes the mount table.
static FS_LOCK: crate::sched::sync::KRwLock = crate::sched::sync::KRwLock::new_named("vfs (FS_LOCK)");

/// For writing (like the former KMutex).
struct FsWrite;
impl FsWrite {
    fn lock() -> crate::sched::sync::KRwGuard<'static> {
        FS_LOCK.write()
    }
}

fn mounts() -> &'static mut Vec<Mount> {
    // Modified only under FS_LOCK for writing; read also under the read lock.
    unsafe { &mut *core::ptr::addr_of_mut!(MOUNTS) }
}

/// Mount index and relative path (under FS_LOCK – read or write).
fn find_mount(path: &str) -> Result<(usize, String)> {
    let path = normalize("/", path);
    let m = mounts();
    let mut best: Option<usize> = None;
    for (i, mount) in m.iter().enumerate() {
        if !mount.visible() {
            continue;
        }
        let p = mount.path.as_str();
        let matches = p == "/" || path == p || path.starts_with(p) && path.as_bytes().get(p.len()) == Some(&b'/');
        if matches && best.map_or(true, |b| m[b].path.len() < p.len()) {
            best = Some(i);
        }
    }
    let i = best.ok_or(FsError::NotFound)?;
    let mp = m[i].path.as_str();
    let rel = if mp == "/" {
        path.clone()
    } else if path.len() == mp.len() {
        String::from("/")
    } else {
        String::from(&path[mp.len()..])
    };
    Ok((i, rel))
}

/// An operation on the path's file system – concurrently (FS_LOCK for
/// reading) if the file system has its own locks (`concurrent`), otherwise
/// exclusively (`excl`, FS_LOCK for writing).  A task holding FS_LOCK
/// for reading cannot upgrade to writing – then Busy (does not happen: the VFS
/// does not hold a read lock when calling an operation on a file system without locks).
fn with_fs<R>(
    path: &str,
    conc: impl FnOnce(&dyn ConcurrentFs, &str) -> Result<R>,
    excl: impl FnOnce(&mut dyn FileSystem, &str) -> Result<R>,
) -> Result<R> {
    with_fs_guard(path, false, conc, excl)
}

/// `with_fs` for an operation that changes something: `/.deso` of a DeSoFS volume is
/// refused under the same lock that picks the volume and runs the operation – the mount
/// table cannot change in between (a volume mounted at /disk right after a check made
/// outside the lock would get the write).
fn with_fs_change<R>(
    path: &str,
    conc: impl FnOnce(&dyn ConcurrentFs, &str) -> Result<R>,
    excl: impl FnOnce(&mut dyn FileSystem, &str) -> Result<R>,
) -> Result<R> {
    with_fs_guard(path, true, conc, excl)
}

fn with_fs_guard<R>(
    path: &str,
    guard: bool,
    conc: impl FnOnce(&dyn ConcurrentFs, &str) -> Result<R>,
    excl: impl FnOnce(&mut dyn FileSystem, &str) -> Result<R>,
) -> Result<R> {
    #[cfg(selftest)]
    race_hook();
    {
        let _g = FS_LOCK.read();
        let (i, rel) = find_mount(path)?;
        if let Some(c) = mounts()[i].fs.concurrent() {
            if guard {
                may_change(i, &rel)?;
            }
            return conc(c, &rel);
        }
    }
    if FS_LOCK.read_held() {
        return Err(FsError::Busy);
    }
    if guard {
        resolve_change(path, excl)
    } else {
        resolve(path, excl)
    }
}

/// Seals `path` (see ConcurrentFs::seal) – only ramfs can.
pub fn seal(path: &str) -> Result<()> {
    with_fs(path, |c, p| c.seal(p), |_, _| Err(FsError::Unsupported))
}

/// `path` is a sealed node.
pub fn is_sealed(path: &str) -> bool {
    let path = normalize("/", path);
    let _g = FS_LOCK.read();
    match find_mount(&path) {
        Ok((i, rel)) => mounts()[i].fs.concurrent().is_some_and(|c| c.sealed(&rel)),
        Err(_) => false,
    }
}

/// `path` or something under it is sealed (under FS_LOCK).
fn protects_locked(path: &str) -> bool {
    match find_mount(path) {
        Ok((i, rel)) => mounts()[i].fs.concurrent().is_some_and(|c| c.protects(&rel)),
        Err(_) => false,
    }
}

/// The system's own directory on a DeSoFS volume: `/.deso` and everything under it (the
/// last known good time, time/lkg.rs).  Decided on the resolved object – the volume the
/// normalized path lands on and the node's path inside it – never on the text a program
/// gave: "..", ".", relative paths and directory handles all end here, and DeSoFS has no
/// links and compares names exactly, so no other path reaches the same node.  The kernel
/// writes there only through `with_desofs_at` (the volume itself), never through these
/// functions.  (Under FS_LOCK.)
fn reserved_locked(path: &str) -> bool {
    match find_mount(path) {
        Ok((i, rel)) => is_reserved_rel(i, &rel),
        Err(_) => false,
    }
}

/// Mount `i`, path `rel` inside it (from `find_mount`, under FS_LOCK): the reserved node?
fn is_reserved_rel(i: usize, rel: &str) -> bool {
    mounts()[i].fs.kind() == "desofs" && (rel == "/.deso" || rel.starts_with("/.deso/"))
}

/// Whether the current task may change path `rel` of mount `i` (under FS_LOCK): never the
/// reserved node, nothing where programs only read.
fn may_change(i: usize, rel: &str) -> Result<()> {
    if is_reserved_rel(i, rel) {
        return Err(FsError::Reserved);
    }
    if mounts()[i].closed_to_me() {
        return Err(FsError::ReadOnly);
    }
    Ok(())
}

/// The self-test's way into the gap a check outside the lock would leave: runs once, at the
/// start of every changing operation, before it takes FS_LOCK (LKG TEST mounts a volume at
/// /disk there).  The check under the lock must still see that volume.
#[cfg(selftest)]
pub static RACE_HOOK: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

#[cfg(selftest)]
fn race_hook() {
    let f = RACE_HOOK.swap(0, Ordering::SeqCst);
    if f != 0 {
        // Set only by the self-test, from a `fn()`.
        let f: fn() = unsafe { core::mem::transmute::<usize, fn()>(f) };
        f();
    }
}

/// `path` is in a DeSoFS volume's `/.deso` (see `reserved_locked`).
pub fn is_reserved(path: &str) -> bool {
    let path = normalize("/", path);
    let _g = FS_LOCK.read();
    reserved_locked(&path)
}


/// Mounts a file system at `path` (the directory must exist, except for "/").  Not over a
/// sealed node or a directory holding one (it would hide it).
pub fn mount(path: &str, fs: Box<dyn FileSystem>) -> Result<()> {
    let _g = FsWrite::lock();
    let path = normalize("/", path);
    if mounts().iter().any(|m| m.path == path) {
        return Err(FsError::Busy);
    }
    if path != "/" && protects_locked(&path) {
        return Err(FsError::Immutable);
    }
    // Nothing is mounted on /.deso or inside it (it would hide or replace the file).
    if path != "/" && reserved_locked(&path) {
        return Err(FsError::Reserved);
    }
    if path != "/" {
        match stat(&path) {
            Ok(m) if m.kind == FileType::Directory => {}
            Ok(_) => return Err(FsError::NotADirectory),
            Err(e) => return Err(e),
        }
    }
    // A disk someone holds (the installer, a check, a format) gets no mount: opened before the
    // claim, it would show a file system that is not there any more.
    if fs.disk().is_some_and(crate::block::is_claimed) {
        return Err(FsError::Busy);
    }
    mounts().push(Mount { path, fs, users: Arc::new(AtomicUsize::new(0)), only: 0, closed: false });
    Ok(())
}

/// Mounts a file system at `path` for task `only` alone: for every other one the path does not
/// exist, and no directory is made for it.  The installer's way to "DeSo boot" (install.rs).
/// `closed` – to read only.
pub fn mount_private(path: &str, fs: Box<dyn FileSystem>, only: u64, closed: bool) -> Result<()> {
    let _g = FsWrite::lock();
    let path = normalize("/", path);
    if only == 0 || path == "/" || mounts().iter().any(|m| m.path == path) || protects_locked(&path) {
        return Err(FsError::Busy);
    }
    mounts().push(Mount { path, fs, users: Arc::new(AtomicUsize::new(0)), only, closed });
    Ok(())
}

pub fn unmount(path: &str) -> Result<()> {
    let _g = FsWrite::lock();
    let path = normalize("/", path);
    if path == "/" {
        return Err(FsError::Busy);
    }
    let m = mounts();
    let i = m.iter().position(|m| m.path == path).ok_or(FsError::NotFound)?;
    // Processes still use it: refuse before anything is written (new pins wait for
    // FS_LOCK, so the count cannot grow while we hold it for writing).
    let users = m[i].users.load(Ordering::SeqCst);
    if users > 0 {
        return Err(FsError::InUse(users));
    }
    m[i].fs.sync()?;
    m.remove(i);
    Ok(())
}

/// Unmount without flushing buffers – the disk is gone (USB stick removed,
/// usbd exited); a USB disk is read-only anyway.
pub fn unmount_lost(path: &str) -> Result<()> {
    let _g = FsWrite::lock();
    let path = normalize("/", path);
    if path == "/" {
        return Err(FsError::Busy);
    }
    let m = mounts();
    let i = m.iter().position(|m| m.path == path).ok_or(FsError::NotFound)?;
    m.remove(i);
    Ok(())
}

/// The disk (block number) of the file system mounted exactly at `path`.
pub fn mounted_disk(path: &str) -> Option<usize> {
    let _g = FS_LOCK.read();
    let path = normalize("/", path);
    mounts().iter().find(|m| m.path == path).and_then(|m| m.fs.disk())
}

/// The path lies on a read-only file system.
pub fn is_read_only(path: &str) -> bool {
    let _g = FS_LOCK.read();
    match find_mount(path) {
        Ok((i, _)) => mounts()[i].fs.read_only() || mounts()[i].closed_to_me(),
        Err(_) => false,
    }
}

/// (mount point, type, source)
pub fn mount_list() -> Vec<(String, &'static str, String)> {
    let _g = FS_LOCK.read();
    mounts().iter().filter(|m| m.visible()).map(|m| (m.path.clone(), m.fs.kind(), m.fs.source())).collect()
}

/// Mount points of file systems on disk `disk` or on one of its partitions.
pub fn mounts_of_disk(disk: usize) -> Vec<String> {
    let on: Vec<(String, usize)> = {
        let _g = FS_LOCK.read();
        mounts().iter().filter_map(|m| m.fs.disk().map(|d| (m.path.clone(), d))).collect()
    };
    on.into_iter()
        .filter(|(_, d)| *d == disk || crate::block::with_device(*d, |x| x.parent()).ok().flatten() == Some(disk))
        .map(|(p, _)| p)
        .collect()
}

/// Unmounts every file system on disk `disk` (before formatting it).  Stops at the first
/// one that cannot be unmounted (e.g. its buffers cannot be written – `sync` failed):
/// that one stays mounted and the caller must not touch the disk.  Ok: the paths unmounted.
pub fn unmount_disk(disk: usize) -> core::result::Result<Vec<String>, String> {
    // All or nothing, under one write lock: every mount on the disk unused, then every one
    // synced, only then all removed – a refusal leaves every mount (and the disk) as it was.
    let _g = FsWrite::lock();
    let paths = mounts_of_disk(disk);
    let nothing = |p: &str, e: FsError| alloc::format!("cannot unmount {} ({}) - nothing changed", p, e);
    for p in &paths {
        let m = mounts().iter().find(|m| &m.path == p).ok_or_else(|| nothing(p, FsError::NotFound))?;
        let users = m.users.load(Ordering::SeqCst);
        if users > 0 {
            return Err(nothing(p, FsError::InUse(users)));
        }
        if m.only != 0 {
            return Err(alloc::format!("the disk is being installed (process {}) - nothing changed", m.only));
        }
    }
    for p in &paths {
        let m = mounts().iter_mut().find(|m| &m.path == p).ok_or_else(|| nothing(p, FsError::NotFound))?;
        m.fs.sync().map_err(|e| nothing(p, e))?;
    }
    mounts().retain(|m| !paths.contains(&m.path));
    Ok(paths)
}

/// Runs `f` on the DeSoFS volume of disk `disk` mounted in the VFS (not a snapshot view),
/// under FS_LOCK for writing – no other operation runs on the volume meanwhile.  false –
/// no such mount.
pub fn with_mounted_desofs(disk: usize, f: &mut dyn FnMut(&mut desofs::vol::Volume)) -> bool {
    let _g = FsWrite::lock();
    for m in mounts().iter_mut() {
        if m.fs.kind() == "desofs" && m.fs.disk() == Some(disk) && m.fs.with_desofs(f) {
            return true;
        }
    }
    false
}

/// Runs `f` on the DeSoFS volume mounted exactly at `path` (not a snapshot view), under
/// FS_LOCK for writing.  The kernel's own way to /.deso (time/lkg.rs).  false – no such
/// mount.
pub fn with_desofs_at(path: &str, f: &mut dyn FnMut(&mut desofs::vol::Volume)) -> bool {
    let _g = FsWrite::lock();
    for m in mounts().iter_mut() {
        if m.path == path && m.fs.kind() == "desofs" && m.fs.with_desofs(f) {
            return true;
        }
    }
    false
}

/// Statistics of the file system mounted exactly at `path`.
pub fn mount_stats(path: &str) -> Option<FsStats> {
    // A file system with its own lock (USB disk) – without locking the whole VFS.
    {
        let _g = FS_LOCK.read();
        if let Some(m) = mounts().iter().find(|m| m.path == path) {
            if let Some(c) = m.fs.concurrent() {
                return Some(c.stats());
            }
        }
    }
    let _g = FsWrite::lock();
    mounts().iter_mut().find(|m| m.path == path).and_then(|m| m.fs.stats())
}

fn is_mount_point(path: &str) -> bool {
    let _g = FS_LOCK.read();
    path != "/" && mounts().iter().any(|m| m.visible() && m.path == path)
}

/// Finds the file system for an absolute path; returns it and the relative path.
fn resolve<R>(path: &str, f: impl FnOnce(&mut dyn FileSystem, &str) -> Result<R>) -> Result<R> {
    let _g = FsWrite::lock();
    let (i, rel) = find_mount(path)?;
    f(mounts()[i].fs.as_mut(), &rel)
}

/// `resolve` for a change: `/.deso` refused under the same write lock.
fn resolve_change<R>(path: &str, f: impl FnOnce(&mut dyn FileSystem, &str) -> Result<R>) -> Result<R> {
    let _g = FsWrite::lock();
    let (i, rel) = find_mount(path)?;
    may_change(i, &rel)?;
    f(mounts()[i].fs.as_mut(), &rel)
}

// ------------------------------------------------------------
// Operations (absolute paths)
// ------------------------------------------------------------

pub fn stat(path: &str) -> Result<Metadata> {
    with_fs(path, |c, p| c.stat(p), |fs, p| fs.stat(p))
}

pub fn read_dir(path: &str) -> Result<Vec<DirEntry>> {
    read_dir_max(path, usize::MAX)
}

/// A directory listing of at most `max` entries (sorted, case-insensitively); more –
/// FsError::TooMany, without building the whole list (readdir: what fits in the caller's
/// buffer).
pub fn read_dir_max(path: &str, max: usize) -> Result<Vec<DirEntry>> {
    let mut entries = with_fs(path, |c, p| c.read_dir_max(p, max), |fs, p| fs.read_dir_max(p, max))?;
    // Compared character by character – no lowercase copies per comparison.
    entries.sort_by(|a, b| a.name.chars().flat_map(char::to_lowercase).cmp(b.name.chars().flat_map(char::to_lowercase)));
    Ok(entries)
}

/// Part of a directory: (position of each entry, entry) and the position of the next part
/// (None = end).
pub type DirPart = (Vec<(u64, DirEntry)>, Option<u64>);

/// A directory in parts (see FileSystem::read_dir_at) – not sorted: the order of the
/// file system, so that the parts fit together.
pub fn read_dir_at(path: &str, cursor: u64, max: usize) -> Result<DirPart> {
    with_fs(path, |c, p| c.read_dir_at(p, cursor, max), |fs, p| fs.read_dir_at(p, cursor, max))
}

/// The default read_dir_at: `cursor` is an index into the whole list.
pub fn dir_page(mut v: Vec<DirEntry>, cursor: u64, max: usize) -> Result<DirPart> {
    let len = v.len() as u64;
    if cursor > len {
        return Err(FsError::BadCursor);
    }
    let end = cursor.saturating_add(max.max(1) as u64).min(len);
    v.truncate(end as usize);
    let page = v.split_off(cursor as usize).into_iter().enumerate().map(|(i, e)| (cursor + i as u64, e)).collect();
    Ok((page, if end < len { Some(end) } else { None }))
}

/// Pushes onto a list that grows with fallible allocation (lists sized by data from a disk).
pub fn try_push<T>(v: &mut Vec<T>, x: T) -> Result<()> {
    if v.len() == v.capacity() {
        v.try_reserve(v.len().max(16)).map_err(|_| FsError::NoSpace)?;
    }
    v.push(x);
    Ok(())
}

pub fn read(path: &str, offset: u64, buf: &mut [u8]) -> Result<usize> {
    // `buf` is needed in both branches – via a pointer (only one is used).
    let ptr = buf.as_mut_ptr();
    let len = buf.len();
    with_fs(
        path,
        |c, p| c.read(p, offset, unsafe { core::slice::from_raw_parts_mut(ptr, len) }),
        |fs, p| fs.read(p, offset, unsafe { core::slice::from_raw_parts_mut(ptr, len) }),
    )
}

pub fn write(path: &str, offset: u64, data: &[u8]) -> Result<usize> {
    // A write of 0 bytes returns 0 and changes nothing, whatever the offset (POSIX) – on every
    // file system; the file must still be there, and be a file (a directory: IsADirectory, as
    // for a write with data).
    if data.is_empty() {
        return match stat(path)?.kind {
            FileType::File => Ok(0),
            FileType::Directory => Err(FsError::IsADirectory),
        };
    }
    with_fs_change(path, |c, p| c.write(p, offset, data), |fs, p| fs.write(p, offset, data))
}

pub fn create(path: &str) -> Result<()> {
    with_fs_change(path, |c, p| c.create(p), |fs, p| fs.create(p))
}

pub fn mkdir(path: &str) -> Result<()> {
    with_fs_change(path, |c, p| c.mkdir(p), |fs, p| fs.mkdir(p))
}

pub fn remove(path: &str) -> Result<()> {
    remove_gated(path, |_| Ok(()))
}

/// `remove` with a gate called once the file system of the path is known, before anything
/// changes (the unlink syscalls: DeSoFS reserves its heap quota there – user/heapgate.rs);
/// its error ends the removal.
pub fn remove_gated(path: &str, gate: impl FnOnce(&'static str) -> Result<()>) -> Result<()> {
    #[cfg(selftest)]
    race_hook();
    // FS_LOCK for reading during the whole operation – the mount table cannot
    // change between the checks and the removal (mounting takes the write lock).
    let _g = FS_LOCK.read();
    if is_mount_point(&normalize("/", path)) {
        return Err(FsError::Busy);
    }
    let (i, rel) = find_mount(path)?;
    may_change(i, &rel)?;
    // Heap measurement: an unlink's sub-row by file system.
    #[cfg(selftest)]
    crate::memory::heapacct::note_fs(mounts()[i].fs.kind());
    gate(mounts()[i].fs.kind())?;
    if let Some(c) = mounts()[i].fs.concurrent() {
        return c.remove(&rel);
    }
    drop(_g);
    let _w = FsWrite::lock();
    if is_mount_point(&normalize("/", path)) {
        return Err(FsError::Busy);
    }
    resolve_change(path, |fs, p| fs.remove(p))
}

/// Renames / moves `from` to `to` in one step – both on the same file system (otherwise
/// FsError::Unsupported: a copy is the caller's job); a mount point cannot move or be
/// replaced (FsError::Busy).
pub fn rename(from: &str, to: &str) -> Result<()> {
    let (from, to) = (normalize("/", from), normalize("/", to));
    #[cfg(selftest)]
    race_hook();
    let _g = FS_LOCK.read();
    if is_mount_point(&from) || is_mount_point(&to) || from == "/" {
        return Err(FsError::Busy);
    }
    // A sealed node (or a directory holding one) does not move and is not replaced, and a
    // sealed directory neither loses nor gains an entry.
    let sealed_parent = |p: &str| {
        let (parent, _) = split_parent(p);
        match find_mount(if parent.is_empty() { "/" } else { parent }) {
            Ok((i, rel)) => mounts()[i].fs.concurrent().is_some_and(|c| c.sealed(&rel)),
            Err(_) => false,
        }
    };
    if protects_locked(&from) || protects_locked(&to) || sealed_parent(&from) || sealed_parent(&to) {
        return Err(FsError::Immutable);
    }
    // Nothing leaves /.deso, nothing goes into it (also not /.deso itself).
    if reserved_locked(&from) || reserved_locked(&to) {
        return Err(FsError::Reserved);
    }
    let (i, rf) = find_mount(&from)?;
    let (j, rt) = find_mount(&to)?;
    if i != j {
        return Err(FsError::Unsupported);
    }
    may_change(i, &rf)?;
    if let Some(c) = mounts()[i].fs.concurrent() {
        return c.rename(&rf, &rt);
    }
    drop(_g);
    let _w = FsWrite::lock();
    let (i, rf) = find_mount(&from)?;
    let (j, rt) = find_mount(&to)?;
    if i != j || is_mount_point(&from) || is_mount_point(&to) {
        return Err(FsError::Unsupported);
    }
    // The lock was let go in between: the checks again, under this one.
    may_change(i, &rf)?;
    may_change(j, &rt)?;
    mounts()[i].fs.rename(&rf, &rt)
}

pub fn truncate(path: &str, size: u64) -> Result<()> {
    with_fs_change(path, |c, p| c.truncate(p, size), |fs, p| fs.truncate(p, size))
}

/// The path's file system has its own locks – we call it under FS_LOCK
/// for reading (`Some(result)`); `None` – the old exclusive path is needed.
fn try_concurrent<R>(path: &str, f: impl FnOnce(&dyn ConcurrentFs, &str) -> Result<R>) -> Option<Result<R>> {
    let _g = FS_LOCK.read();
    let (i, rel) = match find_mount(path) {
        Ok(x) => x,
        Err(e) => return Some(Err(e)),
    };
    mounts()[i].fs.concurrent().map(|c| f(c, &rel))
}

/// `try_concurrent` for a change: `/.deso` refused under the same lock.
fn try_concurrent_change<R>(path: &str, f: impl FnOnce(&dyn ConcurrentFs, &str) -> Result<R>) -> Option<Result<R>> {
    #[cfg(selftest)]
    race_hook();
    let _g = FS_LOCK.read();
    let (i, rel) = match find_mount(path) {
        Ok(x) => x,
        Err(e) => return Some(Err(e)),
    };
    let c = mounts()[i].fs.concurrent()?;
    if let Err(e) = may_change(i, &rel) {
        return Some(Err(e));
    }
    Some(f(c, &rel))
}

/// Flushes every file system, each on its own: (mount point, result) – one failure does not
/// skip the others (the reset before a new init logs each).
pub fn sync_each() -> Vec<(String, Result<()>)> {
    let _g = FsWrite::lock();
    mounts().iter_mut().map(|m| (m.path.clone(), m.fs.sync())).collect()
}

/// Flushes the buffers of all file systems.
pub fn sync_all() -> Result<()> {
    let _g = FsWrite::lock();
    for m in mounts().iter_mut() {
        m.fs.sync()?;
    }
    Ok(())
}

/// A zeroed buffer of `size` bytes for a whole file – the size comes from the disk (a
/// pendrive may claim a 4 GiB file), so fallible: ERROR_NO_SPACE instead of a kernel
/// panic when the heap has no such block.
pub fn zeroed(size: u64) -> Result<Vec<u8>> {
    let size = usize::try_from(size).map_err(|_| FsError::NoSpace)?;
    let mut v = Vec::new();
    v.try_reserve_exact(size).map_err(|_| FsError::NoSpace)?;
    v.resize(size, 0);
    Ok(v)
}

/// A whole file into memory.
pub fn read_file(path: &str) -> Result<Vec<u8>> {
    // A file system with its own locks – one atomic read.
    if let Some(r) = try_concurrent(path, |c, p| c.read_all(p)) {
        return r;
    }
    let _g = FsWrite::lock(); // the whole read is consistent
    let meta = stat(path)?;
    if meta.kind == FileType::Directory {
        return Err(FsError::IsADirectory);
    }
    let mut data = zeroed(meta.size)?;
    let mut done = 0;
    while done < data.len() {
        let n = read(path, done as u64, &mut data[done..])?;
        if n == 0 {
            break;
        }
        done += n;
    }
    data.truncate(done);
    Ok(data)
}

/// read_each on a file system already locked: stat, then 4 KiB at a time.
fn read_each_locked(fs: &mut dyn FileSystem, path: &str, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<u64> {
    let meta = fs.stat(path)?;
    if meta.kind == FileType::Directory {
        return Err(FsError::IsADirectory);
    }
    let mut buf = [0u8; 4096];
    let mut done = 0u64;
    while done < meta.size {
        let want = ((meta.size - done) as usize).min(buf.len());
        let n = fs.read(path, done, &mut buf[..want])?;
        if n == 0 {
            break;
        }
        sink(&buf[..n])?;
        done += n as u64;
    }
    Ok(done)
}

/// The whole file into `sink`, at most 4 KiB at a time, as one consistent read (like
/// read_file) – for files that must not sit in one big heap buffer (exec).  Returns the size.
pub fn read_each(path: &str, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<u64> {
    let mut sink = Some(sink);
    if let Some(r) = try_concurrent(path, |c, p| c.read_each(p, sink.take().unwrap())) {
        return r;
    }
    let sink = sink.take().unwrap();
    let _g = FsWrite::lock(); // the whole read is consistent
    let meta = stat(path)?;
    if meta.kind == FileType::Directory {
        return Err(FsError::IsADirectory);
    }
    let mut buf = [0u8; 4096];
    let mut done = 0u64;
    while done < meta.size {
        let want = ((meta.size - done) as usize).min(buf.len());
        let n = read(path, done, &mut buf[..want])?;
        if n == 0 {
            break;
        }
        sink(&buf[..n])?;
        done += n as u64;
    }
    Ok(done)
}

/// Creates a file or replaces its contents.
pub fn write_file(path: &str, data: &[u8]) -> Result<()> {
    if let Some(r) = try_concurrent_change(path, |c, p| c.write_whole(p, data)) {
        return r;
    }
    let _g = FsWrite::lock();
    // Under the write lock from here on (the calls below take it again – it is reentrant).
    if reserved_locked(path) {
        return Err(FsError::Reserved);
    }
    match stat(path) {
        Ok(m) if m.kind == FileType::Directory => return Err(FsError::IsADirectory),
        Ok(_) => truncate(path, 0)?,
        Err(FsError::NotFound) => create(path)?,
        Err(e) => return Err(e),
    }
    if !data.is_empty() {
        write(path, 0, data)?;
    }
    resolve(path, |fs, _| fs.sync())
}

/// Appends to the end of a file (creates it if it does not exist).
pub fn append_file(path: &str, data: &[u8]) -> Result<()> {
    if let Some(r) = try_concurrent_change(path, |c, p| c.append(p, data)) {
        return r;
    }
    let _g = FsWrite::lock();
    // Under the write lock from here on (the calls below take it again – it is reentrant).
    if reserved_locked(path) {
        return Err(FsError::Reserved);
    }
    let size = match stat(path) {
        Ok(m) if m.kind == FileType::Directory => return Err(FsError::IsADirectory),
        Ok(m) => m.size,
        Err(FsError::NotFound) => {
            create(path)?;
            0
        }
        Err(e) => return Err(e),
    };
    write(path, size, data)?;
    resolve(path, |fs, _| fs.sync())
}

// ------------------------------------------------------------
// Startup
// ------------------------------------------------------------

/// Mounts ramfs at "/" and the system volume at "/disk": in an installed system (an A/B start) the
/// "DeSo system" partition of the disk it started from, otherwise the first disk (DeSoFS or
/// FAT32, see `mount_disk`).
pub fn init() {
    use crate::serial_println;

    // /disk is created only when a disk is mounted – otherwise writes to
    // "/disk" would silently go to RAM and vanish after a reboot.
    // ramfs contains a KRwLock (the statistics registry keeps its address
    // from first use) – move it to the heap first, only then do the first operation.
    let _ = mount("/", Box::new(ramfs::RamFs::new()));
    let _ = mkdir("/tmp");

    // Programs built into the kernel -> /bin (ELF files).
    let programs = crate::initrd::install();
    serial_println!("[FS] /bin: {} programs (ELF, built from user/{{bin,drivers,services,tests}}/*.rs)", programs);

    if crate::bootab::slot() != 0 {
        init_installed();
        mount_esp();
        return;
    }
    // From a stick: no internal disk becomes /disk by itself, whatever is on it – the stick's own
    // "DeSo system" does, once usbd brings the stick (block/usbdisk.rs).
    crate::bootab::note_stick();
    if crate::bootab::from_stick() {
        crate::block::set_internal(0);
        SYSTEM_DISK.store(usize::MAX, Ordering::SeqCst);
        serial_println!("[FS] / = ramfs; started from a USB stick: /disk is the stick's \"DeSo system\", if it has one");
        mount_esp();
        return;
    }
    // The internal disk (disk 0, registered by the PCI drivers before this point; never a USB
    // disk) – the one that keeps /disk when it holds DeSoFS.
    crate::block::set_internal(0);
    if crate::block::count() == 0 {
        serial_println!("[FS] / = ramfs (no disk)");
        return;
    }
    match mount_disk(0, "/disk") {
        DiskMount::DeSoFs(None) => serial_println!("[FS] / = ramfs, /disk = desofs (disk 0, read-write)"),
        DiskMount::DeSoFs(Some(why)) => serial_println!("[FS] / = ramfs, /disk = desofs (disk 0) READ-ONLY: {} - see 'desofs check 0' / 'desofs repair 0'", why),
        DiskMount::Fat32(desc) => serial_println!("[FS] / = ramfs, /disk = fat32 ({})", desc),
        DiskMount::Nothing(why) => serial_println!("[FS] / = ramfs; disk 0: {} - /disk not available", why),
    }
    mount_esp();
}

/// The disk or partition whose place is /disk: disk 0, in an installed system its "DeSo system"
/// partition (usize::MAX – it has none).
static SYSTEM_DISK: AtomicUsize = AtomicUsize::new(0);

pub fn system_disk() -> usize {
    SYSTEM_DISK.load(Ordering::SeqCst)
}

/// /disk of an installed system: the one partition of type and name "DeSo system" on the disk
/// this start came from – never another disk's, never a guess.  It and the start's own partition
/// are the two a locked disk lets us write to, after the strict check of the whole table.
fn init_installed() {
    use crate::block::{self, grants};
    use crate::serial_println;
    let none = |why: &str| serial_println!("[FS] / = ramfs; /disk not available: {}", why);
    SYSTEM_DISK.store(usize::MAX, Ordering::SeqCst);
    let boot = match crate::bootab::boot_partition() {
        Ok(i) => i,
        Err((_, why)) => return none(&why),
    };
    let Some(disk) = block::with_device(boot, |d| d.parent()).ok().flatten() else { return none("the start's disk is not known") };
    block::set_internal(disk);
    let named = |i: usize, kind: &str, name: &str| block::partition_kind(i) == Some(kind) && block::partition_id(i).is_some_and(|p| p.0 == name);
    #[cfg(not(install_mutant = "otherdisk"))]
    let systems: Vec<usize> = block::partitions_of(disk).into_iter().filter(|&i| named(i, block::gpt::DESO_SYSTEM_NAME, block::gpt::DESO_SYSTEM_NAME)).collect();
    #[cfg(install_mutant = "otherdisk")]
    let systems: Vec<usize> = (0..block::count()).filter(|&i| named(i, block::gpt::DESO_SYSTEM_NAME, block::gpt::DESO_SYSTEM_NAME)).take(1).collect();
    let mut parts = systems.clone();
    if systems.len() != 1 {
        parts.clear();
    }
    if named(boot, block::gpt::ESP_NAME, block::gpt::DESO_BOOT_NAME) {
        parts.push(boot);
    }
    match grants::give(disk, &parts) {
        Ok(true) => serial_println!("[FS] disk {}: writes only to its DeSo partitions ({:?})", disk, parts),
        Ok(false) => {}
        Err(why) => {
            serial_println!("[FS] disk {}: NOTHING IS WRITTEN to it - {}", disk, why);
            if !block::is_read_only(disk) {
                return none("the disk cannot be written safely");
            }
        }
    }
    let [system] = systems[..] else {
        return none(&alloc::format!("{} \"DeSo system\" partitions on the disk this start came from (exactly one is needed)", systems.len()));
    };
    SYSTEM_DISK.store(system, Ordering::SeqCst);
    match mount_disk(system, "/disk") {
        DiskMount::DeSoFs(None) => serial_println!("[FS] / = ramfs, /disk = desofs (partition disk {}, read-write)", system),
        DiskMount::DeSoFs(Some(why)) => serial_println!("[FS] / = ramfs, /disk = desofs (partition disk {}) READ-ONLY: {}", system, why),
        DiskMount::Fat32(desc) => serial_println!("[FS] / = ramfs, /disk = fat32 ({})", desc),
        DiskMount::Nothing(why) => none(&why),
    }
}

/// What `mount_disk` did.
#[derive(Debug, PartialEq, Eq)]
pub enum DiskMount {
    /// DeSoFS; Some(reason) = mounted read-only.
    DeSoFs(Option<String>),
    /// FAT32 (description).
    Fat32(String),
    /// Nothing mounted (why, and what the user can do).
    Nothing(String),
}

/// Mounts disk `disk` at `path` by what is on it.  A DeSoFS marker in either superblock
/// slot (even with a bad checksum) means only the DeSoFS rules apply – read-write,
/// read-only or not mounted – never a fallback to FAT32.  Without the marker: FAT32 as
/// before.  Never formats anything.
pub fn mount_disk(disk: usize, path: &str) -> DiskMount {
    if desofs::has_marker(disk) {
        return match desofs::vol::Volume::mount(disk) {
            Ok(mut v) => {
                // Unfinished temporary files of write_atomic go before anyone sees the volume.
                desofs::temp::after_mount(disk, &mut v);
                let ro = v.read_only_reason().map(String::from);
                let _ = mkdir(path);
                match mount(path, Box::new(Locked::new(v))) {
                    Ok(()) => {
                        // The system volume: its last known good time.
                        if path == crate::time::lkg::SYSTEM_MOUNT {
                            crate::time::lkg::load();
                        }
                        DiskMount::DeSoFs(ro)
                    }
                    Err(e) => DiskMount::Nothing(alloc::format!("DeSoFS volume, mount {}: {}", path, e)),
                }
            }
            Err(e) => DiskMount::Nothing(alloc::format!("DeSoFS volume that cannot be mounted ({}) - see 'desofs check {}'", e, disk)),
        };
    }
    match fat32::Fat32::open(disk) {
        Ok(fs) => {
            let desc = fs.source();
            let _ = mkdir(path);
            match mount(path, Box::new(fs)) {
                Ok(()) => DiskMount::Fat32(desc),
                Err(e) => DiskMount::Nothing(alloc::format!("mount {}: {}", path, e)),
            }
        }
        Err(e) => {
            if crate::block::is_read_only(disk) {
                DiskMount::Nothing(alloc::format!("{} (read-only disk)", e))
            } else {
                DiskMount::Nothing(alloc::format!("{} - format it with 'desofs format {} yes'", e, disk))
            }
        }
    }
}

/// The partition mounted at /esp (usize::MAX – none): desoupdate writes the A/B slots there,
/// so the kernel checks it is the start's own partition (kernel/bootab.rs).
static ESP_DISK: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(usize::MAX);

/// The partition mounted at /esp by `mount_esp`, if any.
pub fn esp_disk() -> Option<usize> {
    let d = ESP_DISK.load(core::sync::atomic::Ordering::SeqCst);
    (d != usize::MAX).then_some(d)
}

/// The first "EFI System" partition (GPT) with FAT32 -> /esp.  On a
/// real SSD it is read-only (writes are blocked by the block layer); for programs it always is,
/// but for a running desoupdate (`Mount::closed`).
pub fn mount_esp() -> Option<usize> {
    use crate::serial_println;
    if stat("/esp").is_ok() {
        return None; // already mounted
    }
    // An A/B start: its own partition or none (another disk's ESP – e.g. Windows' – is not ours,
    // and with two partitions of the same GUID neither is known to be).
    let own = crate::bootab::own_esp();
    if own == Some(None) {
        serial_println!("[FS] /esp not mounted: the A/B start's own partition is not known");
        return None;
    }
    for i in 0..crate::block::count() {
        if own.is_some_and(|o| o != Some(i)) {
            continue;
        }
        if crate::block::partition_kind(i) != Some(crate::block::gpt::ESP_NAME) {
            continue;
        }
        match fat32::Fat32::open(i) {
            Ok(fs) => {
                let desc = fs.source();
                let ro = crate::block::is_read_only(i);
                let _ = mkdir("/esp");
                match mount("/esp", Box::new(fs)) {
                    Ok(()) => {
                        {
                            let _g = FsWrite::lock();
                            if let Some(m) = mounts().iter_mut().find(|m| m.path == "/esp") {
                                m.closed = true;
                            }
                        }
                        serial_println!("[FS] /esp = fat32 ({}){}", desc, if ro { ", read-only" } else { "" });
                        ESP_DISK.store(i, core::sync::atomic::Ordering::SeqCst);
                        return Some(i);
                    }
                    Err(e) => {
                        let _ = remove("/esp");
                        serial_println!("[FS] mount /esp: {}", e);
                    }
                }
            }
            Err(e) => serial_println!("[FS] EFI System partition (disk {}): {}", i, e),
        }
    }
    None
}

// ------------------------------------------------------------
// TEST (only in builds with --cfg selftest)
// ------------------------------------------------------------

#[cfg(selftest)]
macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            crate::serial_println!("[FS TEST] FAIL: {}", format_args!($($msg)*));
            return;
        }
    };
}

#[cfg(selftest)]
fn ok<T>(r: Result<T>, what: &str) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(e) => {
            crate::serial_println!("[FS TEST] FAIL: {}: {}", what, e);
            None
        }
    }
}

#[cfg(selftest)]
pub fn self_test() {
    use crate::block::{self, RamDisk};
    use crate::serial_println;
    use alloc::format;

    macro_rules! t {
        ($e:expr, $what:expr) => {
            match ok($e, $what) {
                Some(v) => v,
                None => return,
            }
        };
    }

    serial_println!("[FS TEST] Starting VFS + ramfs + FAT32 tests...");
    crate::selftest::begin();

    // 1. Paths.
    check!(normalize("/", "a/b/../c/./d") == "/a/c/d", "normalize 1");
    check!(normalize("/x/y", "..") == "/x", "normalize 2");
    check!(normalize("/x", "/../..//z/") == "/z", "normalize 3");
    check!(split_parent("/a/b") == ("/a", "b") && split_parent("/a") == ("/", "a"), "split_parent");
    serial_println!("[FS TEST] 1/12 path normalization PASS");

    // 2. ramfs through the VFS: files, directories, errors.
    t!(mkdir("/tmp/t"), "mkdir /tmp/t");
    t!(write_file("/tmp/t/a.txt", b"hello"), "write a.txt");
    t!(append_file("/tmp/t/a.txt", b" world"), "append");
    check!(t!(read_file("/tmp/t/a.txt"), "read") == b"hello world", "content");
    check!(create("/tmp/t/a.txt") == Err(FsError::AlreadyExists), "create existing");
    check!(remove("/tmp/t") == Err(FsError::NotEmpty), "remove non-empty");
    check!(read_file("/tmp/t") .err() == Some(FsError::IsADirectory), "read dir");
    check!(stat("/tmp/nope").err() == Some(FsError::NotFound), "stat missing");
    check!(mkdir("/tmp/t/a.txt/x") == Err(FsError::NotADirectory), "mkdir under file");
    t!(remove("/tmp/t/a.txt"), "rm a.txt");
    t!(remove("/tmp/t"), "rmdir");
    // A mount point cannot be removed.
    t!(mkdir("/tmp/mp"), "mkdir mp");
    t!(mount("/tmp/mp", Box::new(ramfs::RamFs::new())), "mount ramfs");
    check!(remove("/tmp/mp") == Err(FsError::Busy), "remove mount point");
    t!(unmount("/tmp/mp"), "unmount mp");
    t!(remove("/tmp/mp"), "rm mp");
    serial_println!("[FS TEST] 2/12 ramfs: files, dirs, append, errors PASS");

    // 3. FAT32 on a RAM disk (8 MiB) – mkfs + mount.
    let disk = block::register(alloc::boxed::Box::new(RamDisk::new("ram0", 16384))).unwrap_or(usize::MAX);
    let info = t!(fat32::mkfs(disk, "TESTVOL", true), "mkfs");
    let fs = t!(fat32::Fat32::open(disk), "open fat32");
    t!(mkdir("/tmp/fat"), "mkdir mountpoint");
    t!(mount("/tmp/fat", Box::new(fs)), "mount");
    let free0 = mount_stats("/tmp/fat").map(|s| s.free_bytes).unwrap_or(0);
    check!(free0 > 7 * 1024 * 1024, "free after mkfs = {}", free0);
    check!(t!(read_dir("/tmp/fat"), "ls root").is_empty(), "fresh root not empty");
    serial_println!("[FS TEST] 3/12 mkfs + mount ({}) PASS", info);

    // 4. Names: 8.3, lowercase (NT), long names with Polish characters, letter case.
    t!(write_file("/tmp/fat/README.TXT", b"upper"), "8.3 upper");
    t!(write_file("/tmp/fat/notes.txt", b"lower"), "8.3 lower");
    t!(write_file("/tmp/fat/Zażółć gęślą jaźń.md", b"polski"), "LFN polish");
    t!(write_file("/tmp/fat/a very long file name with spaces.text", b"long"), "LFN long");
    let names: Vec<String> = t!(read_dir("/tmp/fat"), "ls").into_iter().map(|e| e.name).collect();
    for n in ["README.TXT", "notes.txt", "Zażółć gęślą jaźń.md", "a very long file name with spaces.text"] {
        check!(names.iter().any(|x| x == n), "missing {:?} in {:?}", n, names);
    }
    check!(t!(read_file("/tmp/fat/readme.txt"), "case-insensitive") == b"upper", "case");
    check!(t!(read_file("/tmp/fat/ZAŻÓŁĆ GĘŚLĄ JAŹŃ.MD"), "case polish") == b"polski", "case polish");
    check!(create("/tmp/fat/NOTES.TXT") == Err(FsError::AlreadyExists), "dup case");
    check!(create("/tmp/fat/bad:name") == Err(FsError::InvalidName), "invalid name");
    serial_println!("[FS TEST] 4/12 names: 8.3, lowercase, long + Polish, case-insensitive PASS");

    // 5. A large file spanning many clusters, reading at an offset, appending.
    let big: Vec<u8> = (0..5000u32).map(|i| (i * 31 % 251) as u8).collect();
    t!(write_file("/tmp/fat/big.bin", &big), "write big");
    check!(t!(read_file("/tmp/fat/big.bin"), "read big") == big, "big content");
    let mut part = [0u8; 700];
    let n = t!(read("/tmp/fat/big.bin", 1000, &mut part), "read offset");
    check!(n == 700 && part[..] == big[1000..1700], "offset read");
    t!(append_file("/tmp/fat/big.bin", &big[..300]), "append big");
    let mut expect = big.clone();
    expect.extend_from_slice(&big[..300]);
    check!(t!(read_file("/tmp/fat/big.bin"), "read appended") == expect, "append content");
    serial_println!("[FS TEST] 5/12 multi-cluster file, offset read, append PASS");

    // 6. Writing in the middle, a zero-filled hole, truncation.
    t!(write("/tmp/fat/big.bin", 10, b"XYZ"), "overwrite middle");
    expect[10..13].copy_from_slice(b"XYZ");
    check!(t!(read_file("/tmp/fat/big.bin"), "read mid") == expect, "middle write");
    t!(write_file("/tmp/fat/sparse", b"ab"), "sparse create");
    t!(write("/tmp/fat/sparse", 3000, b"cd"), "sparse write");
    let sp = t!(read_file("/tmp/fat/sparse"), "sparse read");
    check!(sp.len() == 3002 && &sp[..2] == b"ab" && sp[2..3000].iter().all(|&b| b == 0) && &sp[3000..] == b"cd", "hole not zeroed");
    t!(truncate("/tmp/fat/big.bin", 600), "truncate");
    check!(t!(read_file("/tmp/fat/big.bin"), "read truncated") == expect[..600], "truncate content");
    t!(truncate("/tmp/fat/big.bin", 1000), "grow");
    let g = t!(read_file("/tmp/fat/big.bin"), "read grown");
    check!(g.len() == 1000 && g[..600] == expect[..600] && g[600..].iter().all(|&b| b == 0), "grow zeroes");
    serial_println!("[FS TEST] 6/12 overwrite, sparse hole = zeros, truncate/grow PASS");

    // 7. Directories: nested, many entries (the directory grows by clusters), removal.
    t!(mkdir("/tmp/fat/dir"), "mkdir");
    t!(mkdir("/tmp/fat/dir/sub"), "mkdir nested");
    for i in 0..40 {
        t!(write_file(&format!("/tmp/fat/dir/file number {:02} with long name.txt", i), format!("{}", i).as_bytes()), "many files");
    }
    let listing = t!(read_dir("/tmp/fat/dir"), "ls dir");
    check!(listing.len() == 41, "dir has {} entries", listing.len());
    check!(t!(read_file("/tmp/fat/dir/file number 37 with long name.txt"), "read 37") == b"37", "file 37");
    check!(remove("/tmp/fat/dir") == Err(FsError::NotEmpty), "rmdir non-empty");
    for i in 0..40 {
        t!(remove(&format!("/tmp/fat/dir/file number {:02} with long name.txt", i)), "rm many");
    }
    t!(write_file("/tmp/fat/dir/reuse", b"slot"), "reuse deleted slots");
    t!(remove("/tmp/fat/dir/reuse"), "rm reuse");
    t!(remove("/tmp/fat/dir/sub"), "rmdir sub");
    t!(remove("/tmp/fat/dir"), "rmdir dir");
    serial_println!("[FS TEST] 7/12 nested dirs, 40 long names (dir grows), rm/rmdir PASS");

    // 8. No leaks: after removing everything the free space is as after mkfs.
    for f in ["README.TXT", "notes.txt", "Zażółć gęślą jaźń.md", "a very long file name with spaces.text", "big.bin", "sparse"] {
        t!(remove(&format!("/tmp/fat/{}", f)), "cleanup");
    }
    let free1 = mount_stats("/tmp/fat").map(|s| s.free_bytes).unwrap_or(0);
    check!(free1 == free0, "leaked clusters: free {} -> {}", free0, free1);
    serial_println!("[FS TEST] 8/12 no leaked clusters ({} KiB free) PASS", free1 / 1024);

    // 9. Persistence: unmount, reopen from disk, the data is there.
    t!(write_file("/tmp/fat/persist.txt", "zapisane na dysku ✓".as_bytes()), "persist write");
    t!(mkdir("/tmp/fat/Katalog"), "persist dir");
    t!(unmount("/tmp/fat"), "unmount");
    let fs2 = t!(fat32::Fat32::open(disk), "reopen");
    t!(mount("/tmp/fat", Box::new(fs2)), "remount");
    check!(t!(read_file("/tmp/fat/persist.txt"), "read after remount") == "zapisane na dysku ✓".as_bytes(), "persist");
    check!(t!(stat("/tmp/fat/Katalog"), "stat dir").kind == FileType::Directory, "dir persisted");
    check!(t!(stat("/tmp/fat/persist.txt"), "stat").modified.is_some(), "timestamp");
    serial_println!("[FS TEST] 9/12 unmount + reopen: data persists PASS");

    // 10. Across file systems + redirection in the shell.
    t!(write_file("/tmp/src.txt", b"from ramfs"), "ramfs src");
    let data = t!(read_file("/tmp/src.txt"), "read src");
    t!(write_file("/tmp/fat/Katalog/copy.txt", &data), "copy to fat");
    check!(t!(read_file("/tmp/fat/Katalog/copy.txt"), "read copy") == b"from ramfs", "cross copy");
    let mut cwd = String::from("/tmp/fat");
    let mut out = String::new();
    let mut ctx = crate::shell::Context { history: &[], cwd: &mut cwd, progress: None };
    crate::shell::execute("echo line one > shell.txt", &mut out, &mut ctx);
    crate::shell::execute("echo line two >> shell.txt", &mut out, &mut ctx);
    check!(t!(read_file("/tmp/fat/shell.txt"), "read redirect") == b"line one\nline two\n", "redirection");
    check!(crate::shell::split_args(r#"a "b c" 'd e' f\ g"#) == ["a", "b c", "d e", "f g"], "split_args");
    crate::shell::execute("echo 'x > y' > \"z z.txt\"", &mut out, &mut ctx);
    check!(t!(read_file("/tmp/fat/z z.txt"), "quoted redirect") == b"x > y\n", "quotes + redirect");
    crate::shell::execute("cd Katalog", &mut out, &mut ctx);
    check!(ctx.cwd.as_str() == "/tmp/fat/Katalog", "cd -> {}", ctx.cwd);
    serial_println!("[FS TEST] 10/12 ramfs -> FAT32 copy, shell > >>, quotes, cd PASS");

    // Cleanup: unmount and remove the test disk.
    let _ = unmount("/tmp/fat");
    let _ = remove("/tmp/fat");
    let _ = remove("/tmp/src.txt");
    block::remove(disk);

    // 11. A FAT32 partition from the MBR never reaches past its end: the volume from
    // step 3 copied into partition 1 of a second RAM disk (partition 2 behind it holds
    // a marker); it mounts and is filled up – the marker stays; a BPB claiming more
    // sectors than the partition, or a partition shorter than the volume, does not mount.
    const VOL: u64 = 16384;
    const START: u64 = 2048;
    let src = block::register(alloc::boxed::Box::new(RamDisk::new("ram1", VOL))).unwrap_or(usize::MAX);
    t!(fat32::mkfs(src, "PARTVOL", true), "mkfs ram1");
    let d2 = block::register(alloc::boxed::Box::new(RamDisk::new("ram2", START + VOL + 64))).unwrap_or(usize::MAX);
    let mut chunk = alloc::vec![0u8; 64 * 1024];
    let mut lba = 0;
    while lba < VOL {
        t!(block::read(src, lba, &mut chunk).map_err(FsError::from), "copy read");
        t!(block::write(d2, START + lba, &chunk).map_err(FsError::from), "copy write");
        lba += (chunk.len() / 512) as u64;
    }
    block::remove(src);
    let mbr = |len1: u64| {
        let mut m = [0u8; 512];
        for (p, (kind, start, len)) in [(0x0Cu8, START, len1), (0x83, START + VOL, 64)].into_iter().enumerate() {
            let e = &mut m[446 + p * 16..446 + p * 16 + 16];
            e[4] = kind;
            e[8..12].copy_from_slice(&(start as u32).to_le_bytes());
            e[12..16].copy_from_slice(&(len as u32).to_le_bytes());
        }
        m[510] = 0x55;
        m[511] = 0xAA;
        m
    };
    let marker = [0xA5u8; 512];
    t!(block::write(d2, 0, &mbr(VOL)).map_err(FsError::from), "mbr");
    for k in 0..64 {
        t!(block::write(d2, START + VOL + k, &marker).map_err(FsError::from), "marker");
    }
    let fs3 = t!(fat32::Fat32::open(d2), "open the partition");
    t!(mkdir("/tmp/part"), "mkdir /tmp/part");
    t!(mount("/tmp/part", Box::new(fs3)), "mount the partition");
    let big = alloc::vec![0x5Au8; 256 * 1024];
    let mut files = 0;
    while write_file(&format!("/tmp/part/f{}.bin", files), &big).is_ok() && files < 64 {
        files += 1;
    }
    let _ = unmount("/tmp/part");
    let _ = remove("/tmp/part");
    let mut intact = true;
    let mut sec = [0u8; 512];
    for k in 0..64 {
        intact &= block::read(d2, START + VOL + k, &mut sec).is_ok() && sec == marker;
    }
    check!(files >= 20 && files < 64 && intact, "a full partition ({} files of 256 KiB) must not touch the next one (intact: {})", files, intact);
    t!(block::write(d2, 0, &mbr(VOL - 8)).map_err(FsError::from), "short mbr");
    check!(matches!(fat32::Fat32::open(d2), Err(FsError::Corrupt(_))), "a volume longer than its partition must not mount");
    t!(block::write(d2, 0, &mbr(VOL)).map_err(FsError::from), "mbr again");
    let mut bs = [0u8; 512];
    t!(block::read(d2, START, &mut bs).map_err(FsError::from), "read bpb");
    bs[32..36].copy_from_slice(&((VOL + 64) as u32).to_le_bytes());
    t!(block::write(d2, START, &bs).map_err(FsError::from), "lying bpb");
    check!(matches!(fat32::Fat32::open(d2), Err(FsError::Corrupt(_))), "a BPB larger than its partition must not mount");
    block::remove(d2);

    // A BPB numbering more clusters than FAT32 can (0x0FFFFFF7 on are markers): a sparse
    // 2 TiB disk (only the boot sector stored, everything else zeros), 1 sector per
    // cluster, a FAT big enough for 0x10000000 entries – it must not mount.
    struct Sparse([u8; 512]);
    impl block::BlockDevice for Sparse {
        fn name(&self) -> &str {
            "sparse"
        }
        fn description(&self) -> String {
            String::from("sparse test disk")
        }
        fn sector_count(&self) -> u64 {
            u32::MAX as u64
        }
        fn read_only(&self) -> bool {
            true
        }
        fn read(&mut self, lba: u64, buf: &mut [u8]) -> core::result::Result<(), BlockError> {
            block::check_range(self.sector_count(), lba, buf.len())?;
            buf.fill(0);
            if lba == 0 {
                buf[..512].copy_from_slice(&self.0);
            }
            Ok(())
        }
        fn write(&mut self, _: u64, _: &[u8]) -> core::result::Result<(), BlockError> {
            Err(BlockError::ReadOnly)
        }
        fn flush(&mut self) -> core::result::Result<(), BlockError> {
            Ok(())
        }
    }
    let mut b = [0u8; 512];
    b[11..13].copy_from_slice(&512u16.to_le_bytes());
    b[13] = 1; // sectors per cluster
    b[14..16].copy_from_slice(&32u16.to_le_bytes()); // reserved
    b[16] = 1; // FATs
    b[32..36].copy_from_slice(&0xFFFF_0000u32.to_le_bytes()); // total sectors
    b[36..40].copy_from_slice(&(0x1000_0000u32 / 128 + 1).to_le_bytes()); // FAT sectors
    b[44..48].copy_from_slice(&2u32.to_le_bytes()); // root cluster
    b[510] = 0x55;
    b[511] = 0xAA;
    let sp = block::register(alloc::boxed::Box::new(Sparse(b))).unwrap_or(usize::MAX);
    let r = fat32::Fat32::open(sp);
    block::remove(sp);
    check!(matches!(r, Err(FsError::Corrupt(_))), "a volume with more than {:#x} clusters must not mount", fat32::FAT32_MAX_CLUSTERS);
    serial_println!("[FS TEST] 11/12 MBR partition: filled up ({} files), the next partition intact; a volume longer than its partition and more clusters than FAT32 can number refused PASS", files);

    // 12. Sizes from a hostile disk do not crash the kernel: a file claiming 3.75 GiB
    // (reading it whole – as exec does – is ERROR_NO_SPACE, not a failed allocation) and a
    // directory chain longer than FAT allows (65 536 entries) – refused as corrupt.
    let d3 = block::register(alloc::boxed::Box::new(RamDisk::new("ram3", 16384))).unwrap_or(usize::MAX);
    t!(fat32::mkfs(d3, "HOSTILE", true), "mkfs ram3");
    t!(mkdir("/tmp/h"), "mkdir /tmp/h");
    t!(mount("/tmp/h", Box::new(Locked::new(t!(fat32::Fat32::open(d3), "open ram3")))), "mount ram3");
    t!(write_file("/tmp/h/huge.bin", b"ten bytes!"), "huge.bin");
    t!(mkdir("/tmp/h/d"), "mkdir d");
    t!(mkdir("/tmp/h/e"), "mkdir e");
    t!(unmount("/tmp/h"), "unmount ram3");
    let mut bs = [0u8; 512];
    t!(block::read(d3, 0, &mut bs).map_err(FsError::from), "bpb");
    let reserved = u16::from_le_bytes([bs[14], bs[15]]) as u64;
    let mut sec = [0u8; 512];
    let mut dir_cluster = 0u32;
    let mut full_cluster = 0u32;
    let mut patched = false;
    // The short entries ("HUGE    BIN", "D          ") – in the root directory (data area).
    for lba in reserved..16384u64 {
        t!(block::read(d3, lba, &mut sec).map_err(FsError::from), "scan");
        let mut dirty = false;
        for e in sec.chunks_mut(32) {
            if &e[..11] == b"HUGE    BIN" {
                e[28..32].copy_from_slice(&0xF000_0000u32.to_le_bytes());
                dirty = true;
            } else if &e[..11] == b"D          " && e[11] & 0x10 != 0 {
                dir_cluster = u32::from(u16::from_le_bytes([e[20], e[21]])) << 16 | u32::from(u16::from_le_bytes([e[26], e[27]]));
            } else if &e[..11] == b"E          " && e[11] & 0x10 != 0 {
                full_cluster = u32::from(u16::from_le_bytes([e[20], e[21]])) << 16 | u32::from(u16::from_le_bytes([e[26], e[27]]));
            }
        }
        if dirty {
            t!(block::write(d3, lba, &sec).map_err(FsError::from), "patch size");
            patched = true;
        }
        if patched && dir_cluster != 0 && full_cluster != 0 {
            break;
        }
    }
    check!(patched && dir_cluster >= 2 && full_cluster >= 2, "test entries not found on the disk ({} {} {})", patched, dir_cluster, full_cluster);
    // The directory's chain: its cluster -> 8000 -> 8001 -> ... -> 12100 (512 B clusters:
    // 4102 clusters = 2 MiB + a bit), in the first FAT.
    let set = |c: u32, v: u32| -> bool {
        let off = c as u64 * 4;
        let lba = reserved + off / 512;
        let mut s = [0u8; 512];
        if block::read(d3, lba, &mut s).is_err() {
            return false;
        }
        let o = (off % 512) as usize;
        s[o..o + 4].copy_from_slice(&v.to_le_bytes());
        block::write(d3, lba, &s).is_ok()
    };
    let mut ok = set(dir_cluster, 8000);
    for c in 8000..12100u32 {
        ok &= set(c, c + 1);
    }
    ok &= set(12100, 0x0FFF_FFFF);
    check!(ok, "writing the long chain");
    // A directory of exactly 65 536 entries (the FAT maximum, 2 MiB): its cluster ->
    // 3000 -> ... -> 7094 (4096 clusters of 512 B), every slot a short entry "Fnnnnnnn".
    let num_fats = bs[16] as u64;
    let fat_size = u32::from_le_bytes([bs[36], bs[37], bs[38], bs[39]]) as u64;
    let data_start = reserved + num_fats * fat_size;
    let mut cl = full_cluster;
    let mut k = 0u32;
    for next in (3000..3000 + 4095u32).map(Some).chain(core::iter::once(None)) {
        let mut sec = [0u8; 512];
        for e in sec.chunks_mut(32) {
            e[..11].copy_from_slice(b"F0000000BIN");
            let mut v = k;
            for d in (1..8).rev() {
                e[d] = b'0' + (v % 10) as u8;
                v /= 10;
            }
            e[11] = 0x20;
            k += 1;
        }
        ok &= block::write(d3, data_start + (cl as u64 - 2), &sec).is_ok();
        ok &= set(cl, next.unwrap_or(0x0FFF_FFFF));
        if let Some(nx) = next {
            cl = nx;
        }
    }
    check!(ok && k == 65536, "writing the full directory ({} entries)", k);
    t!(mount("/tmp/h", Box::new(Locked::new(t!(fat32::Fat32::open(d3), "reopen ram3")))), "remount ram3");
    check!(t!(stat("/tmp/h/huge.bin"), "stat huge").size == 0xF000_0000, "the size patch did not take");
    check!(read_file("/tmp/h/huge.bin") == Err(FsError::NoSpace), "a 3.75 GiB file read whole must be ERROR_NO_SPACE: {:?}", read_file("/tmp/h/huge.bin").map(|v| v.len()));
    check!(matches!(read_dir("/tmp/h/d"), Err(FsError::Corrupt(_))), "a directory over 65536 entries must be refused as corrupt: {:?}", read_dir("/tmp/h/d").map(|v| v.len()));
    // The full directory: a listing of at most 100 entries stops at the 101st (what a
    // readdir with a small buffer asks for); a lookup walks all 65 536 entries to the last
    // one (and to the end for a missing name) without building any list.
    let heap0 = crate::memory::heap::used_bytes();
    check!(matches!(read_dir_max("/tmp/h/e", 100), Err(FsError::TooMany)), "a listing limited to 100 entries must stop: {:?}", read_dir_max("/tmp/h/e", 100).map(|v| v.len()));
    check!(stat("/tmp/h/e/F0065535.BIN").is_ok() && matches!(stat("/tmp/h/e/nothere.txt"), Err(FsError::NotFound)), "lookups in the full directory");
    let heap1 = crate::memory::heap::used_bytes();
    check!(heap1 <= heap0 + 512 * 1024, "kernel heap grew by {} KiB after listing the full directory", (heap1.saturating_sub(heap0)) / 1024);
    let _ = unmount("/tmp/h");
    let _ = remove("/tmp/h");
    block::remove(d3);
    serial_println!("[FS TEST] 12/12 hostile sizes: a file claiming 3.75 GiB read whole -> ERROR_NO_SPACE, a directory chain over 65536 entries -> corrupt, a directory of exactly 65536 entries: listing limited to 100 stops, lookups through all of it, nothing left on the heap PASS");

    serial_println!("[FS TEST] =================================");
    crate::selftest::pass();
    serial_println!("[FS TEST] VFS + RAMFS + FAT32 TESTS PASSED");
    serial_println!("[FS TEST] =================================");
}
