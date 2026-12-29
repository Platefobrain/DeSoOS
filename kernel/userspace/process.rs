// User process – address space + file descriptors.
// Parent (ppid) and children inheriting input/output.
//
// Belongs to a scheduler task (Task.process).  Plain fields are changed only by
// that task (syscalls), so no locks.  `ppid` and `exiting` are atomic –
// they are also changed by an exiting parent (handing children to init) under
// the zombie table lock (procs.rs).

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use super::space::AddressSpace;
use super::syscalls::ERROR_INVALID_HANDLE;
use crate::console::SerialDecoder;
use crate::sched::sync::Mutex;
use crate::sched::TaskId;

/// Tests: process input from a buffer instead of the keyboard (shared with children,
/// like a terminal).
pub type InBuf = Arc<Mutex<VecDeque<u8>>>;
/// Tests: process output to a buffer instead of the screen (shared with children).
/// SpinLock (not a sleeping Mutex) – `write` runs without the BKL.
pub type OutBuf = Arc<crate::sched::spin::IrqSpinLock<OutChunks>>;

/// Captured output in pieces of OUT_CHUNK bytes, each allocated once at its full size: a
/// write adds at most its own length plus one piece to the kernel heap.  One growing `Vec`
/// would copy itself on every doubling – a write of a few bytes to 300 KiB of output held
/// 300 + 600 KiB at once.
pub const OUT_CHUNK: usize = 16 * 1024;

#[derive(Default)]
pub struct OutChunks {
    parts: Vec<Vec<u8>>,
    len: usize,
}

