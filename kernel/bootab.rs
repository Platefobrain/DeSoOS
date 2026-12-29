// A/B start: what the selector (boot/dssel.rs) passed on, and the three sysctl actions that
// change /EFI/DESO/STATE on the boot partition ("DeSo boot"): BOOT_OK (only init – the
// trial slot started well), BOOT_UPDATE_BEGIN and BOOT_UPDATE_END (desoupdate, around writing
// the other slot).  The state's format: common/bootstate.rs.  docs/ARCHITECTURE.md, "A/B start".
//
// The state file is never written through the file system: its two copies are found once
// through FAT32 (`Fat32::data_place` – a read of the directory and the FAT), checked to lie
// each in its own 4 KiB block of the disk, and overwritten in place, sector by sector, with a
// flush after each copy – no directory entry, no time stamp, no allocation, nothing the /esp
// mount caches.
//
// One action at a time (ACTIONS): each reads the state, decides and writes it as one step, so two
// of them can never both start from the same state and lose one write.  One update at a time
// (OWNER): BOOT_UPDATE_BEGIN belongs to the process that asked, until its BOOT_UPDATE_END or its
// end – in memory only, so an update cut short by a power loss just starts again.

use alloc::format;
use alloc::string::String;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::serial_println;

#[path = "../common/bootstate.rs"]
#[allow(dead_code)]
pub mod state;

use state::State;

/// Held by every action from its first look at OWNER and the state to the last write.
static ACTIONS: crate::sched::sync::Mutex<()> = crate::sched::sync::Mutex::new_named("boot state", ());
/// The process whose update is running (0 = none).  Set and cleared by its own actions under
/// ACTIONS; at its end cleared by `process_ended`.
static OWNER: AtomicU64 = AtomicU64::new(0);

static SLOT: AtomicU64 = AtomicU64::new(0);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static PART_LO: AtomicU64 = AtomicU64::new(0);
static PART_HI: AtomicU64 = AtomicU64::new(0);

const STATE_PATH: &str = "/EFI/DESO/STATE";

/// From BootInfo, once at startup.
pub fn init(boot: &crate::bootinfo::BootInfo) {
    let slot = boot.boot_slot;
    let mut lo = [0u8; 8];
    let mut hi = [0u8; 8];
    lo.copy_from_slice(&boot.boot_partition[..8]);
    hi.copy_from_slice(&boot.boot_partition[8..]);
    PART_LO.store(u64::from_le_bytes(lo), Ordering::SeqCst);
    PART_HI.store(u64::from_le_bytes(hi), Ordering::SeqCst);
    // Called before the heap exists: no String here, the GUID is printed field by field.
    if slot == state::SLOT_A as u64 || slot == state::SLOT_B as u64 {
        SLOT.store(slot, Ordering::SeqCst);
        GENERATION.store(boot.boot_generation, Ordering::SeqCst);
        serial_println!("[BOOT] A/B start: slot {}, STATE generation {}", state::slot_name(slot as u8), boot.boot_generation);
    } else {
        serial_println!("[BOOT] not an A/B start (DSB started directly)");
    }
    let g = &boot.boot_partition;
    if *g == [0u8; 16] {
        serial_println!("[BOOT] started from an unknown partition (no GPT)");
        return;
    }
    serial_println!(
        "[BOOT] started from partition {:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g[3], g[2], g[1], g[0], g[5], g[4], g[7], g[6], g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15]
    );
}

/// The slot this start came from (0 = not an A/B start).
pub fn slot() -> u8 {
    SLOT.load(Ordering::SeqCst) as u8
}

/// The unique GUID of the partition the firmware started DSB from (zeros – unknown).
pub fn partition() -> [u8; 16] {
    let mut g = [0u8; 16];
    g[..8].copy_from_slice(&PART_LO.load(Ordering::SeqCst).to_le_bytes());
    g[8..].copy_from_slice(&PART_HI.load(Ordering::SeqCst).to_le_bytes());
    g
}

