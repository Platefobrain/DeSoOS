// IPC self-tests – handles with rights, channels, shared memory
// (only in builds with --cfg selftest).  The tests run in programs from /bin
// (real syscalls from ring 3); the kernel checks the exit code and output.

use alloc::string::String;

use crate::userspace::*;
use crate::{sched, serial_println};
use crate::time::ticks;

macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            serial_println!("[IPC TEST] FAIL: {}", format_args!($($msg)*));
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

/// Program from /bin with captured output; (how it terminated, output).
fn run(path: &str, args: &[&str], ms: u64) -> Option<(ExitKind, String)> {
    let opts = SpawnOptions { stdin: Some(alloc::vec::Vec::new()), capture: true, ..SpawnOptions::default() };
    let id = exec(path, args, "/", &opts).ok()?;
    if !wait_for(ms, || sched::task_info(id).is_none()) {
        let _ = sched::request_exit(id);
        return None;
    }
    let kind = exit_info(id)?.kind;
    Some((kind, String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned()))
}

pub fn self_test() {
    serial_println!("[IPC TEST] Starting IPC tests (handles, channels, shared memory)...");
    crate::selftest::begin();
    let frames0 = crate::selftest::settled_free_frames();
    // The heap returns pages lazily (as in NET TEST) – its growth is not a leak: its pages
    // (it grows by 128 KiB at a time) and the page-table pages that map them (one per 2 MiB).
    let heap0 = crate::memory::heap::mapped_bytes() as u64;

    // 1. Handles with rights – handle_dup only reduces, read / write
    // without the right = ERROR_ACCESS_DENIED, copies without DUP = ERROR_ACCESS_DENIED, the child inherits rights,
    // limit 64.
    let r = run("/bin/handletest", &["handletest"], 10_000);
    check!(r.is_some(), "handletest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "handletest: {:?} {:?}", kind, out.trim());
    serial_println!("[IPC TEST] 1/5 handle rights: reduce only, ERROR_ACCESS_DENIED without the right, inherited by a child, 64 per process, dcp view follows every change, only own and children: {} PASS", out.trim());

    // 2. Channels – both ends, sender from the kernel, ERROR_WOULD_BLOCK, ERROR_MESSAGE_TOO_LARGE,
    // SEND / RECV rights, ERROR_CLOSED after close, ping-pong with a child, kill
    // of a child waiting in recv.
    let r = run("/bin/chantest", &["chantest"], 60_000);
    check!(r.is_some(), "chantest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "chantest: {:?} {:?}", kind, out.trim());
    serial_println!("[IPC TEST] 2/5 channels: both ways, sender from the kernel, ERROR_WOULD_BLOCK, ERROR_MESSAGE_TOO_LARGE, rights, ERROR_CLOSED, kill while waiting: {} PASS", out.trim());

    // 3. Handles in messages (transfer, rights, TRANSFER, own
    // channel, ERROR_MESSAGE_TOO_LARGE / ERROR_TOO_MANY_HANDLES without loss), release from a closed queue,
    // spawn_ex – a child with a single handle receives a file over the channel.
    let live0 = crate::userspace::channel::LIVE_CHANNELS.load(core::sync::atomic::Ordering::Relaxed);
    let r = run("/bin/xfertest", &["xfertest"], 20_000);
    check!(r.is_some(), "xfertest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "xfertest: {:?} {:?}", kind, out.trim());
    // All channels from the test (including those in in-flight messages) are freed.
    let live = || crate::userspace::channel::LIVE_CHANNELS.load(core::sync::atomic::Ordering::Relaxed);
    check!(wait_for(2_000, || live() <= live0), "channels leaked: {} live before xfertest, {} after", live0, live());
    serial_println!("[IPC TEST] 3/5 handles in messages + spawn_ex: moved with rights, TRANSFER, own channel refused, nothing lost on ERROR_MESSAGE_TOO_LARGE / ERROR_TOO_MANY_HANDLES, child with one handle, no channel cycles (ERROR_BUSY), no channel leaked: {} PASS", out.trim());

    // 4. Shared memory – two mappings and two processes on the same
    // pages, data + doorbell over a channel, read-only, NX,
    // munmap as a whole, the object lives as long as it is mapped.
    let r = run("/bin/shmtest", &["shmtest"], 30_000);
    check!(r.is_some(), "shmtest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "shmtest: {:?} {:?}", kind, out.trim());
    serial_println!("[IPC TEST] 4/5 shared memory: same pages in 2 mappings / 2 processes, doorbell over a channel, read-only, NX, whole munmap, lives while mapped: {} PASS", out.trim());

    // 5. Stress task (ipcload: shm + doorbell, kill of a child while
    // waiting), demo (ipcdemo) and measurement (ipcbench – result in the log).
    let r = run("/bin/ipcload", &["ipcload"], 30_000);
    check!(r.is_some(), "ipcload did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("ipcload: OK"), "ipcload: {:?} {:?}", kind, out.trim());
    let r = run("/bin/ipcdemo", &["ipcdemo"], 10_000);
    check!(r.is_some(), "ipcdemo did not finish");
    let (kind, demo) = r.unwrap();
    check!(
        kind == ExitKind::Exit(0) && demo.contains("CZESC Z DESO") && demo.contains("we wspolnej pamieci"),
        "ipcdemo: {:?} {:?}",
        kind,
        demo.trim()
    );
    let r = run("/bin/ipcbench", &["ipcbench"], 120_000);
    check!(r.is_some(), "ipcbench did not finish");
    let (kind, bench) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && bench.contains("ipcbench-result"), "ipcbench: {:?} {:?}", kind, bench.trim());
    let human = bench.lines().find(|l| l.starts_with("ipcbench: ")).unwrap_or("");
    serial_println!("[IPC TEST] 5/5 stress job (ipcload), demo (ipcdemo), benchmark: {} PASS", human);

    crate::sched::reap();
    let heap = || {
        let pages = (crate::memory::heap::mapped_bytes() as u64).saturating_sub(heap0) / 4096;
        pages + pages.div_ceil(512)
    };
    check!(
        wait_for(2_000, || {
            crate::sched::reap();
            crate::sched::stack::free_frames_flushed() + heap() >= frames0
        }),
        "frames leaked ({} -> {}, heap +{} pages)",
        frames0,
        crate::sched::stack::free_frames_flushed(),
        heap()
    );
    crate::selftest::pass();
}
