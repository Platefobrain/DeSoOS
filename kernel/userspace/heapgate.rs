//! Kernel heap quotas of syscalls (docs/ARCHITECTURE.md, "Kernel heap quotas").
//!
//! Every syscall has a class in abi/abi.toml (`heap`), generated into
//! `abi_generated::HEAP_CLASS` / `HEAP_MAX_KIB`:
//!
//! * gated – before it works the call reserves its quota in the heap gate
//!   (`memory::heap::reserve`); refused = ERROR_OUT_OF_MEMORY and nothing was done,
//! * bounded – it must always work (close, wait, kill...); it holds at most its quota and
//!   nothing while its task is off the CPU, and the sum of all of them is checked by
//!   tools/abigen.py against half of the kernel reserve,
//! * none – it allocates nothing,
//! * split – the kernel picks per argument: SYS_SYSCTL by action (`sysctl_need`),
//!   SYS_UNLINK / SYS_UNLINKAT by the file system of the path (`unlink_gate`, called by
//!   `fs::remove_gated` once the mount is known).
//!
//! The ticket lives in the process (`Process::heap_ticket` – one task per process) and is
//! given back exactly once: at the end of the call (`end`), in `cleanup` on every exit path
//! (`exit_current` – exit, kill, a CPU exception), or by the ticket's Drop when the process
//! is freed (the backstop).  A call that waits for an unbounded time (`wait`: an empty pipe or
//! channel, a full one, a line from the console) gives its ticket back before it sleeps and
//! reserves it again after it wakes, before it takes any data; wait_many gives it back for good
//! (`wait_last` – it needs no heap after the wake).  So 1000 waiting readers hold no heap and
//! the others still get their reservations.  Waits for the disk keep the ticket (they end on
//! their own).
use super::abi_generated::{HEAP_CLASS, HEAP_GATED, HEAP_MAX_KIB, HEAP_SPLIT};
use super::process::Process;
use super::syscalls::*;
use crate::memory::heap;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Calls refused at the gate (a reservation that did not fit) – tests, `mem`.
pub static REFUSED: AtomicU64 = AtomicU64::new(0);
/// Tickets given back before an unbounded wait, and those reserved again after it
/// (the difference: tasks still waiting, or killed while waiting, or refused).
pub static WAIT_GIVEN: AtomicU64 = AtomicU64::new(0);
pub static WAIT_AGAIN: AtomicU64 = AtomicU64::new(0);
/// Tickets given back for good before the last wait of a call that needs no heap after it
/// (wait_many – `wait_last`).
pub static WAIT_LAST: AtomicU64 = AtomicU64::new(0);
/// Unbounded waits that ended without sleeping (the condition held when the scheduler checked
/// it): the ticket stayed where it was.
pub static WAIT_NOSLEEP: AtomicU64 = AtomicU64::new(0);
/// Reservations after a wait that did not fit (the call ended with ERROR_OUT_OF_MEMORY).
pub static WAIT_REFUSED: AtomicU64 = AtomicU64::new(0);
/// Tickets still held when the process ended (given back by `cleanup`).
pub static CLEANED: AtomicU64 = AtomicU64::new(0);

/// The bounded branches of a split call (sysctl sync / unmount / reboot / halt, unlink on
/// ramfs, FAT32 and other file systems): the same as abigen's HEAP_SPLIT_BOUNDED_KIB.
#[cfg_attr(not(selftest), allow(dead_code))]
pub const SPLIT_BOUNDED_KIB: u32 = 16;

/// What one call needs from the heap gate.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Need {
    /// Reserve this many bytes before the call works.
    Gated(usize),
    /// No reservation (bounded, none, or a split call that decides later).
    Free,
}

/// What syscall `frame.rax` with these arguments needs.
pub fn need(nr: u64, arg1: u64, arg2: u64) -> Need {
    let n = nr as usize;
    if n >= HEAP_CLASS.len() {
        return Need::Free;
    }
    #[cfg(mem_mutant = "ungated")]
    if nr == SYS_WRITE {
        // Mutant (MEM TEST 2/5 must catch it): write is treated as `none`.
        return Need::Free;
    }
    match HEAP_CLASS[n] {
        HEAP_GATED => Need::Gated(quota_kib(nr) as usize * 1024),
        HEAP_SPLIT if nr == SYS_SYSCTL => sysctl_need(arg1, arg2),
        _ => Need::Free,
    }
}

