// Channels – `channel_create()` returns a pair of ends; each end has its own
// queue of incoming messages (the channel is bidirectional).
// Design: docs/ARCHITECTURE.md, „IPC”.
//
// * Message: up to MSG_MAX bytes of data + up to MSG_HANDLES handles
//   + the sender (pid) filled in by the kernel.  Queue: up to QUEUE_MAX messages.
// * One lock per queue (IrqSpinLock, level PROCESS); only queue
//   operations happen under it.  Copying from / to the process – in the syscall, outside the lock.
// * Waiting as in pipes: the condition is on atomics (`len`, `closed`), wakeup
//   after a change – no lost wakeups; interrupted by kill / Ctrl+C (ERROR_INTERRUPTED).
// * An end is reference-counted by Arc (handles in tables and in messages in flight);
//   when the last one goes away – Drop: the end is closed, its queue drained
//   (handles in messages released), the other side woken (ERROR_CLOSED).
// * Each queue also has a list of `wait_many` watchers – woken
//   on every change (message, free space, close).
// * No cycles.  A channel end whose queue holds a message carrying
//   another channel end cannot itself travel in a message (ERROR_BUSY).
//   Without this rule: end A in queue B, end B in queue A, the process closes
//   the rest – the channels keep each other alive and the memory never comes back.  Proof
//   that a cycle is impossible: the last insertion closing the cycle would insert
//   an end whose queue already holds the previous element of the cycle – refused.
//   The check and the insertion happen together under the global XFER lock (only messages
//   carrying channel ends – ordinary messages do not take it).

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::process::Handle;
use super::waitset::Observers;
use super::syscalls::{ERROR_WOULD_BLOCK, ERROR_BUSY, ERROR_INTERRUPTED, ERROR_OUT_OF_MEMORY, ERROR_CLOSED};
use crate::sched::spin::{level, IrqSpinLock, SpinLock};
use crate::sched::sync::WaitQueue;

/// Largest message (data bytes).
pub const MSG_MAX: usize = 4096;
/// Maximum number of handles in a message.
pub const MSG_HANDLES: usize = 8;
/// Maximum number of messages in the queue of one end.
pub const QUEUE_MAX: usize = 64;
/// Closing an end with messages in its queue frees them in batches of at most this much cost
/// (data + kbuf::MSG_OVERHEAD), held between the queue and their release – a bigger message
/// goes alone.
const DRAIN_BATCH_BYTES: u64 = 512;
/// The batch's array on the stack (56 B a message): only room, the limit is the cost above.
const DRAIN_BATCH_SLOTS: usize = 16;

pub struct Message {
    pub data: Vec<u8>,
    pub handles: Vec<Handle>,
    /// Sender (pid) – filled in by the kernel, the process cannot supply it.
    pub sender: u64,
}

impl Message {
    /// Channel ends carried in the message.
    fn channel_ends(&self) -> impl Iterator<Item = &Arc<ChanEnd>> {
        self.handles.iter().filter_map(|h| if let super::process::Fd::Channel(e) = &h.obj { Some(e) } else { None })
    }
    fn carries_channel(&self) -> bool {
        self.channel_ends().next().is_some()
    }
    /// Cost against the kernel buffer budget (kbuf).
    fn cost(&self) -> u64 {
        self.data.len() as u64 + super::kbuf::MSG_OVERHEAD
    }
}

/// The "no cycles" check + insertion of a message carrying channel ends.
static XFER: SpinLock<()> = SpinLock::new("chan-xfer", level::CHAN_XFER, ());

/// How many channels are alive (leak test: returns to the previous value after the test).
pub static LIVE_CHANNELS: AtomicUsize = AtomicUsize::new(0);