impl OutChunks {
    pub const fn new() -> Self {
        OutChunks { parts: Vec::new(), len: 0 }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    /// Appends what fits in new pieces it can get; returns the bytes kept.
    pub fn push(&mut self, mut data: &[u8]) -> usize {
        let mut kept = 0;
        while !data.is_empty() {
            let room = self.parts.last().map(|p| p.capacity() - p.len()).unwrap_or(0);
            if room == 0 {
                let mut piece = Vec::new();
                if piece.try_reserve_exact(OUT_CHUNK).is_err() || self.parts.try_reserve(1).is_err() {
                    break;
                }
                self.parts.push(piece);
                continue;
            }
            let n = room.min(data.len());
            if let Some(last) = self.parts.last_mut() {
                last.extend_from_slice(&data[..n]);
            }
            self.len += n;
            kept += n;
            data = &data[n..];
        }
        kept
    }

    /// A copy in one `Vec` (tests reading the output).
    pub fn to_vec(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(self.len);
        for p in &self.parts {
            v.extend_from_slice(p);
        }
        v
    }
}

/// Open file – an object shared by all descriptors that
/// point to it (dup, dup2, child descriptors on spawn): one
/// position, as in Unix (`echo a > f; echo b >> f` in one script,
/// `(cmd1; cmd2) > f`).  The position is under a (sleeping) Mutex – held for
/// the whole read / write, so two processes writing through a shared object do not
/// overwrite each other's data.
pub struct OpenFile {
    pub path: String,
    pub read: bool,
    pub write: bool,
    pub append: bool,
    pub offset: Mutex<u64>,
    /// Keeps the file's mount mounted while the object exists (fs::MountPin) – held
    /// only for its Drop.
    #[allow(dead_code)]
    pub pin: crate::fs::MountPin,
}

/// A directory handle (`dir_open`): the process may work inside this directory
/// only, by paths relative to it (`openat`, `readdirat`, ...).  The path is
/// normalized and absolute; nothing resolved through the handle leaves it.
pub struct DirObj {
    pub path: String,
    /// Keeps the directory's mount mounted while the handle exists (held for its Drop).
    #[allow(dead_code)]
    pub pin: crate::fs::MountPin,
}

/// Handle rights (bits).  Rights can only be reduced (handle_dup); a missing
/// right = ERROR_ACCESS_DENIED (the syscall rights table, sysrights.rs).
/// Design: docs/ARCHITECTURE.md, "Syscalls and handles".
pub mod rights {
    pub const READ: u32 = 1;
    pub const WRITE: u32 = 2;
    pub const SEND: u32 = 4;
    pub const RECV: u32 = 8;
    pub const MAP_READ: u32 = 16;
    pub const MAP_WRITE: u32 = 32;
    pub const DUP: u32 = 64;
    pub const TRANSFER: u32 = 128;
    pub const ALL: u32 = 0xFF;
}

/// Object kind in `handle_info`.
pub mod kind {
    pub const CONSOLE: u64 = 1;
    pub const FILE: u64 = 2;
    pub const PIPE: u64 = 3;
    pub const CHANNEL: u64 = 4;
    pub const SHM: u64 = 5;
    /// Hardware access (init only) and a claimed PCI device.
    pub const HW_ROOT: u64 = 6;
    pub const DEVICE: u64 = 7;
    /// Device interrupt bound to a service.
    pub const IRQ: u64 = 8;
    /// System actions (reboot, halt, sync, stress) – sysctl syscall.
    pub const SYSCTL: u64 = 9;
    /// Input event injection (USB keyboard / mouse) – input_inject.
    pub const INPUT: u64 = 10;
    /// Registering a USB disk in the kernel (blk_attach) – usbd only.
    pub const BLK: u64 = 11;
    /// A directory: work inside it by relative paths (READ – read and list,
    /// WRITE – create, change and remove).
    pub const DIR: u64 = 12;
    /// Setting the wall clock and raising the last known good time (time_set) – the time
    /// service only (init's slot 7, `grant settime`).
    pub const SETTIME: u64 = 13;
    /// The screen for the GUI (screen_info, screen_present – WRITE, screen_event and wait_many
    /// – RECV) – init's slot 8, a copy for the window service (`grant screen`).
    pub const SCREEN: u64 = 14;
}

/// Process handle table entry – object + rights.
#[derive(Clone)]
pub struct Handle {
    pub obj: Fd,
    pub rights: u32,
}

impl Handle {
    /// Handle with rights derived from the object (legacy default behavior).
    pub fn new(obj: Fd) -> Handle {
        use rights::*;
        let io = match &obj {
            Fd::Console => READ | WRITE,
            Fd::File(f) => (if f.read { READ } else { 0 }) | (if f.write { WRITE } else { 0 }),
            Fd::Pipe(e) => {
                if e.write {
                    WRITE
                } else {
                    READ
                }
            }
            Fd::Channel(_) => SEND | RECV,
            Fd::Shm(_) => MAP_READ | MAP_WRITE,
            Fd::Device(_) => MAP_READ | MAP_WRITE,
            Fd::Irq(_) => RECV,
            // No DUP and TRANSFER – it cannot be copied, passed
            // to a child or sent; it stays where the kernel put it (init).
            Fd::HwRoot => return Handle { obj, rights: 0 },
            // Only DUP – init gives a copy to the shell (spawn_ex), but it
            // cannot be sent in a message.
            Fd::Sysctl => return Handle { obj, rights: DUP },
            // WRITE (input_inject) + DUP (init gives copies to usbd); no
            // TRANSFER – it cannot be sent in a message.
            Fd::Input(_) => return Handle { obj, rights: WRITE | DUP },
            // Like INPUT – WRITE (blk_attach) + DUP (init gives copies to usbd).
            Fd::Blk => return Handle { obj, rights: WRITE | DUP },
            // Like BLK – WRITE (time_set) + DUP (init gives a copy to the time service); no
            // TRANSFER – it cannot be sent in a message.
            Fd::SetTime => return Handle { obj, rights: WRITE | DUP },
            // WRITE (screen_present) + RECV (screen_event, wait_many) + DUP (init gives a
            // copy to the window service); a copy loses DUP (handle_for_copy, handle_dup),
            // there is no TRANSFER.
            Fd::Screen(_) => return Handle { obj, rights: WRITE | RECV | DUP },
            // dir_open gives the rights it was asked for; this default is both.
            Fd::Dir(_) => READ | WRITE,
        };
        Handle { obj, rights: io | DUP | TRANSFER }
    }

