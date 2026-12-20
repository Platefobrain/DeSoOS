// Self-tests – housekeeping (IST, 4 KiB MMIO), the process family
// (spawn/wait/zombies/orphans), user-space shell (selftest build only, --cfg selftest).

use alloc::string::String;

use crate::userspace::*;
use crate::sched::{self, TaskId};
use crate::serial_println;
use crate::memory::{page_flags, phys_to_virt, translate};
use crate::time::ticks;

macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            serial_println!("[INIT TEST] FAIL: {}", format_args!($($msg)*));
            procs::set_init_pid(0);
            return;
        }
    };
}

fn wait_for(ms: u64, cond: impl Fn() -> bool) -> bool {
    let end = ticks() + ms;
    while !cond() {
        if ticks() > end {
            return false;
        }
        crate::time::sleep_ms(1);
    }
    true
}

/// Process from /bin (input from a buffer, output captured).
fn start(path: &str, args: &[&str], stdin: &[u8]) -> Option<TaskId> {
    let opts = SpawnOptions { stdin: Some(stdin.to_vec()), capture: true, ..SpawnOptions::default() };
    exec(path, args, "/", &opts).ok()
}

/// Waits for the process to end; (how it ended, output).
fn finish(id: TaskId, ms: u64) -> Option<(ExitKind, String)> {
    if !wait_for(ms, || sched::task_info(id).is_none()) {
        let _ = sched::request_exit(id);
        return None;
    }
    let kind = exit_info(id)?.kind;
    Some((kind, String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned()))
}

fn task_named(name: &str) -> Option<sched::TaskInfo> {
    sched::tasks().into_iter().find(|t| t.name == name)
}