/// This system started from a USB stick (`note_stick`, once at the start of the file systems).
static STICK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Called by `fs::init`, when the internal disks are there and no USB disk is yet: a start from a
/// partition none of them has came from a stick.
pub fn note_stick() {
    let g = partition();
    let internal = (0..crate::block::count()).any(|i| crate::block::partition_id(i).is_some_and(|p| p.1 == g));
    STICK.store(slot() == 0 && g != [0u8; 16] && !internal, Ordering::SeqCst);
}

/// Started from a USB stick: /disk is that stick's or nobody's internal disk's (block/usbdisk.rs).
pub fn from_stick() -> bool {
    STICK.load(Ordering::SeqCst)
}

/// The GUID as GPT tools print it (the first three fields little endian).
pub fn guid_text(g: &[u8; 16]) -> String {
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g[3], g[2], g[1], g[0], g[5], g[4], g[7], g[6], g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15]
    )
}

/// The open state file: the partition (block device number) and the disk sectors of its two
/// copies, checked.
pub(crate) struct Places {
    disk: usize,
    pub lba: [u64; 2],
    /// The claim the state is written in the name of (0 – nobody's; the installer holds one).
    owner: u64,
}

/// Why the state could not be read or written – the text goes to the caller and the log.
pub(crate) type Res<T> = Result<T, (i64, String)>;

fn refuse<T>(code: i64, why: String) -> Res<T> {
    serial_println!("[BOOT] {}", why);
    Err((code, why))
}

/// The partition with the start's unique GUID, of type "EFI System" – exactly one: with a clone
/// of the disk connected nobody can tell which of the two is meant, so neither is used.
pub(crate) fn boot_partition() -> Res<usize> {
    let want = partition();
    let mut found = None;
    let mut n = 0;
    for i in 0..crate::block::count() {
        if crate::block::partition_kind(i) == Some(crate::block::gpt::ESP_NAME) && crate::block::partition_id(i).is_some_and(|p| p.1 == want) {
            found = Some(i);
            n += 1;
        }
    }
    match (n, found) {
        (1, Some(i)) => Ok(i),
        (0, _) => refuse(crate::userspace::syscalls::ERROR_IO, format!("the start's partition {} is not here", guid_text(&want))),
        _ => refuse(crate::userspace::syscalls::ERROR_IO, format!("{} partitions with the start's GUID {} (a cloned disk?) - none is used", n, guid_text(&want))),
    }
}

/// Which partition may be /esp: None – not an A/B start (any will do); Some(None) – an A/B
/// start whose own partition is not here or not the only one: no /esp at all; Some(Some(i)) –
/// this one and no other.
pub fn own_esp() -> Option<Option<usize>> {
    (slot() != 0).then(|| boot_partition().ok())
}

/// Process `id` has an update running: the only program that may write to /esp now (fs/mod.rs).
pub fn updating(id: u64) -> bool {
    id != 0 && OWNER.load(Ordering::SeqCst) == id
}

/// A process has ended and its handles are closed – its last write is over: an update it had
/// begun is no longer running (the slot stays "being written" until the next one).
pub fn process_ended(id: u64) {
    if id != 0 && OWNER.compare_exchange(id, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
        serial_println!("[BOOT] process {} ended in the middle of an update - its slot stays unfinished", id);
    }
}

/// Finds both copies on partition `disk` and checks where they lie: each inside one cluster,
/// on a 4 KiB boundary of the disk, the two in different clusters.
pub(crate) fn places(disk: usize, owner: u64) -> Res<Places> {
    use crate::userspace::syscalls::ERROR_IO;
    let mut fs = match crate::fs::fat32::Fat32::open(disk) {
        Ok(f) => f,
        Err(e) => return refuse(ERROR_IO, format!("the start's partition: {}", e)),
    };
    let start = crate::block::partition_id(disk).map(|p| p.2).unwrap_or(0);
    let mut lba = [0u64; 2];
    let mut clusters = [0u32; 2];
    for k in 0..2 {
        match fs.data_place(STATE_PATH, (k * state::COPY) as u64) {
            Ok((l, c, room)) => {
                if room < state::COPY || (start + l) % 8 != 0 {
                    return refuse(ERROR_IO, String::from("STATE not aligned (each copy must fill one 4 KiB block of the disk) - nothing written"));
                }
                lba[k] = l;
                clusters[k] = c;
            }
            Err(e) => return refuse(ERROR_IO, format!("{}: {}", STATE_PATH, e)),
        }
    }
    if clusters[0] == clusters[1] {
        return refuse(ERROR_IO, String::from("STATE not aligned (both copies in one cluster) - nothing written"));
    }
    Ok(Places { disk, lba, owner })
}