impl Drop for Channel {
    fn drop(&mut self) {
        LIVE_CHANNELS.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Incoming queue of one end.
struct Inbox {
    /// An `IrqSpinLock`: taken with the BKL and without it (BKL-free send / receive) – a
    /// device interrupt taking the BKL must not come while it is held (ARCHITECTURE).
    q: IrqSpinLock<VecDeque<Message>>,
    len: AtomicUsize,
    /// Messages in the queue that carry channel ends.
    chans: AtomicUsize,
    /// The end owning this queue is closed (its last handle went away).
    closed: AtomicBool,
    /// Receivers wait for a message / the other side closing.
    readable: WaitQueue,
    /// Senders (the other side) wait for space / this end closing.
    writable: WaitQueue,
    /// `wait_many` on this queue (receiver – READABLE, senders –
    /// WRITABLE).
    obs: Observers,
}

impl Inbox {
    fn new() -> Inbox {
        Inbox {
            q: IrqSpinLock::new("channel", level::PROCESS, VecDeque::new()),
            len: AtomicUsize::new(0),
            chans: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
            readable: WaitQueue::new(),
            writable: WaitQueue::new(),
            obs: Observers::new(),
        }
    }

    /// After a state change: waiters in recv / send and in `wait_many`.
    fn wake_readers(&self) {
        self.readable.wake_all();
        self.obs.notify();
    }

    fn wake_writers(&self) {
        self.writable.wake_all();
        self.obs.notify();
    }
}

pub struct Channel {
    inbox: [Inbox; 2],
}

/// Channel end: receives from `inbox[side]`, sends to `inbox[1 - side]`.
pub struct ChanEnd {
    ch: Arc<Channel>,
    side: usize,
}

/// Receive error: a code or "buffer too small" with the required size.
pub enum RecvError {
    Code(i64),
    /// (bytes, handles) of the first message – it stays in the queue.
    TooSmall(usize, usize),
}

/// New channel: two ends.
pub fn new() -> (Arc<ChanEnd>, Arc<ChanEnd>) {
    let ch = Arc::new(Channel { inbox: [Inbox::new(), Inbox::new()] });
    LIVE_CHANNELS.fetch_add(1, Ordering::Relaxed);
    (Arc::new(ChanEnd { ch: ch.clone(), side: 0 }), Arc::new(ChanEnd { ch, side: 1 }))
}

impl ChanEnd {
    fn mine(&self) -> &Inbox {
        &self.ch.inbox[self.side]
    }

    fn peer(&self) -> &Inbox {
        &self.ch.inbox[1 - self.side]
    }

    /// Identity for `dcp`: (channel object, side 0 / 1) – which end of which
    /// channel; both ends share the first value.
    pub fn ident(&self) -> (u64, u64) {
        (Arc::as_ptr(&self.ch) as u64, self.side as u64)
    }

    /// The same channel (either end).  No end of a channel may
    /// travel through that channel: the end would land in its own queue
    /// (or a queue it holds itself) and would never be released.
    pub fn same_channel(&self, other: &ChanEnd) -> bool {
        Arc::ptr_eq(&self.ch, &other.ch)
    }

    /// Sends a message to the other side.  On error the message comes back (the handles
    /// in it return to the sender).
    pub fn send(&self, msg: Message, nonblock: bool) -> Result<(), (i64, Message)> {
        let peer = self.peer();
        let mut msg = Some(msg);
        loop {
            if peer.closed.load(Ordering::SeqCst) {
                return Err((ERROR_CLOSED, msg.take().unwrap()));
            }
            {
                // A message with channel ends – none of them may have a message
                // with a channel in its own queue (otherwise a cycle is possible).
                let carries = msg.as_ref().unwrap().carries_channel();
                let _x = if carries { Some(XFER.lock()) } else { None };
                if carries && msg.as_ref().unwrap().channel_ends().any(|e| e.mine().chans.load(Ordering::SeqCst) > 0) {
                    return Err((ERROR_BUSY, msg.take().unwrap()));
                }
                let mut q = peer.q.lock();
                // Again under the queue lock: the receiver may have closed after
                // the check above.  Drop sets `closed` before taking this
                // lock and drains the queue under it – so either we see
                // `closed`, or its draining will take our message.
                if peer.closed.load(Ordering::SeqCst) {
                    drop(q);
                    return Err((ERROR_CLOSED, msg.take().unwrap()));
                }
                if q.len() < QUEUE_MAX {
                    // Kernel buffer budget – above it ERROR_OUT_OF_MEMORY, the message comes back.
                    if !super::kbuf::try_take(msg.as_ref().unwrap().cost()) {
                        drop(q);
                        return Err((ERROR_OUT_OF_MEMORY, msg.take().unwrap()));
                    }
                    if carries {
                        peer.chans.fetch_add(1, Ordering::SeqCst);
                    }
                    q.push_back(msg.take().unwrap());
                    #[cfg(selftest)]
                    if let Some(m) = q.back() {
                        watch::put(m, (Arc::as_ptr(&self.ch) as u64, 1 - self.side as u64));
                    }
                    peer.len.store(q.len(), Ordering::SeqCst);
                    drop(q);
                    peer.wake_readers();
                    return Ok(());
                }
            }
            if nonblock {
                return Err((ERROR_WOULD_BLOCK, msg.take().unwrap()));
            }
            // Full queue: the call's heap ticket is given back while it waits (heapgate::wait);
            // refused after the wake – the message goes back to the sender.
            if let Err(e) = super::heapgate::wait(
                &peer.writable,
                || {
                    peer.len.load(Ordering::SeqCst) < QUEUE_MAX
                        || peer.closed.load(Ordering::SeqCst)
                        || crate::sched::should_exit()
                },
                None,
            ) {
                return Err((e, msg.take().unwrap()));
            }
            if crate::sched::should_exit() {
                return Err((ERROR_INTERRUPTED, msg.take().unwrap()));
            }
        }
    }

    /// Removes the first message if it fits in `cap` bytes and `hcap`
    /// handles.  Empty queue and the other side closed – ERROR_CLOSED.
    /// `room` – free slots in the receiver's handle table: more handles in the
    /// message = ERROR_TOO_MANY_HANDLES, the message stays.
    /// `no_files`: the receiver is in the file sandbox – a first message carrying a FILE or
    /// DIR handle is removed and dropped (ERROR_ACCESS_DENIED), before any size check, so
    /// it can neither be taken nor block the queue.
    pub fn recv(&self, cap: usize, hcap: usize, room: usize, nonblock: bool, no_files: bool) -> Result<Message, RecvError> {
        let mine = self.mine();
        loop {
            {
                let mut q = mine.q.lock();
                if let Some(front) = q.front() {
                    if no_files && front.handles.iter().any(|h| matches!(h.obj, super::process::Fd::File(_) | super::process::Fd::Dir(_))) {
                        let m = q.pop_front().unwrap();
                        #[cfg(selftest)]
                        watch::take(&m);
                        super::kbuf::give(m.cost());
                        if m.carries_channel() {
                            mine.chans.fetch_sub(1, Ordering::SeqCst);
                        }
                        mine.len.store(q.len(), Ordering::SeqCst);
                        drop(q);
                        mine.wake_writers();
                        drop(m); // the handles are released outside the queue lock
                        return Err(RecvError::Code(super::syscalls::ERROR_ACCESS_DENIED));
                    }
                    if front.data.len() > cap || front.handles.len() > hcap {
                        return Err(RecvError::TooSmall(front.data.len(), front.handles.len()));
                    }
                    if front.handles.len() > room {
                        return Err(RecvError::Code(super::syscalls::ERROR_TOO_MANY_HANDLES));
                    }
                    let m = q.pop_front().unwrap();
                    #[cfg(selftest)]
                    watch::take(&m);
                    super::kbuf::give(m.cost());
                    if m.carries_channel() {
                        mine.chans.fetch_sub(1, Ordering::SeqCst);
                    }
                    mine.len.store(q.len(), Ordering::SeqCst);
                    drop(q);
                    mine.wake_writers();
                    return Ok(m);
                }
            }
            if self.peer().closed.load(Ordering::SeqCst) {
                // The other side may have sent just before closing.
                if mine.len.load(Ordering::SeqCst) == 0 {
                    return Err(RecvError::Code(ERROR_CLOSED));
                }
                continue;
            }
            if nonblock {
                return Err(RecvError::Code(ERROR_WOULD_BLOCK));
            }
            let peer = self.peer();
            // Empty queue: the ticket is given back while it waits and reserved again before
            // a message is taken (refused – the message stays in the queue).
            super::heapgate::wait(
                &mine.readable,
                || mine.len.load(Ordering::SeqCst) > 0 || peer.closed.load(Ordering::SeqCst) || crate::sched::should_exit(),
                None,
            )
            .map_err(RecvError::Code)?;
            if crate::sched::should_exit() {
                return Err(RecvError::Code(ERROR_INTERRUPTED));
            }
        }
    }
}

/// Kernel side (ublk) – receive with a deadline.
impl ChanEnd {
    /// Removes the first message (any size; the kernel releases the handles in
    /// it – the caller only reads the data).  Waits at most `timeout_ms`.
    /// Errors: ERROR_TIMED_OUT, ERROR_CLOSED (other side closed, queue empty),
    /// ERROR_INTERRUPTED (the task we wait in was killed).
    pub fn recv_timeout(&self, timeout_ms: u64) -> Result<Message, i64> {
        let mine = self.mine();
        let deadline = crate::time::ticks() + crate::time::ms_to_ticks(timeout_ms);
        loop {
            {
                let mut q = mine.q.lock();
                if let Some(m) = q.pop_front() {
                    #[cfg(selftest)]
                    watch::take(&m);
                    super::kbuf::give(m.cost());
                    if m.carries_channel() {
                        mine.chans.fetch_sub(1, Ordering::SeqCst);
                    }
                    mine.len.store(q.len(), Ordering::SeqCst);
                    drop(q);
                    mine.wake_writers();
                    return Ok(m);
                }
            }
            if self.peer().closed.load(Ordering::SeqCst) {
                if mine.len.load(Ordering::SeqCst) == 0 {
                    return Err(ERROR_CLOSED);
                }
                continue;
            }
            if crate::sched::should_exit() {
                return Err(ERROR_INTERRUPTED);
            }
            let now = crate::time::ticks();
            if now >= deadline {
                return Err(super::syscalls::ERROR_TIMED_OUT);
            }
            let peer = self.peer();
            mine.readable.wait_until(
                || mine.len.load(Ordering::SeqCst) > 0 || peer.closed.load(Ordering::SeqCst) || crate::sched::should_exit(),
                Some(((deadline - now) * 1000 / crate::time::HZ as u64).max(1)),
            );
        }
    }

    /// The other side is closed (e.g. the usbd process has exited).
    pub fn peer_closed(&self) -> bool {
        self.peer().closed.load(Ordering::SeqCst)
    }
}

/// State for `wait_many`.
impl ChanEnd {
    /// There is a message or the other side is closed (recv will not block).
    pub fn readable(&self) -> bool {
        self.mine().len.load(Ordering::SeqCst) > 0 || self.peer().closed.load(Ordering::SeqCst)
    }

    /// There is room on the other side or it is closed (send will not block).
    pub fn writable(&self) -> bool {
        self.peer().len.load(Ordering::SeqCst) < QUEUE_MAX || self.peer().closed.load(Ordering::SeqCst)
    }

    /// Watchers: READABLE – own queue, WRITABLE – the other side's queue
    /// (closing the other side wakes both).
    pub fn observers(&self, write: bool) -> &Observers {
        if write { &self.peer().obs } else { &self.mine().obs }
    }
}

impl Drop for ChanEnd {
    fn drop(&mut self) {
        let mine = self.mine();
        mine.closed.store(true, Ordering::SeqCst);
        // Nobody will ever receive messages sent to a closed end – free them (with the handles
        // inside) outside the lock: dropping a handle may close another channel and take its
        // lock.  In batches into an array on the stack, nothing allocated: what `close` holds
        // meanwhile does not grow with the queue (a bounded call may hold at most 1 KiB when it
        // is switched out – heapacct SWITCH_MAX).  A batch: messages while their cost stays
        // within DRAIN_BATCH_BYTES, at least one (a bigger one alone).
        #[cfg(selftest)]
        let mut first = true;
        loop {
            let mut batch: [Option<Message>; DRAIN_BATCH_SLOTS] = Default::default();
            let mut n = 0;
            {
                let mut q = mine.q.lock();
                let mut cost = 0;
                let mut chans = 0;
                while n < DRAIN_BATCH_SLOTS {
                    let Some(c) = q.front().map(|m| m.cost()) else { break };
                    if n > 0 && cost + c > DRAIN_BATCH_BYTES {
                        break;
                    }
                    let m = q.pop_front().unwrap();
                    #[cfg(selftest)]
                    watch::take(&m);
                    cost += c;
                    if m.carries_channel() {
                        chans += 1;
                    }
                    batch[n] = Some(m);
                    n += 1;
                }
                super::kbuf::give(cost);
                mine.len.store(q.len(), Ordering::SeqCst);
                let _ = mine.chans.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| Some(v.saturating_sub(chans)));
                #[cfg(selftest)]
                if n > 0 {
                    drain_probe::batch(cost, n);
                    if first {
                        drain_probe::mid();
                    }
                }
            }
            if n == 0 {
                break;
            }
            drop(batch);
            #[cfg(selftest)]
            {
                if first {
                    drain_probe::after_first(mine.len.load(Ordering::SeqCst));
                }
                first = false;
            }
        }
        // Senders to this end get ERROR_CLOSED; the receiver on the other side gets ERROR_CLOSED
        // when its queue is empty.
        mine.wake_writers();
        self.peer().wake_readers();
    }
}

/// Self-tests (IPC TEST 3/5): `ChanEnd::drop` of the task `DRAIN_PROBE` names, right after its
/// first batch is freed and before the second is taken, reads the heapacct scope's `run` (what
/// the scheduler would record if it switched the task out there: `run.max(0)`) and how many
/// messages are left.  A read only: no switch, nothing written to the
/// accounting.  Also the largest batch (cost, messages) of any drop.
#[cfg(selftest)]
pub mod drain_probe {
    use core::sync::atomic::{AtomicU64, Ordering::SeqCst};

