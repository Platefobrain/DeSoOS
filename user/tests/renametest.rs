// rename, renameat, write_atomic and mv (ABI 1.2) on a DeSoFS volume.
//   `renametest <dir> <ro-dir> <small-dir>` – <dir>: an empty writable DeSoFS volume (FILE TEST
//   mounts a 16 MiB RAM disk there), <ro-dir>: a read-only DeSoFS volume holding the file `f`
//   and the directory `d`, <small-dir>: an empty 64-block DeSoFS volume (its reserve is small
//   enough for a rename to run out of space – a rename may use the reserve, it frees space).
//   - rename: a file to a new name, into another directory, over an existing file (replaced), a
//     directory, a directory over an empty one; every refusal of docs/abi/SYSCALLS.md with its
//     code: a file onto a directory, a directory onto a file, onto a non-empty directory, into
//     itself, the same name (nothing happens, 0), no source, no target directory, a mount point
//     and /, two file systems and the RAM file system (ERROR_NOT_SUPPORTED), a sealed file and
//     /.deso (ERROR_NOT_PERMITTED), a read-only volume, a full volume (nothing changed);
//   - renameat through directory handles, refused without WRITE on either handle and above a
//     handle; a sandboxed child (SPAWN_NO_FILES): rename by path refused, renameat and the
//     library's relative rename / write_atomic work through the directory handle it was given;
//   - write_atomic: a new file, a replaced one, 0 B, 1 MiB, in a subdirectory, through a
//     directory handle; a full volume – the first error (ERROR_NO_SPACE), the temporary file
//     gone, temp_left false, the target untouched; on the RAM file system – ERROR_NOT_SUPPORTED,
//     no temporary file, the target untouched; afterwards no `.dsotmp` file anywhere;
//   - mv: 8 MiB on a volume where a copy does not fit – a copy written by the test itself ends
//     with exactly ERROR_NO_SPACE before 8 MiB, twice with the same number of bytes (the commit of
//     the same byte to an anchor file before each: the same free blocks), cp of it fails, mv works
//     (nothing copied; rename of it < 50 ms); from the RAM file system to DeSoFS (a copy), a
//     refusal other than "not supported" (an error, nothing copied).
//   Everything happens in <dir>/rt (only the refusals about the root itself – a mount point, /,
//   /.deso – name <dir>), and <dir>/rt is removed whole at the end: FILE TEST checks that the
//   volume then has exactly the free blocks it had before.
// Result: "renametest: N checks OK (...) rename_8mib_ms=T" and code 0, or the first failure and
// code 1.  `renametest child` – the sandboxed child (exit code = the first failed step, 0 = all
// fine; handle 4 = <dir>/box with READ and WRITE).
#![no_std]
#![no_main]

extern crate alloc;

#[macro_use]
#[allow(unused_imports)]
extern crate desolib;
#[allow(unused_imports)]
use desolib as deso;

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use deso::*;

entry!(main);

macro_rules! check {
    ($n:ident, $cond:expr, $($msg:tt)*) => {
        $n += 1;
        if !$cond {
            println!("renametest: FAIL check {}: {}", $n, format_args!($($msg)*));
            return 1;
        }
    };
}

fn pattern(n: usize, seed: u32) -> Vec<u8> {
    (0..n).map(|i| ((i as u32).wrapping_mul(2654435761).wrapping_add(seed) >> 13) as u8).collect()
}

/// Writes a whole file (created or truncated); true when every byte went.
fn put(path: &str, data: &[u8]) -> bool {
    let fd = open(path, O_WRITE | O_CREATE | O_TRUNC);
    if fd < 0 {
        return false;
    }
    let mut done = 0;
    while done < data.len() {
        let w = write(fd as u64, &data[done..]);
        if w <= 0 {
            break;
        }
        done += w as usize;
    }
    close(fd as u64);
    done == data.len()
}

