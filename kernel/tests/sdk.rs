// SDK TEST – a program built outside the repository with the SDK (sdk/deso-build.sh, from a
// copy of sdk/ alone – tests/sdk-test.sh) on a running system: QEMU hands the file over in the
// fw_cfg file `opt/deso/sdkprog`; it must carry the note of this system's ABI, the shell copies it to
// /disk/bin (a DeSoFS volume on the virtio disk) and runs it by name with two arguments, as a
// user would after copying it from a stick (1/3).  Then compat10, built with the frozen SDK of
// ABI 1.0 (sdk/compat/abi-1.0, fw_cfg `opt/deso/compatprog`), runs from /disk/bin through the
// real init with the network card – what a 1.0 program relies on still holds (2/3).  Two programs
// from the window template built with the SDK (desogui, fw_cfg `opt/deso/guiprog` and
// `opt/deso/guiprog2`) run from /disk/bin under `init testgui` (init starts windowd): two
// windows on the desktop at once, the second's first frame on the screen (3/3).

use alloc::string::String;
use alloc::vec::Vec;

use crate::userspace::elf_loader::abi_of;
use crate::userspace::*;
use crate::{sched, serial_println};
use crate::time::ticks;

fn wait_for(ms: u64, cond: impl Fn() -> bool) -> bool {
    let end = ticks() + ms;
    while !cond() {
        if ticks() > end {
            return false;
        }
        crate::time::sleep_ms(5);
    }
    true
}

pub fn sdk(name: &str) {
    serial_println!("[SDK TEST] Starting: {} built with the SDK outside the repository...", name);
    crate::selftest::begin();
    let l = match run(name) {
        Ok(l) => l,
        Err(e) => {
            serial_println!("[SDK TEST] FAIL: {}", e);
            return;
        }
    };
    serial_println!("[SDK TEST] 1/3 {} PASS", l);
    match compat() {
        Ok(l) => serial_println!("[SDK TEST] 2/3 {} PASS", l),
        Err(e) => {
            serial_println!("[SDK TEST] FAIL: {}", e);
            return;
        }
    }
    match window() {
        Ok(l) => {
            serial_println!("[SDK TEST] 3/3 {} PASS", l);
            crate::selftest::pass();
        }
        Err(e) => serial_println!("[SDK TEST] FAIL: {}", e),
    }
}

/// Two window programs built with the SDK from the window template (fw_cfg `opt/deso/guiprog`
/// and `opt/deso/guiprog2`), both on /disk/bin, run by name by the shell under `init testgui`:
/// `sdkwindow` in the background (it stays until windowd ends), `sdkwindow2 --once` while it is
/// there – two programs, two windows on the desktop at once; then `kill gui` ends windowd and
/// `sdkwindow` notices it.  The order of their lines proves the two windows overlapped.
fn window() -> Result<String, String> {
    let (maj, min) = (crate::userspace::elf_loader::ABI_MAJOR, crate::userspace::elf_loader::ABI_MINOR);
    let mut sizes = [0usize; 2];
    for (i, (key, name)) in [(&b"opt/deso/guiprog"[..], "sdkwindow"), (&b"opt/deso/guiprog2"[..], "sdkwindow2")].iter().enumerate() {
        let prog = crate::selftest::fw_cfg_file(key, 8 << 20).ok_or_else(|| alloc::format!("no fw_cfg file {} (or over 8 MiB)", String::from_utf8_lossy(key)))?;
        if abi_of(&prog) != Ok((maj, min)) {
            return Err(alloc::format!("{}: not an ABI {}.{} program ({:?})", name, maj, min, abi_of(&prog)));
        }
        let path = alloc::format!("/disk/bin/{}", name);
        crate::fs::write_file(&path, &prog).map_err(|e| alloc::format!("{}: {}", path, e))?;
        sizes[i] = prog.len();
    }
    let script = "sdkwindow &\nsleep 1000\nsdkwindow2 --once\nkill gui\nwait\n";
    let opts = SpawnOptions { stdin: Some(Vec::from(script.as_bytes())), capture: true, hw_root: true, sysctl: true, input: true, blk: true, settime: true, screen: true, ..SpawnOptions::default() };
    let id = exec("/bin/init", &["init", "testgui", "/bin/sh"], "/", &opts).map_err(|_| String::from("cannot start /bin/init"))?;
    if !wait_for(90_000, || sched::task_info(id).is_none()) {
        let _ = sched::request_exit(id);
        return Err(String::from("init testgui /bin/sh (two window programs) did not finish"));
    }
    let kind = exit_info(id).map(|e| e.kind);
    let out = String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned();
    let at = |t: &str| out.find(t);
    let first = at("sdkwindow: window ");
    let second = at("sdkwindow2: window ");
    let done = at("sdkwindow2: frame on the screen - done");
    let ended = at("sdkwindow: the window service ended");
    let ordered = matches!((first, second, done, ended), (Some(a), Some(b), Some(c), Some(d)) if a < b && b < c && c < d);
    let made = |p: Option<usize>| p.and_then(|i| out[i..].lines().next()).unwrap_or("").trim();
    if kind != Some(ExitKind::Exit(0)) || !ordered || !out.contains("(desogui ") {
        return Err(alloc::format!("two window programs via init testgui: {:?} {:?}", kind, out.trim()));
    }
    Ok(alloc::format!(
        "two programs from the window template ({} B and {} B, desogui) from /disk/bin, at once: {:?} and {:?} (its first frame on the screen, exit 0), then the first noticed windowd end",
        sizes[0],
        sizes[1],
        made(first),
        made(second)
    ))
}