    pub static TASK: AtomicU64 = AtomicU64::new(0);
    /// [the scope's run (i64 bits), messages left, done (1)]
    pub static SEEN: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    /// [the scope's run (i64 bits) inside the first batch – its messages off the queue, not yet
    /// freed – done (1)]
    pub static MID: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    /// The largest batch with more than one message: `cost << 8 | messages` (at most 16), one
    /// `fetch_max` – cost and count always of the same batch.
    pub static BATCH_MAX: AtomicU64 = AtomicU64::new(0);

    fn mine() -> bool {
        let t = TASK.load(SeqCst);
        t != 0 && t == crate::sched::current_id()
    }

    /// Only the drop of the armed task: other closes in the system at the same time are not
    /// the test's.
    pub(super) fn batch(cost: u64, n: usize) {
        if n > 1 && mine() {
            BATCH_MAX.fetch_max(cost << 8 | n as u64, SeqCst);
        }
    }

    pub(super) fn mid() {
        if !mine() {
            return;
        }
        let run = crate::memory::heapacct::scope_read().run;
        MID[0].store(run as u64, SeqCst);
        MID[1].store(1, SeqCst);
    }

    pub(super) fn after_first(left: usize) {
        if !mine() {
            return;
        }
        // The scope's run as it is (i64 in the bits): the test subtracts its value from just
        // before the drop – what the drop itself holds, as a close by another process would.
        let run = crate::memory::heapacct::scope_read().run;
        SEEN[0].store(run as u64, SeqCst);
        SEEN[1].store(left as u64, SeqCst);
        SEEN[2].store(1, SeqCst);
    }
}

/// Self-test builds: every message waiting in a channel queue – who sent it, when, to which
/// end, how it begins – so a soak checkpoint that finds `ipc_bytes` not back can say whose
/// message it is (`counters`, lines `ipcq_…`).  A fixed table, no allocation under its lock;
/// a message with no data has no key (its data address is not unique) and is only counted.
#[cfg(selftest)]
pub mod watch {
    use crate::sched::spin::{level, IrqSpinLock};
    use alloc::string::String;
    use alloc::vec::Vec;

