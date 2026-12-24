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
    // Without the BKL, as chan_send / close run from programs: chan-xfer (a SpinLock) must
    // never be taken both with and without it.
    let drain = crate::sched::bkl::unlocked(drain_case);
    check!(drain.is_ok(), "closing a full queue: {}", drain.as_ref().err().map(String::as_str).unwrap_or(""));
    serial_println!("[IPC TEST] 3/5 handles in messages + spawn_ex: moved with rights, TRANSFER, own channel refused, nothing lost on ERROR_MESSAGE_TOO_LARGE / ERROR_TOO_MANY_HANDLES, child with one handle, no channel cycles (ERROR_BUSY), no channel leaked: {}; {} PASS", out.trim(), drain.unwrap_or_default());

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

/// IPC TEST 3/5, closing a full queue: a channel end with QUEUE_MAX messages of 16 B … 4 KiB
/// waiting (every fourth carries the end of another channel) is closed.  Inside its first batch
/// (its messages off the queue, not yet freed) and right after the batch is freed
/// (channel::drain_probe) the drop holds at most 1 KiB of heap beyond what it had (heapacct SWITCH_MAX – what a bounded call may hold when it is switched out); the
/// moment comes in the middle of the draining; channels, the kbuf budget and the task's heap
/// come back exactly.
fn drain_case() -> Result<String, String> {
    use crate::memory::heapacct;
    use crate::userspace::channel::{self, drain_probe, Message, QUEUE_MAX};
    use crate::userspace::process::{Fd, Handle};
    use core::sync::atomic::Ordering::SeqCst;
    let live0 = channel::LIVE_CHANNELS.load(SeqCst);
    let (kbuf0, _) = crate::userspace::kbuf::stats();
    heapacct::scope_begin();
    let (a, b) = channel::new();
    for k in 0..QUEUE_MAX {
        let len = [16usize, 100, 700, 4096][k % 4];
        let mut handles = alloc::vec::Vec::new();
        if k % 4 == 1 {
            let (x, y) = channel::new();
            drop(y);
            handles.push(Handle::new(Fd::Channel(x)));
        }
        let m = Message { data: alloc::vec![k as u8; len], handles, sender: 0 };
        a.send(m, true).map_err(|(e, _)| alloc::format!("send {}: error {}", k, e))?;
    }
    drain_probe::SEEN[2].store(0, SeqCst);
    drain_probe::MID[1].store(0, SeqCst);
    drain_probe::BATCH_MAX.store(0, SeqCst);
    let before = heapacct::scope_read().run;
    drain_probe::TASK.store(sched::current_id(), SeqCst);
    drop(b);
    drain_probe::TASK.store(0, SeqCst);
    drop(a);
    let end = heapacct::scope_read().run;
    // Other processes send meanwhile too (heartbeats): back means not above where it was.
    let kbuf = || crate::userspace::kbuf::stats().0;
    let live = || channel::LIVE_CHANNELS.load(SeqCst);
    let _ = crate::sched::bkl::with(|| wait_for(2_000, || kbuf() <= kbuf0 && live() <= live0));
    let (kbuf1, live1) = (kbuf(), live());
    if drain_probe::SEEN[2].load(SeqCst) != 1 {
        return Err(String::from("the probe after the first batch was not reached"));
    }
    if drain_probe::MID[1].load(SeqCst) != 1 {
        return Err(String::from("the probe inside the first batch was not reached"));
    }
    let held_mid = (drain_probe::MID[0].load(SeqCst) as i64 - before).max(0) as u64;
    let left = drain_probe::SEEN[1].load(SeqCst);
    let held = (drain_probe::SEEN[0].load(SeqCst) as i64 - before).max(0) as u64;
    let packed = drain_probe::BATCH_MAX.load(SeqCst);
    let (bcost, bn) = (packed >> 8, packed & 0xFF);
    if left == 0 || left >= QUEUE_MAX as u64 {
        return Err(alloc::format!("the probe was not in the middle of the draining: {} of {} messages left", left, QUEUE_MAX));
    }
    if held_mid > 1024 {
        return Err(alloc::format!("the drop held {} B of heap inside its first batch (limit 1024 B)", held_mid));
    }
    if held > 1024 {
        return Err(alloc::format!("the drop held {} B of heap after its first batch (limit 1024 B)", held));
    }
    if bcost > 512 {
        return Err(alloc::format!("a batch of {} messages held {} B (limit 512 B)", bn, bcost));
    }
    if live1 > live0 || kbuf1 > kbuf0 || end != 0 {
        return Err(alloc::format!("not back: channels {} -> {}, kbuf {} -> {} B, the task's heap {} B", live0, live1, kbuf0, kbuf1, end));
    }
    Ok(alloc::format!(
        "closing {} waiting messages: {} B held inside the first batch, {} B after it ({} left), batches <= {} B",
        QUEUE_MAX, held_mid, held, left, bcost
    ))
}