pub fn self_test() {
    use crate::arch::x86_64::gdt;
    serial_println!("[INIT TEST] Starting init / process family / user shell tests...");
    crate::selftest::begin();
    let frames = crate::selftest::settled_free_frames();
    let heap_mapped = crate::memory::heap::mapped_bytes();

    // 1. IST stacks with guard pages.
    for ist in 1..=5u8 {
        let top = gdt::ist_top(ist);
        let bottom = top - crate::sched::stack::STACK_SIZE;
        check!(top >= crate::sched::stack::TASK_STACKS_BASE, "IST {} top {:#x} not in guarded slots", ist, top);
        check!(translate(top - 8).is_some(), "IST {} top not mapped", ist);
        check!(translate(bottom - 4096).is_none(), "IST {} has no guard page under {:#x}", ist, bottom);
        check!(gdt::on_ist_stack(top - 8), "on_ist_stack({:#x}) = false", top - 8);
    }
    let rsp: u64;
    unsafe { core::arch::asm!("mov {}, rsp", out(reg) rsp) };
    check!(!gdt::on_ist_stack(rsp), "task stack {:#x} reported as IST", rsp);
    serial_println!("[INIT TEST] 1/10 IST stacks in guarded slots, schedule() guard PASS");

    // 2. Splitting a 2 MiB direct-map page into 4 KiB pages (map_mmio with RAM next to it).
    let frame = crate::memory::alloc_frame();
    check!(frame.is_some(), "no frame");
    let frame = frame.unwrap();
    let base = frame & !0x1f_ffff;
    let before = page_flags(phys_to_virt(base));
    check!(crate::memory::split_direct_map_huge(frame), "split failed");
    let mut ok = true;
    for i in 0..512u64 {
        let pa = base + i * 4096;
        if translate(phys_to_virt(pa)) != Some(pa) {
            ok = false;
        }
    }
    check!(ok, "translation changed after split");
    let after = page_flags(phys_to_virt(frame)).unwrap_or(0);
    check!(after & (1 << 7) == 0, "still a 2 MiB page after split (flags {:#x})", after);
    check!(
        before.map(|b| b & 0x8000_0000_0000_001f) == Some(after & 0x8000_0000_0000_001f),
        "flags {:?} -> {:#x}", before, after
    );
    check!(crate::memory::split_direct_map_huge(frame), "second split should be a no-op");
    check!(crate::memory::map_mmio(frame, 4096).is_none(), "map_mmio accepted RAM");
    crate::memory::free_frame(frame);
    serial_println!("[INIT TEST] 2/10 direct map 2 MiB -> 4 KiB split (map_mmio) PASS");

    // 3. Foreground stack (Ctrl+C terminates the topmost process).
    crate::console::push_foreground(1001);
    crate::console::push_foreground(1002);
    check!(crate::console::top_foreground() == 1002, "top {}", crate::console::top_foreground());
    crate::console::remove_foreground(1002);
    check!(crate::console::top_foreground() == 1001, "top after remove {}", crate::console::top_foreground());
    crate::console::remove_foreground(1001);
    check!(crate::console::top_foreground() == 0, "stack not empty");
    serial_println!("[INIT TEST] 3/10 foreground stack (Ctrl+C target) PASS");

    // 4. User-space shell: builtins, programs, redirections, line editing.
    let script: &[u8] = b"echo hello world\n\
pwd\n\
cd /bin\n\
pwd\n\
cd /nope\n\
cd /\n\
mkdir /m16\n\
touch /m16/a\n\
echo text > /m16/b\n\
echo more >> /m16/b\n\
cat /m16/b\n\
ls /m16\n\
cp /m16/b /m16/c\n\
cat < /m16/c\n\
rm /m16/a\n\
stat /m16/a\n\
nosuchcmd\n\
args \"one two\" three\n\
echo abc\x1b[D\x1b[DX\n\
\x1b[A\n\
ver\n\
uptime > /m16/up\n\
stat /m16/up\n\
mkfs 0\n\
k mem\n\
disk read 0 0\n\
reboot\n\
lspci -x\n\
kill 1\n\
kill net0\n";
    // A command wider than the screen: shown scrolled while typed, printed whole after Enter.
    let long = "0123456789".repeat(30);
    let mut full = script.to_vec();
    full.extend_from_slice(alloc::format!("echo {}\nexit 7\n", long).as_bytes());
    let script: &[u8] = &full;
    let sh = start("/bin/sh", &["sh"], script);
    check!(sh.is_some(), "cannot start /bin/sh");
    let r = finish(sh.unwrap(), 20_000);
    check!(r.is_some(), "sh timeout");
    let (kind, out) = r.unwrap();
    let expect = [
        "hello world\n",
        "\n/\n",
        "\n/bin\n",
        "cd: /nope: not found",
        "text\nmore\n",
        "a\n",
        "stat: /m16/a: not found",
        "sh: nosuchcmd: command not found",
        "argc = 3\nargv[0] = args\nargv[1] = one two\nargv[2] = three\n",
        "\naXbc\n",
        "DeSo OS v",
        "/m16/up: file,",
        "kill: 1: no such process",
        "kill: net0: not a number (services need the shell started by init)",
        "sh: mkfs: command not found",
        "sh: k: only in the kernel emergency shell",
        "disk: only the list here",
        "reboot: not allowed - this shell has no system control handle",
        "lspci: unsupported arguments",
    ];
    for e in expect {
        check!(out.contains(e), "sh output lacks {:?}:\n{}", e, out);
    }
    check!(out.matches("\naXbc\n").count() == 2, "history (Up) did not repeat the line:\n{}", out);
    check!(out.contains(&alloc::format!("$ echo {}\x1b[K\n{}\n", long, long)), "a long command is not shown whole after Enter:\n{}", out);
    check!(kind == ExitKind::Exit(7), "sh ended with {:?}", kind);
    check!(crate::fs::read_file("/m16/c").ok().as_deref() == Some(b"text\nmore\n".as_slice()), "cp content");
    serial_println!("[INIT TEST] 4/10 user shell: builtins, /bin programs, > >> <, quotes, line editing (a command wider than the screen shown whole after Enter), sysinfo, kernel-only commands / reboot refused PASS");

    // 5. No zombies: the shell collected the status of every child.
    check!(procs::zombies().is_empty(), "zombies left: {:?}", procs::zombies());
    serial_println!("[INIT TEST] 5/10 no zombies after the shell PASS");

    // 6. Orphan without init: the child of a terminating process is reparented to the kernel.
    let sh = start("/bin/sh", &["sh", "-c", "sleep", "400", "&"], b"");
    check!(sh.is_some(), "cannot start sh -c");
    let sh = sh.unwrap();
    let r = finish(sh, 5_000);
    check!(matches!(r, Some((ExitKind::Exit(0), _))), "sh -c: {:?}", r);
    let orphan = task_named("sleep");
    check!(orphan.is_some(), "background sleep not running");
    let orphan = orphan.unwrap();
    check!(orphan.ppid == 0, "orphan ppid {} (want 0 = kernel)", orphan.ppid);
    check!(finish(orphan.id, 2_000).is_some(), "orphan did not end");
    check!(procs::zombies().is_empty(), "orphan left a zombie");
    serial_println!("[INIT TEST] 6/10 orphan without init goes to the kernel PASS");

    // 7. Orphan with init: the "init" process (shell) gets the grandchild and reaps it.
    // "sleep 200" at the start: set_init_pid is called only after the shell starts –
    // without a little slack the inner `sh -c` could finish earlier
    // and the orphan went to the kernel (processes start without the BKL, so faster).
    let init = start("/bin/sh", &["sh"], b"sleep 200\nsh -c \"sleep 300 &\"\nwait\nexit 3\n");
    check!(init.is_some(), "cannot start init shell");
    let init = init.unwrap();
    procs::set_init_pid(init);
    let adopted = wait_for(3_000, || task_named("sleep").map(|t| t.ppid) == Some(init));
    check!(adopted, "sleep not adopted by init {} ({:?})", init, task_named("sleep").map(|t| t.ppid));
    check!(syscalls::sys_kill(0, init) == Err(syscalls::ERROR_NOT_PERMITTED), "kill(init) allowed");
    let r = finish(init, 5_000);
    procs::set_init_pid(0);
    check!(matches!(r, Some((ExitKind::Exit(3), _))), "init shell: {:?}", r);
    check!(task_named("sleep").is_none(), "adopted sleep still running");
    check!(procs::zombies().is_empty(), "zombies after init: {:?}", procs::zombies());
    serial_println!("[INIT TEST] 7/10 orphan adopted and reaped by init, kill(init) = ERROR_NOT_PERMITTED PASS");

    // 8. Ctrl+C (kill) of the foreground program ends the program, not the shell.
    let sh = start("/bin/sh", &["sh"], b"primes 50000000\necho after\n");
    check!(sh.is_some(), "cannot start sh");
    let sh = sh.unwrap();
    check!(wait_for(3_000, || task_named("primes").is_some()), "primes did not start");
    // The shell registers the foreground child right AFTER creating
    // the task – another CPU may see "primes" a moment earlier (seen on real hardware:
    // "foreground 0 is not primes").  We wait for both conditions.
    wait_for(3_000, || crate::console::top_foreground() == task_named("primes").map(|t| t.id).unwrap_or(0));
    let fg = crate::console::top_foreground();
    check!(fg == task_named("primes").map(|t| t.id).unwrap_or(0), "foreground {} is not primes", fg);
    check!(crate::console::interrupt_foreground(), "Ctrl+C found no foreground process");
    let r = finish(sh, 5_000);
    check!(matches!(&r, Some((ExitKind::Exit(0), o)) if o.contains("after\n")), "shell after Ctrl+C: {:?}", r);
    check!(crate::console::top_foreground() == 0, "foreground stack not empty");
    serial_println!("[INIT TEST] 8/10 Ctrl+C ends the foreground program, the shell continues PASS");

    // 9. `desofs` from the user shell (sysctl behind the SYSCTL handle) and busy mounts –
    // /bin/dsfstest gets the SYSCTL handle as init does; a RAM disk of 1 MiB.
    if let Err(e) = desofs_in_user_shell() {
        check!(false, "{}", e);
    }
    serial_println!("[INIT TEST] 9/10 desofs in the user shell: refused without the SYSCTL handle (raw sysctl with a missing number, the console, a pipe, a directory handle; sh without it; a shell's child shell), 'yes' checked by the kernel, the whole disk's SHA-256 unchanged; format / info / mount / check / repair through sh; unmount and format refused while an open file, an open directory, another process's current directory or a child's inherited file uses the mount, allowed once let go (closed or killed); the caller's own current directory does not block it and ends in /; a bad output handle (missing, no WRITE, not an output) refused before the action; an unmount while chdir holds its pin but has not finished refused; 'already mounted', 'counted N'; output at most 64 KiB including the truncation line PASS");

    // 10. Cleanup: files and frames.  Heap frames (the heap grows when loading
    // a program and returns pages only from the end) and the PT table from test 2 are not
    // a leak – we count them separately.
    for f in ["/m16/b", "/m16/c", "/m16/up"] {
        let _ = crate::fs::remove(f);
    }
    let _ = crate::fs::remove("/m16");
    let accounted = || {
        let heap_growth = (crate::memory::heap::mapped_bytes().saturating_sub(heap_mapped) / 4096) as u64;
        crate::sched::stack::free_frames_flushed() + heap_growth + 1 // +1: PT table after splitting the 2 MiB page
    };
    let back = wait_for(1_000, || {
        sched::reap();
        accounted() >= frames
    });
    check!(back, "frames leaked ({} -> {} incl. heap growth)", frames, accounted());
    serial_println!("[INIT TEST] 10/10 no frame leak PASS");
    crate::selftest::pass();
    serial_println!("[INIT TEST] All init / process / shell tests passed");
}