    #[derive(Clone, Copy)]
    struct Entry {
        key: u64,
        sender: u64,
        at_ms: u64,
        cost: u64,
        to: (u64, u64),
        head: [u8; 16],
        hlen: u8,
    }

    const N: usize = 256;
    static T: IrqSpinLock<[Option<Entry>; N]> = IrqSpinLock::new("channel watch", level::CHAN_WATCH, [None; N]);
    /// Messages not in the table: no data, or the table full.
    static UNTRACKED: core::sync::atomic::AtomicI64 = core::sync::atomic::AtomicI64::new(0);

    fn key(m: &super::Message) -> u64 {
        if m.data.is_empty() { 0 } else { m.data.as_ptr() as u64 }
    }

    pub(super) fn put(m: &super::Message, to: (u64, u64)) {
        let k = key(m);
        let mut head = [0u8; 16];
        let hlen = m.data.len().min(16);
        head[..hlen].copy_from_slice(&m.data[..hlen]);
        let e = Entry { key: k, sender: m.sender, at_ms: crate::time::ticks(), cost: m.cost(), to, head, hlen: hlen as u8 };
        let mut t = T.lock();
        if k != 0 {
            if let Some(slot) = t.iter_mut().find(|x| x.is_none()) {
                *slot = Some(e);
                return;
            }
        }
        drop(t);
        UNTRACKED.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    }

