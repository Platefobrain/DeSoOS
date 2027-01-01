# DeSo OS security notes

One entry per threat the system answers: what an attacker can do, what stops it, how a test shows it, and what is
not covered. The design behind each entry is in [ARCHITECTURE](ARCHITECTURE.md); this file says what the design
promises and where the promise ends.

## 1. Programs using up the kernel heap (denial of service) – v0.91

**Threat.** Any program – or many at once – makes the kernel allocate until its heap (64 MiB) is gone. A stable Rust
kernel cannot fail an infallible allocation (`Box`, `Arc`, `Vec` growth): an empty heap is a panic, so this would
stop the whole machine. Ways in: many processes in memory-hungry calls at the same moment (each sees "there is
room" before any of them allocates), many processes each holding a little (waiting calls, objects, memory areas),
calls whose need depends on their arguments.

**What stops it.**
- **The kernel reserve.** Programs are stopped 8 MiB before the heap is full; that last part belongs to the kernel
  (the scheduler, process exit, interrupts, services' kernel side).
- **Every syscall has a class** (`heap` in `abi/abi.toml`, checked by `tools/abigen.py`, the table generated into
  the kernel): `gated` calls reserve their quota before they work and get `ERROR_OUT_OF_MEMORY` when it does not fit
  (`brk` reports its end unchanged); `bounded` calls (close, wait, kill, munmap, seek, irq_read, screen_present,
  screen_event) must always work and hold at most 16 KiB, nothing while off the CPU; `none` calls allocate nothing;
  `split` calls (`sysctl`, `unlink`, `unlinkat`) choose per argument. Quotas come from measurement (the most a call
  held at once in every calibration run × 1.5) or from the code when it gives more.
- **Reservations, not a look at the heap.** A reservation adds to the promised total first and checks after it
  (`heap::reserve`), so two callers never get the same last bytes and a caller preempted in the middle cannot check
  against an old value. A model of every interleaving runs on the host (MEM HOST TEST 5/6).
- **The ticket goes back exactly once** – at the end of the call, on every way a process ends, or by its Drop.
- **A waiting call holds no reservation.** A call that waits for an unbounded time (a pipe, a channel, a line or a
  key from the console) gives its ticket back right before it really sleeps – under the scheduler lock – and
  reserves again after the wake, before it takes any data; refused = `ERROR_OUT_OF_MEMORY`, the data stays.
  `wait_many` gives it back for good (approved exception W1: after the wake it allocates nothing). So a thousand
  waiting programs cannot block everyone else's reservations.
- **The bounded sum.** 16 CPUs × 16 KiB on the CPU + 1024 processes × 1 KiB off it = 1.25 MiB at most, well inside the
  reserve – checked when the description is built, when the kernel starts, and against every run's measurement.
- **Every run is measured against the quotas** (self-tests, the soak, the calibration): a gated or bounded call whose
  measured need was above its quota, a `none` call that allocated, a bounded call holding more than 1 KiB off the CPU, a
  gated call going into the reserve beyond its ticket, a system kernel task over 256 KiB, interrupts over 64 KiB per
  CPU – each is a test failure (`quota_ok=no`). A call's need is the smaller of two estimates of that same call (the
  heap's growth in its clean window, its own allocations less its own frees); this finds quotas set too low in the
  calls that ran, it does not prove a call can never need more – both estimates can be low (another task freeing in
  the window, up to 16 KiB; a call that frees other tasks' blocks before it allocates). The protection itself is the
  reservation before the call and the reserve.

**How it is tested.** MEM TEST (5 parts, `kernel/tests/mem.rs` + `/bin/memtest2`): the gate closes at its line;
every gated call and branch is refused at a full heap; the bounded calls work there; 32 writers at once with room
for two – some refused, the heap never closer than 4 MiB to its maximum, no grant above the line; writers killed in
the middle – nothing stays promised or is given back twice; up to 1000 waiters hold no reservation while others
still get theirs; `wait_many` woken, timed out and killed at a full heap – no reservation, no allocation, no
observer left. `tests/mem-mutants.sh`: nine broken builds (the gate open, the check without the promises, a ticket
leaked or given back twice, write ungated, a too small quota, wait holding memory while it sleeps, a too big bounded
quota, waiting with the ticket) – each must make MEM TEST fail.

**Not covered.**
- Physical memory of processes (their pages): a separate reserve of frames (1/16), not this heap.
- Malicious drivers with DMA: the IOMMU ([iommu/](iommu/README.md)).
- Heap fragmentation: the heap is first-fit and cannot move blocks; after it was nearly full, free room can be in
  pieces (seen in tests: 42 MiB free in 416 pieces, the largest 6.7 MiB). The rule is that nothing in the kernel
  allocates megabytes in one block.
- ramfs files: their data is on the heap within the ramfs limit (24 MiB, counted by length, holes included); one
  `write` stores only its bytes (holes cost nothing), so it stays within its quota whatever its offset.
- RAM disks: their list of frames (2 KiB per MiB) stays on the heap until restart – 4 disks × 1024 MiB = 8 MiB; only
  with the SYSCTL handle, which the kernel gives only to `init` (and to its own tests).
- Quotas measured, not proven: a new code path with a bigger need shows up in the next run's quota check as a failure,
  not before – and only if that run's estimates of the call are not both low (above).

### Large kernel blocks – v0.92.10 – v0.92.13

- Blocks of 256 KiB or more come from their own area, page by page (ARCHITECTURE, "Large blocks"): a heap broken into
  pieces no longer turns a large kernel allocation into a panic while there is room in the budget – the same 64 MiB
  budget and the same gate as before, so nothing new a program can use up.
- Guard pages before and after every large block and unmapping at free turn some memory errors (running past a block,
  use after free until the range is given out again) into a page fault instead of a quiet write into other data – a
  diagnostic, not a guarantee.
- The order at free – entries cleared, every CPU's TLB invalidated and acknowledged, only then the frames back – keeps a
  CPU from writing through a stale entry into a frame given to someone else; LARGE TEST 4–6/11 and the mutants
  `noflush` / `freebeforeflush` check it.
- When the area cannot give a block the heap is tried after a full rollback – the same behaviour as before the area,
  counted (`large_fallbacks`), so a filled area shows up in the measurement instead of quietly.
- The 64 MiB limit of the heap and the large-block area together is one counter (v0.92.13, ARCHITECTURE "One
  budget"): taken with a compare-exchange before any memory is given and given back after it is freed, so the two
  can no longer both pass a check at the same moment and go past 64 MiB by one allocation. Before, the window existed
  only in the code (never seen in a test); it did not corrupt memory – the area has its own addresses and the kernel
  keeps its 8 MiB reserve – but the limit was not exact. MEM TEST 6 and the mutant `budgetskip` check it.
- Device memory (DMA) never comes from the heap or the large-block area – only from frames.

## 2. A service that hangs, or a program that pretends to be init – v0.92

**Threat.** A service (a driver in user space) stays alive but stops serving – a loop, a lost interrupt, a deadlock in
its own code: every client times out, and nothing ends it, because init only restarted services that ended. Or a
program tries to fake init's heartbeat or its `stop`, to keep a hung service "alive" or to stop one.

**What stops it.**
- **The heartbeat comes from init, on the service's connection channel.** Only init can send there (clients get
  channel ends of their own, `connect` hands the end over without letting the client write to the connection
  channel), so neither `ping N` nor `stop` can come from a program. The answer is checked strictly: exactly `pong N`
  with the number of the current question, no handle, on that question's own reply channel before init closed it;
  every handle that comes with anything else is closed by init (a service cannot make init hold handles). Numbers
  grow while init lives, so an answer of an old instance can never count for a new one.
- **The service answers from its main loop** (desolib `listen_recv`, called where it waits for its clients), so a
  service that still runs but no longer serves cannot pass – unlike a heartbeat the service sends on its own.
- **Never two instances** of a service (a new process only after `wait` gave the old PID back), so a restart never
  races the old process for its device or its clients.
- **Bad pulses leave nothing behind:** a heartbeat text with 0 or 2+ handles, or not exactly `ping N`, has every handle
  closed without an answer.

**How it is tested.** SVC HOST TEST (`tests/svchost.rs`: the rules of `user/lib/supervise.rs`, the file init includes,
with 18 broken copies that must fail); SVC TEST 6/7 (a hung echo and a hung netd come back by themselves, a slow one
does not, a late answer and an answer with a handle do not count and the handle is closed, 100 bad pulses against an
echod of the test's own leave no handle, stop and start at once never give two processes, start / stop refused on
the program channel); USB DISK TEST 4/4 (a hung usbd stopped with `/disk` mounted); `reliability-mutants.sh`
`noheartbeat`.

**Not covered.**
- A service with `heartbeat off` (the time service) or one that does not read its connection channel with
  `listen_recv` (or answer the same way) is not checked for hanging.
- A hung service is found after the heartbeat limit of init's supervision time (30 s by default; 90 s when it never
  answered) – clients wait that long, each with its own limit (`ERROR_TIMED_OUT`).
- A service that answers `pong` while its other work is stuck (a loop that only reads the connection channel) passes:
  the heartbeat proves the loop that accepts clients runs, not every part of the service.

## 3. A damaged or replaced kernel on the "DeSo boot" partition – v0.95

**Threat.** A slot file (`/EFI/DESO/A.EFI`, `B.EFI`) changes after `desoupdate` checked it – a bad block, a cut write,
another system writing to the partition – or an update is made of a file nobody signed.

**What stops it.**
- `desoupdate` changes nothing without a good signature (P-256, the package key store, a domain line of its own: a
  package index's signature never passes for a kernel) and compares what it wrote (length, SHA-256).
- The selector checks the same signature before **every** start, with the public keys built into it; a slot whose
  signature is missing or wrong does not start – the other one does if it is good, otherwise recovery.
- One update at a time; only the process that began it can finish it.
- With two partitions of the start's GUID (a clone) the kernel writes to neither.
- **No program writes to `/esp`** but the sealed `/bin/desoupdate`, and that only while its update runs (v0.95.4); each write asks
  again. **Before, any program with access to the files could replace the selector there** – the one file whose signature nobody checks.

**How it is tested.** UPDATE TEST (one changed byte, no signature file, a damaged signature, a shorter / longer file, a
read error, several updates at once, a clone of the disk); mutant `nobootsig`.

**Not covered.**
- **Someone who can write the partition.** The selector lies next to the slots and Secure Boot is off: they can replace
  it, and with it the check. The same holds for the state file. The check is against damage and mistakes. A program on DeSo OS cannot write there (above); another system
  on the computer, or someone with the disk in their hands, can.
- The user's own shell: `desofs format` of a partition of their choice is allowed to it.
- An older kernel with a good signature is accepted (no protection against going back).

## 4. The installer erasing or damaging something else – v0.95.3

**Threat.** `desoinstall` writes to a disk that also holds other systems: a wrong disk or partition, a partition table that lies, a
program that uses the installer's rights, another program writing at the same time, a power loss half-way.

**What stops it.**
- Only two partitions of exact name and type, after a check of the whole table (overlaps, bad entries, GUIDs, both copies); one
  fault or one read error – nothing is written. The disk itself stays read-only, each write passes two range checks.
- The user types the disk's name and then `ERASE`, on the keyboard, after seeing what is on both partitions.
- The kernel hears `INSTALL_*` only from the process it started from the sealed `/bin/desoinstall`; BEGIN only from the process that did
  CHECK. All of `/bin` is sealed (section 5).
- Both partitions are claimed for the whole installation; other writers get "busy".
- A disk that does not answer in time is off until the next start: a late command finds its memory as it was, and nothing more is
  sent (ARCHITECTURE, "Writing to an NVMe disk").
- The old boot state goes first, the new one is written last: never half an installation, never the old kernel without its `/disk`.

**How it is tested.** INSTALL TEST and its mutants; QEMU's own trace of the commands is the witness that no write leaves the two
partitions.

**Not covered.**
- Real SSDs: installed and started on one laptop so far (2027-01-01: the other partitions' entries and boot files unchanged, the disk's count of
  unsafe shutdowns too). Updates and a repair have not been run on a real one yet.
- A disk whose firmware lies about flushes.

## 5. A program that takes the place of the system's own – v0.95.4

**Threat.** The shell and init give rights by path: a driver gets its device, `/bin/desoupdate` the SYSCTL handle. A program that can write
the file at that path, add a manifest to `/etc/services`, or put a new name into `/bin` (looked up before `/disk/bin`) gets them.

**What stops it.** At boot the kernel seals every file of `/bin`, `/bin` itself, the manifests and `/etc/services`, like `/etc` before: nothing there
can be changed, removed, replaced, covered by a mount or added until the next start, which writes them anew from the image. Before v0.95.3
none of `/bin` was sealed, in v0.95.3 six programs; a manifest added to `/etc/services` counted as soon as init had died and was started again.

**How it is tested.** INSTALL TEST (`live`: every program, every way), CERT TEST, SVC TEST; mutant `binopen`.

**Not covered.** Programs on `/disk` have no owner: a program with access to the files can change another one in `/disk/bin` or a package's
directory. Those get no rights from the system, only what the user who types their name has.

## 6. A repair that damages what it should save – v0.95.4

**Threat.** `desoinstall --repair` touches the files, an old stick puts back a kernel that does not know the disk's format, a `desofs repair` or
`snapshot restore` leaves the disk open for writing, or another program writes to the partition while it runs.

**What stops it.** A repair of the start is given writes to "DeSo boot" alone; a DeSoFS of an unknown format is refused, an older kernel
warned about; the writes for files are given for one operation, inside its claim (ARCHITECTURE, "Recovery"). Since v0.95.5 a snapshot made or
deleted on an unmounted volume holds it too.

**How it is tested.** RECOVERY TEST; mutants `repairall`, `grantstays`, `restorenoclaim`, `snapnoclaim`.

**Not covered.** An older kernel is a warning, not a refusal.