/// A whole file, or None.
fn get(path: &str) -> Option<Vec<u8>> {
    let fd = open(path, O_READ);
    if fd < 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let r = read(fd as u64, &mut buf);
        if r < 0 {
            close(fd as u64);
            return None;
        }
        if r == 0 {
            break;
        }
        out.extend_from_slice(&buf[..r as usize]);
    }
    close(fd as u64);
    Some(out)
}

/// Writes `n` bytes of `pattern(n, seed)` in 64 KiB pieces (no buffer of the whole file).
fn put_pattern(path: &str, n: usize, seed: u32) -> bool {
    let fd = open(path, O_WRITE | O_CREATE | O_TRUNC);
    if fd < 0 {
        return false;
    }
    let mut done = 0;
    let mut ok = true;
    while done < n && ok {
        let len = (n - done).min(64 * 1024);
        let piece: Vec<u8> = (done..done + len).map(|i| ((i as u32).wrapping_mul(2654435761).wrapping_add(seed) >> 13) as u8).collect();
        ok = write(fd as u64, &piece) == len as i64;
        done += len;
    }
    close(fd as u64);
    ok
}

/// The file holds exactly `pattern(n, seed)` (read in 64 KiB pieces).
fn is_pattern(path: &str, n: usize, seed: u32) -> bool {
    let fd = open(path, O_READ);
    if fd < 0 {
        return false;
    }
    let mut buf = vec![0u8; 64 * 1024];
    let mut pos = 0usize;
    let mut ok = true;
    loop {
        let r = read(fd as u64, &mut buf);
        if r <= 0 {
            ok &= r == 0;
            break;
        }
        for (k, &b) in buf[..r as usize].iter().enumerate() {
            let i = pos + k;
            ok &= b == ((i as u32).wrapping_mul(2654435761).wrapping_add(seed) >> 13) as u8;
        }
        pos += r as usize;
    }
    close(fd as u64);
    ok && pos == n
}

fn gone(path: &str) -> bool {
    matches!(stat(path), Err(ERROR_NOT_FOUND))
}

/// The commit used before comparing free space: the same byte written again over the same
/// one-byte file (the same change every time).
fn anchor(path: &str) -> bool {
    let fd = open(path, O_WRITE | O_CREATE);
    if fd < 0 {
        return false;
    }
    let ok = write(fd as u64, b"a") == 1;
    close(fd as u64);
    ok
}

/// Copies `from` to `to` in 64 KiB pieces until a write fails: (that error – 0 when everything
/// went, the bytes written).
fn copy_until_error(from: &str, to: &str) -> (i64, usize) {
    let src = open(from, O_READ);
    if src < 0 {
        return (src, 0);
    }
    let dst = open(to, O_WRITE | O_CREATE | O_TRUNC);
    if dst < 0 {
        close(src as u64);
        return (dst, 0);
    }
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0usize;
    let err;
    'outer: loop {
        let r = read(src as u64, &mut buf);
        if r <= 0 {
            err = r;
            break;
        }
        let mut k = 0usize;
        while k < r as usize {
            let w = write(dst as u64, &buf[k..r as usize]);
            if w <= 0 {
                err = if w == 0 { ERROR_IO } else { w };
                break 'outer;
            }
            k += w as usize;
            done += w as usize;
        }
    }
    close(dst as u64);
    close(src as u64);
    (err, done)
}

/// The shape of directory `dir` as a program can see it: its size (DeSoFS keeps a directory's
/// blocks × 4096 there; a directory never shrinks) and its names, sorted.
fn dir_state(dir: &str) -> Option<(u64, Vec<String>)> {
    let size = stat(dir).ok()?.size;
    let (h, rel, own) = dir_for_listing(dir).ok()?;
    let mut names: Vec<String> = Vec::new();
    let mut cur = 0u64;
    let mut buf = vec![0u8; 4096];
    while cur != DIR_END {
        let n = readdir_part(h, rel, &mut buf, &mut cur);
        if n <= 0 {
            break;
        }
        for line in core::str::from_utf8(&buf[..n as usize]).unwrap_or("").lines() {
            if let Some(name) = line.splitn(3, '\t').nth(2) {
                names.push(String::from(name));
            }
        }
    }
    if own {
        close(h);
    }
    names.sort();
    Some((size, names))
}