pub(crate) fn read_file(p: &Places) -> Res<[u8; state::FILE]> {
    let mut f = [0u8; state::FILE];
    for k in 0..2 {
        if let Err(e) = crate::block::read(p.disk, p.lba[k], &mut f[k * state::COPY..(k + 1) * state::COPY]) {
            return refuse(crate::userspace::syscalls::ERROR_IO, format!("STATE read: {}", e));
        }
    }
    Ok(f)
}

/// Writes copy `k` and flushes the disk; the other copy is untouched.
pub(crate) fn write_copy(p: &Places, k: usize, s: &State) -> Res<()> {
    let mut b = [0u8; state::COPY];
    s.encode(&mut b);
    write_raw(p, k, &b)
}

/// Copy `k` as these bytes, flushed.
pub(crate) fn write_raw(p: &Places, k: usize, b: &[u8; state::COPY]) -> Res<()> {
    if let Err(e) = crate::block::write_for(p.disk, p.owner, p.lba[k], b).and_then(|_| crate::block::flush_for(p.disk, p.owner)) {
        return refuse(crate::userspace::syscalls::ERROR_IO, format!("STATE write: {}", e));
    }
    Ok(())
}

/// The current state, read where it lies on the start's partition.
fn load() -> Res<(Places, usize, State)> {
    let disk = boot_partition()?;
    let p = places(disk, 0)?;
    let f = read_file(&p)?;
    match state::current(&f) {
        Some((k, s)) => Ok((p, k, s)),
        None => refuse(crate::userspace::syscalls::ERROR_IO, String::from("STATE: no valid copy")),
    }
}

fn store(p: &Places, k: usize, cur: &State, new: State) -> Res<State> {
    let Some((w, n)) = state::next(k, cur, new) else {
        return refuse(crate::userspace::syscalls::ERROR_IO, String::from("STATE: generation exhausted"));
    };
    write_copy(p, w, &n)?;
    Ok(n)
}

pub const BOOT_OK: u64 = crate::shell::SYSCTL_BOOT_OK;
pub const UPDATE_BEGIN: u64 = crate::shell::SYSCTL_BOOT_UPDATE_BEGIN;
pub const UPDATE_END: u64 = crate::shell::SYSCTL_BOOT_UPDATE_END;

/// Whether `op` is one of the A/B actions.
pub fn is_boot_op(op: u64) -> bool {
    matches!(op, BOOT_OK | UPDATE_BEGIN | UPDATE_END)
}