    pub(super) fn take(m: &super::Message) {
        let k = key(m);
        if k != 0 {
            let mut t = T.lock();
            if let Some(slot) = t.iter_mut().find(|x| x.is_some_and(|e| e.key == k)) {
                *slot = None;
                return;
            }
        }
        UNTRACKED.fetch_sub(1, core::sync::atomic::Ordering::Relaxed);
    }

    /// Lines "ipcq_<n>_from_<name>_<pid>_to_<name>_<pid>_age_<ms>ms_head_<text> <bytes>": the
    /// receiver found by the handle summaries every process publishes (`dcp`); "nobody" = an
    /// end no process holds (in a message, or the kernel's).  Last "ipcq_untracked <count>".
    pub fn report() -> Vec<String> {
        let list: Vec<Entry> = T.lock().iter().flatten().copied().collect();
        let mut procs: Vec<(u64, [u64; crate::userspace::dcp::SLOTS])> = Vec::new();
        crate::sched::for_each_process(|pid, p| procs.push((pid, p.handle_summary())));
        let tasks = crate::sched::tasks();
        let name = |pid: u64| tasks.iter().find(|t| t.id == pid).map(|t| t.name.clone()).unwrap_or_else(|| String::from("gone"));
        let now = crate::time::ticks();
        let mut out = Vec::new();
        for (i, e) in list.iter().enumerate() {
            let detail = ((e.to.0 >> 4) & ((1 << 39) - 1)) | (e.to.1 & 1) << 39;
            let holder = procs.iter().find(|(_, s)| {
                s.iter().any(|&x| x & 0xff == crate::userspace::process::kind::CHANNEL && x >> 24 == detail)
            });
            let to = match holder {
                Some((pid, _)) => alloc::format!("{}_{}", name(*pid), pid),
                None => String::from("nobody"),
            };
            let text: String = e.head[..e.hlen as usize]
                .iter()
                .map(|&b| if b.is_ascii_alphanumeric() { b as char } else { '.' })
                .collect();
            out.push(alloc::format!(
                "ipcq_{}_from_{}_{}_to_{}_age_{}ms_head_{} {}",
                i,
                name(e.sender),
                e.sender,
                to,
                now.saturating_sub(e.at_ms),
                text,
                e.cost
            ));
        }
        out.push(alloc::format!("ipcq_untracked {}", UNTRACKED.load(core::sync::atomic::Ordering::Relaxed).max(0)));
        out
    }
}