    pub fn kind(&self) -> u64 {
        match self.obj {
            Fd::Console => kind::CONSOLE,
            Fd::File(_) => kind::FILE,
            Fd::Pipe(_) => kind::PIPE,
            Fd::Channel(_) => kind::CHANNEL,
            Fd::Shm(_) => kind::SHM,
            Fd::HwRoot => kind::HW_ROOT,
            Fd::Device(_) => kind::DEVICE,
            Fd::Irq(_) => kind::IRQ,
            Fd::Sysctl => kind::SYSCTL,
            Fd::Input(_) => kind::INPUT,
            Fd::Blk => kind::BLK,
            Fd::SetTime => kind::SETTIME,
            Fd::Screen(_) => kind::SCREEN,
            Fd::Dir(_) => kind::DIR,
        }
    }
}

#[derive(Clone)]
pub enum Fd {
    /// Console (0 = input, 1/2 = output).
    Console,
    /// File from the VFS – an object shared by descriptor copies.
    File(Arc<OpenFile>),
    /// Pipe end (for reading or writing).
    Pipe(Arc<super::pipe::PipeEnd>),
    /// Channel end (messages in both directions).
    Channel(Arc<super::channel::ChanEnd>),
    /// Shared memory object.
    Shm(Arc<super::shm::ShmObj>),
    /// Hardware access – dev_claim goes through it; only init has it.
    HwRoot,
    /// PCI device claimed by a service.
    Device(Arc<super::device::DevClaim>),
    /// Device interrupt (counter + wake-up in wait_many).
    Irq(Arc<super::device::IrqObj>),
    /// Right to system actions (sysctl) – created only by the kernel for init.
    Sysctl,
    /// Input event source (input_inject) – created only by the kernel for
    /// init; every copy is a separate source (inputsrc.rs).
    Input(alloc::boxed::Box<super::inputsrc::InputEnd>),
    /// Right to register a disk (blk_attach) – created only by the kernel
    /// for init (slot 6), init gives a copy to every usbd.
    Blk,
    /// Right to set the wall clock (time_set) – created only by the kernel for init
    /// (slot 7), init gives a copy to the time service (`grant settime`).
    SetTime,
    /// The screen for the GUI – created only by the kernel for init (slot 8, the root, which
    /// never presents); every copy is a separate handle, the first one that presents owns the
    /// screen (crate::screen).
    Screen(alloc::boxed::Box<crate::screen::ScreenEnd>),
    /// A directory (dir_open) – rights given at creation (READ / WRITE + DUP, TRANSFER).
    Dir(Arc<DirObj>),
}

/// Handle table: the slots plus a published summary of each slot (kind,
/// rights, a detail – `dcp::summary`) in atomics.  Only the owning process
/// changes its table (no lock); other CPUs (`dcp`) read just the
/// summary, never the handles themselves – no locking on the hot path, no
/// shared references to objects being closed.  Every change goes through a
/// method here, so the summary cannot go stale.
pub struct FdTable {
    v: Vec<Option<Handle>>,
    summary: alloc::boxed::Box<[AtomicU64; super::dcp::SLOTS]>,
}

impl FdTable {
    pub fn new() -> FdTable {
        FdTable { v: Vec::new(), summary: alloc::boxed::Box::new([const { AtomicU64::new(0) }; super::dcp::SLOTS]) }
    }

    pub fn from_vec(v: Vec<Option<Handle>>) -> FdTable {
        let mut t = FdTable::new();
        t.v = v;
        for i in 0..t.v.len() {
            t.publish(i);
        }
        t
    }

    fn publish(&self, i: usize) {
        if let Some(s) = self.summary.get(i) {
            let val = self.v.get(i).and_then(|h| h.as_ref()).map_or(0, super::dcp::summary);
            s.store(val, Ordering::Release);
        }
    }

    pub fn get(&self, i: usize) -> Option<&Option<Handle>> {
        self.v.get(i)
    }

    pub fn iter(&self) -> core::slice::Iter<'_, Option<Handle>> {
        self.v.iter()
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.v.len()
    }

    /// Puts `h` into slot `i` (the table grows as needed); returns the old
    /// handle – the caller drops it (closes the object).
    pub fn set(&mut self, i: usize, h: Option<Handle>) -> Option<Handle> {
        if self.v.len() <= i {
            if h.is_none() {
                return None;
            }
            self.v.resize_with(i + 1, || None);
        }
        let old = core::mem::replace(&mut self.v[i], h);
        self.publish(i);
        old
    }

    pub fn take(&mut self, i: usize) -> Option<Handle> {
        self.set(i, None)
    }

    pub fn push(&mut self, h: Option<Handle>) {
        self.v.push(h);
        self.publish(self.v.len() - 1);
    }

    pub fn clear(&mut self) {
        self.v.clear();
        for s in self.summary.iter() {
            s.store(0, Ordering::Release);
        }
    }

    /// Published summary of every slot (other CPUs; see `dcp`).
    pub fn summary(&self) -> [u64; super::dcp::SLOTS] {
        core::array::from_fn(|i| self.summary[i].load(Ordering::Acquire))
    }
}

