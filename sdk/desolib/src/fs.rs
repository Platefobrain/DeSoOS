// desolib::fs – Files and directories: paths, directory handles, the file sandbox.

#[allow(unused_imports)]
use crate::*;

pub fn write(fd: u64, data: &[u8]) -> i64 {
    syscall3(SYS_WRITE, fd, data.as_ptr() as u64, data.len() as u64)
}

pub fn read(fd: u64, buf: &mut [u8]) -> i64 {
    syscall3(SYS_READ, fd, buf.as_mut_ptr() as u64, buf.len() as u64)
}

/// Opens a file.  A program in the file sandbox that was given a directory handle
/// (`nofiles --dir`) opens relative paths inside that directory instead.
pub fn open(path: &str, flags: u64) -> i64 {
    let r = syscall3(SYS_OPEN, path.as_ptr() as u64, path.len() as u64, flags);
    match in_dir(r, path) {
        Some(d) => openat(d, path, flags),
        None => r,
    }
}

// ------------------------------------------------------------
// Directory handles
// ------------------------------------------------------------

/// A handle to directory `path`: `O_READ` (read, list) and / or `O_WRITE`
/// (create, change, remove inside).  Refused in the file sandbox (a path call).
pub fn dir_open(path: &str, flags: u64) -> i64 {
    syscall3(SYS_DIR_OPEN, path.as_ptr() as u64, path.len() as u64, flags)
}

/// `open` relative to directory handle `dir` (never leaves it).
pub fn openat(dir: u64, path: &str, flags: u64) -> i64 {
    syscall6(SYS_OPENAT, dir, path.as_ptr() as u64, path.len() as u64, flags, 0, 0)
}

/// `readdir` inside `dir` ("" = the directory itself).
/// A directory in parts: entries ("d|f\t<size>\t<name>\n") from position `*cursor` (0 =
/// start) as far as they fit in `buf`; `*cursor` becomes the next position (DIR_END =
/// done).  `dir` is a directory handle (READ), `path` relative to it ("" = itself).
pub fn readdir_part(dir: u64, path: &str, buf: &mut [u8], cursor: &mut u64) -> i64 {
    syscall6(SYS_READDIR_PART, dir, path.as_ptr() as u64, path.len() as u64, buf.as_mut_ptr() as u64, buf.len() as u64, cursor as *mut u64 as u64)
}

/// A handle for reading directory `path` in parts: (handle, path relative to it, whether
/// the caller must close it).  Normally a new READ handle; in the file sandbox the
/// directory handle given to the program (a relative `path` inside it).
pub fn dir_for_listing(path: &str) -> Result<(u64, &str, bool), i64> {
    let h = dir_open(path, O_READ);
    if h >= 0 {
        return Ok((h as u64, "", true));
    }
    match in_dir(h, path) {
        Some(d) => Ok((d, path, false)),
        None => Err(h),
    }
}

pub fn readdirat(dir: u64, path: &str, buf: &mut [u8]) -> i64 {
    syscall6(SYS_READDIRAT, dir, path.as_ptr() as u64, path.len() as u64, buf.as_mut_ptr() as u64, buf.len() as u64, 0)
}

/// `stat` inside `dir` ("" = the directory itself).
pub fn statat(dir: u64, path: &str) -> Result<Stat, i64> {
    let mut out = [0u64; 2];
    let r = syscall6(SYS_STATAT, dir, path.as_ptr() as u64, path.len() as u64, out.as_mut_ptr() as u64, 0, 0);
    if r < 0 { Err(r) } else { Ok(Stat { is_dir: out[0] == 1, size: out[1] }) }
}

pub fn mkdirat(dir: u64, path: &str) -> i64 {
    syscall3(SYS_MKDIRAT, dir, path.as_ptr() as u64, path.len() as u64)
}

pub fn unlinkat(dir: u64, path: &str) -> i64 {
    syscall3(SYS_UNLINKAT, dir, path.as_ptr() as u64, path.len() as u64)
}

/// The first directory handle this process holds (`nofiles --dir` puts one in).
pub fn find_dir() -> Option<u64> {
    (0..64).find(|&h| handle_info(h).map(|(k, _)| k) == Ok(KIND_DIR))
}

/// After a path call was refused: the directory handle to retry through, when the
/// path is relative and the process holds one.
fn in_dir(r: i64, path: &str) -> Option<u64> {
    if r != ERROR_ACCESS_DENIED || path.starts_with('/') {
        return None;
    }
    find_dir()
}

/// New position (SEEK_SET / SEEK_CUR / SEEK_END); result – the position.
pub fn seek(fd: u64, offset: i64, whence: u64) -> i64 {
    syscall3(SYS_SEEK, fd, offset as u64, whence)
}

pub fn chdir(path: &str) -> i64 {
    syscall3(SYS_CHDIR, path.as_ptr() as u64, path.len() as u64, 0)
}