/// Removes `path` with everything below it; true when it is gone.
fn remove_tree(path: &str) -> bool {
    if let Ok((h, rel, own)) = dir_for_listing(path) {
        let mut names: Vec<(bool, String)> = Vec::new();
        let mut cur = 0u64;
        let mut buf = vec![0u8; 4096];
        while cur != DIR_END {
            let n = readdir_part(h, rel, &mut buf, &mut cur);
            if n <= 0 {
                break;
            }
            for line in core::str::from_utf8(&buf[..n as usize]).unwrap_or("").lines() {
                let mut f = line.splitn(3, '\t');
                if let (Some(kind), Some(_), Some(name)) = (f.next(), f.next(), f.next()) {
                    names.push((kind == "d", format!("{}/{}", path, name)));
                }
            }
        }
        if own {
            close(h);
        }
        for (dir, p) in names {
            if dir {
                remove_tree(&p);
            } else {
                unlink(&p);
            }
        }
    }
    unlink(path);
    gone(path)
}

/// Every name below `dir` (recursively) that ends in `.dsotmp`, as "path" lines.
fn temp_files(dir: &str, out: &mut Vec<String>) {
    let Ok((h, rel, own)) = dir_for_listing(dir) else { return };
    let mut cur = 0u64;
    let mut buf = vec![0u8; 4096];
    let mut subdirs: Vec<String> = Vec::new();
    while cur != DIR_END {
        let n = readdir_part(h, rel, &mut buf, &mut cur);
        if n <= 0 {
            break;
        }
        for line in core::str::from_utf8(&buf[..n as usize]).unwrap_or("").lines() {
            let mut f = line.splitn(3, '\t');
            let (Some(kind), Some(_), Some(name)) = (f.next(), f.next(), f.next()) else { continue };
            let p = if dir.ends_with('/') { format!("{}{}", dir, name) } else { format!("{}/{}", dir, name) };
            if kind == "d" {
                subdirs.push(p);
            } else if name.ends_with(".dsotmp") {
                out.push(p);
            }
        }
    }
    if own {
        close(h);
    }
    for s in subdirs {
        temp_files(&s, out);
    }
}

/// Runs a program to its end; its exit code (or -1).
fn run(path: &str, args: &[&str]) -> i64 {
    let pid = spawn(path, args, 0, STDIO);
    if pid <= 0 {
        return -1;
    }
    match wait(pid as u64, 0) {
        Ok((_, code)) => code as i64,
        Err(_) => -1,
    }
}

/// The sandboxed child: handle 4 = <dir>/box (READ, WRITE).
fn child() -> i32 {
    let d = 4u64;
    if handle_info(d).map(|(k, _)| k) != Ok(KIND_DIR) {
        return 10;
    }
    let one = openat(d, "one", O_WRITE | O_CREATE);
    if one < 0 || write(one as u64, b"one") != 3 {
        return 11;
    }
    close(one as u64);
    // By path: refused (a path call); an absolute path has no way into the handle either.
    if syscall6(SYS_RENAME, b"one".as_ptr() as u64, 3, b"two".as_ptr() as u64, 3, 0, 0) != ERROR_ACCESS_DENIED {
        return 12;
    }
    if rename("/one", "/two") != ERROR_ACCESS_DENIED {
        return 13;
    }
    // Through the handle, and the library's relative rename falls back to it.
    if renameat(d, "one", d, "two") != 0 || !matches!(statat(d, "two"), Ok(s) if s.size == 3) || !matches!(statat(d, "one"), Err(ERROR_NOT_FOUND)) {
        return 14;
    }
    if rename("two", "three") != 0 || statat(d, "three").is_err() {
        return 15;
    }
    if renameat(d, "three", d, "../escape") != ERROR_ACCESS_DENIED {
        return 16;
    }
    // write_atomic by a relative path (stat / open / rename / unlink all go through the handle).
    if write_atomic("atomic.txt", b"sandboxed").is_err() {
        return 17;
    }
    let f = openat(d, "atomic.txt", O_READ);
    let mut b = [0u8; 16];
    let n = if f >= 0 { read(f as u64, &mut b) } else { -1 };
    if f >= 0 {
        close(f as u64);
    }
    if n != 9 || &b[..9] != b"sandboxed" {
        return 18;
    }
    0
}