/// What a process is for the shutdown before a new init (`reset_userspace`): decided at spawn
/// from the handles it was given – only init hands out device, interrupt, disk-registration
/// and clock handles, and a process gets no new ones of these later.
pub const ROLE_PROGRAM: u8 = 0;
/// Holds a device, an interrupt or the clock (netd, the time service…).
pub const ROLE_SERVICE: u8 = 1;
/// Registers disks (BLK – usbd): ended last, after its volumes are unmounted.
pub const ROLE_DISKS: u8 = 2;

/// Which of the two programs with actions of their own a process was started from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    None,
    Installer,
    Updater,
}

pub struct Process {
    /// The kernel heap ticket of the syscall this process is in (heapgate.rs) – one task per
    /// process, so this is the task's ticket.  Some only inside a gated call (given back at
    /// its end, before an unbounded wait, in `heapgate::cleanup` on exit; its Drop is the
    /// backstop when the process is freed).
    pub heap_ticket: Option<crate::memory::heap::HeapTicket>,
    /// MEM TEST (W1): the call's allocation counter when a wait_many woke up (selftest build).
    #[cfg(selftest)]
    pub w1_alloc_at_wake: Option<u64>,
    /// Child of init (shell, services) – may dip into the process reserve.
    pub(super) trusted: bool,
    /// Started from the sealed /bin/desoinstall or /bin/desoupdate itself – the only programs whose
    /// INSTALL_* (kernel/install.rs) and BOOT_UPDATE_* (kernel/bootab.rs) actions are heard.  Set at
    /// the spawn, never inherited.
    pub tool: Tool,
    /// ROLE_PROGRAM / ROLE_SERVICE / ROLE_DISKS.
    pub(super) role: u8,
    /// File sandbox: no file system access by path (open, stat, readdir,
    /// mkdir, unlink, chdir, spawn) – only the handles it was given.  Set by
    /// `spawn` with SPAWN_NO_FILES, inherited by every child, never cleared.
    pub no_files: bool,
    pub space: AddressSpace,
    /// Memory areas (heap, mmap, stack) – lazy page allocation.
    pub mem: super::vm::ProcMem,
    /// Handle table (formerly descriptors) – number = index.
    pub(super) fds: FdTable,
    pub(super) stdin: Option<InBuf>,
    pub(super) stdout: Option<OutBuf>,
    /// This process created the stdout buffer (children only inherit it) –
    /// only it (or the last owner) writes the output to the log.
    pub(super) stdout_creator: bool,
    pub syscalls: u64,
    /// RSP at startup (ELF: points at argc) and the current directory
    /// (relative paths in open).
    pub initial_rsp: u64,
    pub cwd: String,
    /// Pin on the mount of `cwd` (set only through `set_cwd`).
    pub cwd_pin: crate::fs::MountPin,
    /// Foreground process: Ctrl+C kills it; a normal exit prints no
    /// kernel message.
    pub foreground: bool,
    /// Parent (0 = kernel – kernel shell, tests, init supervisor).
    pub ppid: AtomicU64,
    /// The process is exiting (children handed over) – new zombies no
    /// longer go to it.
    pub exiting: AtomicBool,
    /// The process had (or received from an exiting parent) children –
    /// without this, process exit skips scanning the task list (reparent).
    pub has_children: AtomicBool,
    /// Live children (spawn +1, child exit −1, adopted in
    /// reparent +n).  A child's exit changes it under the parent's `zombies`
    /// lock together with the zombie entry – `wait` reads it under that lock.
    pub live_children: core::sync::atomic::AtomicU32,
    /// Finished children waiting for `wait` (formerly one global
    /// ZOMBIES table under a sleeping lock – minutes of waiting per
    /// minute of full load on a 16-thread machine).  Now every parent has its own list
    /// (procs::ChildList – a light lock, see the assertion below).
    pub(super) zombies: super::procs::ChildList,
    /// Incremented on every new zombie for this process (wait condition
    /// in `wait` without the lock).
    pub child_gen: AtomicU64,
    /// Key decoder for readkey from the stdin buffer (tests).
    pub(super) key_decoder: SerialDecoder,
}