/// Current directory into `buf`; returns it as &str.
pub fn getcwd(buf: &mut [u8]) -> &str {
    let n = syscall3(SYS_GETCWD, buf.as_mut_ptr() as u64, buf.len() as u64, 0);
    if n <= 0 {
        return "/";
    }
    core::str::from_utf8(&buf[..n as usize]).unwrap_or("/")
}

/// Directory contents: lines "d|f\t<size>\t<name>\n".  ERROR_BUFFER_TOO_SMALL = buffer too small.
pub fn readdir(path: &str, buf: &mut [u8]) -> i64 {
    let r = syscall6(SYS_READDIR, path.as_ptr() as u64, path.len() as u64, buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0);
    match in_dir(r, path) {
        Some(d) => readdirat(d, path, buf),
        None => r,
    }
}

#[derive(Clone, Copy)]
pub struct Stat {
    pub is_dir: bool,
    pub size: u64,
}

pub fn stat(path: &str) -> Result<Stat, i64> {
    let mut out = [0u64; 2];
    let r = syscall3(SYS_STAT, path.as_ptr() as u64, path.len() as u64, out.as_mut_ptr() as u64);
    if let Some(d) = in_dir(r, path) {
        return statat(d, path);
    }
    if r < 0 { Err(r) } else { Ok(Stat { is_dir: out[0] == 1, size: out[1] }) }
}

pub fn mkdir(path: &str) -> i64 {
    let r = syscall3(SYS_MKDIR, path.as_ptr() as u64, path.len() as u64, 0);
    match in_dir(r, path) {
        Some(d) => mkdirat(d, path),
        None => r,
    }
}

pub fn unlink(path: &str) -> i64 {
    let r = syscall3(SYS_UNLINK, path.as_ptr() as u64, path.len() as u64, 0);
    match in_dir(r, path) {
        Some(d) => unlinkat(d, path),
        None => r,
    }
}

// ------------------------------------------------------------
// Rename (ABI 1.2)
// ------------------------------------------------------------

/// Renames / moves `from` to `to` in one step on the same file system: on DeSoFS one
/// transaction – an existing file at `to` (or an empty directory, for a directory) is replaced
/// in it, so after a power loss there is either the old or the new name, never neither.
/// ERROR_NOT_SUPPORTED: FAT32, the RAM file system (`/`), or two file systems – copy instead
/// (as `mv` does); a system before ABI 1.2 answers ERROR_NOT_IMPLEMENTED, the same case for a
/// program.  In the file sandbox relative paths go into the directory handle given to the
/// program (`renameat`).
pub fn rename(from: &str, to: &str) -> i64 {
    let r = syscall6(SYS_RENAME, from.as_ptr() as u64, from.len() as u64, to.as_ptr() as u64, to.len() as u64, 0, 0);
    if r == ERROR_ACCESS_DENIED && !from.starts_with('/') && !to.starts_with('/') {
        if let Some(d) = find_dir() {
            return renameat(d, from, d, to);
        }
    }
    r
}

/// `rename` inside directory handles (both need WRITE); the paths are relative to their handle
/// and never leave it.
pub fn renameat(from_dir: u64, from: &str, to_dir: u64, to: &str) -> i64 {
    syscall6(SYS_RENAMEAT, from_dir, from.as_ptr() as u64, from.len() as u64, to_dir, to.as_ptr() as u64, to.len() as u64)
}

// ------------------------------------------------------------
// Replacing a file safely (write_atomic)
// ------------------------------------------------------------

/// Why `write_atomic_report` failed: the first error (of creating the temporary file, writing
/// it or the rename), never the error of removing the temporary file after it; `temp_left`:
/// that removal did not work either, so a temporary file (`.~<16 hex>.dsotmp` next to the
/// target) is still there – the target is untouched all the same, and the next read-write mount
/// of the volume removes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtomicError {
    pub error: i64,
    pub temp_left: bool,
}

/// Where the file is: a path, or a name inside a directory handle.
#[derive(Clone, Copy)]
enum Place {
    Path,
    Dir(u64),
}

/// Longest path a call takes.
const PATH_MAX: usize = 255;
/// `.~` + 16 hex digits + `.dsotmp`.
const TEMP_LEN: usize = 25;

/// The temporary name for `target` in `buf`: the target's directory part, then
/// `.~<16 hex>.dsotmp`.
fn temp_name<'a>(target: &str, rnd: u64, buf: &'a mut [u8; PATH_MAX]) -> Result<&'a str, i64> {
    let dir = match target.rfind('/') {
        Some(i) => &target[..i + 1],
        None => "",
    };
    if dir.len() + TEMP_LEN > PATH_MAX {
        return Err(ERROR_INVALID_ARGUMENT);
    }
    buf[..dir.len()].copy_from_slice(dir.as_bytes());
    let mut k = dir.len();
    buf[k..k + 2].copy_from_slice(b".~");
    k += 2;
    for i in (0..16).rev() {
        let d = ((rnd >> (i * 4)) & 15) as u8;
        buf[k] = if d < 10 { b'0' + d } else { b'a' + d - 10 };
        k += 1;
    }
    buf[k..k + 7].copy_from_slice(b".dsotmp");
    k += 7;
    core::str::from_utf8(&buf[..k]).map_err(|_| ERROR_INVALID_ARGUMENT)
}