fn main(args: Args) -> i32 {
    if args.get(1) == Some("child") {
        return child();
    }
    let (Some(root), Some(ro), Some(small)) = (args.get(1), args.get(2), args.get(3)) else {
        println!("usage: renametest <dir on DeSoFS> <read-only DeSoFS dir> <64-block DeSoFS dir>");
        return 2;
    };
    let work = format!("{}/rt", root);
    let p = |s: &str| format!("{}/{}", work, s);
    let mut n = 0;
    check!(n, mkdir(&work) == 0, "mkdir {}", work);

    // 1. Files: a new name, another directory, over an existing file (replaced in one step).
    check!(n, mkdir(&p("a")) == 0 && mkdir(&p("b")) == 0, "mkdir a, b");
    check!(n, put(&p("a/x"), b"x data") && put(&p("b/z"), b"old z"), "files");
    let r = rename(&p("a/x"), &p("a/y"));
    check!(n, r == 0 && gone(&p("a/x")) && get(&p("a/y")).as_deref() == Some(&b"x data"[..]), "rename a/x -> a/y: {}", strerror(r));
    let r = rename(&p("a/y"), &p("b/y"));
    check!(n, r == 0 && gone(&p("a/y")) && get(&p("b/y")).as_deref() == Some(&b"x data"[..]), "rename a/y -> b/y: {}", strerror(r));
    let r = rename(&p("b/y"), &p("b/z"));
    check!(n, r == 0 && gone(&p("b/y")) && get(&p("b/z")).as_deref() == Some(&b"x data"[..]), "rename b/y over b/z: {}", strerror(r));
    // 2. Directories: renamed with what is inside, over an empty directory.
    check!(n, put(&p("a/in"), b"inside") && mkdir(&p("e")) == 0, "a/in, e");
    let r = rename(&p("a"), &p("c"));
    check!(n, r == 0 && gone(&p("a")) && get(&p("c/in")).as_deref() == Some(&b"inside"[..]), "rename directory a -> c: {}", strerror(r));
    let r = rename(&p("c"), &p("e"));
    check!(n, r == 0 && gone(&p("c")) && get(&p("e/in")).as_deref() == Some(&b"inside"[..]), "rename directory c over empty e: {}", strerror(r));

    // 3. Every refusal with its code (nothing changes).
    check!(n, mkdir(&p("f")) == 0 && put(&p("f/g"), b"g") && mkdir(&p("e/sub")) == 0, "f/g, e/sub");
    let cases: [(&str, String, String, i64); 11] = [
        ("a file onto a directory", p("b/z"), p("e"), ERROR_IS_DIRECTORY),
        ("a directory onto a file", p("e"), p("b/z"), ERROR_NOT_DIRECTORY),
        ("onto a non-empty directory", p("e"), p("f"), ERROR_NOT_EMPTY),
        ("a directory into itself", p("e"), p("e/sub/inner"), ERROR_INVALID_ARGUMENT),
        ("no source", p("nothing"), p("b/q"), ERROR_NOT_FOUND),
        ("no target directory", p("b/z"), p("nodir/q"), ERROR_NOT_FOUND),
        ("a mount point", String::from(root), String::from("/renametest-moved"), ERROR_BUSY),
        ("/", String::from("/"), p("root"), ERROR_BUSY),
        ("two file systems", p("b/z"), String::from("/renametest-z"), ERROR_NOT_SUPPORTED),
        ("a sealed file", String::from("/etc/certs/roots"), String::from("/etc/certs/moved"), ERROR_NOT_PERMITTED),
        ("into /.deso", p("b/z"), format!("{}/.deso", root), ERROR_NOT_PERMITTED),
    ];
    for (what, from, to, want) in cases.iter() {
        let r = rename(from, to);
        check!(n, r == *want, "rename {} ({} -> {}): {} (want {})", what, from, to, error_name(r), error_name(*want));
    }
    check!(n, get(&p("b/z")).as_deref() == Some(&b"x data"[..]) && get(&p("e/in")).is_some() && get(&p("f/g")).is_some(), "the refusals changed something");
    let r = rename(&p("b/z"), &p("b/z"));
    check!(n, r == 0 && get(&p("b/z")).as_deref() == Some(&b"x data"[..]), "rename onto the same name: {}", strerror(r));
    check!(n, put("/renametest-ram-a", b"ram") && rename("/renametest-ram-a", "/renametest-ram-b") == ERROR_NOT_SUPPORTED && get("/renametest-ram-a").is_some(), "rename on the RAM file system must be ERROR_NOT_SUPPORTED");
    unlink("/renametest-ram-a");
    let rof = format!("{}/f", ro);
    let r = rename(&rof, &format!("{}/f2", ro));
    check!(n, r == ERROR_READ_ONLY && stat(&rof).is_ok(), "rename on a read-only volume: {}", error_name(r));
    let r = rename(&format!("{}/d", ro), &format!("{}/d2", ro));
    check!(n, r == ERROR_READ_ONLY, "rename of a directory on a read-only volume: {}", error_name(r));

    // 4. renameat: through handles, both need WRITE, nothing above a handle.
    let dh = dir_open(&work, O_READ | O_WRITE);
    check!(n, dh >= 3, "dir_open {}: {}", work, strerror(dh));
    let dh = dh as u64;
    let eh = dir_open(&p("e"), O_READ | O_WRITE);
    check!(n, eh >= 3, "dir_open e: {}", strerror(eh));
    let eh = eh as u64;
    let r = renameat(dh, "b/z", eh, "z2");
    check!(n, r == 0 && gone(&p("b/z")) && get(&p("e/z2")).as_deref() == Some(&b"x data"[..]), "renameat b/z -> e/z2 across two handles: {}", strerror(r));
    let ro_h = handle_dup(dh, R_READ | R_DUP);
    check!(n, ro_h >= 0, "handle_dup read-only");
    let ro_h = ro_h as u64;
    check!(n, renameat(ro_h, "f/g", dh, "g2") == ERROR_ACCESS_DENIED && renameat(dh, "f/g", ro_h, "g2") == ERROR_ACCESS_DENIED, "renameat with a handle without WRITE must be ERROR_ACCESS_DENIED (either one)");
    check!(n, renameat(eh, "z2", eh, "../outside") == ERROR_ACCESS_DENIED && renameat(eh, "../f/g", eh, "g3") == ERROR_ACCESS_DENIED, "renameat above a handle must be ERROR_ACCESS_DENIED");
    let fh = open(&p("f/g"), O_READ);
    check!(n, fh >= 0 && renameat(fh as u64, "x", dh, "y") == ERROR_INVALID_HANDLE, "renameat with a file handle must be ERROR_INVALID_HANDLE");
    if fh >= 0 {
        close(fh as u64);
    }
    close(ro_h);
    close(eh);

    // 5. A sandboxed child with only <dir>/box.
    check!(n, mkdir(&p("box")) == 0, "mkdir box");
    let bh = dir_open(&p("box"), O_READ | O_WRITE);
    check!(n, bh >= 3, "dir_open box");
    let pid = spawn_ex("/bin/renametest", &["renametest", "child"], &[(1, 1), (1, 2), (bh as u64, 4)], SPAWN_NO_FILES);
    check!(n, pid > 0, "spawn the sandboxed child: {}", strerror(pid));
    let w = wait(pid as u64, 0);
    check!(n, w == Ok((pid as u64, 0)), "the sandboxed child failed at step {:?}", w.map(|(_, c)| c));
    close(bh as u64);
    check!(n, get(&p("box/three")).as_deref() == Some(&b"one"[..]) && get(&p("box/atomic.txt")).as_deref() == Some(&b"sandboxed"[..]), "the child's files");

    // 6. write_atomic.
    let t = p("w.txt");
    check!(n, write_atomic(&t, b"first").is_ok() && get(&t).as_deref() == Some(&b"first"[..]), "write_atomic: a new file");
    check!(n, write_atomic(&t, b"second, longer").is_ok() && get(&t).as_deref() == Some(&b"second, longer"[..]), "write_atomic: replacing");
    check!(n, write_atomic(&t, b"").is_ok() && get(&t).map(|v| v.len()) == Some(0), "write_atomic: 0 B");
    let mib = pattern(1 << 20, 5);
    check!(n, write_atomic(&t, &mib).is_ok() && get(&t).as_deref() == Some(&mib[..]), "write_atomic: 1 MiB");
    check!(n, write_atomic(&p("e/sub/deep.txt"), b"deep").is_ok() && get(&p("e/sub/deep.txt")).as_deref() == Some(&b"deep"[..]), "write_atomic in a subdirectory");
    check!(n, write_atomic_at(dh, "e/sub/at.txt", b"through a handle").is_ok() && get(&p("e/sub/at.txt")).as_deref() == Some(&b"through a handle"[..]), "write_atomic_at");
    // The RAM file system: refused, nothing left, the target as it was.
    check!(n, put("/renametest-ram.txt", b"ram old"), "ram file");
    let r = write_atomic_report("/renametest-ram.txt", b"ram new");
    check!(n, r == Err(AtomicError { error: ERROR_NOT_SUPPORTED, temp_left: false }) && get("/renametest-ram.txt").as_deref() == Some(&b"ram old"[..]), "write_atomic on the RAM file system: {:?}", r);
    let mut left = Vec::new();
    temp_files("/", &mut left);
    check!(n, left.is_empty(), "temporary files after write_atomic on the RAM file system: {:?}", left);
    unlink("/renametest-ram.txt");

    // 7. mv: 8 MiB where a copy does not fit (only a rename can move it), then the time of a
    // rename of it, from the RAM file system (a copy), a refusal that is not "not supported".
    check!(n, put_pattern(&p("big"), 8 << 20, 9), "write 8 MiB");
    // A second copy does not fit: the test's own copy ends with exactly ERROR_NO_SPACE before
    // 8 MiB – twice, after the same commit, with the same number of bytes (the space came back).
    check!(n, anchor(&p(".anchor")), "the anchor commit");
    // The same shape of the working directory before both copies (FILE TEST checks only the
    // volume's root): its size (= blocks), its names, the size of big.
    let shape1 = (dir_state(&work), stat(&p("big")).map(|s| s.size).ok());
    let (e1, bytes1) = copy_until_error(&p("big"), &p("copy"));
    check!(n, e1 == ERROR_NO_SPACE && bytes1 > 0 && bytes1 < 8 << 20, "a copy of 8 MiB: {} after {} bytes (want ERROR_NO_SPACE after more than 0 and before 8 MiB)", error_name(e1), bytes1);
    check!(n, unlink(&p("copy")) == 0 && anchor(&p(".anchor")), "remove the partial copy");
    let shape2 = (dir_state(&work), stat(&p("big")).map(|s| s.size).ok());
    check!(n, shape1.0.is_some() && shape1 == shape2, "{} before the second copy {:?}, before the first {:?} (size, names; size of big)", work, shape2, shape1);
    let (e2, bytes2) = copy_until_error(&p("big"), &p("copy"));
    check!(n, e2 == ERROR_NO_SPACE && bytes2 == bytes1, "the same copy again: {} after {} bytes (the first: {} bytes)", error_name(e2), bytes2, bytes1);
    check!(n, unlink(&p("copy")) == 0 && anchor(&p(".anchor")), "remove the second partial copy");
    let cp = run("/bin/cp", &["cp", &p("big"), &p("copy")]);
    check!(n, cp != 0, "cp of 8 MiB fitted on the volume - the no-copy check needs a volume where it does not");
    unlink(&p("copy"));
    let code = run("/bin/mv", &["mv", &p("big"), &p("big2")]);
    check!(n, code == 0 && gone(&p("big")), "mv of 8 MiB on the same volume: exit {}", code);
    check!(n, is_pattern(&p("big2"), 8 << 20, 9), "the moved 8 MiB differ");
    let t0 = uptime_ms();
    let r = rename(&p("big2"), &p("big3"));
    let ms = uptime_ms() - t0;
    check!(n, r == 0 && ms < 50, "rename of 8 MiB: {} in {} ms (limit 50)", strerror(r), ms);
    check!(n, put("/renametest-src.txt", b"from the RAM file system"), "ram source");
    let code = run("/bin/mv", &["mv", "/renametest-src.txt", &p("moved.txt")]);
    check!(n, code == 0 && gone("/renametest-src.txt") && get(&p("moved.txt")).as_deref() == Some(&b"from the RAM file system"[..]), "mv from / to DeSoFS (a copy): exit {}", code);
    let code = run("/bin/mv", &["mv", &p("moved.txt"), &p("nodir/x")]);
    check!(n, code != 0 && get(&p("moved.txt")).is_some() && gone(&p("nodir")), "mv refused for another reason must fail without copying: exit {}", code);

    // 8. A full volume (64 blocks): rename and write_atomic refused, nothing changed, nothing
    // left behind.
    let q = |s: &str| format!("{}/{}", small, s);
    check!(n, put(&q("keep.txt"), b"keep") && mkdir(&q("e")) == 0, "keep.txt on the small volume");
    let fill = open(&q("fill"), O_WRITE | O_CREATE);
    check!(n, fill >= 0, "open fill");
    let chunk = pattern(4096, 7);
    let mut full = false;
    for _ in 0..1000 {
        let w = write(fill as u64, &chunk);
        if w == ERROR_NO_SPACE {
            full = true;
            break;
        }
        if w <= 0 {
            break;
        }
    }
    close(fill as u64);
    check!(n, full, "the 64-block volume did not fill up");
    let r = rename(&q("keep.txt"), &q("e/kept.txt"));
    check!(n, r == ERROR_NO_SPACE && get(&q("keep.txt")).as_deref() == Some(&b"keep"[..]) && gone(&q("e/kept.txt")), "rename on a full volume: {}", error_name(r));
    let r = write_atomic_report(&q("keep.txt"), b"new contents");
    check!(n, r == Err(AtomicError { error: ERROR_NO_SPACE, temp_left: false }) && get(&q("keep.txt")).as_deref() == Some(&b"keep"[..]), "write_atomic on a full volume: {:?}", r);
    let mut left = Vec::new();
    temp_files(small, &mut left);
    check!(n, left.is_empty(), "temporary files left on the full volume: {:?}", left);
    check!(n, unlink(&q("fill")) == 0 && unlink(&q("keep.txt")) == 0 && unlink(&q("e")) == 0, "clean the small volume");
    let mut left = Vec::new();
    temp_files(root, &mut left);
    check!(n, left.is_empty(), "temporary files left on the volume: {:?}", left);
    close(dh);
    check!(n, remove_tree(&work), "remove {} whole", work);
    println!(
        "renametest: {} checks OK (files, directories, replace, 11 refusals with their codes, the RAM file system, a read-only volume, a full volume; renameat with two handles and without WRITE; a sandboxed child; write_atomic new / replace / 0 B / 1 MiB / subdirectory / handle, refused on the RAM file system, the first error on a full volume; mv of 8 MiB without a copy (a copy ends with no space after {} bytes, twice the same), from / with a copy) rename_8mib_ms={}",
        n, bytes1, ms
    );
    0
}