/// Step 9 – see self_test.
fn desofs_in_user_shell() -> Result<(), String> {
    use crate::shell::{sysctl, Capped, SYSCTL_DESOFS_FORMAT, SYSCTL_YES};
    use core::fmt::Write;
    let sum = |d: usize| {
        let mut v = alloc::vec![0u8; 1024 * 1024];
        let _ = crate::block::read(d, 0, &mut v);
        crate::fs::desofs::sha256(&v)
    };
    // The output limit: cut with a line that says how much is missing.
    let mut c = Capped::new(100);
    let _ = c.write_str(&"x".repeat(60));
    let _ = c.write_str(&"y".repeat(60));
    let _ = c.write_str("z");
    let t = c.finish();
    // 121 bytes into 100: the text is cut so that the line about it fits inside the limit too.
    if t != alloc::format!("{}\n... output truncated: 86 bytes more\n", "x".repeat(35)) || t.len() > 100 {
        return Err(alloc::format!("output limit: {:?}", t));
    }

    let d = crate::block::register(alloc::boxed::Box::new(crate::block::RamDisk::new("dsfu", 2048))).unwrap_or(usize::MAX);
    let r = (|| -> Result<(), String> {
        // A pattern, so that "unchanged" means something.
        let pattern: alloc::vec::Vec<u8> = (0..1024 * 1024u32).map(|i| (i * 7 + i / 4096) as u8).collect();
        crate::block::write(d, 0, &pattern).map_err(|e| alloc::format!("write pattern: {:?}", e))?;
        let before = sum(d);
        // "yes" is checked in the kernel: without it format only describes.
        let mut cwd = String::from("/");
        let t = sysctl(SYSCTL_DESOFS_FORMAT, d as u64, None, &mut cwd, &mut |_| {}).unwrap_or_default();
        if !t.contains("To continue type") || sum(d) != before {
            return Err(alloc::format!("format without yes: {:?}, disk changed: {}", t, sum(d) != before));
        }
        if sysctl(SYSCTL_DESOFS_FORMAT, d as u64 | SYSCTL_YES << 1, None, &mut cwd, &mut |_| {}).is_some() {
            return Err(String::from("format with an unknown bit accepted"));
        }
        let run = |mode: &str| -> Result<String, String> {
            let opts = SpawnOptions { stdin: Some(alloc::vec::Vec::new()), capture: true, sysctl: true, ..SpawnOptions::default() };
            let ds = alloc::format!("{}", d);
            let id = exec("/bin/dsfstest", &["dsfstest", mode, &ds], "/", &opts).map_err(|e| alloc::format!("exec dsfstest: {:?}", e))?;
            let (kind, out) = finish(id, 60_000).ok_or_else(|| alloc::format!("dsfstest {} timeout", mode))?;
            if kind != ExitKind::Exit(0) || !out.contains("checks OK") {
                return Err(alloc::format!("dsfstest {}: {:?} {}", mode, kind, out.trim()));
            }
            Ok(String::from(out.trim()))
        };
        let out = run("refuse")?;
        if sum(d) != before {
            return Err(alloc::format!("the disk changed during the refusals ({})", out));
        }
        run("work")?;
        // chdir against unmount: chdir stops after taking its pin and before checking the
        // directory (test hook); an unmount in that window must be refused.
        let t = sysctl(crate::shell::SYSCTL_DESOFS_MOUNT, d as u64, None, &mut cwd, &mut |_| {}).unwrap_or_default();
        if !t.contains("mounted at /desofs") {
            return Err(alloc::format!("mount for the chdir race: {:?}", t));
        }
        crate::userspace::syscalls::chdir_pause::arm("/desofs");
        let sh = start("/bin/sh", &["sh", "-c", "cd", "/desofs"], b"");
        let reached = wait_for(10_000, crate::userspace::syscalls::chdir_pause::reached);
        let during = crate::fs::unmount("/desofs");
        crate::userspace::syscalls::chdir_pause::release();
        let ended = sh.and_then(|id| finish(id, 10_000));
        if !reached || !matches!(during, Err(crate::fs::FsError::InUse(1))) || ended.is_none() {
            return Err(alloc::format!("chdir race: paused {}, unmount during the chdir {:?} (must be in use), sh {:?}", reached, during, ended));
        }
        crate::fs::unmount("/desofs").map_err(|e| alloc::format!("unmount after the chdir: {}", e))?;
        if !crate::fs::mounts_of_disk(d).is_empty() || crate::fs::mount_users("/desofs").is_some() {
            return Err(String::from("something still mounted after dsfstest work"));
        }
        if !matches!(crate::fs::desofs::probe(d).state, crate::fs::desofs::State::ReadWrite) {
            return Err(String::from("the disk is not a sound DeSoFS volume after dsfstest work"));
        }
        Ok(())
    })();
    let _ = crate::fs::unmount("/desofs");
    crate::block::remove(d);
    r
}