/// Shared memory mappings are torn down BEFORE the fields are dropped
/// – the address space's Drop frees every mapped frame, but the object's frames
/// belong to the object (other processes may still be using it).
/// Limit on the number of processes.  Above MAX_PROCS − PROC_RESERVE spawn gets
/// ERROR_WOULD_BLOCK; the last PROC_RESERVE slots are only for init and its direct
/// children (shell, services) – after a `spawn` bomb the shell can still run `ps`/`kill`,
/// and init can restart a service.  There are 4096 task stacks – the limit leaves room for
/// kernel tasks.
pub const MAX_PROCS: usize = 1024;
pub const PROC_RESERVE: usize = 64;
pub static LIVE_PROCS: AtomicUsize = AtomicUsize::new(0);

impl Drop for Process {
    fn drop(&mut self) {
        LIVE_PROCS.fetch_sub(1, Ordering::SeqCst);
        self.mem.release_shared(&mut self.space);
    }
}

// Process takes the heap fast path (classes up to 2 KiB, alignment
// to 16 B) – a field with 64-byte alignment (e.g. IrqSpinLock) would move every
// process onto the slow, global block list.
const _: () = assert!(core::mem::align_of::<Process>() <= 16 && core::mem::size_of::<Process>() <= 2048);

impl Process {
    /// Current directory (absolute, normalized) – the new mount is pinned before the
    /// old pin is dropped.
    pub fn set_cwd(&mut self, path: String) {
        let pin = crate::fs::MountPin::take(&path);
        self.set_cwd_pinned(path, pin);
    }

    /// Current directory with a pin taken earlier (chdir pins before it checks the path).
    /// Path and pin change together; the old pin is dropped only after both are replaced.
    pub fn set_cwd_pinned(&mut self, path: String, pin: crate::fs::MountPin) {
        let old = core::mem::replace(&mut self.cwd_pin, pin);
        self.cwd = path;
        drop(old);
    }

    pub fn new(space: AddressSpace) -> Self {
        let mut fds = FdTable::new();
        fds.push(Some(Handle::new(Fd::Console))); // 0 stdin
        fds.push(Some(Handle::new(Fd::Console))); // 1 stdout
        fds.push(Some(Handle::new(Fd::Console))); // 2 stderr
        Process {
            space,
            // asm programs (tests): heap after the data page; ELF – after the image
            // (spawn sets `mem` anew).
            mem: super::vm::ProcMem::new(super::USER_DATA + 4096),
            fds,
            stdin: None,
            stdout: None,
            stdout_creator: false,
            heap_ticket: None,
            #[cfg(selftest)]
            w1_alloc_at_wake: None,
            syscalls: 0,
            initial_rsp: super::USER_STACK_TOP,
            cwd: String::from("/"),
            cwd_pin: crate::fs::MountPin::none(),
            foreground: false,
            ppid: AtomicU64::new(0),
            exiting: AtomicBool::new(false),
            has_children: AtomicBool::new(false),
            live_children: core::sync::atomic::AtomicU32::new(0),
            zombies: super::procs::ChildList::new(),
            child_gen: AtomicU64::new(0),
            key_decoder: SerialDecoder::new(),
            trusted: false,
            tool: Tool::None,
            role: ROLE_PROGRAM,
            no_files: false,
        }
        .counted()
    }

    /// Process counter (live + not yet reaped).
    fn counted(self) -> Self {
        LIVE_PROCS.fetch_add(1, Ordering::SeqCst);
        self
    }

    pub fn ppid(&self) -> TaskId {
        self.ppid.load(Ordering::SeqCst)
    }

    pub(super) fn fd(&self, fd: u64) -> Result<&Fd, i64> {
        self.handle(fd).map(|h| &h.obj)
    }

    /// Handle (object + rights).
    pub(super) fn handle(&self, fd: u64) -> Result<&Handle, i64> {
        self.fds.get(fd as usize).and_then(|f| f.as_ref()).ok_or(ERROR_INVALID_HANDLE)
    }

    pub(super) fn is_console(&self, fd: u64) -> bool {
        matches!(self.fds.get(fd as usize), Some(Some(Handle { obj: Fd::Console, .. })))
    }

    /// Published summary of the handle table (other CPUs – `dcp`).
    pub fn handle_summary(&self) -> [u64; super::dcp::SLOTS] {
        self.fds.summary()
    }

    /// Number of open files (3+).
    #[allow(dead_code)]
    pub fn open_files(&self) -> usize {
        self.fds.iter().skip(3).filter(|f| f.is_some()).count()
    }
}