fn place_stat(at: Place, p: &str) -> Result<Stat, i64> {
    match at {
        Place::Path => stat(p),
        Place::Dir(d) => statat(d, p),
    }
}

fn place_open(at: Place, p: &str, flags: u64) -> i64 {
    match at {
        Place::Path => open(p, flags),
        Place::Dir(d) => openat(d, p, flags),
    }
}

fn place_unlink(at: Place, p: &str) -> i64 {
    match at {
        Place::Path => unlink(p),
        Place::Dir(d) => unlinkat(d, p),
    }
}

fn place_rename(at: Place, from: &str, to: &str) -> i64 {
    match at {
        Place::Path => rename(from, to),
        Place::Dir(d) => renameat(d, from, d, to),
    }
}

/// Removes the temporary file after an error (a best effort): whether it is still there.
fn drop_temp(at: Place, tmp: &str) -> bool {
    let r = place_unlink(at, tmp);
    r != 0 && r != ERROR_NOT_FOUND
}

fn atomic(at: Place, target: &str, data: &[u8]) -> Result<(), AtomicError> {
    let fail = |error: i64| AtomicError { error, temp_left: false };
    let mut buf = [0u8; PATH_MAX];
    // 1. A new temporary file in the target's directory (a fresh random name if one exists).
    let mut created: Option<(u64, usize)> = None;
    for _ in 0..4 {
        let mut r = [0u8; 8];
        getrandom(&mut r).map_err(fail)?;
        let tmp = temp_name(target, u64::from_le_bytes(r), &mut buf).map_err(fail)?;
        match place_stat(at, tmp) {
            Ok(_) => continue,
            Err(ERROR_NOT_FOUND) => {}
            Err(e) => return Err(fail(e)),
        }
        let len = tmp.len();
        let fd = place_open(at, tmp, O_WRITE | O_CREATE | O_TRUNC);
        if fd < 0 {
            let tmp = core::str::from_utf8(&buf[..len]).unwrap_or("");
            return Err(AtomicError { error: fd, temp_left: drop_temp(at, tmp) });
        }
        created = Some((fd as u64, len));
        break;
    }
    let Some((fd, len)) = created else { return Err(fail(ERROR_ALREADY_EXISTS)) };
    let tmp = core::str::from_utf8(&buf[..len]).unwrap_or("");
    // 2. All of it (several writes – the name the program reads is not this one yet).
    let mut done = 0;
    let mut first = 0i64;
    while done < data.len() {
        let w = write(fd, &data[done..]);
        if w <= 0 {
            first = if w < 0 { w } else { ERROR_IO };
            break;
        }
        done += w as usize;
    }
    close(fd);
    if first != 0 {
        return Err(AtomicError { error: first, temp_left: drop_temp(at, tmp) });
    }
    // 3. One rename puts it in place of the target.
    let r = place_rename(at, tmp, target);
    if r < 0 {
        return Err(AtomicError { error: r, temp_left: drop_temp(at, tmp) });
    }
    Ok(())
}

/// Replaces (or creates) file `path` with `data` so that a power loss at any moment leaves
/// either the old contents or the new, whole – never a part.  A temporary file in the same
/// directory is written first and then renamed over the target in one step.  Atomic on
/// DeSoFS; refused elsewhere: on FAT32 and the RAM file system the rename gives
/// ERROR_NOT_SUPPORTED, the temporary file is removed and the target is untouched (no silent
/// fallback to a plain write – call `write` for a write that is not atomic).  The error is
/// always the first one (`write_atomic_report` also says whether a temporary file was left).
pub fn write_atomic(path: &str, data: &[u8]) -> Result<(), i64> {
    atomic(Place::Path, path, data).map_err(|e| e.error)
}

/// `write_atomic` with the full report of a failure.
pub fn write_atomic_report(path: &str, data: &[u8]) -> Result<(), AtomicError> {
    atomic(Place::Path, path, data)
}

/// `write_atomic` of `name` inside directory handle `dir` (READ and WRITE – the temporary file
/// is checked, created, renamed and, after an error, removed through the handle).
pub fn write_atomic_at(dir: u64, name: &str, data: &[u8]) -> Result<(), i64> {
    atomic(Place::Dir(dir), name, data).map_err(|e| e.error)
}

/// `write_atomic_at` with the full report of a failure.
pub fn write_atomic_at_report(dir: u64, name: &str, data: &[u8]) -> Result<(), AtomicError> {
    atomic(Place::Dir(dir), name, data)
}
