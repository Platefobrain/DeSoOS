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

**How it is tested.** MEM TEST (5 parts, `kernel/user/test_mem.rs` + `/bin/memtest2`): the gate closes at its line;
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