/// Test 6: compat10, built with the frozen SDK of ABI 1.0 (sdk/compat/abi-1.0) – fw_cfg file
/// `opt/deso/compatprog` – run from /disk/bin through the real init with the network card.
fn compat() -> Result<String, String> {
    let prog = crate::selftest::fw_cfg_file(b"opt/deso/compatprog", 8 << 20).ok_or_else(|| String::from("no fw_cfg file opt/deso/compatprog (or over 8 MiB)"))?;
    if abi_of(&prog) != Ok((1, 0)) {
        return Err(alloc::format!("compat10: not an ABI 1.0 program ({:?})", abi_of(&prog)));
    }
    crate::fs::write_file("/disk/bin/compat10", &prog).map_err(|e| alloc::format!("/disk/bin/compat10: {}", e))?;
    let opts = SpawnOptions { stdin: Some(Vec::new()), capture: true, hw_root: true, sysctl: true, input: true, blk: true, ..SpawnOptions::default() };
    let id = exec("/bin/init", &["init", "test", "/disk/bin/compat10"], "/", &opts).map_err(|_| String::from("cannot start /bin/init"))?;
    if !wait_for(120_000, || sched::task_info(id).is_none()) {
        let _ = sched::request_exit(id);
        return Err(String::from("init test /disk/bin/compat10 did not finish"));
    }
    let kind = exit_info(id).map(|e| e.kind);
    let out = String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned();
    let line = out.lines().find(|l| l.starts_with("compat10:")).unwrap_or("").trim();
    if kind != Some(ExitKind::Exit(0)) || !line.contains("checks OK") {
        return Err(alloc::format!("compat10 via init: {:?} {:?}", kind, out.trim()));
    }
    Ok(alloc::format!("{} B, built with the frozen SDK of ABI 1.0, run from /disk/bin through init: {}", prog.len(), line))
}

fn run(name: &str) -> Result<String, String> {
    if name.is_empty() {
        return Err(String::from("bad phase (expected \"sdk <name>\")"));
    }
    let prog = crate::selftest::fw_cfg_file(b"opt/deso/sdkprog", 8 << 20).ok_or_else(|| String::from("no fw_cfg file opt/deso/sdkprog (or over 8 MiB)"))?;
    // Built with today's SDK: the note of this system's ABI.
    let (maj, min) = (crate::userspace::elf_loader::ABI_MAJOR, crate::userspace::elf_loader::ABI_MINOR);
    if abi_of(&prog) != Ok((maj, min)) || !prog.windows(5).any(|w| w == b"DeSo\0") {
        return Err(alloc::format!("{}: not an ABI {}.{} program with the note ({:?})", name, maj, min, abi_of(&prog)));
    }
    if !wait_for(10_000, || crate::fs::mounted_disk("/disk").is_some()) || crate::fs::is_read_only("/disk/x") {
        return Err(String::from("/disk is not a read-write volume"));
    }
    // Where a user would have it after plugging in a stick: a file outside /disk/bin.
    let staged = alloc::format!("/{}.new", name);
    crate::fs::write_file(&staged, &prog).map_err(|e| alloc::format!("{}: {}", staged, e))?;
    let script = alloc::format!("mkdir /disk/bin\ncp {staged} /disk/bin/{name}\n{name} first second\nhelp\n");
    let opts = SpawnOptions { stdin: Some(script.into_bytes()), capture: true, ..SpawnOptions::default() };
    let id = exec("/bin/sh", &["sh"], "/", &opts).map_err(|_| String::from("cannot start /bin/sh"))?;
    if !wait_for(20_000, || sched::task_info(id).is_none()) {
        let _ = sched::request_exit(id);
        return Err(String::from("the shell did not finish"));
    }
    let out = String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned();
    let _ = crate::fs::remove(&staged);
    let hello = alloc::format!("Hello from {}, built with the DeSo OS SDK (ABI {}.{})", name, maj, min);
    let lines: Vec<&str> = out.lines().collect();
    let ok = lines.iter().any(|l| l.starts_with(&hello))
        && lines.iter().any(|l| l.trim() == "argument 1: first")
        && lines.iter().any(|l| l.trim() == "argument 2: second");
    if !ok {
        return Err(alloc::format!("the program's output: {:?}", out));
    }
    let on_disk = crate::fs::read_file(&alloc::format!("/disk/bin/{}", name)).map_err(|e| alloc::format!("/disk/bin/{}: {}", name, e))?;
    if on_disk != prog {
        return Err(String::from("/disk/bin holds other bytes than the program"));
    }
    if !lines.iter().any(|l| l.contains("Programs from the disk") && l.contains(name)) && !out.contains(&alloc::format!("  {}", name)) {
        return Err(alloc::format!("help does not list {} among the programs from the disk", name));
    }
    Ok(alloc::format!("{} ({} B, ABI {}.{} note): copied to /disk/bin by the shell, run by name with 2 arguments, listed by help", name, prog.len(), maj, min))
}