/// The A/B actions of sysctl.  `caller`: the process; `from_init`: it is init; `updater`: it was
/// started from the sealed /bin/desoupdate.  Ok = the text for the output handle; Err = (error code,
/// the text).
pub fn sysctl(op: u64, arg: u64, caller: u64, from_init: bool, updater: bool) -> Result<String, (i64, String)> {
    use crate::userspace::syscalls::{ERROR_ACCESS_DENIED, ERROR_INVALID_ARGUMENT, ERROR_NOT_SUPPORTED};
    let _one = ACTIONS.lock();
    let booted = slot();
    match op {
        BOOT_OK => {
            if !from_init {
                return Err((ERROR_ACCESS_DENIED, String::from("boot ok: only init confirms a start\n")));
            }
            if arg != 0 {
                return Err((ERROR_INVALID_ARGUMENT, String::from("boot ok takes no argument\n")));
            }
            #[cfg(selftest)]
            if let Some(e) = test_refusal() {
                return Err((e, String::from("boot ok refused by the self-test\n")));
            }
            if booted == 0 {
                return Ok(String::from("boot ok: not an A/B start - nothing to confirm\n"));
            }
            let (p, k, cur) = load().map_err(nl)?;
            if cur.active == booted {
                return Ok(if cur.trial == 0 {
                    format!("boot ok: slot {} is already the active one\n", state::slot_name(booted))
                } else {
                    format!("boot ok: running the active slot {} - the trial of {} did not start and is rejected at the next start\n", state::slot_name(booted), state::slot_name(cur.trial))
                });
            }
            let seen = GENERATION.load(Ordering::SeqCst);
            if cur.trial != booted || !cur.started || cur.generation != seen {
                let why = format!(
                    "boot ok refused: started slot {} with STATE generation {}, now trial {} started {} generation {}",
                    state::slot_name(booted),
                    seen,
                    state::slot_name(cur.trial),
                    cur.started,
                    cur.generation
                );
                serial_println!("[BOOT] {}", why);
                return Err((ERROR_INVALID_ARGUMENT, why + "\n"));
            }
            let mut n = cur;
            n.active = booted;
            n.trial = 0;
            n.started = false;
            n.set_slot(booted, state::GOOD);
            let n = store(&p, k, &cur, n).map_err(nl)?;
            serial_println!("[BOOT] slot {} confirmed - active from now on (STATE generation {})", state::slot_name(booted), n.generation);
            Ok(format!("boot ok: slot {} confirmed (STATE generation {})\n", state::slot_name(booted), n.generation))
        }
        // The handle alone is not enough: /esp opens for whoever begins.
        UPDATE_BEGIN | UPDATE_END if !updater => Err((ERROR_ACCESS_DENIED, String::from("only /bin/desoupdate updates\n"))),
        UPDATE_BEGIN => {
            if arg != 0 {
                return Err((ERROR_INVALID_ARGUMENT, String::from("update begin takes no argument\n")));
            }
            if booted == 0 {
                return Err((ERROR_NOT_SUPPORTED, String::from("not an A/B start - this system is not updated with desoupdate\n")));
            }
            // Only this action sets OWNER, under ACTIONS: checked and taken as one step.
            let owner = OWNER.load(Ordering::SeqCst);
            if owner != 0 {
                return Err((ERROR_ACCESS_DENIED, format!("another update is running (process {})\n", owner)));
            }
            let (p, k, cur) = load().map_err(nl)?;
            if cur.active != booted {
                return Err((ERROR_NOT_SUPPORTED, format!("started from slot {}, not the active slot {} - recovery first\n", state::slot_name(booted), state::slot_name(cur.active))));
            }
            // desoupdate writes the slot through /esp: it must be this partition.
            if crate::fs::esp_disk() != Some(p.disk) {
                return Err((ERROR_NOT_SUPPORTED, String::from("/esp is not the partition this system started from\n")));
            }
            let target = state::other(booted);
            let mut n = cur;
            n.trial = 0;
            n.started = false;
            n.set_slot(target, state::WRITING);
            store(&p, k, &cur, n).map_err(nl)?;
            OWNER.store(caller, Ordering::SeqCst);
            serial_println!("[BOOT] slot {} is being written (process {})", state::slot_name(target), caller);
            Ok(format!("slot {}\n", state::slot_name(target)))
        }
        UPDATE_END => {
            if booted == 0 {
                return Err((ERROR_NOT_SUPPORTED, String::from("not an A/B start\n")));
            }
            if OWNER.load(Ordering::SeqCst) != caller {
                return Err((ERROR_ACCESS_DENIED, String::from("update end: this process has no update running\n")));
            }
            let target = state::other(booted);
            if arg != target as u64 {
                return Err((ERROR_INVALID_ARGUMENT, format!("update end: the slot being written is {}\n", state::slot_name(target))));
            }
            let (p, k, cur) = load().map_err(nl)?;
            if cur.active != booted || cur.slot(target) != state::WRITING {
                return Err((ERROR_INVALID_ARGUMENT, format!("update end: slot {} is {}, not being written\n", state::slot_name(target), state::state_name(cur.slot(target)))));
            }
            let mut n = cur;
            n.set_slot(target, state::GOOD);
            n.trial = target;
            n.started = false;
            store(&p, k, &cur, n).map_err(nl)?;
            OWNER.store(0, Ordering::SeqCst);
            serial_println!("[BOOT] slot {} written - it is tried at the next start", state::slot_name(target));
            Ok(format!("slot {}: tried at the next start (it must confirm, or the start after it goes back to {})\n", state::slot_name(target), state::slot_name(booted)))
        }
        _ => Err((ERROR_INVALID_ARGUMENT, String::new())),
    }
}