/// The quota of SYS_SYSCTL's action `op` (argument `arg`), from the measurements
/// (`[MEM-CAL]` x 1.5, rounded up to 16 KiB): gated actions reserve, the rest are bounded.
/// A RAM disk grows with its size: 16 KiB + 3 KiB per MiB (its block table and index).
/// `sync` and `desofs unmount` hold little themselves, but their text goes to the output
/// handle like every action's – to a pipe that is a new 4 KiB page of its ring, kept until it
/// is read – so they reserve too (16 KiB); bounded they held 4 KiB when switched out.
pub fn sysctl_need(op: u64, arg: u64) -> Need {
    use crate::shell::*;
    let kib: usize = match op {
        SYSCTL_DESOFS_INFO | SYSCTL_DESOFS_CHECK | SYSCTL_SNAPSHOT_LIST => 256,
        SYSCTL_DESOFS_FORMAT | SYSCTL_DESOFS_MOUNT | SYSCTL_SNAPSHOT_MOUNT | SYSCTL_SNAPSHOT_DELETE => 256,
        SYSCTL_SNAPSHOT_RESTORE => 448,
        // The strict check of a partition table on top (a "DeSo system" repaired from the stick).
        SYSCTL_DESOFS_REPAIR => 128,
        SYSCTL_SNAPSHOT_CREATE => 32,
        SYSCTL_STRESS | SYSCTL_SYNC | SYSCTL_DESOFS_UNMOUNT => 16,
        // A/B start: 8 KiB of state read, two FAT32 lookups, the text to a pipe.
        SYSCTL_BOOT_OK | SYSCTL_BOOT_UPDATE_BEGIN | SYSCTL_BOOT_UPDATE_END => 32,
        // The installer: a look at the disk like `desofs info`, both formats; END like the A/B ones.
        SYSCTL_INSTALL_CHECK | SYSCTL_INSTALL_REPAIR_CHECK | SYSCTL_INSTALL_BEGIN => 256,
        SYSCTL_INSTALL_END => 64,
        SYSCTL_RAMDISK if (1..=crate::block::RAM_DISK_MAX_MIB).contains(&arg) => ramdisk_kib(arg),
        // reboot, halt (they do not come back), and anything refused before it runs.
        _ => return Need::Free,
    };
    Need::Gated(kib * 1024)
}

/// The quota of syscall `nr` in KiB as the kernel uses it (the generated table; 0 – none /
/// split).  The mutants `smallquota` and `bigbounded` change it here, `abi.toml` stays as it is.
pub fn quota_kib(nr: u64) -> u32 {
    #[cfg(mem_mutant = "smallquota")]
    if nr == SYS_WRITE {
        return 16;
    }
    #[cfg(mem_mutant = "bigbounded")]
    if nr == SYS_CLOSE {
        return 1024;
    }
    HEAP_MAX_KIB.get(nr as usize).copied().unwrap_or(0)
}

/// `desofs ramdisk <MiB>`: the quota in KiB.
pub fn ramdisk_kib(mib: u64) -> usize {
    16 + 3 * mib as usize
}

/// The quota of an unlink on a file system of this kind: DeSoFS is gated (its journal and
/// cache work), the others are bounded.
pub fn unlink_kib(kind: &str) -> Option<usize> {
    (kind == "desofs").then_some(64)
}

/// Start of a call: reserve what it needs.  Err(ERROR_OUT_OF_MEMORY) – refused, nothing done.
pub fn begin(p: &mut Process, nr: u64, arg1: u64, arg2: u64) -> Result<(), i64> {
    debug_assert!(p.heap_ticket.is_none(), "a ticket left from the previous call");
    if let Need::Gated(bytes) = need(nr, arg1, arg2) {
        take(p, bytes)?;
    }
    Ok(())
}

fn take(p: &mut Process, bytes: usize) -> Result<(), i64> {
    #[cfg(mem_mutant = "noadmit")]
    {
        // Mutant (MEM TEST 2/5 must catch it): the gate lets every call through.
        let _ = (&p, bytes);
        return Ok(());
    }
    #[allow(unreachable_code)]
    match heap::reserve(bytes) {
        Some(t) => {
            // A second ticket in one call (should not happen) replaces the first – which
            // is given back by its Drop, so nothing stays promised.
            p.heap_ticket = Some(t);
            Ok(())
        }
        None => {
            REFUSED.fetch_add(1, Relaxed);
            Err(ERROR_OUT_OF_MEMORY)
        }
    }
}

