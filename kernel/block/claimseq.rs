// The disk claim: one owner at a time takes a disk for itself (`desofs check`, `repair`,
// `format`), and while it holds it no other write or flush reaches the disk.
//
// No `use` and no dependencies: kernel/block/mod.rs includes this file with `include!` and so
// do the host tests (tests/clockhost – the protocol under `loom`, with the same functions and
// the same orderings).  The including file supplies `A64` (an atomic u64 with `load`,
// `fetch_add`, `fetch_sub` and `compare_exchange`) and `SeqCst`.
//
// The words: `claim` – 0 free, otherwise the owner's number (from a counter that never
// repeats); `mounted` – how many DeSoFS volumes of the disk are alive.  The caller runs
// `claim_try` and `claim_release` under the disk's lock, and every write goes through
// `write_enter` – the claim is read under the lock the write itself then runs under – so a
// write already going on ends before a claim succeeds, and a write that comes later sees the
// claim.  `exclusive_enter` and `mount_enter` read the other word after changing their own (all
// SeqCst): of a claim and a mount racing, at least one sees the other and gives up; both may
// give up, never both go on.  That read is a read-modify-write (`fetch_add(0)`), not a load: an
// RMW reads the newest value and orders itself after the other side's RMW, so the rule holds
// even where SeqCst is modelled weaker than in C++ (loom: acquire / release – with plain loads
// it reports both going on).

/// Takes a free claim for `id` (never 0).
pub fn claim_try(claim: &A64, id: u64) -> bool {
    id != 0 && claim.compare_exchange(0, id, SeqCst, SeqCst).is_ok()
}

/// Gives back the claim of `id` – only its own (a claim taken by someone else stays).
pub fn claim_release(claim: &A64, id: u64) -> bool {
    id != 0 && claim.compare_exchange(id, 0, SeqCst, SeqCst).is_ok()
}

/// Takes the disk's lock (`lock`) and asks under it whether a write of `owner` may go on:
/// Some(guard) – write while holding it; None – refused (the lock given back).  The question
/// and the write are one stretch under the lock: no claim comes between them.
pub fn write_enter<G>(lock: impl FnOnce() -> G, claim: &A64, owner: u64) -> Option<G> {
    let g = lock();
    if write_allowed(claim, owner) {
        Some(g)
    } else {
        drop(g);
        None
    }
}

/// Whether a write of `owner` (0 – an ordinary write, not a claim's) may go to the disk.
pub fn write_allowed(claim: &A64, owner: u64) -> bool {
    let c = claim.load(SeqCst);
    c == 0 || (owner != 0 && c == owner)
}

/// A claim that excludes mounted volumes: taken, then the mount count read; a mounted volume
/// – given back, false.
pub fn exclusive_enter(claim: &A64, mounted: &A64, id: u64) -> bool {
    if !claim_try(claim, id) {
        return false;
    }
    if mounted.fetch_add(0, SeqCst) != 0 {
        claim_release(claim, id);
        return false;
    }
    true
}

/// A volume coming alive: counted, then the claim read; a claim – the count taken back, false.
pub fn mount_enter(mounted: &A64, claim: &A64) -> bool {
    mounted.fetch_add(1, SeqCst);
    if claim.fetch_add(0, SeqCst) != 0 {
        mounted.fetch_sub(1, SeqCst);
        return false;
    }
    true
}

/// A volume gone.
pub fn mount_leave(mounted: &A64) {
    mounted.fetch_sub(1, SeqCst);
}