fn nl(e: (i64, String)) -> (i64, String) {
    (e.0, e.1 + "\n")
}

/// Self-tests (UPDATE TEST): the generation the start saw (Some – set it, to see a mismatch
/// refused); returns the value before.
#[cfg(selftest)]
pub fn test_generation(set: Option<u64>) -> u64 {
    let old = GENERATION.load(Ordering::SeqCst);
    if let Some(g) = set {
        GENERATION.store(g, Ordering::SeqCst);
    }
    old
}

/// Self-tests (UPDATE TEST): init's BOOT_OK requests since `test_refuse`, how many of them are
/// still to be refused, and with which error.
#[cfg(selftest)]
static OK_ASKED: AtomicU64 = AtomicU64::new(0);
#[cfg(selftest)]
static OK_REFUSE: AtomicU64 = AtomicU64::new(0);
#[cfg(selftest)]
static OK_ERROR: core::sync::atomic::AtomicI64 = core::sync::atomic::AtomicI64::new(0);

/// Self-tests: the next `n` BOOT_OK requests of init are refused with `error` before anything is
/// read or written; the count of requests starts again at 0.
#[cfg(selftest)]
pub fn test_refuse(n: u64, error: i64) {
    OK_REFUSE.store(0, Ordering::SeqCst);
    OK_ERROR.store(error, Ordering::SeqCst);
    OK_ASKED.store(0, Ordering::SeqCst);
    OK_REFUSE.store(n, Ordering::SeqCst);
}

/// Self-tests: nothing refused any more (the count stays).
#[cfg(selftest)]
pub fn test_refuse_end() {
    OK_REFUSE.store(0, Ordering::SeqCst);
}

/// Self-tests: init's BOOT_OK requests since `test_refuse`.
#[cfg(selftest)]
pub fn test_asked() -> u64 {
    OK_ASKED.load(Ordering::SeqCst)
}

/// One request counted; Some = refuse it (called under ACTIONS).
#[cfg(selftest)]
fn test_refusal() -> Option<i64> {
    OK_ASKED.fetch_add(1, Ordering::SeqCst);
    let left = OK_REFUSE.load(Ordering::SeqCst);
    if left == 0 {
        return None;
    }
    OK_REFUSE.store(left - 1, Ordering::SeqCst);
    Some(OK_ERROR.load(Ordering::SeqCst))
}

/// Self-tests (UPDATE TEST): the process whose update is running (0 = none).
#[cfg(selftest)]
pub fn test_owner() -> u64 {
    OWNER.load(Ordering::SeqCst)
}

/// Self-tests (UPDATE TEST): the current state as one line, or why there is none.
#[cfg(selftest)]
pub fn describe() -> String {
    let _one = ACTIONS.lock();
    match load() {
        Ok((_, k, s)) => format!(
            "copy {} generation {} active {} trial {} started {} A {} B {}",
            k,
            s.generation,
            state::slot_name(s.active),
            state::slot_name(s.trial),
            s.started as u8,
            state::state_name(s.slots[0]),
            state::state_name(s.slots[1])
        ),
        Err((_, why)) => format!("none ({})", why),
    }
}