/// End of a call: the ticket goes back (if the call had one).  A call ended by kill comes here
/// too (it returns ERROR_INTERRUPTED first, then the process exits).
pub fn end(p: &mut Process) {
    #[cfg(any(mem_mutant = "leakreserve", mem_mutant = "doublerelease"))]
    if crate::sched::should_exit() {
        if let Some(t) = p.heap_ticket.take() {
            // Mutants (MEM TEST 5/5 must catch them): the ticket of a killed call is never
            // given back / is given back twice.
            #[cfg(mem_mutant = "leakreserve")]
            core::mem::forget(t);
            #[cfg(mem_mutant = "doublerelease")]
            {
                heap::release_again(t.bytes());
                drop(t);
            }
        }
        return;
    }
    p.heap_ticket = None;
}

/// Unlink of a split class: called with the file system of the path, before the removal.
/// DeSoFS – reserve its quota now (refused = ERROR_OUT_OF_MEMORY, nothing removed).
pub fn unlink_gate(kind: &str) -> Result<(), crate::fs::FsError> {
    let Some(kib) = unlink_kib(kind) else { return Ok(()) };
    let Some(p) = crate::sched::current_process() else { return Ok(()) };
    if p.heap_ticket.is_some() {
        return Ok(());
    }
    take(p, kib * 1024).map_err(|_| crate::fs::FsError::OutOfMemory)
}

/// Every exit path of a process (exit_current: exit, kill, an exception): the ticket of the
/// call it was in goes back now, not when the process is freed.
pub fn cleanup(p: &mut Process) {
    if p.heap_ticket.take().is_some() {
        CLEANED.fetch_add(1, Relaxed);
    }
}

/// An unbounded wait inside a call: `wq.wait_until(cond, limit)` with the call's ticket given
/// back for the time it sleeps.  The ticket goes in the scheduler's hook right before the task
/// really sleeps – under the scheduler lock, after the condition said no (`wait_until_hooked`) –
/// so a wait whose condition already holds keeps its ticket and cannot be refused for nothing.
/// After a real sleep the same bytes are reserved again before the caller looks at the data;
/// Err(ERROR_OUT_OF_MEMORY) when that does not fit (nothing was taken – the data stays where it
/// is).  A task told to exit does not reserve again (it returns ERROR_INTERRUPTED and ends).
/// Without a ticket (a kernel task, a call of another class) this is just the wait.  The hook
/// may run more than once (the task sleeps again after a wake that was not for it): the first
/// time it gives the ticket back, later there is nothing to give.
pub fn wait(wq: &crate::sched::sync::WaitQueue, cond: impl FnMut() -> bool, limit: Option<u64>) -> Result<bool, i64> {
    let Some(p) = crate::sched::current_process() else { return Ok(wq.wait_until(cond, limit)) };
    let pp: *mut Process = p;
    let mut given: Option<usize> = None;
    let (woke, slept) = wq.wait_until_hooked(
        cond,
        limit,
        &mut || {
            // SAFETY: the process of the current task, which is this task (it is about to
            // sleep): nobody else touches its ticket.
            let p = unsafe { &mut *pp };
            give_back(p, &mut given);
        },
    );
    let Some(bytes) = given else {
        if !slept {
            WAIT_NOSLEEP.fetch_add(1, Relaxed);
        }
        return Ok(woke);
    };
    WAIT_GIVEN.fetch_add(1, Relaxed);
    if crate::sched::should_exit() {
        return Ok(woke);
    }
    // SAFETY: as above.
    let p = unsafe { &mut *pp };
    match heap::reserve(bytes) {
        Some(t) => {
            p.heap_ticket = Some(t);
            WAIT_AGAIN.fetch_add(1, Relaxed);
            Ok(woke)
        }
        None => {
            WAIT_REFUSED.fetch_add(1, Relaxed);
            Err(ERROR_OUT_OF_MEMORY)
        }
    }
}

/// The hook before a real sleep: the ticket goes back once (its size remembered).  Under the
/// scheduler lock – the ticket's Drop is an atomic update of RESERVED, nothing else.
fn give_back(p: &mut Process, given: &mut Option<usize>) {
    #[cfg(mem_mutant = "holdwait")]
    {
        // Mutant (MEM TEST 5/5 must catch it): the ticket stays while the task sleeps.
        let _ = (p, given);
        return;
    }
    #[allow(unreachable_code)]
    if given.is_none() {
        if let Some(t) = p.heap_ticket.take() {
            *given = Some(t.bytes());
        }
    }
}

/// The last wait of a call that does nothing with the heap after it (wait_many: it only
/// reads the readiness of its objects and leaves their observer lists): the ticket goes back in
/// the same hook before a real sleep and is not reserved again (the exception W1 of the plan –
/// reserving would only give it back at once, and a refusal there would fail a call that needs
/// nothing).  Without a sleep the ticket stays to the end of the call.
pub fn wait_last(wq: &crate::sched::sync::WaitQueue, cond: impl FnMut() -> bool, limit: Option<u64>) -> bool {
    let Some(p) = crate::sched::current_process() else { return wq.wait_until(cond, limit) };
    let pp: *mut Process = p;
    let mut given: Option<usize> = None;
    let (woke, slept) = wq.wait_until_hooked(
        cond,
        limit,
        &mut || {
            // SAFETY: as in `wait`.
            let p = unsafe { &mut *pp };
            give_back(p, &mut given);
        },
    );
    if given.is_some() {
        WAIT_LAST.fetch_add(1, Relaxed);
    } else if !slept {
        WAIT_NOSLEEP.fetch_add(1, Relaxed);
    }
    #[cfg(selftest)]
    w1_woke();
    woke
}

/// MEM TEST (W1): what a wait_many allocated between its wake and the end of the call – the
/// task's call counter at the wake, compared in `w1_end` (syscall_dispatch, after wait_many).
#[cfg(selftest)]
pub static W1_AFTER_WAKE_MAX: AtomicU64 = AtomicU64::new(0);
#[cfg(selftest)]
pub static W1_CALLS: AtomicU64 = AtomicU64::new(0);

#[cfg(selftest)]
fn w1_woke() {
    if let Some(p) = crate::sched::current_process() {
        p.w1_alloc_at_wake = Some(crate::memory::heapacct::call_alloc_now());
    }
}

/// syscall_dispatch, at the end of wait_many (selftest build): allocations after the wake.
#[cfg(selftest)]
pub fn w1_end(p: &mut Process) {
    if let Some(at) = p.w1_alloc_at_wake.take() {
        let now = crate::memory::heapacct::call_alloc_now();
        W1_AFTER_WAKE_MAX.fetch_max(now.saturating_sub(at), Relaxed);
        W1_CALLS.fetch_add(1, Relaxed);
    }
}

/// Gated calls that report a refusal through their normal result (abigen's
/// HEAP_REFUSE_UNCHANGED): brk returns the end of the heap, unchanged.
pub fn refuse_unchanged(nr: u64) -> bool {
    nr == SYS_BRK
}

/// Checks at start (selftest): the generated table agrees with the class rules and the
/// bounded sum the description was checked against.
#[cfg(selftest)]
pub fn check_table() -> Result<(), &'static str> {
    use super::abi_generated::{HEAP_BOUNDED, HEAP_NONE, HEAP_SUM};
    let (cpus, procs, switch_kib, split_kib, limit) = HEAP_SUM;
    if split_kib != SPLIT_BOUNDED_KIB {
        return Err("split bounded quota differs from abigen");
    }
    let mut bmax = split_kib;
    for (n, &c) in HEAP_CLASS.iter().enumerate() {
        let q = quota_kib(n as u64);
        match c {
            HEAP_GATED | HEAP_BOUNDED if q == 0 || q % 16 != 0 => return Err("gated / bounded without a quota"),
            HEAP_NONE | HEAP_SPLIT if q != 0 => return Err("none / split with a quota"),
            HEAP_BOUNDED => bmax = bmax.max(q),
            _ => {}
        }
    }
    if cpus as u32 * bmax + procs as u32 * switch_kib > limit {
        return Err("bounded sum over half the reserve (the kernel's table)");
    }
    if (limit as usize) * 1024 * 2 > heap::KERNEL_RESERVE {
        return Err("bounded limit over half the kernel reserve");
    }
    Ok(())
}
