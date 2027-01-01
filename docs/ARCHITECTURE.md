# DeSo OS Architecture

How the system is built and how it works. Change history lives in `CHANGELOG.md`, test results and current limitations
in `docs/RELEASE.md`.

## Overview

DeSo OS is an x86_64 kernel written in Rust. It boots from UEFI (its own bootloader, DSB) and runs on
multiple cores (up to 16). It targets ordinary PCs and laptops as well as QEMU.

**A modular monolith now, a hybrid as the goal. Priority: speed.**

- The kernel keeps everything that almost every syscall passes through or that must keep up with an
  interrupt (memory, scheduler, IPC, VFS, basic drivers).
- User space gets what is large, risky and off the critical path (networking, USB, audio, GUI).
- Every driver sits behind a common interface (`BlockDevice`, `input`, `console`, `FileSystem`), so
  moving it to user space means swapping the implementation, not rewriting the system.
- **Measure first, then change.** Every performance decision is based on a profile and a stress run on
  real hardware (a 16-thread laptop) as well as QEMU.
- **Nothing "for AI" in the kernel.** The kernel enforces permissions (handles); an agent will be an
  ordinary program (see "Future: the DeSo AI agent").

Why not a pure microkernel: everything would depend on IPC, and without an IOMMU a driver with DMA can
write any memory anyway. Why not a monolith forever: a bug in a large, optional driver takes down the whole
system.

## Layers

```
                                 DeSo OS
                                    │
        ┌───────────────────────────┴───────────────────────────┐
     KERNEL                                                 USER SPACE
        │                                                       │
syscalls + handles ────────── boundary ────────── init, shell, programs (/bin)
        │                                                       │
  ┌─────┼────────────┬───────────┬─────────────┐                │
 MM Scheduler       IPC         VFS         drivers         services
  │  + locks     channels,  ramfs, DeSoFS  (console,       ┌────┴────┐
  │            shared memory   FAT32       serial, fb,    USB       NET    (GUI,
  │                  │           │         PS/2, PCI,                │       sound)
  │                  │      block cache    NVMe, virtio,             │
  │                  │           │         RTC)                      │
  │                  │           │             │                     │
  │                  ╚═══════════╪═════════════╪═════════════════════╡  data: shared memory
  │                            block           │                     │
  │                                            ╘═════════════════════╛  control: MMIO, IRQ→handle, DMA, (IOMMU)
  │
  ├──────── random numbers (getrandom), wall clock (time) ────────
  └──────── arch / SMP: per-CPU, APIC, IPI, spinlocks, TLB shootdown ────────

  libraries (included in the code that uses them, not services):
  DeSoCrypto – kernel and programs; DeSoTLS – programs
```

| Component | Where | Why / condition |
|---|---|---|
| memory, scheduler, syscalls, IPC | kernel | core of the system |
| interrupts, timers, SMP | kernel | must be on time |
| console, serial, framebuffer, PS/2 | kernel | needed for boot and diagnostics |
| random numbers (`getrandom`), wall clock (`time`, RTC) | kernel | one source for every program; the generator must be seeded before the first process |
| DeSoCrypto, DeSoTLS | libraries, not services | included by the code that uses them (DeSoCrypto: kernel and programs; DeSoTLS: programs) – no syscall per operation |
| PCI, disks (virtio, NVMe), GPT | kernel | on the path of every file read |
| VFS, ramfs, FAT32, DeSoFS (with its block cache) | **kernel, permanently** | every `open`/`read`/`write` |
| init, shell, tools | user space | |
| networking | user space (`/bin/netd`, one per card) | card driver + ARP/IPv4/ICMP/UDP/TCP/DHCP/DNS in one process; programs talk to it over channels |
| USB + HID + USB storage | user space (`/bin/usbd`) | keyboard events go to the kernel via `input_inject`, disk sectors via `ublk`; a crashed usbd is restarted by init |
| GUI | user space (`/bin/windowd`, v0.86) | the kernel copies a rectangle of the service's buffer to the screen; programs' windows are shared memory |
| sound (HD Audio) | user space (`/bin/audiod`, one per controller, v0.88) | controller and codec driver in one process; the kernel gives it registers, MSI and DMA buffers in the device's IOMMU domain |
| exotic filesystems | user space (future) | FS through the VFS (like FUSE) |

**The file system stays in the kernel.** A user-space FS means process → kernel → FS server → kernel →
disk on every call – that is what slowed down early microkernels. Linux, Windows and macOS keep the VFS in
the kernel.

**IPC rule: a message is control, data goes through shared memory** – a ring buffer on both sides, many
requests per batch, a notification only when the queue was empty. A call into the kernel costs
nanoseconds, a conversation with a service microseconds (channel ping-pong ≈ 6.6 µs on real hardware) – that
does not matter for a keyboard, but it does for disks and networking.

## Memory

### Address space

| Address | PML4 | What |
|---|---|---|
| `0x0000_0000_0000_0000 ..` | 0..255 | process (own PML4): ELF from `0x40_0000`, heap (`brk`), mmap regions from `0x1000_0000_0000`, stack below `0x7fff_ffff_0000` (grows to 8 MiB) |
| `0xffff_8000_0000_0000` | 256..383 | direct map: physical X at this address + X |
| `0xffff_c000_0000_0000` | 384 | kernel heap (max 64 MiB) |
| `0xffff_d000_0000_0000` | 416 | on-demand region |
| `0xffff_e000_0000_0000` | 448 | task stacks: 1 MiB slot, top 64 KiB mapped, the rest is a guard |
| `0xffff_ff00_0000_0000` | 510 | recursive mapping |
| `0xffff_ffff_8000_0000` | 511 | kernel image (code read-only), then a guard + 256 KiB stack |

The upper half is shared (entries 256..511 are allocated at boot), so changing CR3 swaps only the process
part. Protection: NX, SMEP, SMAP, CR0.WP, W^X for programs.

### Physical frames

- A bitmap of 4 KiB frames, plus contiguous ranges (for DMA); protected by an `IrqSpinLock`.
- **Per-CPU frame cache:** each CPU keeps up to 64 free frames, refilled and drained in batches of 32 under
  the lock (IF = 0). A single `alloc_frame` / `free_frame` takes no lock. Frames in the caches count as free.
- A second, atomic "allocated" bitmap verifies, without a lock, that a frame being freed really was allocated
  (double free, reserved frames, addresses outside RAM – refused).
- Contiguous ranges are always allocated under the lock; `alloc_frames_below` finds a range below an address
  limit (for 32-bit DMA devices).

### Kernel heap

- Blocks up to 32 KiB (alignment ≤ 16) are served from size classes 16 B..32 KiB (powers of two). Each CPU has
  its own free list per class (no lock, IF = 0; large classes hold 2–8 blocks) and exchanges batches with the
  shared heap.
- Larger blocks and alignment > 16 (for example structures containing a `SpinLock`, which is aligned to a
  64 B cache line) go to a shared address-ordered list (first-fit, coalescing) under one lock – avoid this
  on hot paths.
- The heap grows and returns pages from its end. A block that does not fit maps only what the free block at the
  end lacks (the new pages merge with it). First-fit cannot move blocks: after the heap was nearly full, a few
  long-lived blocks left high up can split the free room so that no large block fits (seen in the tests: 42 MiB free
  in 416 pieces, the largest 6.7 MiB) – so nothing allocates megabytes in one block (tests hash whole disks in parts,
  `desofs::disk_sha256`). A refused allocation prints
  `[HEAP] allocation of N bytes failed: used …, mapped …, free blocks (…, the largest …, at the end …)` (sizes that
  could never fit are not reported, of the rest the first 16) – an infallible one panics right after.
- **The heap watch (self-test builds).** Measures how broken into pieces the free heap gets: a look at the free list
  every 100 ms from CPU 0's PIT tick (`HEAP_LOCK` is an interrupt lock, so nobody on that CPU holds it while
  interrupts are on) and at the end of each self-test suite, and a look by every allocation of 64 KiB or more at the
  moment it asks. Large allocations are counted by size and by who asked (heapacct's row of the current syscall,
  `irq`, `kernel-task`) and suite. Atomics only – the allocator calls it. Numbers in `[RESULT-MEM]` and
  `[MEM] large:` (who asked: 64 places, by heapacct's row only) – the base for the 256 KiB threshold below.
- **Large blocks (≥ 256 KiB) have their own area** (`kernel/memory/large.rs`, v0.92.10). PML4[400],
  `0xffff_c800_0000_0000`, 256 MiB of addresses: every large block gets its own range there and one frame per page,
  mapped side by side – contiguous in addresses only (as Linux's `vmalloc`) – so a heap broken into pieces does not
  matter to it (v0.92.6: 44 MiB free, the largest piece 3 MiB, a panic on a 4 MiB block). The threshold comes from
  v0.92.9's measurement: ~440 blocks of 256 KiB or more per self-test run; the frequent 64–128 KiB ones stay on the heap.
  - **No recursion into the allocator:** a static bitmap of the area's 65536 pages and a static table of 512 live
    blocks; frames from the frame allocator – no heap anywhere. PML4[400]'s PDPT exists from boot like every
    upper-half one, so every process shares the area.
  - **Page tables made once, never freed:** 128 PTs + 1 PD (516 KiB) when the area opens
    (`paging::prepare_kernel_tables`; `unmap_kernel_range` keeps them). The page tables have no SMP lock – the heap
    maps only under its own lock, a process's space under its own – and the area maps on several CPUs at once: two
    CPUs making the same table lost one CPU's pages (found on KVM). Now each CPU writes only its block's entries.
  - **One budget:** a large block counts its whole pages with the heap's `used` – the gate, the 8 MiB reserve,
    `LIVE` / `PEAK` and the heap's own refusal all see the sum against 64 MiB (the heap's addresses may still be mapped
    beyond its blocks, so the frames in use can exceed 64 MiB by the heap's free mapped pieces). Since v0.92.13 the
    limit is one counter, `heap::BUDGET` (bytes: heap blocks + large-block pages): `budget_take` is a compare-exchange
    loop that adds only when `bytes ≤ 64 MiB − now`, so the counter never goes above 64 MiB even for a moment, and two
    sides can no longer both pass a check that saw only its own part (before, the heap checked under `HEAP_LOCK` and
    raised its count later, while the area reserved its own and read the heap's – both could pass). Four rules:
    1. no overflow – the check is `bytes > MAX − now`, never `now + bytes` first;
    2. every way out after a take gives it back – the heap with no block; the area with no range, no table entry, or
       a failed mapping (rolled back in `release`); a refused alignment or size returns before the take;
    3. given back only after the resources are – the heap when the block is on the free list (the same place `used`
       falls; a block in a CPU list still counts), the area at the end of `release`, after the shootdown, the frames
       and the range;
    4. the same units – the heap's rounded block `size` (as `used`), the area's `pages × 4096` (as `large::USED`).

    `budget_give` checks the old value: a give-back below zero is undone, counted (`BUDGET_UNDERFLOW`, in `[MEM]
    budget`) and a panic in self-test builds. `heap::USED` and `large::USED` stay as measurements; MEM TEST 6 and the
    end of LARGE TEST check `BUDGET = heap + large` with a stable read (budget → heap → large → budget).
  - **Guard pages** before and after every block (unmapped): running past either end is a page fault. Not caught: bytes
    past the end inside the block's last page, and use after free once the range was given out again (the cursor goes
    round the area first). Freeing at the right time stays the owner's job (`Box` / `Vec` / `Arc`).
  - **Freeing, in this order:** the block marked "freeing" under the area lock, the lock let go; its page table entries
    cleared, every CPU's TLB invalidated and acknowledged (`paging::unmap_kernel_range`); only then the frames back to
    the frame allocator; last the range back to the bitmap. The shootdown never runs with the area lock held, so a CPU
    answering it never waits for that lock. Nothing is taken while it is held, and a large block may be freed with any
    other lock held, so its level `LARGE` is 254, just below the console. Self-test builds check it right before the
    shootdown: `spin::holds_level(LARGE)` – this CPU must not hold the area lock (other locks are allowed: the heap
    shrinks under `HEAP_LOCK`, a driver may free under its own); a panic with the block's address otherwise.
  - **Not from the area:** allocations in an interrupt, with interrupts off or with a spinlock held (no page mapping
    there – the heap as before; `large::wants` decides from atomics and the CPU's flags, no lock), and anything a
    device reads or writes (below).
  - **The heap as a fallback:** if the area cannot give a block (the table full, no range, alignment above 2 MiB, no
    frames, the budget), everything it took is rolled back first and then the heap is asked, as before the area – never
    worse than v0.92.9. `large::try_alloc` returns the block or its reason, and heap.rs counts it once – the total and
    one counter per reason (budget, alignment, frames, table, range; no shared "last reason"): `[MEM] large path: … N
    fallbacks to the heap (budget …, alignment …, frames …, table …, range …)` and `large_fallbacks=` (the total) in
    `[RESULT-MEM]`; 0 in the soak, LARGE TEST 6, 8 and 11 cause them on purpose.
  - LARGE TEST checks it (11 cases), `tests/mem-mutants.sh` 10 mutants of it; `[MEM] large path:` in the measurement.
- **Memory a device reads or writes never comes from the heap** – only from frames: `dma_alloc` for services, and in
  the kernel's own drivers `alloc_frames` (virtio-blk's 64 KiB data buffer, NVMe's PRP lists). A heap block is
  contiguous only in virtual addresses as far as a device is concerned, and large blocks are pages mapped one by
  one (below).
- **Rule: a hot allocator has no global lock per operation.** Why: a single heap lock once consumed 83% of
  CPU time on 16 cores.
- **Kernel heap reserve (8 MiB).** An empty heap is a kernel panic (a stable Rust toolchain has no fallible `Box`
  / `Arc`), so programs may fill the heap only up to 56 MiB; the rest belongs to the kernel itself – the scheduler,
  interrupts, process exit, services' own work.
- **Reservations.** `heap::reserve(bytes) -> Option<HeapTicket>` promises room before the work starts: the bytes go
  into `RESERVED` first (an atomic add), only then are `used` and the CPU lists' bytes read and the limit
  (`used − cached + RESERVED + KERNEL_RESERVE ≤ 64 MiB`) checked, and on failure the bytes come out again – so two
  callers never both get the same last bytes, and a caller preempted in the middle cannot check against an old `used`
  (a holder allocates before it drops its ticket; the drop is a release on `RESERVED`, the next add an acquire, so the
  next check sees those blocks); two callers at the very edge may both be refused. MEM HOST TEST 5/6 checks a model
  of it: every interleaving of 3 tasks with the add, the two reads and the check as separate steps, the limit after
  every step, and the two broken orders (read first, drop the ticket before allocating) caught – `reserve()` and the
  model must change together. The ticket gives the bytes back exactly once, when it is dropped (a give-back below
  zero is counted, never wrapped). It allocates nothing – while the holder allocates, its blocks count twice, on the
  safe side. Users: every `gated` syscall (below) and the DeSoFS cache index (below).
- **Syscall heap classes** (`abi/abi.toml` `heap`, generated `HEAP_CLASS` / `HEAP_MAX_KIB`, `user/heapgate.rs`;
  the table with quotas is `docs/abi/SYSCALLS.md`): `gated` calls (40 – data copies, new objects, processes, memory
  areas, paths, text for the caller) reserve their quota in `syscall_dispatch` once the sandbox and rights gate
  passed – refused = `ERROR_OUT_OF_MEMORY` and nothing done (`brk` returns its unchanged end instead); `bounded` calls
  (close, wait, kill, munmap, seek, irq_read, screen_present, screen_event) always work, hold at most 16 KiB and nothing while
  off the CPU; `none` calls allocate nothing; `split` calls choose inside – `sysctl` by action (`heapgate::sysctl_need`:
  restore 448 KiB, info / check / format / mount / snapshot list / mount / delete 256, repair 64, snapshot create 32,
  stress / sync / unmount 16, a RAM disk 16 + 3 KiB × its MiB; reboot / halt bounded – sync and unmount since v0.94.7:
  their text to a pipe takes a 4 KiB page of its ring, kept until read), `unlink` / `unlinkat` by the
  file system once the mount is known (`fs::remove_gated`: DeSoFS 64 KiB, ramfs / FAT32 bounded). Quotas are the most
  one call held at once in every calibration run (`[MEM-CAL]` clean windows and `[MEM-SWITCH]`) × 1.5, rounded up to
  16 KiB – except where the code gives a larger bound than any run reached: a call that adds a memory area may
  double the process's area list (up to 4097 × 24 B, the old and the new list at once – 144 KiB), so `mmap` and
  `brk` have 160 KiB, and `shm_map` / `dev_map`, which also grow the list of shared mappings, 256 KiB. **The ticket lives in the process** (`Process::heap_ticket`, one task per process) and goes back exactly
  once: at the end of `syscall_dispatch`; in `heapgate::cleanup`, the first thing `exit_current` does (exit, kill, a
  CPU exception – every way out); by its Drop when the process is freed (only the backstop). **Unbounded waits give
  it back** (`heapgate::wait`: a read from an empty pipe, a write to a full one, a receive from an empty channel, a
  blocking send to a full one, a line or a key from the console): the ticket goes in a hook the scheduler calls
  right before the task really sleeps – under the scheduler lock, after the condition said no
  (`WaitQueue::wait_until_hooked` / `sched::wait_event_hooked`), so the condition check, the give-back and the sleep
  are one step and a wait whose condition already holds keeps its ticket (counted as `wait_nosleep`). After a real
  sleep the same bytes are reserved again, before any data is taken – refused = `ERROR_OUT_OF_MEMORY` (a short count
  for a pipe write that had written), the data stays; a task told to exit does not reserve again. The hook may run
  more than once (a wake that was not for the task): it gives the ticket back the first time only. **Exception W1
  (approved 2026-12-12, plan ver11):** `wait_many` gives it back for good (`heapgate::wait_last`) – after the wake it
  only reads its objects' readiness and leaves their observer lists (no allocation), so a reservation there would
  only fail a call that needs nothing (the main loops of `windowd` and `usbd` end on its error); MEM TEST 5/5 checks
  the mask, no reservation and no allocation after the wake, and no observer left after a wake, a time-out and a
  kill. Without a ticket (a kernel task) it is just the wait. So 1000 sleeping readers hold no reservation and the
  others still get theirs. Waits for the disk keep the ticket (they end on their own). **The bounded sum:** 16 CPUs × 16 KiB on
  the CPU + 1024 processes × 1 KiB off it = 1.25 MiB, at most 4 MiB (half the reserve) – checked by
  `tools/abigen.py` and by ABI TEST 1/3 at start.
- **Control C – every run checked against the quotas** (`heapacct::quota_check`, self-test build; at the end of the
  self-tests, of the soak and of the calibration, and in MEM TEST 3/5): a gated or bounded row whose need is above its quota – the
  largest need of one call, each call's need the smaller of ITS clean-window peak and ITS rise (with no clean window:
  its rise; `call_need` / `need_after` in `heapacct_math.rs`, MEM HOST TEST 1/6), a `none` row that allocated, a bounded row holding more than 1 KiB off the CPU, the
  measured bounded sum above 4 MiB, a system kernel task (`input-repeat`, `screen-switch`, `iommu-events`,
  `usb-disks`, `statusbar`) over 256 KiB, interrupts over 64 KiB per CPU, a gated call that went into the kernel
  reserve holding more than its ticket – each a line `[MEM] …` and `quota_ok=no` in `[RESULT-MEM]`, a FAIL of
  `tests/test.sh` / `tests/soak.sh`. Every allocation above the line is counted by who made it
  (`[MEM] reserve entered:` – gated calls, other calls, kernel tasks, interrupts, the deepest one): the reserve is
  for the kernel, a gated call may be there only within its ticket. Why the smaller of the two, and why per call: the
  clean-window peak is the heap's growth while the call ran – too high when a kernel task or a woken receiver allocated
  in the window (`chan_send` 452 KiB in the soak, its own rise 8 KiB); the rise is the call's own allocations less its
  own frees – too high when another task freed its blocks (a long pipe write whose buffers the reader took). The two
  must come from the same call: the smaller of the row's largest window and its largest rise (v0.91.2–0.91.5) could
  pair a call with a big window and a small rise with another call's big rise and hide the second (review of
  v0.91.5). A row whose largest window or rise is above the quota while every call's own need is within gets a `[MEM]
  one bound over quota` note. **What it promises:** a measurement of the calls that ran – both estimates of a call can
  also be low (another task freeing in its window, within the 16 KiB of noise a clean window allows; a call that frees
  other tasks' blocks before it allocates), so it finds quotas set too low, it does not prove them; the protection is
  the reservation and the reserve. MEM TEST 3/5 runs one lone write first, so `write` always has a clean-window peak to
  check.
- **MEM TEST** (group 51, `kernel/tests/mem.rs` + `/bin/memtest2`, the last suite): the gate closes at its line; every
  gated call (from the generated table, with handles of the kinds its rights row asks for) and every gated branch of
  `sysctl` / `unlink` is refused at a full heap; the bounded calls work there; 32 writers with room for two – no grant
  ever above the line, the heap never closer than 4 MiB to its maximum; killed writers leave nothing promised; up to
  1000 waiters hold no reservation; W1. `tests/mem-mutants.sh` – nine broken builds, each must make it fail.
  This covers every way a program can grow the heap at once (many processes with many memory areas, blocked pipe
  writers, empty files, many objects – each with its own budget, but all of them together could exceed the heap);
  the budgets stay as the first line.
- **Heap measurement (self-test build only, `memory/heapacct.rs`).** Per syscall, kernel task and CPU interrupts:
  `alloc` (bytes allocated by that task itself, exact), `rise` (highest allocated-minus-freed, approximate), and
  for the whole heap `LIVE` / `PEAK_LIVE` and `PEAK_USED`; at the end `[MEM]` and `[RESULT-MEM]`. **Rule: one entry
  – one update.** The counters change only in `GlobalAlloc::alloc` (after a non-null pointer) and `dealloc` (before
  the block goes back) – never in the CPU lists' refill and drain, which move blocks inside the allocator; `PEAK_USED`
  only next to `USED.store`. The task's counters live in the task (written through the CPU's current-task pointer
  with IF = 0), interrupt allocations go to the CPU. Every counter saturates, overflow counters too; an overflow
  marks the result unreliable. **Calibration – how much heap one call holds at once:** `alloc` overstates "allocate, copy, free" loops and
  `rise` understates calls that first free others' blocks, so neither is a quota. One call at a time owns a window
  (LIVE at entry, the highest LIVE while it allocates); every allocation or free by anyone else during it is noise, and
  a window with at most 16 KiB of noise is a clean sample (peak − entry). Calls that never return or mostly wait (exit,
  wait, sleep, yield, readkey, wait_many, irq_read) do not take the window; one held over 2 s is taken over and its sample
  dropped. A clean window also gives `kept` – the call's own `run` at the end: what its allocations still held after
  it returned (a cache, an object it created), not a buffer of the call; from the task's counters, so others cannot
  add to it. **Switch-out:** when the scheduler takes the CPU from a task
  in the middle of a syscall (it blocks, or an interrupt preempts it – kernel code is preemptible outside spinlocks),
  what the call holds then (its `run`) goes to the row: `[MEM-SWITCH] SYS_x held_blocked_max_b=… held_preempted_max_b=…`.
  A call that holds heap across a switch can be in progress in many tasks at once, not only on as many CPUs as there
  are. Sub-rows `sysctl:<action>` and `unlink:<file system>`. `[MEM-CAL]` lines in every run; `tests/memcal.sh`
  (fw_cfg phase `memcal`, `/bin/memcal`) runs the heavy cases on a quiet system. The arithmetic – saturating additions, `LIVE`'s add and remove, the margin
  in i128, the overflow counters – is in `heapacct_math.rs`, one source: the kernel includes it and MEM HOST TEST compiles
  it for the build host (with a broken copy that must fail). Limits: no owner per block (no headers, a block table would change what is measured),
  so `alloc` does not include work a call leaves to other tasks, and `rise` is too low when a task frees others'
  blocks and too high when others free the task's blocks (a producer and its consumer). The normal image has none of
  it.
- **Rule: no multi-MiB heap blocks at run time.** After the heap has been full, its free space is fragmented
  (blocks allocated meanwhile stay where they are), so a large contiguous block may not exist even with most of the
  heap free. Large buffers live in pieces (ramfs files in 64 KiB chunks, the selftest RAM disk too) or in frames.
- **Sizes from a disk are untrusted.** A whole-file buffer (`fs::read_file`, exec), a FAT32 cluster chain and a
  FAT32 directory are allocated with `try_reserve`: a pendrive claiming a 4 GiB file or a huge chain gives
  `ERROR_NO_SPACE`, not a failed allocation; a directory over 65 536 entries (the FAT maximum, 2 MiB) is refused as
  corrupt before anything is allocated. Directory entries are read one at a time (`for_each_entry` – lookups build
  no list); a listing takes at most as many entries as can fit (`read_dir_max`: `readdir` asks for buffer / 7 + 1, a
  larger directory is `ERROR_BUFFER_TOO_SMALL` before any list is built), and the text for the caller stops at its
  buffer. Captured output of kernel-started programs keeps at most 1 MiB, in 16 KiB pieces each allocated once at its full size
  (`OutChunks`) – one growing `Vec` copied itself on every doubling, so a short write to 300 KiB of output held
  900 KiB at once (control C caught it: `write` 609 KiB on TCG); at exit the pieces are moved to the log, not copied.

### Kernel memory reserve

Processes may use every frame except the **kernel reserve: 1/16 of RAM, clamped to 16–256 MiB**. The check is
lock-free (a copy of the free-frame counter plus the per-CPU caches) and happens on every process page
fault. Over the limit: the faulting process is killed, `shm_create` returns `ERROR_OUT_OF_MEMORY`. The kernel itself can
always allocate (see "Resource limits").

### Task stacks

64 KiB with a guard page. The stack of a finished task stays mapped and is reused by the next spawn (no
zeroing and no TLB shootdown).

### Process memory (`kernel/userspace/vm.rs`)

- A list of regions (heap, mmap, stack, shared), sorted by address; at most **4096 regions** per process (96 KiB of
  kernel heap) – one more is `ERROR_OUT_OF_MEMORY`, and so is a full kernel heap (the list grows with fallible
  allocation).
- **Lazy pages:** a page is created zeroed on first access (#PF from ring 3, or `copy_from_user` /
  `copy_to_user`).
- `brk` up to 1 GiB; anonymous `mmap`/`munmap`; 4 GiB total per process (a counter, not a sum on every call).
- **mmap addresses:** `0x1000_0000_0000` (`MMAP_BASE`) up to the lowest stack page (`MMAP_END`); next fit from the
  end of the last region with a guard page above every region, and from `MMAP_BASE` again at the end – ranges
  freed by `munmap` are reused, the range never runs out while the regions fit.
- **Protection:** `PROT_READ`, `PROT_READ | PROT_WRITE`, or `0` (`PROT_NONE` – a reserved range, never mapped: every
  access is a #PF, a kernel copy is `ERROR_INVALID_ADDRESS`). Pages are never executable.
- `munmap` skips stretches without a page table (2 MiB / 1 GiB / 512 GiB) instead of walking every page.
- `munmap` allocates nothing: it changes the area list in place, and the room for the one extra area a hole makes is
  kept by every insert (`mmap`, which may be refused). It must work with a full kernel heap – it gives memory back –
  and a copy of the list was up to 4096 × 24 B = 96 KiB. The list grows by doubling, but never past 4097 entries
  (plain `reserve` would double 4096 to 8192 = 192 KiB).
- `munmap` (and a shrinking `brk`) frees the page tables, directories and PDPTs that are left without any entry
  in the unmapped range (`AddressSpace::prune`), then reloads CR3 on this CPU so no cached entry points at a freed
  table (other CPUs load another CR3 whenever they leave the process). Before v0.67.0 they stayed until the process
  ended – with next-fit addresses a long-running process that keeps mapping collected one table per new 2 MiB (found
  by the soak test).
- A process is single-threaded, so only the process itself changes its regions and page tables – no locks.
- A ring-3 #PF runs on the task stack (no IST); a kernel stack overflow → #DF (on an IST stack).
- **Shared regions** – pages of a shared memory object, mapped eagerly, always NX; the frames belong to the
  object, not the process (see IPC).

## Processes and programs

```
kernel ── starts ──> /bin/init ──> /bin/sh ──> programs (ls, primes &, a | b ...)
                         ^                         |
                         └── orphans ──────────────┘
```

- The kernel starts only `/bin/init`. If init dies it is restarted; 3 deaths within 10 s → the kernel
  emergency shell. Init starts the shell and services (it contains the service manager) and reaps orphans;
  `kill(init)` → `ERROR_NOT_PERMITTED`.
- **init ends → a clean user space first** (`user::reset_userspace`, before the next init): the old services
  would otherwise keep running beside new ones (their devices still claimed). In order: every file system synced
  (each result logged; a failure does not stop it – DeSoFS commits each operation and a rw mount always runs
  `desofs check`); programs ended (≤ 2 s); the USB volumes still mounted unmounted and the stick's write registration
  withdrawn; services ended (≤ 5 s), then the disk services – usbd – last; then
  checked: no user process, and no more devices claimed by services, USB disks or live channels – and no fewer free
  MSI vectors – than before the first init (fewer is fine: something alive at the snapshot, e.g. a channel of the
  test before, may have closed since). Anything left → the kernel emergency shell, never a second set of services. A
  process's role (program / service / disk service) is fixed at spawn from the handles init gave it (device,
  interrupt, clock → service; BLK → disk service). Not checked, because it is not tied to a process: DMA a device
  was told to do before its service ended (with the IOMMU active the device's domain is blocked and confirmed at its
  end – "IOMMU (AMD-Vi)"). Linux panics when PID 1 ends, Windows stops
  (wininit / csrss); this is closer to systemd's soft reboot. In practice usbd and netd have already ended by the
  time the reset starts – a service ends when init's channels close (that is how init stops them) – so /disk on a
  stick goes the way of a pulled stick: harmless with DeSoFS, which commits every operation before it returns
  (USB DISK TEST 2/3 kills usbd during writes). The unmount-first step is for a service that stays; when a file
  system that buffers writes arrives, services must wait for an explicit stop instead (planned then, not needed
  now). Tested in USB DISK TEST 3/3; switching a step off (`tests/reliability-mutants.sh`: no service ending, no
  final check) is caught there.
- **`kill` only for descendants:** a process may end itself and its descendants (children, their children...),
  anything else → `ERROR_ACCESS_DENIED` (the kernel walks the parent links). Init is everyone's ancestor, so it can
  end anything; services are init's children, so a program ends a service only by asking init (`"kill <name>"` on
  the service channel – needs the shell's own channel, not the program channel). The shell's `kill` is a built-in
  (an external `/bin/kill` would be the shell's child, a sibling of the jobs, and could not end them).
- **`spawn` instead of `fork`/`exec`** – a new ELF image, a copy of the cwd, selected handles. `spawn_ex` gives
  the child **only** the listed handles (the basis of sandboxing).
- **Zombies.** A finished process stays a zombie (only its exit code) until the parent calls `wait`. Status:
  code 0..255 or `0x100 | reason` (9 = kill, 14 = #PF).
  - Zombies are stored **in the parent process** (`Process.zombies`, a per-parent lock), not in a global table.
    The child appends itself under the scheduler lock (`with_process` on the parent – it checks that the parent
    is not exiting and is still its parent). An exiting parent, in one section, sets `exiting`, takes its zombies
    and hands live children over (`reparent_with`); its zombies go to init. `wait` takes only its own list lock.
    A child whose parent finished exiting between the child reading `ppid` and looking the parent up checks
    `ppid` again and goes to the new parent (init) – otherwise its exit status was lost.
  - `wait` returns a status only once the child's task is dead (`gone` in `procs.rs` – the child leaves its status
    and then finishes `sched::exit`, microseconds later): after `wait` the child is in no list (`ps`, `dcp`), as on Linux.
  - The list holds 4 entries inline in the process (no heap), more in a `Vec`.
  - The list lock is a single byte, not an `IrqSpinLock`. Why: `IrqSpinLock` is 64 B aligned and would push every
    `Process` onto the slow heap path. A compile-time assertion keeps `Process` ≤ 2 KiB with alignment ≤ 16.
  - A waiting parent sleeps in one of 64 wait queues; the wake condition is its own `child_gen` counter.
- **Ctrl+C** ends the process on top of the foreground stack, not the shell.
- **Programs** – static ELF64 written in Rust (`user/{bin,drivers,services,tests}/*.rs`, all of them `/bin/<name>`, library `desolib` in `sdk/desolib`, linked with
  `sdk/desolib/link.ld`), built into the kernel image (initrd) and unpacked into ramfs as `/bin/<name>`. Loader:
  segments only in the ABI 1.0 load range, not overlapping, W^X, a System V-style stack (argc, argv); before
  anything is mapped it reads the program's ABI note (a `DeSo` note of type 1 in its own PT_NOTE: major, minor,
  flags) – no note = 1.0, a newer minor, another major, unknown flags, a damaged or doubled note = `ERROR_ABI`
  (`abi/README.md`). The library allocator uses `brk` (small blocks) and `mmap` (large). Outside the repository a
  program is built with the SDK – `sdk/` copied anywhere, `sdk/deso-build.sh` (`rustc` alone, offline, the same
  options as `build.sh`), then copied to `/disk/bin` (`abi/SDK.md`; test `tests/sdk-test.sh`, SDK TEST).
- Shell: pipelines `a | b | c`, `>`, `>>`, `<`, quotes, history, `&`.

## Syscalls and handles

The whole contract a program relies on – numbers, arguments with types, errors, rights, constants, the loader's
limits – is described in `abi/abi.toml` (ABI 1.0, frozen in `abi/abi-1.0.lock`) and generated into
`abi/SYSCALLS.md`; the rules (only additions within a major version, each a new minor) and the tests are in
`abi/README.md`.  How a program starts (the stack, the slots, exit codes) is in `abi/STARTUP.md`; the service
protocols – init's service manager (`svc`), netd (`net`) – each have their own version and a `version` request
(`abi/SERVICES.md`).  The SDK of ABI 1.0 is kept frozen in `sdk/compat/abi-1.0` and built and run on every later
system (`tests/sdk-test.sh`).

`SYSCALL`/`SYSRET`; number in RAX, arguments in RDI, RSI, RDX, R10, R8, R9; result in RAX (negative = an error, see
"Errors" below). Process memory is accessed only via `copy_from_user`/`copy_to_user` (page check + SMAP). Almost
all syscalls run without the Big Kernel Lock (99% of calls under stress).

| No. | Calls |
|---|---|
| 0–8 | `exit`, `write`, `read`, `open`, `close`, `getpid`, `sleep`, `yield`, `uptime` |
| 9–12 | `spawn`, `wait`, `getppid`, `kill` |
| 13–18 | `chdir`, `getcwd`, `readdir`, `stat`, `mkdir`, `unlink` |
| 19–20 | `readkey` (line editor), `tasks` (ps) |
| 21 | reserved – removed before ABI 1.0, never used again (`ERROR_NOT_IMPLEMENTED`) |
| 22–25 | `dup`, `dup2`, `seek`, `pipe` |
| 26–28 | `brk`, `mmap`, `munmap` |
| 29–30 | `handle_dup`, `handle_info` |
| 31–33 | `channel_create`, `chan_send`, `chan_recv` |
| 34, 35, 37 | `shm_create`, `shm_map`, `shm_size` |
| 36 | `spawn_ex` |
| 38 | `wait_many` |
| 39–41 | `dev_claim`, `dev_info`, `dev_map` |
| 42–43 | `irq_bind`, `irq_read` |
| 44–45 | `dma_alloc`, `dma_phys` |
| 46–47 | `sysinfo` (read-only), `sysctl` (reboot, halt, sync, stress, `desofs` – requires a `SYSCTL` handle) |
| 48 | `dev_find` |
| 49 | `input_inject` |
| 50 | `blk_attach` |
| 51–56 | `dir_open`, `openat`, `readdirat`, `statat`, `mkdirat`, `unlinkat` (directory handles) |
| 57 | `readdir_part` (a directory in parts through a directory handle, see DeSoFS) |
| 58 | `getrandom(buf, len, flags)` – up to 4096 random bytes from the kernel's generator; no right needed, never blocks (see "Random numbers") |
| 59 | `time(out)` – the wall clock: Unix seconds, 0 or why the clock is not plausible, the build date; no right needed (see "DeSoTLS" and `desotls/CERTIFICATES.md`, the clock) |
| 60 | `time_set(SETTIME, t_ms, u_ms, servers)` – the time service gives T ± U agreed by 2–3 operators: the LKG raised / repaired, the wall clock set (`time/TIMEKEEPER.md`) |
| 61 | `time_bound(out, len)` – 40 bytes: the bootstrap bound, the LKG in memory, the build date, the LKG's source and file state, flags; no right needed |

The syscall profiler (`prof.rs`) tracks all 62 numbers (0–61). Error numbers are the Linux ones, with DeSo OS names (below).

### Errors

One set of error names for the kernel and for programs (`kernel/userspace/syscalls.rs`, `desolib` from `abi/abi.toml`;
`strerror` gives the text, `error_name` the name). A syscall returns the negative number. The numbers are the
Unix ones, so a future Linux compatibility layer needs no translation; the names are DeSo OS's – readable, with
one prefix, `ERROR_`.

| Name | No. | Text | Typical cause |
|---|---|---|---|
| `ERROR_NOT_PERMITTED` | -1 | operation not permitted | killing init |
| `ERROR_NOT_FOUND` | -2 | not found | no such file, service, topic or device |
| `ERROR_NO_PROCESS` | -3 | no such process | kill / wait on a process that does not exist |
| `ERROR_INTERRUPTED` | -4 | interrupted | Ctrl+C or kill while waiting |
| `ERROR_IO` | -5 | input / output error | the disk or the device failed |
| `ERROR_TOO_MANY_ARGUMENTS` | -7 | too many arguments | spawn with too many arguments |
| `ERROR_NOT_EXECUTABLE` | -8 | not an executable (bad ELF file) | spawn of a file that is not a valid ELF |
| `ERROR_INVALID_HANDLE` | -9 | invalid handle | no such handle, or a handle of the wrong kind |
| `ERROR_NO_CHILD` | -10 | no child processes | wait with no children left |
| `ERROR_WOULD_BLOCK` | -11 | would have to wait | non-blocking send / receive that would wait |
| `ERROR_OUT_OF_MEMORY` | -12 | out of memory | no free memory, a limit reached |
| `ERROR_ACCESS_DENIED` | -13 | access denied | a handle without a right from the rights table; the file sandbox |
| `ERROR_INVALID_ADDRESS` | -14 | invalid memory address | a pointer outside the process memory |
| `ERROR_BUSY` | -16 | already in use | a device another service owns |
| `ERROR_ALREADY_EXISTS` | -17 | already exists | mkdir of an existing name |
| `ERROR_NO_DEVICE` | -19 | no such device | no device at that address |
| `ERROR_NOT_DIRECTORY` | -20 | not a directory | a path through a file |
| `ERROR_IS_DIRECTORY` | -21 | is a directory | open of a directory |
| `ERROR_INVALID_ARGUMENT` | -22 | invalid argument | a bad flag, size or number |
| `ERROR_TOO_MANY_HANDLES` | -24 | too many handles | 64 handles in use |
| `ERROR_NO_SPACE` | -28 | no space left | the disk or a table is full |
| `ERROR_NOT_SEEKABLE` | -29 | not seekable | seek on the console or a pipe |
| `ERROR_READ_ONLY` | -30 | read-only | writing to a read-only disk |
| `ERROR_CLOSED` | -32 | the other end is closed | the other end of a pipe or channel is gone |
| `ERROR_BUFFER_TOO_SMALL` | -34 | buffer too small | the text does not fit (nothing is cut) |
| `ERROR_NOT_IMPLEMENTED` | -38 | no such system call | a syscall number without a row in the rights table |
| `ERROR_NOT_EMPTY` | -39 | directory not empty | removing a directory that has files |
| `ERROR_MESSAGE_TOO_LARGE` | -90 | message too large | a message over 4 KiB / the receive buffer too small |
| `ERROR_TIMED_OUT` | -110 | timed out | a service did not answer in time |

### Handles

Each process has a handle table (64 entries; 0/1/2 = stdin/stdout/stderr). Each entry is an object + rights.
A new handle takes the lowest free number – and 0 is an ordinary number: init starts services without a stdin, so
a service's first channel, socket or interrupt may well be handle 0. Code never uses 0 as "no handle" (`Option`).

Objects are reference-counted with `Arc` – they live as long as someone can see them.

| Kind | Object |
|---|---|
| — | console, file (`OpenFile` – position shared between copies, as in Unix), pipe end (64 KiB buffer; a write is copied in 4 KiB pieces, so a writer waiting for room holds 4 KiB of kernel heap, not 64), channel end |
| 5 `SHM` | shared memory object (also used for DMA buffers) |
| 6 `HW_ROOT` | the root of hardware access – only init has it |
| 7 `DEVICE` | one claimed PCI device |
| 8 `IRQ` | an interrupt bound to a device |
| 9 `SYSCTL` | permission for system actions (reboot, halt, sync, stress, `desofs`) |
| 10 `INPUT` | an input event source (keyboard/mouse) |
| 11 `BLK` | permission to register a block device |
| 12 `DIR` | a directory: work inside it by relative paths (`READ` – read and list, `WRITE` – create, change, remove) |
| 13 `SETTIME` | permission to set the wall clock and raise the last known good time (`time_set`) – the time service only |

| Right | For | Meaning |
|---|---|---|
| `READ`, `WRITE` | console, file, pipe, directory, `INPUT`/`BLK` (`WRITE`) | missing → `ERROR_ACCESS_DENIED` |
| `SEND`, `RECV` | channel; `IRQ` (`RECV`) | missing → `ERROR_ACCESS_DENIED` |
| `MAP_READ`, `MAP_WRITE` | shared memory, device | missing → `ERROR_ACCESS_DENIED` |
| `DUP` | all | may be copied (`dup`, `handle_dup`, handle for a child) |
| `TRANSFER` | all | may be passed in a message |

**Rights can only be reduced** (`handle_dup(h, mask)`); no operation adds them.

**The rights table** (`kernel/userspace/sysrights.rs`): one row per syscall – which arguments are handles, of which
kinds, and which rights each needs – some only when the call asks for them (a mapping needs `MAP_WRITE` only
when it asks for writing; `openat` needs the directory's `READ` / `WRITE` according to its flags). `syscall_dispatch`
asks the table before the call is decoded – one gate for every syscall; the syscall functions only use the
objects. A handle that does not exist or is of the wrong kind → `ERROR_INVALID_HANDLE`; a handle without a right → `ERROR_ACCESS_DENIED`
(the same for every syscall, `read` / `write` included – unlike POSIX, where a read-only descriptor gives
`ERROR_INVALID_HANDLE`); a number without a row → `ERROR_NOT_IMPLEMENTED`. Handles passed in a list in memory (the handles in a message:
`TRANSFER`; the `wait_many` list; `spawn` / `spawn_ex`: `DUP`; the `sysctl` output handle: `WRITE`) are checked
by the call itself, and the row says so. The table also has the `path` column (file sandbox, below). It is
readable as text (`sysinfo rights`): `nr name path|- reg:kinds:need[+reg:bit:right]… …`.
RIGHTS TEST checks it three ways: the gate alone against every row (every right of every handle argument taken
away in turn), `/bin/rightstest` through real syscalls with a real object of every kind (it reads the table from
the kernel, so a new row is tested without changing it), and the gate's cost (~20–40 ns per syscall in QEMU TCG;
`[RESULT-RIGHTS]`).

**This is the whole permission model (capabilities).** A process has no user or group; what it may do is exactly
the handles it holds. Unlike Linux (UID/GID + `rwx` bits, root may do everything), a program started from the shell
gets only the handles its parent passes; `usbd` holds one claimed controller, `INPUT` and `BLK`, nothing else.
Files are the exception: by default a process may open any path – unless it runs in the file sandbox, where it
reaches only the files and directories it was given.

**File sandbox:** `spawn` / `spawn_ex` with `SPAWN_NO_FILES` starts a process with no file system access by
path. `open` (every mode), `stat`, `readdir`, `mkdir`, `unlink`, `chdir`, `spawn` and `spawn_ex` give `ERROR_ACCESS_DENIED`,
refused in one place before the call is decoded (the `path` column of the rights table; a new path syscall
must be marked there). File handles it was given **at start** keep working with their rights; it cannot receive new
ones: a message carrying a `FILE` or `DIR` handle is removed from its queue and dropped, and its `chan_recv` gives
`ERROR_ACCESS_DENIED` (checked before the size checks, so such a message can neither be taken nor block the queue).
The flag is inherited by every child and can never be cleared. Shell: `nofiles <program> [args]` – e.g. `nofiles cat < file` works (the shell opens the file and
passes the handle), `nofiles cat file` gets "access denied". Half of the `sysfuzz` children run in it.

**Directory handles** (`dir_open` → kind 12 `DIR`): a process works inside one directory by paths relative to the
handle – `openat`, `readdirat`, `statat`, `mkdirat`, `unlinkat`. The path is resolved by the kernel against the
handle's directory: an absolute path, or a `..` that would climb above the directory, is `ERROR_ACCESS_DENIED`;
`sub/../x` stays inside; `""` / `.` is the directory itself (list, stat – not remove). There are no symbolic links
(ramfs, FAT32), so there is no other way out. Rights: `READ` to read and list, `WRITE` to create, change and remove
(`openat` needs whichever its flags ask for); `handle_dup` makes a read-only copy. `dir_open` itself takes a path,
so it is refused in the sandbox – a sandboxed process gets directories only from its parent.
Shell: `nofiles --dir <dir> <program>` (read and write) or `--dir-ro <dir>` (read only) – the program gets the
handle in slot 4; the user library retries a refused relative `open` / `readdir` / `stat` / `mkdir` / `unlink`
inside it, so ordinary programs work unchanged: `nofiles --dir-ro /notes cat todo.txt`. Limit: the handle holds the
directory's path, not the directory itself – a directory removed and created again under the same name is reached
through the old handle (directories cannot be moved yet). Plan: a busy directory before folders can be moved, the
directory itself (a node number) with the native file system.
Test: FILE TEST 8/8 (`/bin/dirtest`: seven ways out refused, read-only / write-only rights, a sandboxed child with
only a read-only directory) and 3/8 (`nofiles --dir` in the shell).

**DCP (DeSo OS Capability Permissions)** is the name of this model, and `dcp` the command that shows it:
`dcp` (every visible process: devices, system powers, file access), `dcp inspect <pid>` (every capability with
its rights and a detail such as the PCI device, MSI vector, shared memory size, or who holds the other end of a
channel / pipe) and `dcp audit` (the last 64
refusals: sandbox path calls, a handle without a right from the table – with the missing right named, other
`ERROR_ACCESS_DENIED`). DCP names: kinds `CONSOLE`,
`FILE`, `PIPE`, `IPC`, `MEM_SHARE`, `DEVICE_CLAIM` (HW_ROOT), `DEVICE_CONTROL`, `DEVICE_IRQ`, `SYS_POWER` (SYSCTL),
`INPUT_SEND`, `DISK_ATTACH` (BLK); rights `READ`, `WRITE`, `SEND`, `RECEIVE`, `MAP_READ`, `MAP_WRITE`, `COPY` (DUP),
`SHARE` (TRANSFER). **Who sees what:** a process sees itself and its descendants (and audit entries of itself and
its descendants – each entry keeps up to 16 ancestors of the refused process as they were at that moment; PIDs
are never reused, so an old entry cannot show up for a newer process); a holder of `SYS_POWER` (the shell) and the kernel's emergency shell see everything. A process
changes its own table without locks, so other CPUs never touch its handles: the table (`FdTable`) publishes a
64-bit summary per slot in atomics on every change (kind, rights, detail), and `dcp` reads only those under the
scheduler lock (`user/dcp.rs`, `sched::process_caps`). The audit log is a fixed ring under a leaf spinlock,
written only on the error path of a syscall.

## IPC

Processes talk through **channels** (small messages, control) and **shared memory** (data).

### Channels (`kernel/userspace/channel.rs`)

A pair of ends, bidirectional; each end has its own queue.

- A message: up to 4 KiB of data + up to 8 handles; a queue holds up to 64 messages. **The sender's pid is filled
  in by the kernel** – it cannot be forged.
- **Handle transfer:** handles in a message are **moved** (they disappear from the sender and require
  `TRANSFER`). The whole list is validated before anything is removed; on error everything is put back.
- **No-cycle rule:** a channel end cannot travel through its own channel. Also, a channel end whose queue holds
  a message carrying another channel end cannot itself be sent in a message (`ERROR_BUSY`). This makes a cycle of
  ends inside queues impossible – the insertion that would close the cycle would have to send an end whose
  queue already holds the previous element. Why: such a cycle would never be freed. The check and the insertion
  happen under one `chan-xfer` lock (level 35, before the queue lock); only messages carrying channel ends take
  it.
- Full queue / empty queue: block, or `ERROR_WOULD_BLOCK` with `CHAN_NONBLOCK`. Buffer too small (`ERROR_MESSAGE_TOO_LARGE`) or no room
  for handles (`ERROR_TOO_MANY_HANDLES`) – the message **stays** in the queue and `info` reports the required size. Other side
  closed: `ERROR_CLOSED`. Kill / Ctrl+C interrupts the wait.
- Closing the last handle to an end frees the messages in its queue (including handles inside) and wakes the
  other side. In batches (v0.94.6): messages are taken from under the queue lock into an array on the stack (16
  places, 896 B of stack) while the batch's cost (data + `MSG_OVERHEAD`) stays within 512 B – at least one, a bigger
  message alone – freed outside the lock, again until the queue is empty. Nothing is allocated (before: one `Vec`
  of the whole queue, up to 64 × 56 B → a 4 KiB block): `close` is a `bounded` call, and what it holds when switched
  out must stay within 1 KiB (heapacct `SWITCH_MAX`). IPC TEST 3/5 reads, inside the first batch (its messages off
  the queue, not yet freed) and right after it, the heap the drop holds (`channel::drain_probe`, self-test builds:
  the heapacct scope's `run`, a read only; only the armed task's drop is recorded, the largest batch as one
  `fetch_max` value).
- The kernel can also wait on a channel with a deadline (`ChanEnd::recv` with timeout; used by `ublk`).
- **Self-test builds only: which messages wait (`channel::watch`).** Every message put in a queue is noted in a
  fixed table (256 places, lock `channel watch`, level 47, taken only inside a queue lock): sender, the receiving
  end, when, the first 16 bytes; taken off when the message leaves the queue. `counters` lists what is waiting as
  `ipcq_<n>_from_<name>_<pid>_to_<name>_<pid>_age_<ms>ms_head_<text> <bytes>` – the receiver found by the handle
  summaries every process publishes (`dcp`), `nobody` for an end no process holds. The soak prints them when
  `ipc_bytes` is not back. Not in a normal kernel.

### Shared memory (`kernel/userspace/shm.rs`)

An object of up to 16 MiB; frames are allocated eagerly and zeroed.

- `shm_map(h, prot)` maps the whole object immediately in the mmap area; **never executable**, writable only
  with `MAP_WRITE`. `munmap` only as a whole.
- **Frames belong to the object.** Process exit first removes shared mappings (`release_shared`), then frees
  its own address space; the frames are returned when the last handle and the last mapping are gone.
- "Data ready" is signalled by a short message on a channel (a doorbell). Futexes and library ring buffers –
  Not implemented yet (only when measurements show a need).

### Kernel buffer budget

Channel queues and pipe buffers live on the kernel heap; together they are limited to **16 MiB** (`kbuf`).
Over the budget, `chan_send` / a pipe write returns `ERROR_OUT_OF_MEMORY`, so no process can exhaust the kernel heap
through IPC.

### Locking rules in IPC code

Each channel has its own lock (level `PROCESS`); there is no global IPC lock. Data from the process is copied
before taking the lock, data to the process after releasing it; under the lock there is only queue
manipulation, never sleeping.

### Performance (real hardware, 16 threads)

Ping-pong 6.6 µs; channel 165–190 thousand 4 KiB messages/s (645–744 MB/s); 16 MiB over a channel
21–25 ms vs. 5 ms through shared memory. A stress load of constantly communicating processes (killed while
waiting) does not slow the rest of the system.

## SMP and locking

```
BSP (CPU 0)                           AP (CPU 1..15)
PIT 1000 Hz: time, wake-ups           LAPIC timer 100 Hz: quantum
I/O APIC + MSI: device interrupts     IPI: resched, TLB shootdown, halt (panic)
```

- **AP startup:** INIT-SIPI-SIPI → trampoline below 1 MiB → straight to 64-bit → own GDT/TSS/IST, IDT, FPU,
  SMEP/SMAP, SYSCALL, LAPIC. The CPU number comes from `rdtscp` (TSC_AUX), because GS belongs to the process.
- **FPU/SSE:** saved and restored on every switch – migrating a process needs nothing more.

### Scheduler

- One global ready queue (FIFO), per-CPU `current` and a 10 ms quantum (`QUANTUM_TICKS` = 10). A task becoming
  ready → an idle CPU (IPI) or preemption.
- The lists (ready, `WaitQueue` channels, sleepers with deadlines) are intrusive in `Task` – **nothing allocates
  under the scheduler lock**. `WaitQueue` checks the condition and goes to sleep under the scheduler lock, so a
  wake-up from another CPU cannot be lost.
- **Scheduler lock:** a spinlock with an owner CPU, recursive on the same CPU, always held with IF = 0. Its wait
  loop reads the owner and tries `compare_exchange` only when the lock looks free (test-and-test-and-set). Why:
  a `compare_exchange` on every spin steals the cache line from the holder and from other waiters, and the
  hand-off cost grows with the number of waiters ("Non-scalable locks are dangerous"). The same approach is used
  by the zombie-list lock and the TLB shootdown initiator; ordinary spinlocks also spin on reads, and the BKL is
  a ticket lock.
- **Task table under its own RW lock** (`TABLE` in `sched/mod.rs`, a `RwSpinLock`). It holds `tasks` + `ids`.
  Writers: `spawn_in` (insert), `reap` (remove), `reparent_with` (change parents – must exclude
  `with_process`). Readers in parallel: `with_process`, `task_exists`, `children_of`, `for_each_process`.
  Readers do not see `state`, only an atomic `dead` mirror (state changes under the scheduler lock). Order:
  scheduler → table (spawn and reap take both); readers take only the table, with IF = 0. A task lives as long
  as it is in the table, so a reference obtained while reading is valid until the lock is released. Why: reads
  of processes by id (`wait`, `kill`, parent lookup) were the most frequent users of the scheduler lock.
- **Context switch outside the lock.** Under the scheduler lock: picking the next task, states, queues,
  `current[]`. Then the lock is released, and only after that come FXSAVE/FXRSTOR, TSS / SYSCALL stack, CR3 and
  `sched_switch`. Each task has an `on_cpu` flag, set when it is picked and cleared by the CPU after it has left
  the task (the first thing the next task does, `finish_switch`). A CPU that picked a task still marked `on_cpu`
  (e.g. woken before the previous CPU left it) waits for the flag to clear (a few hundred ns) – like `on_cpu` in
  Linux. Reap skips tasks with `on_cpu` set (a dead task may still be on its own stack). Wake-ups are unchanged
  (state and buckets under the lock), so sleep and wake-up cannot miss each other. Why: switching under the
  lock (the lock was released only by the next task) kept the global lock held during the most expensive part
  of `wait_event` and `exit`; under stress on 16 threads the lock was busy ~27% of the time.
- **Idle polling before `hlt`.** An idle CPU first spins briefly with IF = 1 and a `POLLING` flag set; a waker
  that sees the flag only sets `NEED_RESCHED` and skips the IPI. The flag/`NEED_RESCHED` ordering (Dekker-style,
  `SeqCst`) plus a final check with IF = 0 right before `hlt` guarantee no wake-up is lost. The spin window
  adapts per CPU (like Linux `haltpoll`): if work arrived within the window after sleeping, the window doubles
  (minimum 10 µs); after a longer sleep it halves down to 0, so an idle system does not spin (battery). Upper
  bound: `DESO_IDLE_POLL_US` (default 200 µs; 0 = `hlt` immediately); `DESO_IDLE_POLL_ADAPT=0` gives a fixed
  window. Why: on real hardware `hlt` puts the core into a deep sleep state and waking takes tens of µs, which
  lengthens every task hand-off.
- **`yield_now` hands the BKL over.** Kernel tasks run under the BKL; the switch releases it, but when nothing
  else is ready on that CPU there is no switch, the task keeps running – and kept the BKL. `yield_now` now lets
  a waiting CPU in (release + a new ticket) before returning. Why: a task waiting for others in a yield loop held
  the BKL until a timer tick happened to hit its short IF = 1 window; the tasks it waited for needed the BKL, so
  under QEMU TCG the whole system stood for seconds to minutes (the rare ALLOC TEST 4/5 "hang": 3 stalls of 30 s
  to 111 s in ~400 runs of the test before, none after the fix in 400 runs with 4 CPUs and 400 with 8).
- The idle loop runs without the BKL; only one CPU at a time reaps dead tasks (taking the BKL only when there is
  something to free). Why: idle CPUs re-taking the BKL after every wake-up caused most of the BKL contention.
- Future (only if measurements show the scheduler lock still contended): per-CPU ready queues with work
  stealing (as in FreeBSD ULE; MuQSS-style trylock when picking), separate locks for wait buckets (protocol like
  Linux `try_to_wake_up`), remote wake-up via a list + IPI (Linux `TTWU_QUEUE`). Why not now: a single global
  queue (as in BFS) scales to about 16 CPUs, which is the current target.

### Lock types

- *Big Kernel Lock* – only rare paths remain (ring-3 exceptions, PS/2 keyboard, `tasks`, freeing a process
  address space in reap, `dev_*` syscalls, `input_inject`). Ticket lock.
- *Scheduler lock* – see above.
- *SpinLock / IrqSpinLock* – short sections; a lock taken both with and without the BKL must be an
  `IrqSpinLock`: a device interrupt takes the BKL on entry (`exceptions.rs`), so a plain lock held without the BKL
  with IF = 1 can be interrupted into waiting for the BKL while the BKL holder waits for that lock – a deadlock
  (`iommu units`, KVM, v0.92.13). Self-test builds check the rule **for plain `SpinLock`s** (v0.92.14, `spin.rs`
  `note_bkl_mix`): every take records "with the BKL" or "without it with IF = 1" (without it with IF = 0 is safe and
  not recorded), the first site of each; a lock with both gets one line `[LOCK] taken with and without the BKL:
  'NAME' (with at …, without at …)`, and the run ends `[LOCK] mixed BKL locks: N (kernel), M (tests)` – N > 0 fails
  it (test locks, levels 200–220, only in M; LOCK TEST 8 checks the check). Atomics only: the site stored by
  compare-exchange before the kind's bit, the bit set by `fetch_or(AcqRel)` on one word, so the CPU that sets the
  second bit sees the other site. Not checked: `RwSpinLock`, `KMutex` / `KRwLock`, the BKL itself – and only the paths
  a run takes; **N = 0 does not prove every kernel lock safe**. One report per lock name (instances of one lock –
  each channel, pipe, device – share it). A list of known, not fixed locks (`[LOCK] known, not fixed`, counted
  apart, not failing) exists for a case that needs a decision of its own – empty since v0.92.16. Fixed in v0.92.14:
  `iommu units`, `iommu domain ids`, `iommu seen ids`, `channel`, `channel watch`, `dcp-audit`, `block list`,
  `dma-buffers` (its buffer made and zeroed outside the lock); in v0.92.16 `pipe`: its bytes are a fixed ring of 18
  fixed 4 KiB chunks (`Box<[u8; 4096]>` with start / end indices – written only at the end of the last, read only
  from the start of the first; the only chunk, once read empty, is used again); chunks are made and freed outside the
  lock, under it at most 4 KiB is copied and nothing can grow – fixed-size types, not assertions. A write takes the
  `kbuf` budget for exactly the bytes it copies, under the lock before the ring changes (a refusal changes nothing);
  a read gives it back per chunk. Two readers of one pipe can interleave per chunk (no order between two readers,
  as before).
- *RwSpinLock* – read often, µs sections (ramfs tree, task table).
- *KMutex / KRwLock* – sleeping locks (VFS, disks); a short spin (`SPIN_ITERS` = 200) before sleeping, waking
  one waiter.

### Lock ordering

Locks are taken in ascending level order. **Lockdep-lite** checks this at run time: a violation is a panic
naming both locks and where they were taken. Inside an interrupt handler, locks taken by the handler are marked
in the held-locks table and the order is checked only against them (a lock held by the interrupted code is not
a violation – the interrupted code does not wait for the handler); recursion is always checked.

| Level | Lock |
|---|---|
| — | Big Kernel Lock (always outermost) |
| 20 `VFS` | VFS |
| 30 `BLOCK` | block layer disk list, disk drivers |
| 35 `CHAN_XFER` | passing channel ends in messages (no-cycle rule) |
| 40 `PROCESS` | processes (descriptors), pipes, channels |
| 45 `WAITERS` | `wait_many` observer lists (`IrqSpinLock`) |
| 50 `SCHED` | scheduler (outside lockdep, recursive) |
| — | task table (`RwSpinLock`, taken after the scheduler) |
| (52) | per-parent zombie list – a one-byte lock with IF = 0, outside lockdep (under the scheduler or alone; never two at once) |
| 55 `PAGING` | page tables, task stack pages |
| 100 `OUTPUT` | process output (captured stdout, shell line) |
| 224 `HEAPACCT` | heap measurement – ended kernel tasks with the highest heap peak (self-test build only; leaf, no allocation, never in an interrupt) |
| 225 `EXIT_LOG` | process exit log (leaf, no allocation) |
| 226 `IOMMU` | IOMMU units and state (`iommu/`; leaf – MMIO and memory, allocation allowed above it; never in an interrupt; the two never held together) |
| 227 `RANDOM` | the random number generator (`random.rs`; leaf, no allocation, never in an interrupt – interrupts write per-CPU counters) |
| 228 `IOMMU_IDS` | IOMMU DomainID allocator (taken under the units' lock; leaf) |
| 230 / 240 `HEAP` / `FRAMES` | heap / frame allocator (allocation allowed from anywhere, including interrupts) |
| 250 / 255 `TLB` / `CONSOLE` | TLB shootdown / console (logging is always allowed) |

Levels 200–220 are reserved for tests. While holding a spinlock it is forbidden to sleep, wait for the BKL or
execute `hlt`.

### Other SMP mechanisms

- **TLB shootdown** (upper half): clear the PTE → IPI to the other CPUs + wait for acknowledgement → only then
  free the frame. A CPU waiting with IF = 0 services pending requests itself – **every** wait loop with IF = 0
  must call `tlb::poll_from_wait()` (spinlocks, rwlocks, BKL, scheduler lock, console, the zombie-list lock):
  the holder of the lock may free heap memory, the heap shrinks, and the holder waits for acknowledgements from
  exactly the CPUs that wait for its lock. The zombie-list lock (`ChildList`) once lacked it – a rare deadlock
  on TCG; TLB TEST 6/6 recreates that situation. The lower half needs no shootdown –
  a process runs on one CPU at a time (no threads yet).
- **Time:** the HPET is the only shared counter – **TSCs of different cores are not guaranteed to be
  synchronized** on real hardware, so measurements are taken on one CPU (task CPU time). The tick count follows
  the HPET (below); wall clock = RTC at boot + uptime.
- **The timer is checked before anybody waits for it** (`time::check_start`, right after interrupts are enabled). Nearly every wait
  sleeps until a tick, so a PIT whose interrupt never comes would end the start without a word; on a laptop that happened after a
  warm restart, when the hardware may keep what the system before had set. The HPET's "legacy replacement" (its timer 0 takes
  IRQ0) is always switched off, TPR set to 0. Then 3 **interrupts** must come within 200 ms by the HPET – interrupts, not ticks, since one
  interrupt may add many ticks. If not, step by step: leftovers "in service" in the local APIC ended, the interrupt line set
  again, the PIT programmed again. If nothing helps: the state of these parts, "The timer does not tick", and the end, before any
  disk is touched. No substitute clock. Waits at the start (`clock::Limit`, the PS/2 controller) end by the HPET **and** by
  a number of turns, should the HPET stand still too.
- **Ticks follow the HPET** (v0.94.2, `kernel/time/mod.rs` `pit_tick_early`, the arithmetic and the seqlock in
  `kernel/time/clockseq.rs`): the PIT interrupt (CPU 0 only, before the BKL) only triggers an update, the HPET says
  how many ticks are due: `target = TICKS_FIRST + HPET_TOTAL × period × PIT frequency` (u128, from the start of the
  comparison every time – rounded down once, so the error stays below one tick and never grows), `n = min(max(0,
  target − TICKS), 10 000)`, and `TICKS` changes only by `fetch_add(n)` in this handler (the only place that changes
  it). `HPET_TOTAL` is the HPET counter widened to 64 bits (`hpet_delta`: plain subtraction for a 64-bit counter,
  modulo 2^32 for a 32-bit one). An interrupt with nothing due adds 0 (`no_advance`) – before, every interrupt added at
  least one tick and a lead of the PIT was remembered only down to −5 ms, so the PIT interrupts QEMU/KVM delivers
  late after a stretch with interrupts off (its default "delay" policy for lost ticks) were counted a second time:
  +32 s in a KVM test run, NTP TEST case 4 failed (a run with `-global kvm-pit.lost_tick_policy=discard` showed −0.47 s
  instead – the late delivery confirmed). More than 10 000 due: 10 000 now, the rest in the next interrupts
  (`deferred_irqs`, the largest rest `deferred_max`) – nothing lost (a 60 s gap is made up in at most 7 interrupts).
  The start (`TICKS_FIRST` read from `TICKS`, `HPET_FIRST`, `HPET_TOTAL` = 0, `CLOCK_STARTED`) is published in the
  first window on CPU 0 once the other CPUs run and the HPET works, adding no tick; before it – one CPU or no HPET –
  each interrupt adds 1 tick as before. A 32-bit HPET wraps every 2^32 ticks (43 s in QEMU): a longer gap would be
  counted short by whole periods and that time cannot be recovered, so a gap of at least half a period by CPU 0's
  TSC (coarse – a risk, not a measurement) counts in `wrap_risk` with a `[CLOCK] a gap of about N ms on a 32-bit
  HPET …` line. The comparison state (`TICKS_FIRST`, `HPET_FIRST`, `HPET_TOTAL`, `HPET_LAST`, the ticks after the
  update, `started`) is read with a **seqlock of one writer** (the PIT handler, IF = 0): every operation SeqCst – the
  number and the fields, writer and reader – so all lie in one total order and a reader whose two even reads of the
  number are equal saw one window only; checked under `loom` with four broken versions that must be caught (CLOCK
  HOST TEST). `ticks()` / `uptime_ms()` still read `TICKS` alone. `cpus` shows the ticks minus the HPET at the last
  update and the counters; the self-test run ends with `[RESULT-CLOCK]` and fails when the ticks are more than 200 ms
  from the HPET, a wrap may have been lost or a snapshot never got a consistent state. LOCK TEST 9/9 (CLOCK TEST)
  stops the PIT interrupts on CPU 0 twice for 500 ms (the I/O APIC mask – KVM drops ticks pending on a masked line –
  and interrupts off on CPU 0, after which KVM delivers the lost ones late) and checks the error from snapshots at fixed moments and 100 000 snapshots from the other
  CPUs. Not changed: CPU 0 in an interrupt waits for the BKL with IF = 0 while another CPU holds it (~30 ms during
  long DeSoFS operations) – that delays interrupts, but no longer the time.
- **Clock gaps:** the PIT interrupt goes to CPU 0 only. A gap > 2 ms is recorded (`cpus`: start, length, other
  interrupts CPU 0 took meanwhile); after 6 ms another CPU sends CPU 0 an NMI that records RIP, IF and return
  addresses (`gap_probe` / `gap_nmi` in time/mod.rs). On the test laptop the only long gaps (33–40 ms) start exactly
  when `usbd` asks the firmware to hand over an xHCI controller: firmware SMM work (SMI), not the kernel – the NMI
  lands only after the machine resumes, inside the interrupted MSI handler. Linux sees the same. The ticks are
  made up from the HPET. `[RESULT-CLOCK] gap` lines: the 16 longest gaps of a self-test run with the suite they
  began in.
- **Per-CPU data** lives in separate cache lines (`PerCpu`, `PerCpuCounter`) – dense arrays of atomics caused
  false sharing (7–15% of throughput).
- **Watchdog:** if the clock stalls for 10 s → NMI to all CPUs and a report (BKL owner, RIP, IF, spinlocks).
  Spinlock deadlock detector (HPET): report after 2 s, panic after 10 s. The report names the holder: a spinlock its
  CPU, how long and where it was taken; an rwlock its writer (CPU and the place of `write()`) and the CPUs holding it
  for reading (one bit per CPU). It also says whether the holder's CPU did anything – a timer tick (the PIT on
  CPU 0, the LAPIC timer on the others) or a spin in a lock's wait loop – in the **last window** of the wait (half
  the time to the report, 50 ms … 1 s; the report gives the window's measured length), not since the wait began:
  a CPU that ran at first and was stopped later is seen as stopped from the next window on. A snapshot of the
  holders is taken only when their mask is the same before and after reading their work; a lock that changed hands
  starts over ("the holder changed - not judged yet"). A window that ended more than twice its length after it began
  is not judged – the waiter itself did not look in time (it was printing the report, slow under QEMU TCG, or its
  own CPU stood still), and such a window mixes what the holder did before and after; the verdict stays and a new
  window starts. The rule:

  | waited | ran in the last window / holder unknown | did nothing / not judged yet |
  |---|---|---|
  | > 10 s | panic | wait on |
  | > 60 s | panic | panic |

  "Did nothing … its CPU is not running (host?)" is what a virtual CPU the host does not run looks like, while the
  HPET we measure with goes on; the wait ends by itself when that CPU comes back. A CPU stuck with IF = 0 outside a
  lock's wait loop also looks like that – it is caught 50 s later (the NMI watchdog still reports a stalled clock on
  CPU 0). After the report, a change of the verdict (stopped, or ran again) gets one `[LOCK] … holder now …` line
  naming the current holder (at most 8 per wait). LOCK TEST 7 checks the rule, the window on made-up work and four
  live reports.

  Self-test builds only, for LOCK TEST 7's rare wrong verdict (v0.92.12, diagnosis – nothing here changes a
  verdict): the waiter keeps its last 8 **judged** windows (v0.92.15: only a window the verdict was made on, the same first
  holder at its start and end – no restart, holder change or stretched window) with that holder's two parts of `activity` apart (timer ticks,
  spin rounds); every CPU keeps its last spin round – the lock it waits **for** (not one it holds) and when, under a
  sequence number (a record that changed while read is marked inconsistent; the protocol in `kernel/sched/spinrec.rs`,
  every operation SeqCst like the clock's seqlock – v0.94.3; before, Release / Acquire with Relaxed fields, which loom
  showed could give fields of two writes under an equal, even number; CLOCK HOST TEST 5/6 and 6/6); `time/mod.rs` records the largest single
  step of the tick count (the HPET making up missed ticks) while LOCK TEST arms it for one case. A wrong verdict prints all three.
  The record is written with interrupts off (`without_interrupts`, the previous state restored; once per 1024 rounds,
  atomics only, no lock): an interrupt handler spinning on a lock would otherwise write the same record in the middle
  and leave fields of two writes under an even sequence number. NMIs take no locks, so they never write it. Every
  record carries a generation (`ROUND_GEN`, `u64`, inside the same sequence protocol); `time::jump_arm` starts a new
  one for each LOCK TEST 7 mode, and `last_spin_round` reports only records of the current one – no CPU's record needs
  clearing in time.
  LOCK TEST 7 modes 3 and 4 (v0.94.6): the holder lets go with interrupts still off and turns them on after – the PIT
  interrupt that comes at once catches the ticks up (hundreds at once on CPU 0, v0.94.2) and may wait for the BKL
  before the holder gets on; a window ending meanwhile counted that as work ("ran"). Mode 4: the holder keeps doing
  nothing until the waiter's own wait has judged it "stopped" (at most 3 s) – the waiter's report can take most of a
  second to print on TCG and leave the window meanwhile unjudged (too long). `spin::verdict_probe` (self-test builds):
  the lock's address and the waiting task, armed by the test (task, count := 0, last the address – all SeqCst), a
  "stopped" verdict of that lock in that task adds 1, disarmed after the wait. The verdicts themselves, `activity()`
  (caught-up ticks of CPU 0 do count as work – the CPU took an interrupt) and the panic rule are unchanged.

## Files

- **VFS** (`kernel/fs/`) with mount points; `/` = ramfs, `/disk` = FAT32, `/esp` = EFI partition, `/usbN` = FAT32
  on USB storage (read-only).
- `FS_LOCK` is a readers–writer lock. Filesystems with their own locking (`ConcurrentFs`) run concurrently under
  the read side. ramfs: the tree under a `RwSpinLock`, each file's contents under its own mutex (a deleted file
  lives as long as someone reads it). A file's mutex sleeps, so it is never taken under the tree (a spinlock):
  the tree only finds the node and clones the file's `Arc`, the file is locked after the tree is let go – `seal()`
  too. File data is kept in 64 KiB chunks (a chunk's capacity doubles up to 64 KiB,
  so small files stay small): appending never copies the whole file – with one `Vec` per file, 10 MiB written in
  4 KiB pieces took 19.5 s in QEMU, now 52 ms. A chunk stores only up to its last written byte; the rest of the file
  reads as zeros (holes): a `seek` far + a short write, or a truncate upwards, allocates nothing for the gap, so one
  `write` adds at most its bytes plus the zeros before them inside their chunks (< 2 × 64 KiB) – within the write's
  heap quota. Before, the gap was filled with zeros: control C caught sysfuzz's 22-byte write to `/fuzz/shared` at a
  far offset taking 609 KiB in one call (TCG); up to the ramfs limit (24 MiB, beyond the 8 MiB reserve) a single
  write could have taken past its ticket. The ramfs limit still counts the file's length, holes included. A write of
  0 bytes returns 0 and changes nothing whatever the offset (POSIX) – in `fs::write` for every file system (the file
  must exist; a directory gets IsADirectory, as with data), in ramfs also directly; it used to grow the file to the offset (review of v0.91.10; fdtest part 6
  checks it through the syscall on ramfs and on DeSoFS). The data
  part (`FileData`: grow, shrink, read, write, to_vec) is `kernel/fs/ramfs_data.rs`, without kernel dependencies –
  `ramfs.rs` includes it and RAMFS HOST TEST compiles the same file on the host (chunk edges, 20000 random operations
  against a `Vec`, storage, broken copies); `ramfs.rs` keeps the accounting (`set_len`) and the locks.
- `fs::Locked<F>` wraps a filesystem without its own locks in one sleeping `Mutex` and implements
  `ConcurrentFs`, so it also runs under the read side of `FS_LOCK`. Used for FAT32 on USB disks: waiting for a
  slow pendrive blocks only that filesystem. `kind` / `source` / `read_only` are copied at mount time (so `mount`
  and `open` do not wait for the disk); `df` (`mount_stats`) goes through the concurrent path. Mount and unmount
  (write side) wait for in-flight reads – at most the ublk timeout (5 s).
- **FAT32:** long file names (including Polish characters), cluster-leak check; `fat32::mkfs` is used only by tests (the shell command was removed in v0.64.1 – DeSo OS formats only as DeSoFS). **Volume bounds:** on an MBR
  partition the length comes from the partition table; a BPB claiming more sectors than the partition (or the
  disk) does not mount (`file system corrupt`), and every sector read or written is checked against the volume –
  a lying or damaged FAT32 never reaches the next partition. A volume with more clusters than FAT32 can number
  (over 0x0FFFFFF5 – higher values are the bad-cluster and end-of-chain markers) does not mount either. Performance features
  (each pendrive request is a SCSI command costing hundreds of µs to ms):
  - FAT read in blocks of 8 sectors,
  - cluster cache (≤ 512 KiB / 64 entries, write-through) – reading a file does not re-read path directories,
  - contiguous clusters of a file read in one request (≤ 1 MiB),
  - 64 KiB read-ahead for small reads,
  - remembered position in the cluster chain (sequential reads do not walk the chain from the start; `fat_set`
    invalidates it).
- **Read-only disks:** FAT32 on a read-only disk rejects changes immediately (`open` for writing → `ERROR_READ_ONLY`).
  `df` on a read-only disk counts free clusters from the FAT itself (once, in 64 KiB blocks), because FSInfo may
  be stale.
- **Block layer:** disks in a `Vec<Option<Arc<Disk>>>` under a `block list` SpinLock (level `BLOCK`) used only
  for lookup; each `Disk` has its own `KMutex`, so a slow USB disk does not stall NVMe or virtio. Partition →
  parent disk, always in that order; `partitions_of` takes no disk locks. Disks can be removed; a block-layer
  number returns to the pool only after unmount, and `sdX` names keep increasing and are never reused.
- **Sealed nodes** (ramfs, v0.74.0): at boot the kernel writes the trusted CA store `/etc/certs/roots` and seals it,
  `/etc/certs` and `/etc` (`fs::seal`, no unsealing); since v0.95.4 also every program in `/bin`, `/bin` itself,
  the service manifests and `/etc/services` (`kernel/initrd.rs`). A sealed file cannot be written, truncated, replaced or removed
  (also through an `Arc` taken before), a sealed directory gets no new entry and loses none, a directory holding
  anything sealed cannot be removed; the VFS refuses opening such a file for writing, renaming from, to or into a
  sealed place and mounting over it. Everyone gets `FsError::Immutable` / `ERROR_NOT_PERMITTED` – programs and the
  kernel's own shell. The check is in ramfs itself, under the same locks
  as the change, not in a syscall – every path to a change goes through it.
- `desofs` works in the shell started by init (sysctl, `SYSCTL` handle). Raw disk writes (`disk read/write`) and
  asm test programs (`run`) are available only in the kernel emergency shell; `/bin/sh` answers "only in the kernel
  emergency shell".
- **The line editor** (`/bin/sh` and the kernel emergency shell, the same design): lines up to 4096 characters; the
  prompt and the line fit one row of the screen console (its columns – `console::columns()`, for `/bin/sh` sysinfo
  `columns`; 80 without a screen), so a longer line scrolls sideways – the part around the cursor is shown, the
  rest is kept (as linenoise's single-line mode). After Enter such a line is printed again whole and the terminal
  wraps it, so the screen keeps the command that ran. History, Tab, Home / End, Ctrl+U work on the whole line.
  The serial port gets the same output and does not report its size: there a line wider than the serial
  terminal wraps and its redraws mix rows (Linux keeps a size per terminal – `TIOCGWINSZ`).

### What is on disk when a call returns

| file system | after an operation returns | power loss during one | rename | `write_atomic` |
|---|---|---|---|---|
| **DeSoFS** | every operation is one transaction committed before it returns (new blocks, flush, superblock, flush; `sync` does nothing) | the state before or after the operation, never between | yes – one transaction (`SYS_RENAME` / `SYS_RENAMEAT`, ABI 1.2) | **atomic replace** |
| **FAT32** | file and directory data written at once; FAT sectors buffered and written at the end of the operation; the device flushed only by `sync` | an in-between state is possible (e.g. a directory entry without its FAT chain) – FAT32 has no journal | **no** – `ERROR_NOT_SUPPORTED` | **refused** (`ERROR_NOT_SUPPORTED`, the target untouched) |
| **ramfs** (`/`) | memory only | nothing is left after a restart | **no** – `ERROR_NOT_SUPPORTED` | **refused** |

One `write` call writes at most 64 KiB (`MAX_IO` – a short write); `desolib` writes more in a loop and each call is its
own DeSoFS transaction, so a plain write of a large file can be cut short by a power loss. `write_atomic` (`desolib`,
`sdk/desolib/src/fs.rs`) is the answer: a temporary file `.~<16 hex>.dsotmp` in the target's directory (64 random bits
from `getrandom`; an existing name → a new one, 4 tries; `stat` then `O_CREATE` – the ABI has no exclusive create),
all of the data written into it, then `rename` over the target – one transaction. The same directory, because a
program in the file sandbox has only a directory handle, and a rename inside one DeSoFS volume is always one
transaction. On FAT32 / ramfs the rename is refused: the temporary file is removed and `ERROR_NOT_SUPPORTED` returned –
no quiet fallback to a non-atomic write, and no check of the file system type beforehand (ABI 1.1 does not tell it, and
no call is added for that – the cost is one needless write). After an error the temporary file is removed as a best
effort; the result is always the **first** error (creating, writing, renaming), never the removal's, and
`write_atomic_report` adds `temp_left` – the removal failed too (e.g. the volume turned read-only after a failed
commit; a failed commit itself answers `ERROR_READ_ONLY`). Such files go at the next read-write mount (DeSoFS below).

## Hardware and data safety

- **ACPI** – tables only (no AML): MADT (cores, I/O APIC), MCFG (PCIe ECAM), HPET.
- **PCI** – I/O ports, then ECAM (when consistent with ports). Device interrupts via **MSI/MSI-X** (INTx needs
  AML). ISA lines (timer, keyboard, serial, mouse) via the I/O APIC; the 8259 PIC is masked.
- **Disks** – virtio-blk, NVMe (admin + I/O queue), GPT/MBR partitions as separate disks; USB storage via `ublk`.
- **Input/output** – UEFI framebuffer (text console with Polish characters, scrollback), serial, PS/2 (keyboard,
  mouse), USB keyboard/mouse via `/bin/usbd`.  On the screen every kernel line starts with the time since the timer
  started in seconds with milliseconds (`[15.728] `) – how long each step of the start took, also on a machine without a serial port; the
  serial copy (the log the tests read) has no such prefix.  A computer without COM1 gets an information line, not a
  warning ("no serial port (COM1) - typing only on the keyboard").

**Data protection on real hardware** – independent barriers:

1. the NVMe driver writes freely only to a controller emulated by QEMU; a real SSD is read-only as a whole, and at most its
   two DeSo partitions can be given writes – by an installation, a repair or a start from that disk (see "Writing to an NVMe
   disk"),
2. the block layer rejects every write to a read-only disk (partitions, formatting, files → `ERROR_READ_ONLY`),
3. FAT32 on a read-only disk rejects changes up front,
4. USB storage is read-only end to end (see "USB").

## User-space services

Goal: a device driver as an ordinary process. The kernel gives it access to **one** device – through handles,
like everything else. A service crash does not affect the kernel or other processes; init restarts it.

```
 kernel                                  init (has HW_ROOT)               service /bin/edud
 ──────                                  ──────────────────               ─────────────────
 PCI table, device owner           ◄── dev_claim(root, 00:06.0) ──► DEVICE handle ─spawn_ex─► slot 3
 MSI → IRQ object (counter, wake) ─────────────────────────────────────────► wait_many: IRQ
 DMA frames (contiguous, < limit) ◄── dma_alloc(dev, size) ──────────────── maps, writes address
 BAR registers (UC, NX) ─────────────────── dev_map(dev, bar) ──────────────► MMIO in the process
                                         client ── "edu" + channel end ──► init ──► service
```

### Waiting on many handles – `wait_many`

A service waits at once for requests from many clients (each with its own channel) and for an interrupt.
`wait_many(list, n, timeout_ms)` – a list of up to 16 [handle, signals] pairs; returns a mask of ready entries
(bit i = entry i), 0 = timeout.

| Signal | Ready when |
|---|---|
| `READABLE` | channel: a message is queued or the other side closed; pipe: data or no writers |
| `WRITABLE` | channel / pipe: there is room or the other side closed |
| `IRQ` | interrupt object: counter > 0 |

Requires `RECV` / `SEND` / `READ` (as for the operation being waited for). Kill / Ctrl+C interrupts (`ERROR_INTERRUPTED`).

**How it works:** every waitable object (channel end, pipe, IRQ) has an observer list (up to 16 tasks) under its
own lock. `wait_many` registers the task with each object, checks the conditions and sleeps on its own
`WaitQueue` channel (the task number); a state change wakes the observers. After waking it unregisters from all
of them. No scan of all tasks, no global lock. A wake-up is never lost, because registration happens before the
condition check (as in `KMutex`). The observer count is atomic, so an object with no waiters does not take the
list lock. Code: `kernel/userspace/waitset.rs` (`Observers`, `IrqSpinLock` at level `WAITERS` = 45), `syscalls.rs`
(`sys_wait_many`).

### Device claims

- **`HW_ROOT`** (kind 6) – the only object a device can be taken from. The kernel creates it once and gives it
  **only** to `/bin/init` (slot 3). Init does not pass it on; services get single devices.
- **`dev_find(root, class, n)`** (48) → the BDF of the `n`-th device with a given class (24 bits: class, subclass,
  prog-if); `ERROR_NOT_FOUND` when there are no more, `ERROR_INVALID_HANDLE`. Requires `HW_ROOT`.
- **`dev_claim(root, PCI address)`** → a `DEVICE` handle (kind 7; rights `MAP_READ|MAP_WRITE|DUP|TRANSFER`).
  One device – one owner at a time (`ERROR_BUSY`). Refused (`ERROR_ACCESS_DENIED`):
  - the device has an in-kernel driver (virtio disk, NVMe, the graphics card with the framebuffer),
  - mass storage class (0x01) – **always**, even without a driver (protects disks on real hardware),
  - bridges (0x06) and the interrupt controller – changing their settings breaks the whole system.

  A claimed device is woken before the service sees it (`pci::Device::wake`, as Linux's `pci_enable_device`):
  power state D0 if the firmware left it in D3 (10 ms, then its BARs written back – leaving D3 resets them) and
  memory decoding on. Otherwise every register of a device the firmware does not use may read as all ones. A
  change is logged (`[PCI] … handed to a service: power state D3 -> D0, memory decoding on`).
- **`dev_info(dev, out)`** – vendor, device, class, BAR sizes, whether MSI is present.
- **`dev_map(dev, bar)`** → an address in the process mmap area: the registers of a memory BAR, **uncached (UC),
  never executable**. Pages containing the MSI-X table / PBA are skipped – writing there could direct an
  interrupt to any vector (e.g. a kernel IPI). The BAR must be ≥ 4 KiB and page-aligned. I/O-port BARs – Not
  implemented yet (future: TSS I/O bitmap).
- A service never writes PCI configuration space (BARs, MSI and bus mastering are set by the kernel).
- A mapping keeps the claim alive. Process exit removes shared mappings already in `exit_current`, so the device
  is free before the parent (the service manager) gets the status from `wait`. `dev_*` syscalls run under the
  BKL (PCI configuration via ports). `lspci` shows the device owner.
- Code: `kernel/userspace/device.rs` (`DevClaim`, BAR pages), `drivers/pci.rs` (`OWNERS`, `claim_user`,
  `msix_regions`), `vm.rs` (`map_mmio`, `SharedRef`).

### Interrupts

- **`irq_bind(dev)`** → an `IRQ` handle (kind 8, right `RECV`; requires `MAP_WRITE` on the device). The kernel
  allocates an MSI vector (0x30–0x3F, freed again on release – services can restart), writes it to the device,
  enables MSI and bus mastering (MSI is a memory write).
- The kernel handler only increments a counter and wakes observers – nothing else (no locks except the observer
  list, an `IrqSpinLock`). MSI is edge-triggered, so the line need not be masked. The handler also records an
  HPET timestamp of the vector's last interrupt (used for HID latency).
- `irq_read(irq)` → how many interrupts since the last read (and resets it). Several interrupts before handling
  = one wake-up with a count; nothing piles up. The counter means "at least one" – the APIC merges interrupts of
  the same vector that arrive before the previous one was serviced. After waking, a service always reads the
  device status, like any driver.
- INTx (level-triggered lines) – not supported: on real hardware they require ACPI AML.
- Code: `device.rs` – static vector ↔ counter slots + `Observers` (the handler never touches memory someone could
  free), `IrqObj` (keeps the claim; Drop: MSI off → read back a register → `msi::free`).

### DMA

- **`dma_alloc(dev, size, address_bits)`** → a shared memory handle (mapped with `shm_map`) + a physical address
  (`dma_phys`). Frames are **contiguous**, zeroed, below `2^address_bits` (32-bit devices; `edu` defaults to 28
  bits). Up to 2 MiB per buffer, 16 MiB per device. The first `dma_alloc` enables bus mastering.
- **A DMA buffer lives as long as the device claim** – closing the buffer handle does not free it. Otherwise a
  service could free a buffer the device is still writing to, and the frame would end up in the kernel or another
  process.
- **Without an IOMMU** a bus-mastering device can write all memory – a user-space driver is therefore isolated from
  bugs in its code (pointers, panics), not from malicious programming of the device. Hence only init has
  `HW_ROOT`, and disks are excluded from `dev_claim`. With the AMD-Vi IOMMU active (next section) each claimed device
  gets its own domain that maps only its DMA buffers.
- Code: `DevClaim::dma_alloc` (buffer list in the claim, 16 MiB limit), `ShmObj::new_dma`,
  `frame::alloc_frames_below`.

### IOMMU (AMD-Vi) (`kernel/iommu/`)

**The full description is in [`iommu/README.md`](iommu/README.md) (what is protected, the modes, how to check it) and
[`iommu/DESIGN.md`](iommu/DESIGN.md) (the IVRS table, the device table, the commands, the stop of a device and what
guarantees it, the tests).** In short:

- A device a service claims gets its own domain – a 4-level I/O page table that starts empty; `dma_alloc` maps
  exactly its buffers (identity, read and write). Kernel devices (NVMe, virtio-blk) are passed through. Not full
  hardware isolation: no interrupt remapping.
- `kernel/iommu/ivrs.rs` reads the ACPI IVRS table (pure parsing, also compiled for the host); an ambiguous or
  uncovered device and a device of a group already claimed are refused at `dev_claim`. `amdvi.rs` drives a unit:
  device table, command buffer, event log, invalidations, domains – six enabling steps, each rolled back on failure;
  every IOMMU sequence (attach, mapping, stop) at most 1 s; lock `iommu units` level 226, DomainIDs level 228 – both
  `IrqSpinLock` (v0.92.14: taken with the BKL from syscalls and without it from `DevClaim::drop`; as plain locks they
  deadlocked with a device interrupt taking the BKL). Nothing under them waits for an interrupt: COMPLETION_WAIT only
  stores to memory, the time limits count HPET / TSC. The worst case – a unit that never confirms – is 1 s with
  IF = 0 (the watchdog waits 10 s; HPET catches the ticks up).
  `mod.rs` holds the mode (`DESO_IOMMU=auto|require|off`), the state, the policy, the firmware's xHCI handoff before
  a controller is isolated, `iommu`, `sysinfo dma`, IOMMU TEST.
- The decision about DMA is in one place, `DevClaim::dma_alloc`: a domain → isolated; no working IOMMU in `auto` /
  `off` → unprotected as before; `require` → `ERROR_ACCESS_DENIED`.
- Memory goes back only after the IOMMU confirmed the stop (blocked entry, INVALIDATE_DEVTAB_ENTRY,
  INVALIDATE_IOMMU_PAGES of the domain, COMPLETION_WAIT – AMD 48882 §2.4.11.2); an unconfirmed stop or domain switch
  leaves the device `failed` until a restart (buffers and tables quarantined) – see "Cleanup after a service" below.

### Cleanup after a service (kill at any moment)

When the last `DEVICE` handle disappears (process exit, close), the kernel, in this order:

1. disables bus mastering and MSI in the device and reads a register back (PCI writes are posted – the read
   guarantees they arrived); PCI Express "Transactions Pending" is logged if still set (reads only – it proves
   nothing),
2. unmaps the BARs from the process (already done by process exit or `munmap`),
3. frees the MSI vector and the IRQ object (wakes observers – `wait_many` returns an error),
4. with the IOMMU active: blocks the device's entry and waits for the unit to confirm (INVALIDATE_DEVTAB_ENTRY,
   INVALIDATE_IOMMU_PAGES of its domain, COMPLETION_WAIT) – not confirmed: the buffers and page tables go to
   quarantine for good and the device is marked failed (never handed out again until a restart); steps 5–6 skipped,
5. only then frees the DMA frames (and the domain's page tables),
6. releases the claim – a new service instance can take the device.

### Service manager in init

- **Manifests:** init reads `/etc/services/*.svc` once at its start (built into the kernel image from
  `user/etc/services/`, written to ramfs at boot and sealed there: init started again after its death reads them anew, and must find only the image's). A manifest says
  exactly what a service gets – nothing is given by program name any more:

  ```
  name       usb                  # usb0, usb1… with `instances`
  title      xHCI USB controller  # messages only
  program    /bin/usbd
  device     class 0c0330         # every device of the class (dev_find); or `device pci 00:06.0`; or none
  instances  4
  grant      input                # INPUT handle, slot 5
  grant      blk                  # BLK handle, slot 6
  grant      settime              # SETTIME handle, slot 7 (the time service)
  grant      net                  # a service channel narrowed to connections + UDP, slot 3 (not with a device)
  grant      roots                # /etc/certs/roots opened for reading, slot 8
  grant      screen               # a SCREEN copy, slot 9 – drawing the GUI and its input (the window service)
  tests      gui                  # started by `init test` only as `init testgui` (the window service)
  tests      off                  # not started by `init test` (talks to servers outside on its own)
  files      none                 # SPAWN_NO_FILES – no path calls at all; or `all`
  heartbeat  30                   # the heartbeat limit, 6-600 s (default 30), or `off`
  ```

  Shipped: `edu` (pci 00:06.0), `echo` (no device), `usb` (class 0C0330, input + blk), `net` (class 020000),
  `time` (`/bin/timekeeper`: net + settime + roots, tests off, heartbeat off) – all with `files none` (no path calls, and no file or directory handle can be handed to them later). An unknown key or
  grant, a key or grant given twice, a missing name / program / files line, or a service name already used (also by
  an instance like `usb0`) → "bad manifest (…)", the service is not started, the others are. A class manifest whose
  devices would exceed the 16 services is not started at all (no device silently left without its driver); more
  devices than `instances` are reported. `dev_claim` refused for any reason other than `ERROR_BUSY` (e.g. a device a
  kernel driver owns – `ERROR_ACCESS_DENIED`) → "cannot claim device … - not started", state broken, no retrying. For each instance: `dev_claim` from `HW_ROOT` → `spawn_ex`
  (slot 1 console, 3 device, 4 connection channel, plus its grants). No device (`ERROR_NO_DEVICE`) → state "no
  device", no attempts. **Roles are disjoint** (v0.92): at most one of `grant net` (a network client), `device class
  020000` (a network card) and `grant blk` (a disk service) – more is a bad manifest ("roles: … exclude each other").
- **Supervision (v0.92)** – the rules are one file without system calls, `user/lib/supervise.rs`, included by init and
  by the host test `tests/svchost.rs` (SVC HOST TEST: the same code, plus 18 broken copies that must each fail):
  - **Restart:** after a failure, a delay of 100 ms, 1, 2, 4, 8, 16, 30 s (then 30 s) by the *streak*; 60 s of real
    (`uptime_ms`), unbroken healthy running (`running` and no missed heartbeat question) sets the streak back to 0.
    **"Broken"** by a separate *window*: the times of the last 5 failures; broken when the 5th comes less than
    600 000 ms after the oldest of the five (exactly 10 min is not); healthy running does not clear the window – a
    service that hangs every 2 min comes back quickly each time, but is broken after ~8 min. A failure is an end
    init did not ask for: an exit (any code but 78 "no driver"), a kill from outside, or a kill by init after the
    heartbeat; it is written in one place only, when `wait` gives the PID back (a kill only records why). Before
    v0.92: 100 ms doubled up to 5 s, 5 failures within 30 s – a service that hangs every 40 s would never have been
    broken. `ERROR_BUSY` at start (the kernel still cleaning the old instance up) → retry in 100 ms.
  - **Heartbeat:** every limit/3 of *supervision time* init sends `ping N` on the service's connection channel, with
    one handle – a reply channel of its own for every question; `N` grows for as long as init lives (never reset at
    a restart). desolib's `listen_recv` – what every service reads its connection channel with – answers `pong N`
    and closes the handle. An answer is only exactly `pong N`, with the current `N`, no handle, on that question's
    channel before init closed it; anything else is a miss (init closes every handle that came with it). In each
    turn of its loop init first takes the answers, then looks at the times (an answer waiting when the time runs
    out counts). 3 misses in a row → `init: service X not answering for N s (supervision time) - killed`: init
    closes the question's channel, kills the process, the state is `restarting` (the PID still alive, no delay yet);
    when `wait` gives the PID back, the failure is written and the delay counted. The **supervision clock** adds at
    most 500 ms per turn of init's loop, so time when init itself got no CPU (a busy host, TCG) is not counted
    against the services – the limit is supervision time, so in real time the detection takes at least the limit,
    longer when init itself stands; never "exactly 30 s". Misses count only after the first answer or after a start
    period of 2× limit – a service that never answers is "not answering" after exactly 3× limit (90 s at 30 s).
    Closing a question's channel by init (a stop, an end) is never a miss. `heartbeat off` (the time service: no
    clients, rounds with limits of their own) – the process is supervised only for ending; `services` marks it, and
    there "running" only means the process lives. The limit 30 s is generous on purpose: usbd's longest work in its
    loop is about 1 s per xHCI command, netd's DNS + ARP about 5 s; `init: heartbeat NAME: N pings, slowest M ms,
    misses K, open 0|1` at the end of `init test` shows the slowest answers of every run.
  - **States:** `running`, `restarting` (killed and waiting for the old PID, or waiting for the delay), `stopping`,
    `stopped` (stopped on purpose – by `services stop` or `init test`), `broken` (by the supervision), `no device`,
    `no driver`. **Never two instances:** a new process of a service starts only when it has no PID alive, i.e. `wait`
    gave the old one back – for every service, with a device or without (`ERROR_BUSY` is only the kernel's second
    fence).
  - **`services stop NAME`** (svc 1.1, the shell's own channel only): state `stopping`, the heartbeat off; a disk
    service (`grant blk`) is synced first (`init: sync before stopping usb0: OK in N ms`; the kernel call cannot be
    cut short – the USB request limits bound it, 3 × 5 s per volume of a hung usbd; above 30 s a line the tests take
    as a failure); init sends `stop` (no handle) on the connection channel, closes it, and gives the service 3 s to
    end by itself, then kills it, without ever waiting in place (the PID and the times are kept, `wait` with
    `WNOHANG` finds the end). The answer comes when the PID is back: `stopped NAME (exited in N ms)` / `stopped NAME
    (killed after 3 s)`; a PID that does not end 5 s after the kill → `stop NAME failed: pid N did not end after
    kill`, the state stays `stopping` (start answers `stopping` – no second instance). Requests that waited in the
    queue while init did the sync are served after it has closed the connection channel: `connect` → `ERROR_CLOSED`,
    `start` / `stop` → `stopping`, `kill` → `not running`; every answer handle is closed even when the client is gone.
    Why `stop` and not just closing the channel: a closed channel (init ended) must not end usbd – the kernel's reset
    unmounts its disks first ("init ends"); and in `init test` every service waiting 3 s would add minutes to the
    self-tests.
  - **`services start NAME`:** a `stopped` or `broken` service starts at once with both counters cleared; `already
    running` also while init waits for a restart or for the old PID; `stopping`; `no device` / `no driver` stay.
  - **Order by role:** stop – network clients, then network cards and the other services (table order from the
    end), then the sync and the disk services; start – the reverse, except that network cards start before their
    clients. Logged: `init: starting services: …` / `init: stopping services: …`. When init itself ends (a panic,
    killed), the order is still the kernel's (`reset_userspace`, the same order of roles).
  - Compared with others: systemd's watchdog has the service send `WATCHDOG=1` (here init asks, so a loop that
    still sends but no longer serves cannot pass), `RestartSteps` / `StartLimitBurst` are the delays and the window;
    Windows' service manager restarts only on a crash (first / second / later failure, a reset of the count after a
    quiet time) and has no heartbeat for a live service; Redox's init has restarting failed services only as a goal.
- **Connecting by name:** the shell and its programs have, in slot 3 (`SVC`), a channel end to init with only
  `SEND | DUP` rights (only init can receive). A client creates its own channel and sends `"connect edu"` + one
  end; init forwards that end to the service's connection channel (without waiting); afterwards the client and
  the service talk directly. Unknown / not running service → init closes the end and the client gets `ERROR_CLOSED`.
  `"list"` + an end → init replies with lines "name state pid N restarts N (program)" and closes.
  `"kill <name>"` + an end → init ends the service (it is restarted by the rules above) and replies `killed <name>
  (pid N)`, `not allowed` (the program channel or a narrowed one), `no such service` or `not running`.
  `"start <name>"` / `"stop <name>"` (svc 1.1) – above. `"version"` + an end → `svc 1.1` (the protocol's version,
  `abi/SERVICES.md`); any other request → `unknown request` and the end closed. Library: `svc_connect("edu")`,
  `svc_list(buf)`, `svc_kill("net0", buf)`, `svc_start` / `svc_stop` (45 s for the answer – a limit for the expected
  run, not a guarantee), `svc_version()`, and for services `listen_recv`; commands `services [start|stop NAME]`,
  `kill <name>` (the shell gives `/bin/services` its own channel, like `netconfig`).
- Client limits (desolib): a request to init that waits for an answer (`svc_list`, `svc_kill`, `svc_narrow`) gives
  `ERROR_TIMED_OUT` after 5 s, and every request waits for room in init's queue at most that long
  (`svc_connect` too); `udp_open_via` waits for netd's answer at most 10 s (above netd's own
  DNS + ARP path). The reply end is closed, so a late answer is dropped; the service is neither told nor killed (a
  socket netd made for a client that is gone is freed when netd finds the connection closed). `fetch` (netget,
  desopkg): netd's answer to the connection request within 30 s, and at most 60 s without any message before the
  answer is whole. A closed service is still `ERROR_CLOSED` at once, Ctrl+C still `ERROR_INTERRUPTED`.
- Service crashed → its clients get `ERROR_CLOSED` and reconnect (after the restart).
- The shell checks at startup whether slot 3 is a channel; if so, it starts programs with `spawn_ex` and
  `[(in,0), (out,1), (2,2), (5,3)]` – the program channel from slot 5 as the child's slot 3 (only `netconfig` gets
  the shell's own channel, see "Network access is a capability"), otherwise with `spawn`.
- Init loop: restarts whose time has come → `wait_many` on the svc channel (at most 100 ms) → reaping children
  (`wait` with `WNOHANG`): shell, services, orphans → the supervision clock → for every service: the heartbeat
  (answers first, then times, then new questions), the streak's healthy time, the stop and kill graces.
- `init test <program>` – self-test mode: instead of the shell, `<program>` runs; when it ends, init stops the
  services in the stop order, one after another, as `services stop` does and without blocking its loop (the next
  begins when the previous is `stopped`, or stuck 5 s after its kill); then `init: heartbeat …` per service and
  `init: handles N at the start, M at the end`, and it exits with the program's code.
- **Future: a separate `/bin/svcmgr`.** Init would stay minimal (shell, `svcmgr`, orphans). Benefit: a bug in the
  manager would not restart init and the shell. Cost: after a manager crash the services run unsupervised and a
  new manager must find them (their devices are still claimed – `ERROR_BUSY`). Currently everything is in init because
  it is simpler; the move is a user-space code change only, with no kernel changes – to be done when the manager
  grows or its crashes become a problem.

### `sysinfo` and `sysctl`

- **`sysinfo(topic, buffer)`** (46) – read-only text: `ver`, `uptime`, `date`, `mem`, `counters`, `irq`, `cpus`,
  `lspci` (`-v`), `acpi`, `iommu`, `disk` (list only), `mount`, `df`, and `dma` (not a shell command – the
  `services` program prints it: how the DMA of the services' devices is protected, one line per claimed or failed
  device). Any program may ask. The shell runs these by name
  (`mem`, `lspci -v > file`). `counters` is for programs (the soak test): one `name value` per line – `frames_free`
  (after the task stack cache is emptied), `heap_used`, `heap_mapped`, `heap_console` (the screen scrollback inside
  the heap: 1000 lines, all allocated when the console is made, so a scroll never allocates – a program writing
  hundreds of lines in one `write` added a line buffer per line before, 608 KiB in one call on TCG, above the quota), `tasks`, `tasks_dead`, `processes`,
  `zombies`, `ipc_bytes`, `ramfs_bytes`, and `mem_<pid>_<name>` (heap + other areas of every process).
- **`sysctl(handle, action, arg, fd)`** (47) – `reboot`, `halt`, `sync`, `stress [s]` (actions 1–4) and `desofs`
  (5 info, 6 format, 7 mount, 8 unmount, 9 check, 10 repair, 16 ramdisk – `arg` = size in MiB; `arg` = disk number in bits 0–31, bit 32 = "yes" for
  format / repair – checked by the kernel, so without it nothing is written even for a program calling sysctl
  directly; any other bit or "yes" elsewhere → `ERROR_INVALID_ARGUMENT`). The text goes to `fd`, at most 64 KiB
  including the line "... output truncated: N bytes more" (`shell::Capped` keeps room for it; never a silent cut).
  `fd` is checked before the action (v0.65.1: before, a bad one was found only after a format had run) – the console
  (not stdin), or a handle with `WRITE` to a pipe's write end or a file opened for writing; otherwise
  `ERROR_ACCESS_DENIED` (no `WRITE`) / `ERROR_INVALID_HANDLE`. The `desofs` actions
  run the same code as the kernel emergency shell; the result comes at the end (no progress while it runs; the
  syscall holds the BKL, which is released while it waits for the disk). The caller's own current directory does
  not keep a mount busy for it: its pin is dropped for the action and taken again (on "/" if the unmount moved it).
  The handle is checked twice: by the rights table (argument 0 must be a `SYSCTL` handle) and in `sys_sysctl`.
  Works only with a `SYSCTL`
  handle (kind 9, right `DUP` only: it can be given to a child via `spawn_ex`, but not sent in a message). The
  kernel creates it only for init (slot 4); init gives a copy to the shell (slot 4), and the shell does **not**
  pass it to programs – a program started from the shell cannot reboot the computer. System actions sit behind a
  handle, consistent with the permission model.

Init slots at startup: 3 `HW_ROOT`, 4 `SYSCTL`, 5 `INPUT`, 6 `BLK`, 7 `SETTIME`.

### Example service – `edu`

`edu` (PCI 1234:11e8) is a QEMU device made for learning driver writing: an identification register, factorial
computed in a register, an interrupt on request and after the factorial, DMA to a buffer. The QEMU test scripts
use `-device edu,addr=06`. Real hardware has no `edu`; there `/bin/echod` (a service without hardware) exercises
the manager, restarts and `wait_many`.

**`/bin/edud`** – the edu driver as an ordinary process:

- handles at startup: 1 console, 3 device, 4 connection channel; registers via `dev_map`, interrupt via
  `irq_bind`, buffer via `dma_alloc`,
- one `wait_many` loop: connection channel + interrupt + up to 14 clients; requests served in turn (there is one
  device), replies sent without waiting (a client that does not receive cannot stall the service); completion is
  decided by device status, the interrupt only wakes,
- protocol `user/lib/edu_proto.rs`: a 16 B header (`op`, `arg` / `status`, `value`) + data; `PING`, `FACT`, `COPY`
  (DMA, up to 4000 B), `STATS`; a bad request → `ERROR_INVALID_ARGUMENT`, the service keeps running,
- service killed → clients get `ERROR_CLOSED`, the device is released immediately, a new instance can claim it,
- exit: connection channel closed and no clients – code 0.

**Measured cost** (same work on `edu` in the kernel and in user space, QEMU KVM, 4 CPUs): interrupt → driver
woken 32.6 µs kernel / 31.9 µs service; factorial 53.1 / 55.5 µs (in-process), 84.4 µs for a client via `edud`;
`PING` via the service 22.6 µs; service restart 1.2 ms. Conclusion: a user-space driver adds no measurable cost
to interrupt handling – under KVM the time is dominated by the host waking a halted virtual CPU (~3 µs under TCG,
where the CPU does not sleep). An intermediary (client → service) costs about 2 process switches. Benchmarks:
`kernel_edu_bench` in `kernel/tests/svc.rs`, `/bin/svcbench`.

## USB

USB keyboards, mice, hubs and USB storage (read-only) are handled by a **user-space service** `/bin/usbd` (one
per xHCI controller), built on the service mechanisms above. The kernel receives only two things from USB:
**input events** and **disk sectors**. Nothing of the USB protocol lives in the kernel.

```
 kernel                                   init (HW_ROOT, INPUT, BLK)          usbd (one per controller)
 ──────                                   ──────────────────────────          ─────────────────────────
 dev_find(class 0C03/30) ───────────────► controller BDFs ─ spawn_ex ───────► slot 3 DEVICE, 4 INPUT, 5 BLK
 PCI table, MSI-X, DMA frames   ◄──────── dev_claim / irq_bind / dma_alloc ── xHCI rings, TRBs, contexts
 kernel/input.rs ◄── input_inject(INPUT, events) ──────────────────────────── HID reports → events
 ublk (BlockDevice) ◄─ channel: request / reply, data in DMA buffer ───────── BOT + SCSI READ(10)
 FAT32 /usbN (read-only)                                       client ── "usb0" ──► init ──► usblist, status
```

### Security boundary – DMA without an IOMMU

usbd itself writes physical addresses into xHCI structures (DCBAA, rings, TRBs, contexts). **The kernel cannot
check those addresses** – the controller reads them directly from memory. Without an IOMMU a buggy or malicious
usbd can make the controller write anywhere in RAM, including the kernel.

- Process isolation of usbd protects against: panics, bad pointers, hangs, leaks, bad state after a crash – the
  kernel cleans up and init restarts it.
- **It does not protect against rogue DMA.** usbd is therefore trusted system code (like an in-kernel driver),
  only running in a process. Hence: only init has `HW_ROOT`, usbd gets a single device, and the usbd binary is
  built into the image (initrd), not loaded from disk.
- Remaining constraints: buffers only from `dma_alloc` (contiguous, 16 MiB per device), living at least as long as
  the claim; after usbd dies, bus mastering is disabled before frames are freed.
- DMA isolation: with the AMD-Vi IOMMU active, usbd's controller reaches only usbd's DMA buffers ("IOMMU (AMD-Vi)"
  above); without one, as before.

### Syscalls and handles

| No. | Call | Handle / rights | Result, errors |
|---|---|---|---|
| 48 | `dev_find(root, class, n)` | `HW_ROOT` | BDF of the `n`-th device of the class (24 bits: class, subclass, prog-if); `ERROR_NOT_FOUND` – no more, `ERROR_INVALID_HANDLE` |
| 49 | `input_inject(h, events, n)` | `INPUT`, `WRITE` | LED state (bit 0 Num, 1 Caps, 2 Scroll) – usbd sets them on the keyboard; `ERROR_INVALID_ARGUMENT` (n > 64, bad kind), `ERROR_INVALID_ADDRESS`, `ERROR_INVALID_HANDLE` |
| 50 | `blk_attach(h, channel, buffer, info)` | `BLK`, `WRITE`; channel `SEND`+`RECV`+`TRANSFER`; buffer `MAP_READ` | USB disk number (0 = sda); `ERROR_INVALID_ARGUMENT` (block ≠ 512/4096, 0 blocks, slots outside 1..8, buffer < slots × 64 KiB), `ERROR_NO_SPACE` (8 USB disks), `ERROR_ACCESS_DENIED`, `ERROR_INVALID_HANDLE`, `ERROR_INVALID_ADDRESS` |

Handle kinds **10 `INPUT`** (rights `WRITE` + `DUP`, no `TRANSFER`) and **11 `BLK`**. The kernel gives them to
init at startup (slots 5 and 6); init passes each usbd a copy **without `DUP`** (usbd cannot pass them on); the
shell does not get them. `INPUT` is effectively the system keyboard (it can type into the shell) – hence the
narrow distribution. No new error codes were needed (`ERROR_IO`, `ERROR_NO_DEVICE`, `ERROR_BUSY`, `ERROR_NO_SPACE`, `ERROR_INVALID_ARGUMENT`, `ERROR_INVALID_HANDLE`,
`ERROR_READ_ONLY`).

### Input – `input_inject`

An 8 B event: `kind u8`, `pressed u8`, `code u16` (HID usage, page 7 – keyboard), `dx i16`, `dy i16` (mouse: kind
2, `code` = buttons, `pressed` = wheel as i8). At most 64 events per call.

- All events are validated first (bad kind → `ERROR_INVALID_ARGUMENT`, nothing is applied). The kernel translates HID usage →
  `KeyCode` (table in `kernel/input.rs`, next to the PS/2 translation) and continues as for PS/2: modifiers,
  Caps/Num, Polish layout, console, `readkey`, `keys`. Mouse wheel → `mouse::add_wheel` (console scrolling);
  cursor – together with the GUI (Future).
- **Autorepeat in the kernel** for USB sources (a USB keyboard, unlike PS/2, does not repeat by itself): 500 ms,
  then 30/s; one key at a time (the last pressed), modifiers and lock keys do not repeat; stopped by releasing the
  key or by the source disappearing.
- Each `INPUT` handle is a separate **source**: **a copy of the handle is a new source** with its own map of
  pressed keys (`impl Clone` in `inputsrc.rs`). Releasing a key the source did not press is ignored.
- Closing the last copy (usbd exit) = **releasing all of the source's keys** – no stuck Shift or Ctrl after a
  crash. Drop only touches atomics (`input::usb_release_all`); the actual release is done by the `input-repeat`
  kernel task under the BKL.
- **HID latency:** on a key press, `input_inject` measures the time from the last device interrupt of the process
  (the MSI timestamp) to the character in the kernel input queue (`input::hid_latency` – count, average, min, max;
  values > 1 s are ignored).

### Disk – `ublk` and the request protocol

usbd creates a channel and a buffer (`dma_alloc` – the same buffer the pendrive writes to via DMA, no copy in
usbd) and calls `blk_attach(BLK, channel_end, buffer, info)`.

`info` (64 B): blocks u64, block size u32, slots u32, timeout_ms u32 (0 = 5 s; tests use shorter values,
100..30 000), write protection u32 (MODE SENSE: 0 unknown, 1 off, 2 on – anything but 1 means the disk is never
written), a 40 B ASCII description (vendor + product from INQUIRY).

The kernel takes **its own references** to the channel and the buffer and registers a `ublk` disk (always
`read_only` as a whole) with a new **generation** (a counter that never repeats a value), then scans GPT / MBR
partitions as for NVMe.

Messages (48 B over the channel – control; data in the buffer):

| Direction | Fields |
|---|---|
| kernel → usbd | `id u32`, `op u32`, `lba u64`, `blocks u32`, `slot u32`, `gen u64`, `session u64`, `len u64` |
| usbd → kernel | `id u32`, `status i32` (0, `ERROR_IO`, `ERROR_NO_DEVICE` – medium removed), `blocks u32` (reply ≥ 12 B) |

Ops: 1 READ (`blocks` from `lba` into `slot`), 2 WRITE (`blocks` from `slot` to `lba`, with `gen` and `session`),
3 FLUSH (SYNCHRONIZE CACHE, `gen`, `session`), 4 REG (a registration – next section), 9 TEST (self-test builds
only).

- "Blocks" are **device blocks** (512 or 4096 B); the kernel converts from 512 B sectors, reads whole blocks and
  copies the needed part.
- **Slots:** the buffer is split into 64 KiB slots (default 4 = 256 KiB), one slot per request; `id` increases
  monotonically (64-bit counter in the kernel, 32 bits in the message – it will not wrap during a disk's lifetime).
- **Pipelining:** a read longer than a slot sends up to 4 requests at once (usbd takes the next one from the
  channel right after the previous). On an error reply no new requests are sent and in-flight ones are awaited
  (their slots return); on a timeout in-flight slots go to quarantine.
- **Slot ownership at every moment:** `free` (kernel) → `at usbd` (from sending the request) → `free` after a reply
  with the same `id`, `blocks` = requested and `status` = 0 (only then does the kernel copy the data). Any other
  reply (unknown `id`, wrong block count, oversized message) is **rejected** and counted as a protocol error.
- **Timeout:** 5 s per request (a pendrive may take seconds to wake). After a timeout: `ERROR_IO` for the caller, and the
  slot goes into **quarantine** – it does not return to the pool, because the device may still write into it. It
  returns only after the late reply with that `id` (which the kernel discards) or after usbd dies.
- **3 consecutive timeouts or a closed channel** (usbd died) = the disk **disappears**: further operations return
  `ERROR_NO_DEVICE`/`ERROR_IO`, a filesystem mounted on it returns `ERROR_IO`. The `usb-disks` kernel task (running from boot)
  mounts new disks (`scan_partitions` → FAT32 on partitions, the whole disk or the first MBR partition →
  `/usbN`), checks every 200 ms for closed channels while disks exist, and on loss unmounts without writing
  (`unmount_lost`), removes partitions and the disk, and releases the buffer and channel.
- **usbd death:** the kernel first disables bus mastering (standard service cleanup); the buffer frames live as
  long as ublk holds a reference and are freed only when the disk is removed. Nothing writes to a freed frame.
- **Data from a pendrive is untrusted input** – FAT32 and GPT parsing must survive corrupted disks; tests use a
  deliberately corrupted FAT32 image.
- **usbd does not use the VFS after startup** (it gets only handles from init). Why: it could otherwise wait for a
  lock held on its own behalf and deadlock until the timeout.

**Read-only by default.** The `ublk` disk as a whole always reports `read_only` and the block layer rejects writes
to it (`ERROR_READ_ONLY`); FAT32 on it refuses `open` for writing. A write happens only through a partition the kernel
granted it to, inside a registration – the next section. usbd sends no other medium-changing SCSI command than
WRITE(10) and SYNCHRONIZE CACHE(10) (a compile-time assertion: no FORMAT UNIT, MODE SELECT, WRITE SAME, UNMAP, WRITE
BUFFER, ...).

### Writing to a USB disk (v0.80)

Only one kind of place on a USB stick is ever written: a GPT partition of type **"DeSo system"**
(`1A0E2E7D-DE32-4C13-9442-9FCB2649CA02`, `gpt::DESO_SYSTEM`) on a stick that is known not to be write-protected.
The ESP next to it, every other partition, FAT32 sticks and the whole disk stay read-only. (Which partition gets
`/disk` and when – stage B of the V080 plan; this section is the mechanism under it.)

**Registrations.** At most one per disk at a time, created and withdrawn only by the kernel (`block::control`), each a
REG message usbd answers and keeps its own copy of. Every one carries the disk's generation:

| Kind | Created | WRITE | FLUSH | Gone |
|---|---|---|---|---|
| probe | after GPT + type + MODE SENSE (WP off), before the full rules | never | exactly one | after that FLUSH (success or not), a timeout, removal |
| rw | after the full rules (probe OK, superblock, `desofs check`) | inside [start, start + len) | yes | withdrawal (unmount), removal, usbd restart |
| format | for `desofs format` (with a probe OK) | only with the session identifier | only with it | the end of the session |

The probe answers "is SYNCHRONIZE CACHE confirmed at all?" before anything may be written: a stick whose FLUSH fails
or is refused never gets rw (a FLUSH is never reported as done when it was not). Session identifiers and
generations come from counters that never wrap: when the next value would not fit (`checked_add`), the attach /
format is refused.

**Three independent locks** against a write outside the partition:
1. the **partition object** (`block::Partition`): its own range, and a grant (tag 0 = rw, otherwise the format
   session) – without a grant a partition of a USB disk is read-only;
2. **ublk**: the request against its registration (kind, tag, range), for the whole request and for every 64 KiB
   piece, `lba + blocks` / `start + len` / `blocks × block size` with `checked_add` / `checked_mul`; a request that
   crosses the boundary is refused whole, never trimmed;
3. **usbd**: its own copy of the registration, generation and write protection, before every WRITE(10) /
   SYNCHRONIZE CACHE(10); without a registration every WRITE and FLUSH is refused.

**Writes and FLUSH.** A write goes out in 64 KiB pieces (one slot each, so at most 128 blocks – the 16-bit count of
WRITE(10) always suffices; LBAs above 2³² are refused, never truncated – sticks over 2 TiB are refused at attach).
It succeeds only when every piece got a reply with status 0 and its block count; usbd replies 0 only after a CSW
with status 0 and residue 0 for all the bytes. Any error, timeout or refusal of one piece fails the whole write
(the pieces already written are in an unknown state – DeSoFS publishes a superblock only after confirmed writes and
a FLUSH). FLUSH is a barrier: it goes out only after every earlier piece was answered (the disk lock keeps the next
write out until the FLUSH is answered). A FLUSH or REG that timed out leaves its `id` in a short "stale" list: its
late reply is discarded, never taken as the answer to a later request (slots: quarantine, as for reads).

**A stick removed, usbd restarted.** The registration goes with the device on both sides; the stick (or the same
stick plugged back, or usbd's restart re-attaching it) gets a new generation and no registration. Disk numbers are
reused, disk objects never: every disk object has a `uid` (a counter that never repeats) and a partition reaches its
parent only by number **and** `uid` – an operation that still holds a partition of a removed stick gets `NoDevice`, even
when a new stick got the same numbers and an rw registration. Request ids: every id a reply may still come for is in a
busy or quarantined slot or in the stale list (16 – then the disk is declared gone, nothing is ever dropped from it);
after the 32-bit counter wraps those ids are skipped. Every sector is
then the old or the new version (USB WRITE TEST 3/3).

| | Linux | Windows | DeSo OS |
|---|---|---|---|
| Who may write a USB disk | any opener with permission | any process with access | only the kernel, only a "DeSo system" partition with a registration |
| Write-protect switch | MODE SENSE → read-only | the same | the same, and "unknown" = read-only |
| FLUSH not supported | sd: skipped when the device reports no write cache | the same | probe at mount: refused = never writable |
| Writes outside the partition | the block layer's partition range | the same | three locks: partition, ublk, usbd |

### A USB stick as /disk (v0.80)

`kernel/block/usbdisk.rs`, run by the `usb-disks` task after every change of the USB disks, once they were quiet for
1.5 s (two sticks plugged in at boot are both seen before anything is decided); each change is decided once.

**Who gets /disk** (a *candidate* = a USB disk instance + a "DeSo system" partition with a DeSoFS marker in either
superblock):
0. in an installed system (an A/B start) no stick ever gets /disk ("Installing" below);
0. **a system started from a USB stick** (the start's partition is on none of the internal disks): the "DeSo system" of that
   very stick, also when the internal disk holds DeSoFS – `/disk` always comes from the medium the system started from. The internal
   volume is mounted by hand (`desofs mount`, at `/desofs`), never as `/disk`: a stick without a "DeSo system" gives no
   `/disk` on such a computer. Two sticks with the start's GUID – none;
1. the **internal disk** – the first disk registered before the file systems start (PCI: virtio-blk, then NVMe),
   remembered by its identity, never by number (a USB disk that later gets number 0 is never it) – keeps /disk when it
   holds a recognised DeSoFS (a marker in either superblock, even with a bad checksum, or a "DeSo system"
   partition); no USB candidate takes it, damaged or not;
2. otherwise, and only while /disk is really free (whatever is mounted there – e.g. FAT32 from the internal disk –
   stays), **exactly one** candidate gets /disk; two or more – none (also two partitions on one stick), with one
   message per change;
3. every other candidate is mounted read-only under `/usbN`; a candidate that becomes the only one is unmounted there
   first – a volume is never mounted twice;
4. /disk is never taken away; a stick removed – everything is decided anew.
5. **who holds what comes from the mount table**, not from a remembered flag: a stick holds /disk only while DeSoFS of
   its partition is really mounted there (the same for `/usbN`); /disk unmounted some other way – the record is
   dropped, the rw registration withdrawn, and the choice made again;
6. **`desofs unmount`** of /disk or `/usbN` on a stick: the rw registration goes at once, and the partition is no
   candidate until the stick is plugged in again (the user unmounted it, perhaps to pull it out – like udisks on
   Linux and "safely remove" on Windows; mounting it back by itself 1.5 s later would write to a stick being pulled).

A read-only mount under `/usbN` counts as an attempt only with a result: no free `/usbN` (16 names; an empty directory
left by an unmount is free again) is no attempt – an unmount or a removed stick frees one and is a change by itself;
a failed mount is retried after the next settle window, 3 times at most.

**The way to a read-write /disk** (all for one generation of the stick): write protection known off → partition ≤
64 GiB → **probe** (one confirmed SYNCHRONIZE CACHE) → **`desofs check`** (read only; DeSoFS has no "dirty" flag, so
it runs at every rw mount) → rw registration + grant → `fs::mount_disk` (which reads the last known good time).
Any step that fails: /disk read-only, the reason in the log, no registration left behind. Repair is never automatic
(`desofs repair <disk> yes`).

**The stick removed**: /disk unmounted, the file state of the last known good time back to "no volume"
(`time::lkg::volume_gone`); the time stays in memory. **Rule D**: when a volume is mounted whose LKG file is missing or
older than the time in memory, the save is marked pending (`DIRTY`) – the next accepted time writes max(memory, its
own); a stick lost during the save reports nothing saved and is written once it is back.

**`desofs format` on a USB partition** (rule F): only a "DeSo system" partition, ≤ 64 GiB, not mounted, write
protection off, a probe first; then a format session (its identifier, the grant) only for the time of the format –
ended on every way out before the result goes back to the shell. Synchronous: Ctrl+C does not interrupt it.

**DeSoFS by identity**: a mounted volume remembers its disk's `uid` and reads / writes / flushes with it
(`block::read_as` / `write_as` / `flush_as`) – a volume of a removed stick never reaches the disk that got its
number.

Tests – **USB DISK TEST**: fake sticks with a write cache (`/bin/blkdtest`: a write is durable only after a FLUSH; power
loss at the k-th write keeps a random part of the unflushed writes) for every rule above and power loss at each of
12 writes of an operation (the old or the new version, the volume comes back read-write after `desofs check`); real
usbd with the writable QEMU stick (formatted, /disk, 1 MiB, the LKG, unplugged and plugged back; usbd killed while
files are written and renamed into place – the writes fail at once instead of hanging, /disk goes and comes back
read-write after `desofs check`, every committed version is there and every file is one whole version; init ends –
by a panic, then killed – with usb0, net0, echo and /disk running: `reset_userspace` leaves nothing, the next init
gets each service once and /disk back with a file written just before; a resource left stops the restart). **USB RESTART
TEST** – a third QEMU start without virtio and NVMe: the stick becomes /disk by itself and the LKG is read from it.
In a self-test kernel the automatic /disk is off (`usbdisk::AUTO`) except in these tests – the other suites keep the
/disk they expect. Mutations caught (9 + 4): no pending save for a volume without the LKG file / with an older one; the
internal disk's DeSoFS ignored; the first of several candidates taking /disk; /disk in use ignored; `desofs check`
skipped; the probe skipped; the format session left open; any USB partition formattable. After the review of stage B (4 more): an attempt
counted with no free `/usbN`; the owner taken from the record, not the mount table; the registration left after
`desofs unmount /disk`; a partition the user unmounted mounted again by itself.

### Programs from the disk (v0.80)

The user shell (`user/bin/sh.rs`, `find_program`) resolves a command name in this order: built-ins → `/bin/<name>` →
information commands (`mem`, `lspci`, …) and kernel-only names → **`/disk/bin/<name>`**. A name the system uses is never
looked up on the disk, so a copy called `primes`, `mem`, `echo` or `run` in `/disk/bin` is never run by name (by path
it is, like any file). A program from the disk is started like a `/bin` program typed by hand – stdio and the program
channel (slot 3); the shell's SYSCTL (slot 4), SETTIME (slot 7) and HW_ROOT are never passed on (DCP: the rights come
from the handles, not from where the file lies). The network administration channel goes to exactly `/bin/netconfig`
(before v0.80 to any path ending in `netconfig`; since v0.80.1 tested on the handles the processes really get: a shell
with an administration and a program channel, `/bin/netconfig`'s request on the first only, every disk program with
"netconfig" in its name or path on the second only). exec reads the whole ELF into memory (`fs::read_each` into physical frames, at most 8
MiB – no big kernel-heap block; the loader reads it through `elf_loader::Source`) before the program starts, so pulling the stick out does not disturb a running program; the next start finds nothing.
No signatures or versions yet – packages (PKG) come later; until then a program in `/disk/bin` is as trusted as a
command typed by hand. Linux: `PATH` with `/usr/local/bin` before `/usr/bin` lets a local copy hide a system command –
here the order is fixed the other way; Windows: the current directory used to come first in the search order (DLL /
EXE planting) – not here. Tested in USB DISK TEST 1/3 (`/bin/privtest` compares the handles).

### A stick with a disk: `make-usb.sh --with-disk` (v0.80)

`./make-usb.sh --with-disk /dev/sdX` (on Linux) erases a USB stick and lays it out with **`tools/mkusb.py`** – the
same code writes an image file (`--image FILE SIZE_MIB`, no sudo), which `tests/test.sh` and
`tests/make-usb-test.sh` start in QEMU, so the tests run the code a real stick gets:

| | Partition 1 | Partition 2 | Rest |
|---|---|---|---|
| Type | EFI System | "DeSo system" `1A0E2E7D-DE32-4C13-9442-9FCB2649CA02` | unallocated |
| Size | 128 MiB from 1 MiB | the rest, 1 MiB aligned, 64 MiB – 64 GiB | what is over 64 GiB (reported) |
| Content | FAT32 `DESO`, `EFI/BOOT/BOOTX64.EFI` (built in Python: 512 B clusters, FSInfo, backup boot sector) | an empty DeSoFS (`tools/mkdesofs.py`: random uuid, the current time) | – |
| In DeSo OS | `/usb0`, never written | `/disk` read-write (rules D2 / E) | – |

Order of the writes: the old table areas (sectors 0–2047 and the last 33) cleared → the ESP → DeSoFS (the kernel's
order, flushed) → the GPT and the protective MBR last – an interrupted run leaves no table pointing at half-written
data. Then a read-back (on a device after `BLKFLSBUF`): both GPT headers and tables (CRC32), the types and ranges,
`BOOTX64.EFI` read through the FAT equal to the built file, both DeSoFS superblocks. Partitions and FAT are written by
our own code rather than `sgdisk` / `mkfs.vfat` + `mcopy`: no packages beyond Python, no root for an image, and the image
the tests start is made by the very code that writes a stick (`fsck.vfat -n` checks the ESP in
`tests/make-usb-test.sh`).

Safety (`make-usb.sh`, every unclear answer stops): a whole disk (not a partition, loop, dm or md), removable
(`/sys/block/X/removable`), USB (`TRAN`), 200 MiB – 256 GiB, 512-byte sectors, not a system disk (`/`, `/boot`,
`/boot/efi`), nothing mounted on it, no swap on it or its partitions (`/proc/swaps`), no holders (LVM / RAID /
dm-crypt); model (lsblk's vendor and model, else udev's from the USB descriptor), size, serial and partitions shown, a "DeSo system" partition already there named ("your DeSo OS data
will be lost"), the device name retyped; then, after the build, **every check again** and the same major:minor, serial
and size – otherwise nothing is written (a stick without a serial number is refused); `tools/mkusb.py` opens the device
with `O_EXCL` (Linux refuses while anything on it is mounted or held), then checks the open descriptor: major:minor,
size and the serial number from the udev record of that major:minor (v0.80.1; missing, empty or doubled – refused, never
the device number alone), and only then writes. `--dry-run` stops before the build. `tools/mkdesofs.py` on its own
formats image files only – a device, or a link to one, is refused also with `--force` (`mkfs.ext4` on Linux formats a
device after a warning, `-F` forces it; here a device is reached only through `make-usb.sh`).

**Update**: `./make-usb.sh /media/$USER/DESO` (the ESP mounted by the desktop) – the same install as for a FAT32
stick: only `BOOTX64.EFI` is replaced; partition 2 is not touched. `tests/make-usb-test.sh` checks it: build `v1`
(`DESO_BUILD_TAG`, shown by `ver`) → ONE STICK TEST part 1 (a file and the LKG on `/disk`) → the ESP rebuilt with
build `v2` (`tools/mkusb.py --update-esp`) → partition 2 the same byte for byte → part 2 from the same image: the
kernel is `v2`, the file and the LKG are there.

**ONE STICK TEST** (`tests/test.sh`, fourth and fifth start, phases `onestick1` / `onestick2`): QEMU with only the image
(`bootindex=0`, no virtio, no NVMe, no other USB disk): UEFI loads `BOOTX64.EFI` from the image's ESP, `/usb0` = that ESP
read-only (a write refused), `/disk` = partition 2 read-write – both partitions of the same disk; start 1 writes a file
and the LKG, start 2 finds both (the LKG read at mount); the ESP is unchanged byte for byte afterwards.

### Controller start and shutdown

usbd: `dev_claim`, `dev_map` BAR0, **handoff from BIOS** (USB Legacy Support in the xHCI extended capabilities:
OS Owned bit, wait ≤ 1 s for the BIOS to release, SMIs disabled), reset (HCRST, ≤ 1 s), DCBAA (+ the event ring
segment table in the same page at offset 0x400), scratchpad buffers, command ring, one interrupter with an event
ring, MSI-X (`irq_bind`), Run. 64-bit DMA addresses if the controller has AC64, otherwise `dma_alloc` with a 32-bit
limit. usbd allocates a few larger DMA buffers and subdivides them itself (16 MiB per device, 2 MiB per buffer);
storage buffers are pooled and returned on disconnect. Besides interrupts, the event ring is polled every 10 ms
(counter `polled`). Shutdown: kill at any moment → service cleanup (bus mastering off → vector → frames → claim); a
new instance performs a full controller reset.

### Enumeration – port state machine

```
 Free ─connect─► Debounce(100 ms) ─► Reset(500 ms) ─► Address(Enable Slot + Address Device, 1 s/command)
   ▲                                                                   │
   │                 Descriptors(GET_DESCRIPTOR: 8 B, full device, 9 B configuration, full configuration)
   │                                                                   │
   └── Ignored ◄── Failed(≤ 3 attempts, then until disconnect) ◄── Configuration(Set Configuration, Configure Endpoint)
                                                                       │
                                                         Working (class: hub / HID / mass storage / unknown)
```

- **Every state has a timeout.** On error: Disable Slot, port disabled, retry after 500 ms; after 3 attempts the
  port is ignored until disconnect. Disconnect (or CSC while `Working`) in any state → slot cleanup and back to
  `Free`.
- Port reset only for USB 2 ports; a USB 3 port with PED set is skipped (the link is already trained).
- Address: Enable Slot, input context (slot + EP0; 32/64 B per CSZ), Address Device, device descriptor 8 B →
  Evaluate Context if the EP0 packet size differs, then 18 B, configuration 9 B → `wTotalLength` → full, strings
  (language from string 0, manufacturer, product).
- Control transfer: Setup (IDT) + Data (ISP) + Status (IOC); transfer events queued (16); short packet → remainder
  from the data TRB. STALL / error → Reset Endpoint + Set TR Dequeue (Clear Halt once, then a device error – not a
  failure of the whole usbd).
- **Limits:** 32 devices per controller (and no more than MaxSlots), configuration descriptor ≤ 4 KiB, ≤ 8 stored
  interfaces (alternate setting 0; more are skipped, not an error), ≤ 64 interface descriptors including alternate
  settings (cameras have dozens), ≤ 16 endpoints per device, hub depth ≤ 5, MaxPacketSize consistent with speed.
- Unknown class: the device is visible in `usblist`, with no driver.
- Enumeration time (port reset → class driver ready) is reported per device ("ready in N ms") and in the status
  (`enum_count`, `enum_avg_ms`, `enum_max_ms`).
- Per-device pages (input/output context, EP0 ring) return to a pool on disconnect; descriptor data lives in one
  controller DMA page.

### HID

- Interface 03/01/01 (keyboard) or 03/01/02 (mouse) with an interrupt IN endpoint → Configure Endpoint (DCI =
  number·2+1; interval: HS/SS `bInterval`−1, FS/LS log2(ms·8) in 3..10), Set Configuration, Set Protocol(boot) and
  Set Idle(0) (errors ignored), 8 Normal TRBs.
- Transfer events for endpoints other than EP0 are handled immediately in `poll_events` (also during a control
  transfer); an endpoint error → Reset Endpoint + Set TR Dequeue + new TRBs from the main loop (no recursive
  commands).
- Keyboard report: ErrorRollOver ignored; processing order: modifiers, releases, presses. LEDs: Set Report (OUT,
  1 B) from the main loop. Unplugging a keyboard releases its keys.

### Mass storage

- Bulk-Only Transport with SCSI: `Storage` (bulk IN/OUT, rings, a command page: CBW at 0, CSW at 512, data at
  1024). INQUIRY up to 4 attempts (pauses 200 / 400 / 600 ms; counter `stor_retries`), READ CAPACITY(10),
  MODE SENSE(6) (write protection), READ(10); WRITE(10) and SYNCHRONIZE CACHE(10) only inside a registration
  (status counters `stor_writes`, `stor_wbytes`, `stor_flushes`, `stor_refused`).
- Registration with the kernel happens from the main loop (`attach_pending`), because the kernel reads partitions
  immediately and usbd must already be receiving requests. Disk channels are in the `wait_many` set next to the
  interrupt and clients. Transfer events: HID handled immediately, the rest (EP0, bulk) queued.
- Limits: LUN 0 only; no READ CAPACITY(16) (disks > 2 TiB are refused); no UAS; MaxBurst 0 (SuperSpeed works,
  without bursts).

### Hubs

- `Dev.loc` (route string, depth, ports along the path, TT, `parent`, `hub_port`) and `Dev.hub` (hub ports driven
  by the same state machine as controller ports, a `pending` change map, an interrupt IN endpoint). The slot
  context always comes from `slot_ctx` (route string, root port of the topmost hub, TT; for a hub the Hub bit,
  port count, TT think time) – for Address Device and every Configure Endpoint.
- Hub configuration: Configure Endpoint (status-change endpoint, slot context without hub fields yet) + Set
  Configuration → Set Hub Depth (USB 3; depth = number of hubs above) → hub descriptor (0x29 / 0x2A) → a second
  Configure Endpoint with only the slot context (like Linux `xhci_update_hub_device`) → SET_FEATURE(PORT_POWER) on
  every port, wait `bPwrOn2PwrGood` × 2 ms → 2 TRBs on the change map, all ports marked for checking.
- A change-map event (from `poll_events`, also during another transfer) only marks ports; hub transfers
  (GET_STATUS, CLEAR_FEATURE C_PORT_*, port reset) are done by `service_hubs` from the main loop. Bit 0 (change of
  the hub itself: power / overcurrent) is cleared. Endpoint error → Reset Endpoint + Set TR Dequeue + all ports
  rechecked.
- Speed of a device behind a hub: USB 3 hub → SuperSpeed; USB 2 → bit 9 (low), bit 10 (high), otherwise full. TT:
  low/full speed behind a high-speed hub → (hub slot, port); deeper – TT inherited from the parent.
- Detach: detaching a hub first (recursively) detaches the devices on its ports – their disks disappear in the
  kernel as when a pendrive is pulled. A hub at level 5 gets no ports (the route string has 5 levels).
- A bulk transfer behind a hub is aborted when the parent hub reports a change on that port
  (`XferError::Interrupted` → `ERROR_IO` for the kernel; `needs_recovery` – reset recovery before the next command if the
  device is still there).

### Descriptor parser and hardware-free tests

`user/lib/usb_desc.rs` – a pure parser (no MMIO, no allocation beyond limits) that returns errors instead of
panicking. `/bin/usbparse` runs a table of malicious cases – `bLength` 0, `bLength` larger than the rest,
`wTotalLength` larger than the buffer, `bNumEndpoints` inconsistent with the content, MaxPacketSize 0, descriptor
loops, a HID descriptor with an odd report – plus 10 000 random mutations with a fixed seed. Requirement: zero
panics; every case ends in an error or a valid result within limits.

### usbd restart – what the user sees

- On restart init prints to the screen and COM1: "USB keyboard and disks back in a moment"; usbd at startup prints
  `usb0: xHCI <vendor:device>, N ports` and each connected device.
- The source's keys are released immediately; the keyboard returns after re-enumeration (~0.1–1 s + the restart
  delay: 100 ms after a first failure, then 1, 2, 4 … 30 s by the streak).
- A usbd that hangs (alive, deaf) is found by the heartbeat (30 s of supervision time) and restarted the same way.
- 5 failures in less than 10 min → `broken`: "USB controller usbN disabled after 5 failures – its USB keyboard and
  disks are unavailable until `services start usbN` or a reboot (PS/2 still works)".
- usbd clients (via init, name `usbN`): `status`, `list` (`usblist`), `noop N`, `idle MS` (interrupt pipeline test).

### USB testing

- QEMU: `qemu-xhci` + `usb-kbd`, `usb-mouse`, `usb-hub`, `usb-storage` with a `readonly=on` image; the QEMU monitor
  provides `sendkey` and `device_add` / `device_del` (hot-plug). `test.sh` runs QEMU with the monitor on a unix
  socket and `qemu-hotplug.py`, which forwards "[HOTPLUG] …" lines printed by the kernel self-test to the monitor
  (the disk is a `-blockdev` so it survives `device_del`).
- The same leak checks as for services (frames, handles, MSI vectors, claims) after every USB test and every usbd
  kill; kills during enumeration, typing and pendrive reads.
- Full queues: a flood of HID events (input buffer full – a lost-events counter, usbd is never blocked), all ublk
  slots busy, timeouts (usbd deliberately silent – test mode), late replies and replies with a foreign `id`.
- The test image has a deliberately wrong primary FSInfo (the backup in sector 7 is correct).
- **USB WRITE TEST** (v0.80): a writable fake stick (`/bin/blkwtest`) for the kernel side – no registration,
  probe, rw, format sessions, each of the first two locks alone, a failed 64 KiB piece, late replies, counters that
  never wrap; then real usbd and a writable QEMU stick (`tests/mkgpt.py`: ESP + "DeSo system") – a real
  SYNCHRONIZE CACHE, the ESP never changes, usbd's lock alone (self-test flags: the kernel's checks off, a stale
  generation, a failed WRITE / FLUSH, a held FLUSH reply), and the stick unplugged / usbd killed during writes.
  Mutations caught (10): a partition reaching its parent by number only (the old partition wrote to the new
  stick); request ids reused after the wrap; ublk's range check off; the partition's range check off (seen by ublk's refusal counter –
  the error alone is the same); usbd's range check off; usbd taking a stale generation; a failed FLUSH reported as
  done; a counter that wraps; a failed piece ignored; usbd flushing without a registration.
- Result line `[RESULT-USB]`: `enum_avg_ms enum_max_ms kread_kbs kcat_kbs hid_n hid_avg_us hid_max_us` (keys sent via
  `sendkey`).

## Network

Same shape as USB: the driver **and the whole protocol stack** run in a user-space service, `/bin/netd`, one per
network card. The kernel gets no network code (at most small helpers if the driver needs them). A bug in a packet
parser kills netd, not the kernel; init restarts it and its clients get `ERROR_CLOSED`.

```
 kernel                       init (HW_ROOT)                       netd (one per NIC)                 programs
 ──────                       ──────────────                       ──────────────────                 ────────
 dev_find(class 02/00) ─────► NIC BDF ─ dev_claim ─ spawn_ex ────► slot 3 DEVICE, 4 connections
 MSI, DMA frames, BAR ◄────── irq_bind / dma_alloc / dev_map ───── rx / tx descriptor rings
                                                                   Ethernet, ARP, IPv4, ICMP,
                                                                   UDP, DHCP, DNS, TCP, loopback
                              "connect net" ──► end ──────────────► control channel ◄──────────── svc_connect("net")
                                                                   socket = one channel per socket ◄──► read / write
```

### Network cards

| Where | Card | Notes |
|---|---|---|
| QEMU (tests) | Intel 82574L (**e1000e**, `8086:10d3`; QEMU's default card on q35) and 82540EM (e1000, `8086:100e`) – same legacy descriptors | **driver done (N2).** QEMU `-netdev user` provides a gateway (10.0.2.2), DHCP and DNS without a real network |
| Real hardware | Realtek **RTL8111/8168** (`10ec:8168`), typical laptop/desktop Ethernet – the test laptop has an RTL8168h (version 541) | **driver done (N8)**, confirmed on the test laptop (DHCP, ping, netget: 10 MiB at 7579 KiB/s – Debian on the same laptop and cable 9.78 MB/s, the link 100 Mb/s) – QEMU has no model of this chip. Registers in memory BAR 2 (BAR 0 is I/O ports); 16-byte descriptors (OWN / end-of-ring / first / last, length with the 4-byte CRC); bring-up: leave the firmware's out-of-band mode, gate reception during the reset, rings, open the gate, MSI before rx/tx on, PHY through GPHY_OCP (advertise, restart auto-negotiation). Written for the 8168g/8168h generation; other versions get a warning. `netconfig` shows the chip version, key registers and any start-up wait that ran out |
| Later | USB Ethernet adapters (ASIX, RTL8153) | through `usbd`, which already exists |
| Not planned | Wi-Fi | needs vendor firmware, 802.11 and WPA2/3 – months of work |

**No DMA from network cards until netd takes them.** A firmware network driver may leave its card receiving
into buffers it freed at ExitBootServices – memory the kernel then uses (one frame there can reset the machine).
DSB turns bus mastering off for every network card right after ExitBootServices, PCI init checks again, and netd
stops reception before `dma_alloc` turns DMA back on.

init finds cards with `dev_find(HW_ROOT, 0x020000, n)` (class Ethernet controller) and starts a `netd` for each
(`net0`, `net1`, like `usbN`). netd checks the chip itself: no driver → a message and exit code 78, which init
records as **"no driver"** (no restarts). netd gets the same slots as other services: 1 console,
3 device, 4 connection channel – no `INPUT`, `BLK` or `SYSCTL`.

**DMA:** netd writes physical addresses into descriptor rings, so – as with usbd – a rogue netd could make the card
write anywhere in RAM (no IOMMU). netd is trusted system code built into the image; untrusted data is the
*packets*, and all their parsing is in netd's process, never in the kernel.

### The card driver (N2)

- **Start:** interrupts masked, `CTRL.RST`, MAC from the receive-address register RA[0] (loaded from the EEPROM at
  reset; EEPROM read via `EERD` as a fallback), RA[0] valid, multicast table cleared.
- **One DMA buffer** (`dma_alloc`, 136 KiB, contiguous): page 0 = 32 receive descriptors, page 1 = 32 transmit
  descriptors (legacy format, 16 B), then 32 × 2 KiB receive buffers and 32 × 2 KiB transmit buffers. Receive
  descriptors all own a buffer (`RDT` = 31); a received frame is handled and its descriptor handed back by moving
  `RDT`. Transmit: copy into the slot's buffer, `EOP | IFCS | RS`, move `TDT`; a slot is reused once the card wrote
  `DD` back.
- **Interrupts:** `irq_bind` (MSI) before `RCTL.EN` / `TCTL.EN` – binding is what turns bus mastering on. Causes:
  receive timer, overrun, descriptor minimum, link change, transmit done. The loop waits on the IRQ, the connection
  channel and the clients with a 1 s timeout; after a timeout the ring is checked anyway ("frames found by polling" –
  0 when interrupts work).
- Received frames are counted by EtherType (ARP / IPv4 / IPv6 / other) and handed to the protocol code (N3, below).
- Client requests (text, like usbd): `status` (card, MAC, link and speed, IPv4, counters, plus a `netd-status k=v`
  line for tests), `arp a.b.c.d` and `ping a.b.c.d [count]`. Tools: `netconfig` (every `netN`), `netarp <ip>`,
  `ping <ip>`.
### ARP, IPv4 and ping (N3)

- **Parsers** (`user/lib/netproto.rs`): pure functions, no allocation, no panics – Ethernet II, ARP (Ethernet/IPv4
  only), IPv4 (header checksum, header and total length checked against the frame, Ethernet padding cut off,
  fragments refused – not reassembled), ICMP (checksum). Every malformed frame ends in an error and is counted
  (`malformed packets dropped` in `netconfig`). The same file builds the frames netd sends, so the test program
  checks both directions. `/bin/netparse` (NET TEST 1/5): RFC 1071 checksum, valid frames, 20 malicious frames with
  the expected error, 20 000 mutations of valid frames.
- **Address:** from DHCP (N4, below); until then netd has none and `ping` / `arp` say so.
- **ARP:** a 16-entry cache, entries valid 60 s, the oldest replaced. A sender is learned from a request for our
  address or when it is already known; replies only when addressed to us (an unasked "is-at" for someone else is
  ignored). Requests for our address are answered.
- **Next hop:** the destination itself on our subnet, else the gateway; its MAC from the cache or by ARP (3 tries
  within 1 s, then "host unreachable" / "gateway unreachable").
- **ICMP echo:** requests to our address are answered straight to the sender's MAC (not to a group address, up to
  1464 data bytes). `ping` sends one request per second with 56 data bytes and an identifier of its own, waits up
  to 1 s per answer and streams one line per answer to the client, then a summary and `ping-end`. Time resolution
  is 1 ms (QEMU's router answers in under 1 ms: `time<1 ms`).
- Since N5 nothing in netd waits: see "Requests without waiting" below.

### UDP and DHCP (N4)

- **UDP** (`parse_udp`, `build_udp_frame`): length checked against the packet, checksum over the pseudo-header
  (0 = not computed, allowed in IPv4); netd sends with a checksum. Packets for ports nobody uses are counted and
  dropped (programs get no UDP sockets yet – UDP is used by netd's own DHCP client and DNS resolver).
- **DHCP parser** (`parse_dhcp`): fixed BOOTP part, magic cookie, options walked with every length checked; a known
  option with a wrong length (mask, router, DNS, lease, T1/T2, server id, message type) is an error, a mask with
  holes is an error, a message without a type (plain BOOTP) is refused. Unknown options are skipped.
- **Client** (`user/lib/dhcp.rs`): a pure state machine – the time is passed in, messages and events come out, so
  netd only sends and applies them. Selecting (DISCOVER after 1, 2, 4, 8, 16, 16... s) → Requesting (REQUEST up to
  4 times, then start over) → Bound → Renewing at T1 (REQUEST to the server, from our address) → Rebinding at T2
  (to everyone, any server may answer) → lease end: address given up, DISCOVER. Resends while renewing or
  rebinding after half the time left, at least 60 s apart (RFC 2131). NAK: start over (and give up the address
  when bound).
- **Untrusted answers:** a reply must carry our transaction id (random per transaction) and our MAC; an offer
  needs a server identifier and a single-machine address (not 0.x, 127.x, multicast or broadcast); while
  requesting or renewing only the chosen server is believed; a gateway off the leased subnet or equal to our
  address is ignored, loopback DNS servers are dropped; prefix 1–30; leases under 30 s are stretched to 30 s;
  T1 / T2 that make no sense are replaced by 1/2 and 7/8 of the lease; "forever" never renews.
- netd asks right after the card is up (DISCOVER from 0.0.0.0 with the broadcast flag; before it has an address
  it accepts DHCP answers sent to the offered address too) and reports
  `net0: address 10.0.2.15/24 from DHCP server 10.0.2.2 in 5 ms, gateway 10.0.2.2, DNS 10.0.2.3`.
  A changed address flushes the ARP cache; a lost one stops ARP and ping until a new lease. Request `renew`
  (`netconfig renew`) renews at once. Checking the address, DECLINE, RELEASE and an address by hand: see below.
- Tests: `/bin/dhcptest` (NET TEST 2/5) drives the state machine through a simulated day: unusable answers,
  resend timing, renewal, rebinding with another server, lease end, NAK, a changed address, odd leases, and that
  a dead server gets fewer than 30 messages from T1 to the lease end. `/bin/netparse` adds UDP and DHCP cases and
  DHCP option mutations; `nettest` checks the lease from QEMU and a renewal.

### DNS and requests without waiting (N5)

- **Requests without waiting:** every client connection carries at most one operation – `ping`, `arp`,
  `resolve`, `renew` – kept in netd's connection table (14 connections) with its own timers. The event loop
  sleeps until a frame, a client message or the earliest timer (DHCP or an operation), then advances whatever is
  due: an echo reply finishes exactly the ping waiting for that sender, id and sequence; a DNS answer the query
  waiting on that port. ARP for the next hop is part of each operation (3 tries, 333 ms apart). Answers to clients
  are sent without blocking – a program that does not read loses lines, never stalls netd; a program that
  closes its connection mid-ping just ends its operation. A second request on a busy connection gets "busy".
  Measured in the test: `status` during two 3 s pings answers at once, and the two pings together take 3 s.
- **Resolver** (`user/lib/dns.rs`, pure): names typed by users are checked (labels 1–63 of letters, digits, `-`,
  `_`; at most 253 characters; a last label of digits is a mistyped address, not a name); the query asks for an
  A record with recursion. Answers are untrusted: the id (random per query) and our port (random 49152–65535)
  must match, the sender must be the server we asked; a wrong id is counted and ignored (the real answer can
  still come). Names in answers are decoded with every length checked, compression pointers only backwards (no
  loops, at most 16 jumps), at most 253 characters, no dots or unprintable bytes inside labels. The question in
  the answer must be ours; only A records for the asked name, or for the end of its CNAME chain (at most 8
  links), are used – at most 4 addresses. A truncated answer (TC – would need TCP) is an error.
- **Cache:** 16 names; an answer lives for its TTL, at most 1 h; "no such name" / "no IPv4 address" 30 s; TTL 0
  and server errors are not kept. Changing the DNS server clears it.
- **Server:** the first DNS server from DHCP (QEMU: 10.0.2.3, which forwards to the host's resolver), 3 queries
  (1, 1, 2 s), then "no answer". `netconfig dns a.b.c.d[:port]` sets one by hand (shown as "set by hand"),
  `netconfig dns auto` goes back to DHCP's. Changing the server is an administrator request – only `netconfig`
  has that right (see "Network access is a capability").
- Tools: `host <name>` (all addresses), `ping <name>` (resolves, then pings the first address).
- Tests: `/bin/dnstest` (NET TEST 3/5): names, the query byte for byte, valid answers (CNAME chain through
  pointers, other types / classes skipped, six addresses → four), 19 malicious answers with the expected error,
  the cache, 20 000 mutations. `tests/dns-stub.py` – a DNS server started by `tests/test.sh` on the host
  (127.0.0.1:53530, reached from the guest as 10.0.2.2:53530) with fixed names under `.deso`: correct,
  CNAME, several addresses, no such name, no address, server failure, truncated, a pointer loop, a forged answer
  with the wrong id before the real one, TTL 0, silence. nettest checks each, ping by name and the concurrency
  above – no internet needed.

### Address checks, RELEASE, an address by hand (before N8)

- **Check before use** (RFC 5227, shortened): after the DHCP ACK the client is in `Checking`; netd sends two ARP
  probes for the offered address (sender 0.0.0.0, 300 ms apart). Another machine answering for it – or probing for
  it itself – is a conflict: DHCPDECLINE to the server, a new attempt after 10 s (RFC 2131). No answer within
  600 ms: the address is used, the lease times count from then, and a gratuitous ARP announces it.
- **Defence:** later ARP from another MAC with our address as sender is reported on the console
  ("address conflict", counted; again every 100th time) – not answered or fought over.
- **RELEASE:** the lease goes back to the server when an address is set by hand and when netd ends (init stops the
  service); a killed netd cannot – the lease simply expires.
- **By hand:** `netconfig set a.b.c.d/nn [gw a.b.c.d] [dns a.b.c.d]` (admin): checked the same way first (two
  probes; "already used by xx:xx:..." and nothing changes), then the DHCP lease is released, the client stops
  (`State::Off`), the address is announced. The gateway must be another address on the subnet. `netconfig dhcp`
  starts DHCP again from 0.0.0.0. Not kept across a restart of netd (no configuration file yet).
- Tests: dhcptest 68 checks (+ Checking with its timing, DECLINE and the 10 s wait, RELEASE, stop/start); nettest
  96 (+ QEMU's router answering for 10.0.2.2 – refused, bad input, a free address with the lease released and a
  ping from it, refused without admin, back to DHCP).

### TCP (N6)

- **Connection** (`user/lib/tcp.rs`, pure – the time is passed in, segments come out): client side of RFC 9293.
  SYN with our MSS (1460) and window scale (shift 5, RFC 7323 – used only when the peer offers one too); the peer's
  MSS bounded to 64–1460 (536 when it sends none); window = free space of a 1 MiB receive ring (an 8 KiB ring
  would cap a download at window / round trip – 178 KiB/s at 45 ms on the test laptop); an 8 KiB send ring. Sending stays within the peer's window and the congestion window (RFC
  3390 initial window, slow start, congestion avoidance, fast retransmit after 3 duplicate ACKs). Retransmission
  timer from measured RTT (RFC 6298, 200 ms – 60 s, doubled per loss, Karn's rule); after a timeout everything
  from the first unacknowledged byte is sent again; 8 timeouts in a row end the connection; SYN resent after 1, 2,
  4, 8 s, then "timed out"; when the first SYN gets no answer at all, netd sends the retries from another local port
  with a new sequence number (`tcp_synmoved=`) – a netd killed with connections open never closed them, and QEMU's
  user network or a NAT router may still hold the old port and ignore its SYNs. A zero window is probed. Data ahead of a gap (a lost segment) is kept in its place
  in the ring – up to 8 separate pieces – with a duplicate ACK for the gap; when the gap fills, the ACK jumps over
  everything kept (one loss no longer means resending the whole window); overlapping resends are trimmed. Closing: FIN after the queued data; all
  RFC paths (FIN-WAIT-1/2, CLOSING, TIME-WAIT 2 s, CLOSE-WAIT, LAST-ACK); FIN-WAIT-2 gives up after 10 s.
- **Untrusted segments:** checksum and header/option lengths checked by the parser; outside the window → dropped
  with an ACK; RST only with exactly the next sequence number, anywhere else in the window a challenge ACK
  (RFC 5961), likewise a SYN on an open connection; an ACK for data never sent is dropped; challenge ACKs at most
  one per 100 ms. Initial sequence numbers and local ports are random. A segment for no connection gets a RST
  (never for a RST, never to a group address).
- **netd:** 8 connections, their blocks (a 1 MiB receive ring and an 8 KiB send ring each) in a static table that costs nothing in the program
  file (an all-zero block is a valid unused one). The program's messages go into the send ring only when a whole
  message fits (otherwise netd does not read – the program's `chan_send` waits: flow control from TCP back to the
  program); received data goes to the program without blocking – when its channel is full, the data stays in the
  ring and the TCP window closes until the program reads. Peer closed + everything delivered → netd closes its end
  of the channel (the program sees `ERROR_CLOSED`) and finishes the closing. The connection reset (or timed out) →
  netd first sends an **empty message**, then closes the channel – data never comes as an empty message, so a
  program tells a cut connection from the peer's FIN (as ECONNRESET versus 0 from `recv` on Linux and Windows);
  received data still in netd when the reset arrives is dropped. The program closes its end → FIN, or a RST if
  received data was never read; data arriving for a program that is gone → RST.
- **`netget [-o file] [-v] [--cipher aes|chacha] [--anchor ca.pem] [--key-update] http[s]://host[:port]/path`:**
  HTTP/1.1 GET (one request per connection, `Accept-Encoding: identity`), the body to the console or a file, a
  summary to stderr; https through DeSoTLS (TLS 1.3 in the program – netd carries only ciphertext; section
  "DeSoTLS"). The answer goes through `user/lib/http.rs` – a parser without I/O and heap, fed in any pieces:
  Content-Length once or `Transfer-Encoding: chunked` (not both), 1xx skipped, 204 / 304 end with their head,
  trailers apart and never framing, no content coding (Content-Encoding a list of plain tokens), nothing after the end; without a length https needs the
  server's close_notify; after a whole answer at most 2 s for the connection's end (a broken record then is still
  exit 5). The rules: `docs/desotls/HANDSHAKE.md`, "netget". Exit 0 complete, 1 usage, 2 no connection, 3 cut
  short, 4 HTTP error or malformed answer, 5 TLS refused.

  | | HTTP | chunked | Transfer-Encoding + Content-Length |
  |---|---|---|---|
  | Linux (curl) | 1.1 / 2 / 3 | yes | Transfer-Encoding wins |
  | Windows (WinHTTP) | 1.1 / 2 / 3 | yes | Transfer-Encoding wins |
  | RedoxOS (curl, reqwest) | 1.1 / 2 | yes | Transfer-Encoding wins |
  | DeSo OS (netget) | 1.1 | yes | refused (RFC 9112 §6.3) |
- Tests: `/bin/httptest` (NET TEST 5/7) – the HTTP parser on 66 answers and a 40 000-byte chunked body, every split
  of the stream giving the same result, 4800 mutations. `/bin/tcptest` (NET TEST 4/7) – 77 checks against a simulated peer: handshake, refused, SYN resend times,
  windows, window scaling, RTO and fast retransmit, zero-window probe, receiving in/out of order and overlapping, a full buffer,
  every closing path, wraparound at 2^32, hostile segments, 20 000 random segments. `tests/http-stub.py` (started
  by `tests/test.sh` on 127.0.0.1:58080, the guest connects to 10.0.2.2:58080 – QEMU's NAT): `/hello`, `/big`
  (1 MiB with a pattern), `/slow`, `/short` (cut), `/reset` (RST), `/nolength`, 404, and the HTTP/1.1 pages of
  `tests/http_pages.py` (chunked, 100 Continue, cut before the last chunk, a reset after a whole answer, a silent
  server) – nettest, see Testing.
  QEMU's user network terminates TCP itself, so hostile TCP behaviour can only come from tcptest – the stub tests
  the whole path (DNS, ARP, TCP, netd, channel, program).
- Not yet: SACK, a bigger send ring (uploads), urgent data, keepalive.

### Servers and loopback (N7)

- **Server side of TCP** (`Tcb::accept`): a SYN to a listening port creates a block in SynReceived (the peer's MSS
  and window, our SYN+ACK with MSS); a repeated SYN gets the SYN+ACK again; an ACK for something we never sent
  gets a RST; the SYN+ACK is resent after 1, 2, 4 s, then the half-open connection is dropped; data riding on the
  handshake ACK is kept.
- **`listen port`** (needs the listen right; 0 = any free port): the connection becomes the listener. Up to 4
  connections per listener may be in the handshake. When one is open, netd creates a new channel, sends one end
  to the listener with `accepted a.b.c.d:port to port N` and keeps the other as that connection's socket – the
  server program reads and writes it like a client socket, and passes it on with `TRANSFER` if it wants.
  Closing the listener resets the connections still in the handshake. A request that arrives together with the
  handshake (common – QEMU's port forwarding does it) is kept, not mistaken for data of a program that is gone.
- **UDP sockets of programs** (`udp host port`, needs the udp right): a connected client socket – after
  `udp a.b.c.d:port from a.b.c.d:lport` every message from the program is one datagram (≤ `UDP_MAX` = 1472 B:
  MTU 1500 − 20 IPv4 without options − 8 UDP; netd enforces it itself – a longer message is not sent, only counted,
  as a program can skip the library's check), every message from netd one datagram from **exactly** that address
  and port (anything else – `udp_foreign`). The local port is uniform in 49152–65535 (14 random bits from netd's
  ChaCha20 generator – no modulo bias, RFC 6056), checked against UDP sockets and DNS queries in one register and
  reserved in the same loop step, and never one of the last 256 local ports handed out (TCP, UDP or DNS – a
  connection that just ended may still live in the peer or a NAT; QEMU's slirp keeps it for seconds); it hinders blind spoofing but authenticates nothing (NTS will). Outgoing
  datagrams always carry a checksum (0 is sent as 0xFFFF), have DF set and no IPv4 options; incoming fragments –
  the first one too – are refused before UDP parsing (`NetError::Fragment(proto)` keeps the protocol from the
  checked header: `udp_fragmented`), checksum 0 is accepted (RFC 768), a wrong one refused. Refused destinations:
  255.255.255.255, this subnet's broadcast `(ip & mask) | !mask` from the current address (recomputed on every
  open – no stored copy), 224.0.0.0 and up, 0.0.0.0, port 0. A datagram that finds the program's channel full
  (64 messages) is dropped (`udp_dropped` – UDP promises nothing); ICMP errors are ignored (easy to forge – the
  program's timeout decides). At most 8 sockets: each is one of netd's 14 client connections (the kernel's wait
  list holds 16 handles). Closing the channel or the program dying frees the port. No server side yet.
- **Address change** (v0.77.1): netd keeps the address and mask its sockets were opened with (`cfg_seen`) and
  compares them after every DHCP step, request and operation step (`sync_config`). When (ip, prefix) really changes –
  `set` (address or only mask), back to `dhcp`, DHCP Changed or Lost – every UDP socket and TCP connection on a
  non-loopback address ends: UDP frees the port and closes the program's channel; TCP drops the state without a RST
  (the old address may be someone else's by then) and gives an open connection the empty message, then closes the
  channel. A renewal with the same values changes nothing; listeners stay. Counted in `udp_cfgclosed` /
  `tcp_cfgclosed`.

  | | On an address change |
  |---|---|
  | Linux | sockets stay; a TCP connection on a removed address times out (or gets a RST when the peer answers) – the program learns late |
  | Windows | similar; apps are told by the network-change notification (NLM) and reconnect themselves |
  | RedoxOS | no special handling (smoltcp sockets keep the address they were opened with) |
  | **DeSo OS** | sockets on the old address end at once: UDP closed, TCP aborted without a RST – the program learns immediately |

  | | API | Connected socket filters the sender | Local port | Right |
  |---|---|---|---|---|
  | Linux | BSD sockets (`connect`, `send`) | yes | random 32768–60999 | none (ports < 1024 aside) |
  | Windows | Winsock | yes | random 49152–65535 | none (firewall) |
  | RedoxOS | `udp:` scheme in smolnetd | yes (address in the path) | random | access to the scheme |
  | DeSo OS | channel to netd = socket, message = datagram | yes (connected only) | uniform 49152–65535 | `udp` from DCP |
- **Loopback:** frames to 127.0.0.1 or to our own address never reach the card – `send` puts them into a 32-frame
  queue that the event loop feeds back into the receive path (127.x is accepted only from that queue, never from
  the cable). Connections to 127.0.0.1 use 127.0.0.1 as their own address. Ping to ourselves is answered the
  same way (the first time our echo answering is tested at all). No ARP for our own addresses.
- **`netweb [-n count] port < page`**: a minimal server – the page from stdin (≤ 64 KiB), GET `/` or `/index.html`,
  else 404, one request at a time with 5 s to send it. `nofiles --listen netweb 8080 < /index.html` runs it with no
  file access at all.
- **From the host:** `run-qemu.sh` forwards the host's 127.0.0.1:18080 to port 8080 of DeSo OS (`HOSTFWD=port`,
  `HOSTFWD=0` – off); `tests/test.sh` forwards 127.0.0.1:58082 to port 8081.
- Tests: `/bin/udptest` (started by nettest, against `tests/udp-stub.py` at 10.0.2.2:58090): echo of text, all
  byte values and an empty datagram, by name; 1472 B both ways, 1473 B refused by the library and – sent straight
  into the channel – by netd (the stub got nothing); 100 numbered datagrams each after the echo of the one before;
  a burst of 200 (measured only); a full channel (64 arrive, the rest dropped); a datagram from another port of the
  peer dropped; 8 sockets with distinct random ports, the 9th refused, all freed, a killed program's socket freed;
  broadcast / multicast / 0.0.0.0 / port 0 / an unknown name refused; rights (a narrowed channel without udp
  refused, with it allowed); `udpsend` exit codes. nettest: the subnet broadcast follows the mask (/24, then /16
  set by hand). netparse: datagrams 0–1472 B round trip with DF, checksum 0 sent as 0xFFFF, UDP fragments. The
  soak's network worker sends UDP echoes.
- Tests: tcptest's server-side checks; nettest: narrowed rights (no listen, no DNS change, no
  other service, no widening), listening + loopback to 127.0.0.1 and to our address (200 KiB and 100 KiB both
  ways, the close seen by the server, a refused port), ping to ourselves, and a sandboxed `netweb` reached over
  loopback and **from the host**: `tests/http-stub.py /connect?port=58082` connects from the host through QEMU's
  forwarding into DeSo OS and returns what netweb answered.

- The test laptop also has an **AMD IOMMU** (00:00.2) – a future way to confine the DMA of usbd and netd to their own
  buffers (Future).

### Time from the network: NTP (v0.78.0)

`/bin/nettime` asks NTP servers what time it is and compares the answer with the clock. **It only reads.** Plain NTP
is not authenticated – anyone on the path can answer – so its result sets nothing: not the RTC, not the clock, not the
verdict "plausible", not a lower bound (LKG). The only syscall that takes a time (`time_set`) needs the SETTIME handle,
which only the time service has, so this is a property of the design, not of the tool's good manners.

- **Where:** a program, not a service – `user/lib/ntp.rs` (no I/O: query, checks, arithmetic; NTS will reuse it and
  add the extension fields) and `user/bin/nettime.rs` over the UDP sockets of netd (the `udp` right).
- **The clock** it compares with is what syscall 59 and `date` give: the RTC read once at boot plus uptime, whole
  seconds. (So it also shows uptime's drift – under QEMU TCG seconds within minutes.)
- **Query:** 48 bytes, version 4, mode 3, poll 0, precision 0x20, the rest zero except Transmit = 64 random bits
  (`getrandom`; no random numbers – nothing is sent). The server copies Transmit into Origin, so the value is both
  privacy (our clock is not sent) and the query's one-time identifier.
- **Checks on an answer, in order:** (1) from the socket's peer (netd), ≥ 48 bytes, mode 4, version 3 / 4, Origin =
  our Transmit; (2) stratum 0 – Kiss-o'-Death, its own branch before any timestamp check (a KoD's Receive / Transmit
  are undefined): DENY / RSTR / RATE end the questions to that server, anything else is refused; because step 1 came
  first, a KoD with a wrong Origin is a forgery like any other and stops nothing; (3) LI ≠ 3, stratum 1–15, Receive
  and Transmit ≠ 0, Transmit ≥ Receive, root delay ≥ 0 and < 16 s, root dispersion < 16 s,
  `root_distance_proxy` = root delay / 2 + root dispersion ≤ 1.5 s (own limit; a simplification of RFC 5905's root
  distance).
- **Arithmetic:** delay = (T4 − T1) − (T3 − T2), T1 / T4 from uptime (ms); server time at arrival ≈ T3 + delay / 2
  (assumes a symmetric path – the error from asymmetry is at most delay / 2). **Era:** NTP's 32-bit seconds wrap in
  2036; the era nearest to the build date is taken, right within ±68 years of it.
- **Run:** all servers (1–4) at once, each on its own socket and deadline; one retry after `-t` ms of no usable
  answer, with a new Transmit value; at most 2 packets per server and 2 × `-t` in all. A wrong answer is skipped
  (counted) and the wait goes on. Several answers: the median, "disagrees" beyond 2 s from it, exit 4 when ≥ 3
  answered and fewer than half are near the median. The summary's words ("agrees to the second" / "about N s ahead
  of / behind") come from `ntp::OffsetText`, from the difference in ms – tested exactly in `ntptest`. This is a simplification, not RFC 5905's selection – that comes
  with NTS, when the result starts to matter.

| | Client | Sets the clock? | Authenticated | Default server |
|---|---|---|---|---|
| Linux (systemd-timesyncd) | SNTP | yes | no | the distribution's NTP Pool vendor zone |
| Linux (chrony) | full NTP | yes | NTS optional | vendor zone |
| Windows (w32time) | NTP / SNTP | yes | no (MS-SNTP inside a domain) | `time.windows.com` |
| RedoxOS | none found in the base system | – | – | – |
| **DeSo OS** | SNTP, one shot (`nettime`) | **no** – information only | no, hence read only; NTS in v0.79 | `time.cloudflare.com` |

**NTS** (v0.79 stage B, `nettime --nts`, `user/lib/nts.rs`): NTS-KE over TLS 1.3 (ALPN `ntske/1`, keys from the TLS
exporter), then NTP with the NTS fields (Unique Identifier, single-use cookies, Authenticator with AES-SIV); an answer
counts only when authenticated. NTS-KE goes one server after the other, each with a limit of 3 × `-t` for the
lookup and connection and 3 × `-t` for TLS (a dead server cannot hold the run for netd's 15 s of SYN retries). nettime stays read only – details in `time/NTS.md`, the model of time in `time/README.md`.

NTP TEST (suite 37): `/bin/ntptest` (200 checks of the NTP and NTS library) and `ntptest net` (140 cases of
`nettime`: against `tests/ntp-stub.py` – 32 servers on the host, one behaviour per port; the stub also checks every
query byte for byte and counts packets and repeated Transmit values – and `nettime --nts` against
`tests/nts-server`, rustls). The kernel side compares the hardware RTC minus the clock before and after.

### The last known good time (v0.79 stage C)

`kernel/time/lkg.rs`: a lower bound for the wall clock that survives a restart – `/.deso/lkg` on the system volume
(the DeSoFS volume mounted read-write at `/disk`; none – in memory only, from the build date). A 56-byte record
(`DESOLKG1`, version, source, time, SHA-256), written atomically (a temporary file, read back, `rename` – each DeSoFS
operation is one transaction, so after a power loss there is the old record or the new one) and read at boot and at
every mount of `/disk`. The clock's verdict gains two reasons, in the order 1–4, 6 → **8** (the file unreadable – never
a quiet reset to the build date) → 5 → **7** (earlier than the LKG, margin 0 s). The VFS reserves `/.deso` of
every DeSoFS volume for the kernel (`fs::is_reserved`, on the resolved volume and node; `FsError::Reserved` →
ERROR_NOT_PERMITTED); the kernel writes it only through the volume (`fs::with_desofs_at`). Only the time service raises
it (below). Details, threats and tests: `time/LKG.md`. LKG TEST is suite 38; RESTART TEST: the first start damages
the LKG and the time service recovers it, the second reads it back at boot.

### The time service (v0.79 stage D)

`/bin/timekeeper`, init's `time` service – the only holder of the SETTIME handle. NTS to three servers of three
operators from a list built into it (Cloudflare, Netnod, PTB – a vote follows the list entry's operator_id, nothing a
server sends), at start and every hour: NTS-KE (`user/lib/ntske.rs`, shared with nettime; backoff 10 s × 1.5, at most
5 days), NTS queries, each answer an interval T ± U, a quorum of at least two operators whose intervals ± 1 s meet
(the largest group, a tie = nothing), the envelope → `time_set`. Without a plausible clock it bootstraps: the
certificates need only `notAfter >= B` (B from `time_bound` = max(LKG in memory, build date)), DeSoTLS keeps that
handshake's chain (`chain::PeerChain`), and after the answer the same chain is checked fully over [T − U, T + U]
(`verify::server_over`) – a failure wipes the server's keys, cookies and chain. Recovery from an unreadable LKG file is
this bootstrap.

Kernel: `time_set` (60, SETTIME + WRITE) checks the numbers (servers 2..=3, U ≤ 10 s, T − U ≥ the build date,
T + U ≤ 2099, T + U ≥ the LKG), raises the LKG to ⌊T − U − 2 s⌋, writes an unreadable LKG file anew (max(L, LKG in
memory)) and sets the wall clock to max(T, LKG) – one atomic correction added to "RTC at boot + uptime"; the uptime,
timeouts, timers and the scheduler never see it, the RTC is never written. `time_bound` (61, no right) gives the
bootstrap bound and the LKG's state in 40 bytes, under the same lock. The kernel cannot check that the time came from
NTS or two operators – that is the service's word; it enforces the numbers and that the LKG never goes down.
Details: `time/TIMEKEEPER.md`. NTS TEST is suite 39.

| | Who sets the clock | Agreement | Without a plausible clock |
|---|---|---|---|
| Linux (chrony + NTS) | chronyd as root | source selection | `nocerttimecheck` – the certificate time check skipped until the first sync |
| Windows | w32time | – | Secure Time Seeding (TLS timestamps, known to jump the clock) |
| RedoxOS | – | – | – |
| **DeSo OS** | the time service with a kernel right; the kernel checks the numbers and the LKG | two of three operators, envelope | a bound from the kernel, then the full check of the same chain over T ± U |

### Network access is a capability

There is no "every program may use the network". A program can reach the network only through a channel to netd,
and it gets one only through init's service channel (`SVC`, slot 3). As built in N7:

- **The shell's programs** get the **program channel** in their slot 3: init gives the shell two service channels –
  its own (slot 3, everything) and the program channel (slot 5: every service, network connections and servers, but
  no network administration; the name is about programs, not user accounts, which DeSo OS does not have).
  `svc_connect("net0")` through the program channel reaches netd as `net0 client
  listen udp`. Only **`netconfig`** gets the shell's own channel and reaches netd as `net0 admin listen udp`: the
  administrator requests (address, DNS server, DHCP on / renew, receive-ring restart). A shell started from the
  shell has only the program channel, so `netconfig` started from it is not an administrator either.
  The choice is made by the shell from the program's name; with a file system that has owners and write
  rights, a program could replace `/bin/netconfig` – today only the initrd provides it.
- **A narrowed service channel** (`svc_narrow("net")`, plus `listen` and / or `udp` – e.g. `"net listen udp"`): init creates a new service
  channel that can only open network connections – `connect` to any other service is refused, there is no admin
  right, and it can only be narrowed further, never widened. init hands such connections to netd as
  `net0 client` (+ `listen`, + `udp`). At most 12 narrowed channels; init forgets one when nobody holds it any more.
- **`nofiles --net <program>`** – the file sandbox plus a narrowed channel (connections only);
  **`nofiles --listen <program>`** – plus servers; **`--udp`** – plus UDP sockets (the flags combine). A compromised server can neither read the disk, nor reach
  another service, nor redirect DNS.
- A program without `SVC` (plain `nofiles`, the `sysfuzz` children) has no way to send a single packet.
- netd checks the rights per connection: `listen` needs listen, `udp` needs udp (datagrams are easy to flood
  with – sandboxes get it only when asked), `dns`, `set`, `dhcp`, `renew` and `rxrestart`
  need admin ("not allowed for this program"); a connection with no rights in init's text gets neither.
  Accepted sockets have no rights of their own – they only carry data.
- Tests (nettest): the program channel reaches netd and echo, may listen, is refused a DNS change; through `sh -c`
  a program is refused and `netconfig` is allowed.

### Sockets as handles

A socket is **one channel between the program and netd**. As built in N6 it is simply the program's connection to
netd: the request `tcp host port` turns it into the socket once netd answers `connected ...` (the first draft
below passed a separate channel end in an `open` request; one connection per socket proved enough). After that:

- data travels as channel messages (up to 4 KiB each; one Ethernet frame carries at most 1460 B of TCP data, so
  one message fits ~2.8 frames). Measured channel throughput (765 MB/s, test laptop) is far above Gigabit
  Ethernet; a shared-memory ring per socket only if measurements show a need.
- the socket's rights are the channel end's rights: `SEND` (write), `RECV` (read), `DUP`, `TRANSFER` (hand the
  socket to another process, e.g. a server passing an accepted connection to a worker). Read-only or
  write-only sockets are a `handle_dup` away; rights never grow.
- `wait_many` already waits on many channels, so a program can wait for several sockets, a pipe and a timeout at
  once – no new kernel mechanism.
- closing the end = closing the socket (netd sees the closed channel and sends FIN / frees the port). netd dies
  → every socket gets `ERROR_CLOSED`.

### Messages (text)

The control protocol is text, one request per message, one reply (or a stream of lines ending in a marker).
A program's connection comes from init (`svc_connect("net0")`) with its rights already decided (see "Network
access is a capability").

| Request | Reply | Right |
|---|---|---|
| `status` | a description (card, MAC, link, address, lease, DNS, counters, last TCP connection) + a `netd-status k=v …` line for tests | – |
| `arp a.b.c.d` | `arp a.b.c.d is-at xx:…:xx in N ms` or no reply after 1 s | – |
| `ping host [count]` | one line per answer as they come, a summary, `ping-end` | – |
| `resolve name` | the IPv4 addresses (DNS, cached) | – |
| `tcp host port` | `connected a.b.c.d:port from …` – from then on the connection **is** the socket | – |
| `udp host port` | `udp a.b.c.d:port from a.b.c.d:lport` – from then on the connection **is** a UDP socket: message = datagram (≤ 1472 B), only from that peer | udp |
| `listen port` | the connection becomes a listener; each accepted connection arrives as `accepted a.b.c.d:port to port N` with a new channel (its socket) | listen |
| `dns a.b.c.d[:port]` / `dns auto` | the DNS server by hand / back to DHCP's | admin |
| `set a.b.c.d/nn [gw …] [dns …]`, `dhcp`, `renew` | an address by hand (checked with ARP first), back to DHCP, renew the lease now | admin |
| `rxrestart` | set the receive ring up again (diagnosis, some cards) | admin |

A request without the right: `netd: "…" is an administrator request - not allowed for this program` (or "not
allowed" for listen). On a socket every message is data – TCP payload in, TCP payload out; up to 4 KiB per
message. The peer closing → netd closes its end, the program sees `ERROR_CLOSED`.
Flow control: netd stops reading a socket's channel when the TCP send ring is full; the program's `chan_send`
then blocks (queue of 64 messages) or gets `ERROR_WOULD_BLOCK` with `CHAN_NONBLOCK`.

### Inside netd

- **One thread, one event loop:** `wait_many` on the IRQ, the connection channel, the control channels and the
  socket channels (16 entries per call – netd rotates through larger sets), with the nearest timer as the
  timeout (ARP retries, DHCP lease, TCP retransmission, TIME-WAIT).
- **Layers, each a separate module with no hardware access** (testable on the host like `usbparse`): driver
  (rings, MSI) → Ethernet → ARP cache → IPv4 (no fragment reassembly at first; fragments dropped and counted) →
  ICMP (echo), UDP, TCP → DHCP client, DNS resolver.
- **TCP:** connection state machine, sequence numbers, retransmission timer with backoff, receive / send windows,
  MSS, window scaling, data kept ahead of a gap, FIN / RST, TIME_WAIT; congestion control: slow start, congestion
  avoidance, fast retransmit (details in "TCP").
- **Loopback** (127.0.0.1) inside netd – lets the self-tests run a TCP client and server in one VM without any
  outside network.
- **Limits:** per-client socket count, receive buffer per socket, total buffers (netd's own memory is already
  capped by the kernel limits); a flood of packets costs netd CPU, never kernel memory.

### Tools

- `netconfig` – every card: link, address, lease, DNS, counters, the last TCP connection; `netconfig renew / dns /
  set / dhcp / rxrestart` – the only program with the admin right.
- `ping <address or name> [count]`, `host <name>` (DNS), `netarp <a.b.c.d>` (one ARP request).
- `netget [-o file] [-v] [--cipher …] [--anchor …] [--key-update] http[s]://host[:port]/path` – HTTP/1.1 download
  (chunked answers) with the speed; https with TLS 1.3 (DeSoTLS).
- `netweb [-n count] <port> < page` – a minimal web server; `nofiles --listen netweb 8080 < /index.html` runs it
  with no file access.
- `udpsend [-t ms] host port text` – one UDP datagram, then the answers until the time runs out (default 2 s); exit
  0 answer, 2 usage / no right / unknown name / refused destination / send error, 3 no answer (also a closed port –
  ICMP is ignored).

### Testing

NET TEST, 7 parts (QEMU q35 with `-device e1000e -netdev user,...`: gateway 10.0.2.2, DNS 10.0.2.3, no internet
needed):

| Part | Program | What |
|---|---|---|
| 1/7 | `netparse` (66 checks) | 37 hostile frames and messages refused with the right error, UDP datagrams and fragments, the broadcast from the mask, 20 000 mutations – no panic, sizes consistent |
| 2/7 | `dhcptest` (68) | the DHCP client with a simulated clock: every state, resends, ARP check, DECLINE, RELEASE, T1/T2, NAK |
| 3/7 | `dnstest` (41) | 19 hostile answers, the cache, 20 000 mutations |
| 4/7 | `tcptest` (77) | TCP against a simulated peer: windows, scaling, retransmission, out-of-order, closing, hostile segments, the server side, 20 000 random segments |
| 5/7 | `httptest` (666) | netget's HTTP/1.1 parser: framing, chunked, trailers, refusals – every split of the stream, mutations |
| 6/7 | `nettest` (118) + `udptest` (46) | the real path: init starts netd, DHCP, DNS against `tests/dns-stub.py`, TCP and netget against `tests/http-stub.py`, UDP sockets against `tests/udp-stub.py`, rights (program channel, narrowed channels), listen + loopback, a sandboxed `netweb` reached from the host, concurrent clients, ARP and ping, netd killed and restarted |
| 7/7 | – | no frames, channels or memory left behind |

- Real hardware: the test laptop over a cable (DHCP from the home router, ping, netget from the internet).
- netd never writes to disk; it only sends packets the user asked for (plus DHCP, ARP and TCP control packets).
  Nothing listens unless a program asked for `listen` (and has the right).

## DeSoFS (`kernel/fs/desofs/`)

DeSo OS's own file system, format 1 – the full specification is `docs/desofs/FORMAT.md` (closed; changes only as
numbered errata until stage 4). In short: copy-on-write, two superblocks written alternately (the next commit goes to
the one with the older generation), every pointer carries the SHA-256 of the block it points to (a Merkle tree), fixed
fan-out trees of 84 pointers, 256-byte nodes with permanent numbers, directories as blocks of entries like ext2. There
is no journal and no allocation structure on disk: free space is what no tree reaches.

Stage 1 (v0.60.0) is read-only: `desofs::probe(disk)` (`mod.rs`, structures in `layout.rs`)
- reads both superblocks and applies the selection rules (uuid, size, generation, tie, features);
- walks everything reachable from the newer superblock first (its live root first – complete duplicate check), then
  from the older one, with a one-byte-per-block map (free / reserved / DATA / METADATA kind+level) and a one-bit map
  per root; a metadata block met again from another root is re-read and checked with the new pointer (checksum,
  birth, kind, level) and its subtree skipped; data blocks are only marked;
- checks every header (kind, level, count, generation = birth, own address, uuid, zero padding), every pointer
  (range, reserved blocks, the one empty form, 1 ≤ birth ≤ generation), every node (format-1 field values, the
  smallest depth for the size, pointers past the size empty, no directory holes), every root entry and the node
  numbers against `next_node`;
- decides: read-write (both trees known), read-only (one tree damaged, or an unknown ro_compat feature) or refused –
  never writes and never panics on a hostile image; the maps are allocated fallibly in 64 KiB pieces.
Directory blocks are checked by `layout::check_dir_block`. SHA-256 comes from DeSoCrypto – its first use in the
kernel.

Stage 2a (v0.61.0) writes – `vol.rs` (`Volume`, a `FileSystem`, mounted through `Locked`) and `format.rs`:
- **one operation = one transaction:** changed blocks are copied to newly allocated places in memory (`Tx::dirty`,
  copy on first change), pointers to them are placeholders; at commit a seal pass goes from the new root block down
  through the new blocks only and fills in checksums bottom-up, then: write new blocks → flush → superblock to the slot
  with the older generation (tie → B) → flush. Only then does the call return;
- **allocator:** next-fit over the stage-1 map; blocks the new tree drops are still in the older superblock's tree, so
  they become free after the next commit (`pending_free`); after a mount, the blocks only the older superblock reaches
  (recorded by the walk) are freed by the first commit. R1: with a snapshot, a block born at or before it is kept;
- **space:** each operation computes an upper bound of new blocks before touching anything and fails with "no space"
  instead of half-way; a reserve of min(max(64, 1/64), 1/4) of the volume is left to remove, truncate and rename (the
  worst case – a cross-directory rename replacing a file with depth-5 trees – is 30 blocks);
- **trees:** fixed fan-out path copy (`tree_set`), pointer blocks without pointers removed, file depth grows and
  shrinks to the smallest that holds the size, node table grows a level when a number does not fit, an emptied node
  block removed (errata E4); directories reuse deleted entries and never shrink (stable readdir cursor);
- **rename:** one commit; replaces a file or an empty directory, refuses a directory into itself, file ↔ directory,
  a non-empty target; new `rename` in the VFS (`FileSystem`, `ConcurrentFs`, `Locked`, `fs::rename`: same file system
  only, mount points busy) – ramfs and FAT32 answer "unsupported", the kernel-shell `mv` then copies (programs got the
  call in v0.94.0 – below);
- **errors:** a write or flush error, or a directory entry that does not match its node, turns the volume read-only;
  a bad data block fails that one read; allocations are fallible.
`desofs format` writes chapter 14 (blocks 0–15 zeroed first; refuses a read-only disk and a whole disk with a
partition table). Kernel shell: `desofs info | format | mount | unmount`.

Testing: `tests/mkdesofs.py` is an independent implementation of the format (written from the specification) and
builds the reference image – two superblocks (generations 4 and 5), a snapshot, a file with a hole, a subdirectory, a
DSPT shared between the trees; `build.sh --selftest` embeds it. DESOFS TEST checks that the kernel accepts exactly
that image, then runs 93 cases, nearly all copies broken in a way the specification forbids – most "resealed" (all checksums above the change
recomputed), so the rule itself must catch it. Every image lives in a RAM disk; nothing touches a real disk. Stage 2a
adds tests 8–14: the kernel's `desofs format` equal byte for byte to `mkdesofs.py --format`; files (depth 0 → 2 → 0,
holes, partial blocks), 300-entry directories, every `rename` rule, a full disk with the reserve, the reference image's
snapshot never overwritten, the VFS with `/bin/sha256sum` reading a DeSoFS file, and a disk that fails at each write
position (operation fails, volume read-only, remount shows old or new). After every operation: the walk accepts the
volume with exact counts, contents equal a model, no operation exceeded its bound, and **no block reachable from
either superblock is free in the allocator** (this invariant catches freeing one commit too early).

Power loss (stage 2b, v0.62.0, `test_crash.rs`, tests 15–18). A test disk (`CrashDev`) keeps an image and records
every write (address, 512-byte sectors) and flush of one operation; crash images are rebuilt from that log on top of
the image the disk held before the operation – the way a disk cache behaves: what was flushed stays, anything since
the last flush may or may not land, in any order, sector by sector.
- every write point: the first k writes landed, nothing after – every write boundary and every sector inside a
  superblock write (a torn superblock), over 21 operations on a 96-block volume (blocks freed earlier are reused) and
  on a 64-block volume at the edge of full (refused operations must write nothing);
- reordered: random subsets of the sectors, or of whole writes, since the last flush (fixed seed);
- write / flush errors at each position: the operation fails, the volume turns read-only; any part of the unflushed
  writes may have landed;
- the reference image's snapshot: no write of any operation touches one of its blocks.
Each image must mount read-write with exact counts, at the generation before (g) or after (g + 1) the operation, with
the matching contents (the model); where the state can change (at a flush, inside / after a superblock) it must also
take a new file, pass the allocator check and survive a remount. Checked by mutation: dropping the flush between the
new blocks and the superblock is caught (a superblock lands before its tree).

### Check and repair (`check.rs`, v0.63.0)

`desofs check <disk>` reads, never writes, and refuses a mounted volume ("unmount first" – a count of live `Volume`s
per disk). Per superblock it reports three things apart: its own checksum, its metadata tree (the mount walk with
fresh maps, `walk_one`), and its data. For every sound tree (once if both superblocks point to the same root):
- every data block of every file and directory, in the live root and in each snapshot, against its pointer's
  SHA-256 – a block reached through a metadata block met before is not read again;
- directories and relations per root in two passes: node types and parents (9 bytes per node number), then every
  directory entry – names an existing node of the same type whose parent is that directory; every node but 1 listed
  exactly once (0 = orphan), node 1 nowhere; parents followed up to node 1 (a cycle is not reachable from `/`);
- E3: a data block met from two different pointer blocks – a second walk compares the 48-byte pointers (up to 65 536
  such blocks, more → a warning);
- `used_blocks` differing from the count is a WARNING, never an error.
- **Completeness:** a limit (16 M node numbers for the relations, 65 536 shared blocks for E3) skips a check – a
  WARNING, the superblock is marked incomplete ("data OK as far as checked (INCOMPLETE)", INCOMPLETE in the result
  line), and `repair` refuses to copy an incomplete superblock (since v0.63.1).
Errors name the path (found by following parents and searching the parent directory); at most 64 error lines.

`desofs repair <disk> [yes]` runs the whole check first and writes nothing before it ends. It needs exactly one
superblock whose checksum, tree and data are all sound; that superblock is only read. Its copy – same uuid, same root,
`used_blocks` as counted, generation = highest valid + 1 – goes to the other slot, then a flush; then `probe` must
say read-write. Without `yes` it only states the plan (including "the changes of generation N are lost" when the
newer state is the damaged one). Refused: nothing to repair, no sound tree, a sound tree with damaged data, a check
that did not run in full (a limit reached), the generation at its maximum, a read-only disk, a mounted volume. A write or flush error leaves the good superblock as
it was; an interrupted repair leaves a mountable volume and can be repeated.

### `desofs check` in pieces (v0.94.5)

**Progress, stop, no Big Kernel Lock.** `check(disk, progress)` asks `progress(done, total) -> bool` every 256 blocks
read, in every phase: during the walk of the trees with (0, 0), during the data with the data blocks done and to do;
a last call says done = total. `false` ends the check with "stopped" – nothing was written. The whole check runs in
`bkl::unlocked`: it touches only the disk (the block layer's per-disk lock, the list of disks), the heap and its own
values; `check.rs` has two statics, the limits `LIMIT_NODES` / `LIMIT_SHARED` (atomics). Lack of memory anywhere in it
(the maps, the walk's maps) is one error, "not enough memory for check", never damage. A data block that cannot be read
is an ERROR line with its block, disk block and path ("read error"); the check goes on. `repair` runs the same check
(stoppable) and writes its one superblock afterwards, with the BKL again.

The shell writes `... N %` (every 10 %) at once: `shell::sysctl` gets a sink (`&mut dyn FnMut(&str)`), `sys_sysctl`
gives one that writes to the caller's output handle under the BKL; the kernel shell writes to the console.

**The disk claim** (`kernel/block/claimseq.rs` – no `use`, included by `block/mod.rs` and by `tests/clockhost`, the
same functions with the same orderings). Each disk object has a word `claim` (0 free, else the owner's number from a
counter that never repeats). `block::claim(disk, mounted)` takes it under the disk's lock (`exclusive_enter`: CAS
0 → number, then the count of mounted volumes read – a mounted disk is given back); the result is a `Claim` – private
fields, not `Clone`, dropped = its own number given back under the lock (only its own: CAS number → 0). Every write
and flush of the block layer – `block::write` / `flush`, `write_as` / `flush_as`, a partition's writes into its parent,
the USB grant writes (`write_part` / `flush_part`), `Held` (tests) and the claim's own `Claim::write` / `flush` – goes
through `on_disk_w`: `write_enter` takes the disk's lock and asks under it whether this writer may write (0 = an
ordinary writer: only an unclaimed disk; a claim: only its own number); the question and the write are one stretch
under the lock. A refused write is `BlockError::Busy` ("the disk is busy (being checked, formatted or repaired)"). A
partition's write meets two claims: the partition's (its own entry) and the parent's (the write into the parent).
`desofs check`, `repair` and `format` claim the disk; DeSoFS refuses in words: mount and snapshot mount ("the disk is
being checked, repaired or formatted - try again when it is done"), `desofs info` of a claimed disk, a second check,
repair or format ("the disk is busy - being checked, repaired or formatted"); a check of a mounted volume: "the volume is
mounted - unmount first".

**Mount against check.** A mount reads only (`scan_volume`) before `mount_enter`: the count up, then the claim read; a
claim – the count back, refused. A check: the claim, then the count read. All SeqCst; the reads of the other word are
read-modify-writes (`fetch_add(0)`), so the rule also holds where SeqCst is modelled as acquire / release (loom):

| order | check | mount | result |
|---|---|---|---|
| claim < count read < count up < claim read | reads 0, goes on | reads the claim, refused | only the check |
| count up < claim read < claim < count read | reads 1, refused | reads 0, goes on | only the mount |
| claim < count up < count read, claim read after the claim | reads 1, refused | reads the claim, refused | both refused (retry works) |
| count up < claim < claim read, count read after the count up | reads 1, refused | reads the claim, refused | both refused |

Never both: a check that goes on read the count before the mount raised it, so the mount's later read sees the claim;
the same the other way round. Safety does not hang on this order anyway: while the claim is held no write reaches
the disk. Tests: CLOCK HOST 7/7 (loom on `claimseq.rs`, four broken copies), DESOFS TEST 38 c5 / c11.

**Ctrl+C** stops an interruptible operation instead of ending its process (`console.rs`). `sh` runs its built-in
`desofs check` itself and is not on the foreground stack, so before this Ctrl+C did not reach it. Lock-free state (the
keyboard interrupt reads it):
- `INTERRUPTIBLE: [AtomicU64; 16]` – one word per entry, `pid << 1 | stop`. `interruptible_begin(pid)` takes a free
  entry (CAS 0 → pid << 1); none free – the operation runs without Ctrl+C, says so at once ("Ctrl+C is not available now
  (too many interruptible operations) - stop it with 'kill <pid>'"), counted in `counters` (`interruptible_full`). The
  guard's end empties the entry. Ctrl+C sets the stop bit only by CAS pid << 1 → pid << 1 | 1 – never on an entry that
  has ended or passed to another process.
- `LINE_READER` – the process that last took a line from the console: an Enter from `readkey` (the user-space shell's
  line editor) or a line from `read(0)`; its process removes it when it ends (CAS pid → 0). Process numbers never
  repeat.
- `interrupt_foreground()`: 1. the top of the foreground stack – its operation stopped, else the process asked to end
  (as before); 2. an empty stack – the line reader's operation; 3. the kernel shell's group (`run n`), none – the kernel
  shell's own operation. A process in the background is never stopped by Ctrl+C.
- The foreground stack is changed one change at a time (`FG_CHANGE`, a spin flag with interrupts off – a removal
  reads the whole stack and writes it back; two at once could bring back a removed entry, and an entry of an ended
  process on top would keep Ctrl+C away from the line reader); the interrupt reads it without the flag. `kill` stops a check as well
  (`sched::should_exit()` asked at the same points). The answer comes within 256 blocks (TCG ~20–30 ms, KVM ~5 ms).

### Directories in parts

`read_dir_at(path, cursor, max) -> (entries, next)` in `FileSystem`, `ConcurrentFs`, `Locked` and the VFS. DeSoFS:
the cursor is a byte position (logical directory block × 4096 + entry offset, `docs/desofs/FORMAT.md` chapter 13) – it must be
the start of an entry (found by stepping over `rec_len` from the block start; deleted entries keep their length, a
length under 16 is a damaged block), otherwise `FsError::BadCursor`. An entry present during the whole listing and
not moved appears exactly once. Default (ramfs, FAT32): an index into the full list. The kernel-shell `ls` reads in
parts of 1024 (one part: sorted as before; more: shown part by part in the file system's order).

### `/disk` as DeSoFS, programs, the restart test (v0.64.0)

**Mounting at start** – `fs::mount_disk(disk, path)`, used by `fs::init` for disk 0 → `/disk`: the DeSoFS marker in
superblock A or B (whatever its checksum) means only DeSoFS rules – read-write, read-only with the reason (the
kernel log says "desofs check 0 / desofs repair 0"), or not mounted with the reason – never a fallback to FAT32;
without the marker FAT32 as before; nothing is ever formatted here. `desofs format 0 yes` mounts the new volume at
`/disk` at once; `desofs mount <disk>` puts disk 0 at `/disk`, others at `/desofs`; `desofs unmount` unmounts
every DeSoFS mount (check / repair need that). A FAT32 `fat32::mkfs` (tests only) zeroes the reserved sectors, so the marker
of an earlier DeSoFS volume goes with it.

**No format under a mounted file system** (v0.64.1): every file system tells its disk (`FileSystem::disk`);
`fs::mounts_of_disk(d)` lists the mount points on disk `d` or its partitions, `fs::unmount_disk(d)` unmounts them
and stops at the first that cannot be unmounted (`unmount` syncs first – a failed sync keeps it mounted). The
kernel-shell `desofs format` unmounts only what is on the target disk and stop with "cannot unmount …
nothing changed" when that fails; `desofs::format::format` and `fat32::mkfs` themselves refuse a disk that is still
mounted (or has a live `Volume`) – a second guard. Test 24: a mounted DeSoFS and a live `Volume` refused (disk
SHA-256 before = after, format works after the unmount); FAT32 whose flush fails – the shell command stops, the file
system stays mounted with its file, the whole disk's SHA-256 is unchanged.

**A mount in use is not unmounted** (v0.65.0): file handles remember a path, not a file system, so unmounting under
them would let them reach whatever is mounted there next (after `desofs format`: a new, empty volume). Every mount
has a pin counter (`users`, atomic); `fs::MountPin::take(path)` – under `FS_LOCK` for reading, the mount the VFS
resolves the path to (longest mount point by whole components, as for every call; "/" is not counted) – is held by
an open file (`OpenFile.pin`, taken before the open does anything), a directory handle (`DirObj.pin`, also taken
first) and a process's current directory (`Process::set_cwd` / `set_cwd_pinned`, the only ways to change it: path
and pin replaced together, the old pin dropped after; `chdir` takes the pin before it checks the directory – v0.65.1,
before an unmount could slip between the check and the pin; a child's `spawn` copies the parent's pin). Test builds
have a stop point in `chdir` between the pin and the check (`chdir_pause`): INIT TEST 9 unmounts there and must be
refused. Drop
is a plain atomic decrement, without a lock: `close`, a handle leaving with a message, process exit (`exit_current`
drops the descriptors and the directory pin at once – a zombie holds nothing) never wait for the VFS. `unmount`
under `FS_LOCK` for writing: pins > 0 → `FsError::InUse(n)` "in use (n open files / directories)" before anything
is written; new pins wait for the lock, so the count cannot grow meanwhile. `unmount_disk` is all or nothing under
one write lock: every mount on the disk unused, then every one synced, only then all removed. Lock order: only
`FS_LOCK` (no process table, no other process's descriptors – `open`, `close`, `chdir` run without the BKL and
change only their own table, so scanning other tables would race). The message has no pid for the same reason; `ps`
and `dcp` show who. The kernel shell moves its directory to "/" only after a successful unmount. `unmount_lost`
(a USB stick pulled out) ignores pins: the disk is gone anyway. INIT TEST 9 (`/bin/dsfstest`).

### Block cache (`cache.rs`, v0.69.0) and the time measurement

- **Measured first** (`vol::Prof`, `[RESULT-FS-PROF]` per benchmark phase of the restart test): TSC timestamps
  (`rdtscp`) around the disk reads, their SHA-256, the header checks, the SHA-256 of sealed blocks, the commit's
  writes, flush 1, the superblock write, flush 2, whole commits and whole operations – the order of writes, flushes
  and checks is untouched; ~50–90 cycles per timestamp, 0.04–0.1 % of a phase. KVM before the cache: reading 1000
  small files 2.44 s = disk reads 68 %, SHA-256 30 % (35 block reads per file: every operation walks the path from
  the root, a directory is searched block by block); creating them 9.45 s = reads 37 %, SHA 13 %, commits 50 % (the
  two flushes 36 %).
- **The cache**: one per mounted volume or snapshot view (`Volume.cache`), between `Tx::read` and the disk. Key =
  (address, the SHA-256 in the parent's pointer): copy-on-write never overwrites a live block and an address used
  again carries another checksum, so nothing is ever invalidated – an entry with another checksum is stale and
  dropped. **A hit is checked like a disk read**: SHA-256 computed again, the header (kind, level, generation,
  address, volume uuid) checked; a copy that fails is dropped (`bad`) and the block read from the disk (a header
  that fails on a good checksum: the disk decides, as without the cache). What the cache cannot see: the disk copy
  going bad after the block was cached – until the copy leaves the cache; `desofs check` / `repair` (and the mount
  walk) read the disk itself, never the cache.
- **What enters**: a block read from the disk after its checks passed; the blocks of a commit only after its second
  flush (each sealed block keeps its checksum for this) – nothing from a commit that failed, nothing uncommitted
  (those blocks are read from the transaction's own dirty map, as before).
- **Memory**: contents in 4 KiB physical frames, the index (slots + an open-addressing hash table on the address)
  on the heap. One global budget for all caches – min(1/16 of memory, 64 MiB) – counts the frames and the heap
  blocks the index really takes (the heap's size classes included); it is reserved by compare-exchange before
  anything is allocated, so volumes working at once cannot pass it. No new frame while free memory is below 1/8 of
  it or below the kernel's reserve – then the cache reuses its own frames. Unmount (dropping the volume) frees every
  frame and returns every byte (`sysinfo counters`: `fs_cache_bytes`). The index grows by doubling inside whatever
  call inserts a block; before it grows it takes a kernel heap reservation for the new slots and table – with no
  room the index does not grow and the cache goes on replacing blocks (the insert is counted as refused), so the
  cache never eats the room programs were promised. In the self-test build these allocations are the cache's
  (`heapacct::Detach`, a flag in the task – it follows the task across switches), not the calling syscall's:
  `[MEM] detached (DeSoFS cache index): grows=… refused=… alloc_kib=…`. Not tested: the branch where the allocator
  gives the index more than asked and the cache budget cannot take the difference (hard to cause in QEMU).
- **Replacement: Clock.** A hit sets the slot's reference bit; the hand skips and clears referenced slots.
  Metadata (root, pointer, node and directory blocks) enters referenced, data blocks not – a large file read once
  leaves first instead of pushing out the node tables and directories.

### Name and node cache (`ncache.rs`, v0.94.3)

- **Why**: the block cache saves disk reads, but every hit still computes the block's SHA-256, and every operation
  walked its path from the root – the root node (node-table pointer block + node block), the directory's blocks one by
  one, the next node… v0.94.2: 17.4 block accesses per operation for 1000 small files (stat + read each), 90 % of the
  time in SHA-256.
- **What**: two tables per volume and per snapshot view (`Volume.nc` – a view never sees the live volume's changes):
  nodes (number → the 256 bytes of the node) and names ((directory number, name) → (node, type, directory block, entry
  offset) – the place is what `remove` and `rename` need). `Tx::get_node` asks the node table first, `Tx::lookup` the
  name table for every component; a miss walks the blocks as before. `entry_node`'s check (the entry's type = the
  node's, its parent = the directory) runs on a hit too, and a name goes in only after that check passed. No negative
  entries ("no such name"): `create` / `mkdir` search the whole directory anyway.
- **Only the committed state**: only a reading operation (`read_op` – its transaction sees the committed state and
  always ends in `abort`) puts entries in. A writing operation reads the cache but never puts anything in, and every
  change removes what it touches right away – `put_node(n)`: node n (and the names of directory n when it is freed);
  `dir_insert` / `dir_remove`: every name of that directory – so the rest of the operation reads its own changes from
  the blocks, and after its commit or its abort nothing left in the cache has changed. Snapshot restore / delete (R3)
  and read-only after an error clear everything; a mount starts empty.
- **Memory**: 37 frames of 4 KiB (256 nodes of 272 B, 15 per frame; 256 names of 288 B, 14 per frame), taken once per
  mount at the first lookup – under the volume's lock – from the block caches' global budget (`cache::reserve`) with
  the same low-memory rule; no kernel heap per entry, so no system call's heap quota grows with it. Refused: the volume
  runs without (`nc_off`) until it is unmounted; dropping the volume returns the frames and the budget. Lookups scan
  the 256 slots (no index); replacement Clock (reference bits in the `Volume`).
- **Checked on a hit**: every entry carries a 64-bit checksum (FNV-1a + a final mix) over its bytes; a hit that does
  not match drops the entry (`nc_bad`) and walks the blocks – against a stray write into our own copy, not
  cryptographic (the bytes passed the disk's SHA-256 when they were read). Not seen: the disk copy going bad after the
  entry was made (as with the block cache) – a disk read or `desofs check` sees it.
- **Locks** (checked in the code): the cache is a field of the `Volume`, used only inside its operations. Every way to
  a mounted volume takes `FS_LOCK` for writing (`resolve*`, `rename`, `with_mounted_desofs`, `with_desofs_at`,
  `mount_stats`, `sync*`, `unmount*`) and then the volume's `Mutex<T>` (`fs::Locked`); before the mount (`temp::after_mount`)
  and for `desofs` on an unmounted disk the volume is a value only its caller has. Order: `FS_LOCK` → the volume's mutex
  → the frame allocator; nothing inside `vol.rs`, `temp.rs`, `cache.rs`, `ncache.rs` takes `FS_LOCK` (only types and
  lock-free helpers from `crate::fs`); a second lock of the same volume's mutex by one task panics. The cache adds no
  edge – the block cache already takes frames under the volume's mutex.
- **Counters**: `[RESULT-FS-PROF]` `nc_node_hits`, `nc_node_misses`, `nc_name_hits`, `nc_name_misses`, `nc_bad`,
  `nc_inval`, `nc_off`; `desofs info` – one line (entries in use, hits, misses, bad, removed by changes).
- **Tests**: DESOFS TEST 37 – a mirror (every hit also checked against the walk, 5000 random operations through the
  VFS against a model, the cache audited every 1000), a node number used again, failed operations audited on the same
  volume (`nc_audit`, `nc_test_abort`), snapshots and views, a damaged entry, no budget, and the criterion: with the
  cache below half the block accesses of the walk alone. Mutants `ncnodeinval`, `ncnameinval`, `ncwriteinsert`.

| | Linux | Windows | Redox | DeSoFS |
|---|---|---|---|---|
| names | dcache (negative entries too) | name cache / FCB | none | name cache, no negative entries |
| nodes | icache | FCB | none | node cache |
| changes | invalidate on change | the same | – | removed in the changing transaction; only reading operations fill |

### Snapshots (v0.66.0, stage 5 – format 1 unchanged)

- **Create** (`Volume::snapshot_create`): one commit whose root block gets a new entry (the first free of 1–31) –
  a copy of the live entry, kind 2, the name, `created_gen` = the generation of the frozen state. Nothing is copied:
  copy-on-write never overwrites, so the old tree simply stays. From then on R1 keeps every block born no later than
  the newest snapshot's `created_gen`; with one or more snapshots this is exact (a block of the live tree born before
  a snapshot was in that snapshot), so `used_blocks` stays exact too.
- **Names**: 1–24 bytes, no `/`, space, control character (NUL included) or DEL, not `.` / `..`, unique – stricter
  than the format, because a name becomes `/snap/<name>` and a shell word. A snapshot with another name (another
  tool) is read and listed but cannot be mounted.
- **Delete**: one commit without the entry, its `used_blocks` lowered by what only that snapshot held, then **R3** –
  the allocator's map from a fresh mount walk (`scan_volume`: both superblocks, every root of each); blocks reachable
  only from the previous superblock wait for the next commit (N + 2) exactly as after a mount. A walk failure makes
  the volume read-only. Refused while the snapshot is mounted as a view (`VIEWS` counter per disk and entry).
- **Restore**: one commit whose live entry is a copy of the snapshot's; every snapshot (newer ones too) stays;
  `used_blocks` lowered by what only the old live state held; then R3 as for delete – the old live state stays
  reserved while the previous superblock reaches it. Only on an unmounted disk, with "yes", which it holds for itself
  meanwhile (`block::claim`).
- **View** (`Volume::mount_snapshot`, `desofs snapshot mount` → `/snap/<name>`): a read-only `Volume` whose live
  root is the snapshot's entry; no allocator use, writes refused; counts as a mounted volume (check, repair, format
  refuse) and holds the snapshot against delete. `desofs unmount` takes views down too.
- **List** (`snapshot_usage`): name, generation and the blocks only that snapshot holds – the other roots of the
  current superblock walked first, then this one; what it marks anew is its own (one walk per snapshot). That is
  what delete gives back (after two commits).
- **Kernel interface**: `desofs snapshot create | list | mount | delete | restore` in both shells; sysctl actions
  11–15, the name as pointer + length (copied, at most 24 bytes, checked by the kernel before the action; every
  other action must pass none). Operations on a mounted volume run on it under `FS_LOCK` (`fs::with_mounted_desofs`,
  `FileSystem::with_desofs`); on an unmounted disk on a volume mounted just for the call.
- Tests: DESOFS TEST 25–28 (create, views, names, the limit; R1 through filling the whole volume, R3 giving back
  exactly what only the snapshot held; restore; power loss at every write and every superblock sector of create,
  delete and restore, each twice in a row so both slots are hit), INIT TEST 9 (`dsfstest`: through `/bin/sh`, raw
  sysctl names), RESTART TEST 5 (a snapshot made before the restart, its view after).

**`readdir_part(dir, path, len, buf, buflen, cursor)`** (syscall 57): a directory in parts through a directory handle
(`READ` – one row in the rights table, like `readdirat`; in the file sandbox the handle given to the program, paths
never above it). Entries in `readdir`'s text form as far as they fit in `buf`; `*cursor` in / out – the byte
position of the next entry in DeSoFS (an index in ramfs / FAT32), `u64::MAX` = end. Every entry carries its own
position (`read_dir_at` returns them), so a part that does not fit resumes exactly at the first entry left out; a
first entry that does not fit = `ERROR_BUFFER_TOO_SMALL`, a wrong position = `ERROR_INVALID_ARGUMENT`. The library
has `dir_for_listing` (a new READ handle, or the sandbox's one) and `readdir_part`; `/bin/ls` reads in parts of
4 KiB (one part: sorted as before; more: part by part in the file system's order).

**Restart test** – `tests/test.sh` starts QEMU twice on the same test disk (`build-test-disk.img`, new for every
run). The last step of the first start (RESTART TEST part 1, `restart.rs`; only in the automatic test mode and only
on an empty disk 0) formats disk 0, mounts it as at start and writes a fixed set: files of 0 B to 1 MiB with a hole,
three directory levels, a 300-entry directory with ten removed, a rename replacing a file, a removed file. The
second start (fw_cfg `opt/deso/phase=restart`) skips every other self-test and checks: `/disk` mounted as DeSoFS
read-write by the kernel itself; every file and directory byte for byte, nothing removed came back, the big
directory read in parts by byte position; `/bin/sha256sum` and `/bin/ls` (`readdir_part`) on `/disk`; a new file
written and read; then `[RESULT-FS]` – 8 MiB written in 64 KiB pieces and read, 1000 files of 100 B created and read,
`desofs check` of the whole volume (0 errors, 0 warnings, complete) – and `test.sh` adds the QEMU mode and
configuration to that line.

Test 23 (`test_check.rs`): `mount_disk` on RAM disks – sound DeSoFS read-write, a damaged tree read-only, FAT32,
the marker over a valid FAT32 with both superblocks broken → not mounted (never the FAT32), an empty disk → not
mounted and untouched.

Tests 19–22 (`test_check.rs`): check on a fresh volume, after work and on the reference image (0 errors; the disk's
SHA-256 unchanged); ten damage cases (file / directory data unresealed – the mount stays read-write; a node in two
entries, an orphan, wrong parent, entry type, a cycle, a removed entry, E3 – resealed), used_blocks → one warning;
repair of the older / newer tree, every refusal (disk unchanged), an interrupted repair after each of the 8
superblock sectors and 16 random parts (mountable, good superblock untouched, repair again works); 150 entries read
in parts of 7 with 50 removes and 50 creates in between, wrong cursors refused, ramfs through the VFS. Checked by
mutation: no data checksum, no orphan rule, no E3 pass, repair into the good slot, repair without the full check, a
cursor that skips an entry, no cursor validation – each makes the suite fail.

### Rename for programs, write_atomic, the cleanup of temporary files (v0.94.0)

- **ABI 1.2:** `SYS_RENAME` (65, a path call – refused in the file sandbox) and `SYS_RENAMEAT` (66, two directory
  handles, both `WRITE`; paths as `openat` – relative, never above the handle) call `fs::rename`. Its answers map to
  codes through `rename_error` (`kernel/userspace/syscalls.rs`): `Unsupported` → **`ERROR_NOT_SUPPORTED`** (new, -95)
  and `Busy` → `ERROR_BUSY`; the rest through `fs_error`, which is not changed (it gives `ERROR_IO` for those two – the
  older calls' codes are in the 1.0 / 1.1 locks). The full table is in `docs/abi/README.md`. Both calls run without the
  BKL (like the other path calls), heap class `gated`, 128 KiB (an estimate from unlink's 64 + mkdir's 64; control C
  checks it in every run). `ERROR_NOT_IMPLEMENTED` keeps its one meaning ("no such call" – abigen's rule); a program
  falls back on either (`/bin/mv`: rename first, copy + remove only on those two).
- **The cleanup** (`kernel/fs/desofs/temp.rs`): `.~<16 lowercase hex>.dsotmp` is reserved for write_atomic's temporary
  files (`FORMAT.md` §8 – nothing in the format changes). `fs::mount_disk` and `desofs mount` call `temp::after_mount`
  on a freshly mounted volume before it goes into the VFS: read-write – the directories walked (since v0.94.1 one frame
  per level and at most 64 levels – the next section), every such **file** removed in transactions of at most 32
  (`Volume::remove_batch` – one ordinary `write_op`, its bound
  the sum of the removals' bounds; removals may use the reserve), a line `[DESOFS] disk N: removed K unfinished
  temporary files in B batches (M ms)`; read-only – only counted (`desofs info` shows the count and the last cleanup).
  Resumable: each batch is committed on its own, a power loss leaves the rest to the next mount, which walks again –
  there is no "cleanup in progress" on disk. A refused batch (no space, an I/O error) stops the cleanup with a warning;
  the mount goes on. The cost is one read of every directory block per mount (`[RESULT-FS] tmp_clean_ms` – RESTART TEST,
  the 64 MiB test volume after the benchmark's 1000 files). Should it prove slow on large volumes: a list of temporary
  files in the format (a later version).
- **Tests:** DESOFS TEST 33–35 cut a recorded write_atomic (the kernel's copy in `test_atomic.rs`: create, 64 KiB
  writes, rename – one commit each) by `test_crash.rs`'s three modes (every write point and torn superblock; 12 random
  subsets per flush interval; a write or flush failing at each position) in six cases (the target there or not, 0 B,
  1 B, 64 KiB + 1, 1 MiB, the temporary file in another directory); every image is mounted and cleaned as at boot and
  must hold the old or the new contents by its generation (the rename's commit decides), the temporary file removed
  exactly when it was committed and not renamed, exact counts. 36: 100 temporary files next to look-alike names –
  4 batches; power loss between batches; batches of 32 where one transaction for 100 would not fit; not even one batch
  fitting; the kernel's own mount (`fs::mount_disk`). FILE TEST 10: `/bin/renametest` through real syscalls on three
  RAM disks (16 MiB, read-only, 64 blocks); RESTART TEST: a temporary file left before the restart is gone after it,
  a look-alike kept. `tests/fs-mutants.sh`: 6 mutants (rename not committed, a replace as two commits, no cleanup,
  a cleanup of every dot name, renameat without WRITE, the cleanup in one transaction).

### The cleanup with bounded memory (v0.94.1)

- **The walk** (`temp.rs`) keeps one frame per directory level – the listing position to come back to and the length
  of the path before that level – and one path buffer (reserved once for `PATH_MAX_WALK`, 16 640 B: 64 levels of
  255-byte names and a file name). It goes down into a directory as soon as it meets it; the position to come back to
  is the next entry's (each entry of `read_dir_at` carries its position; DeSoFS positions stay valid while entries
  are removed) or, after the last entry of a page, the next page's. A listing page is 16 entries.
- **64 levels:** at most `WALK_DEPTH` = 64 levels below the root are walked (65 frames with the root). A directory
  deeper than that is not opened – it counts as one skipped subtree (`too_deep`: how many directories lie below it is
  not known), with `[DESOFS] disk N: temporary-file cleanup skipped K subtrees deeper than 64 levels` at every mount,
  read-only mounts included (`temp::scan`), and in `desofs info`. **A temporary file in such a subtree stays,
  possibly for good** – until it is removed by hand, its directory removed, or moved up to 64 levels or less (the next
  mount then removes it); it only takes its space – the name is reserved, `write_atomic` always makes a new one.
  The cleanup runs at every read-write mount before the volume is in the VFS, so its memory must be known in
  advance; Linux does not clean programs' temporary files at mount at all (`systemd-tmpfiles`, in user space).
- **A batch** holds at most 32 paths and at most `BATCH_BYTES` = 32 KiB of heap blocks (`alloc_cost`: the kernel's
  allocator rounds up to a power of two up to 32 KiB – a path of 15 KiB is a 16 KiB block, one of the deepest level a
  32 KiB block, a batch of its own). `removed` and `batches` count only committed batches; a refused one stops the
  cleanup as before (no space: the volume stays writable; an I/O error: read-only).
- **Memory, in allocator blocks, every buffer alive at once:** the path buffer 32 KiB, the batch at most 32 KiB, the
  page being built (16 names of up to 255 B and its vector) 6 KiB, the frames and the batch's vector 3 KiB, and inside
  a directory read 12 KiB of blocks (the directory block, the node-table block of an entry and a pointer block on the
  way down to it). Together 85 KiB – so a batch heavier than `READ_RESERVE` = 24 KiB is removed before every directory
  read: 77 KiB at most inside a read, 73 KiB outside (`WALK_HEAP_MAX` = 80 KiB), whatever the number or width of the
  directories. The path buffer and the frames live through the whole walk, so the transaction of a batch (its blocks
  bounded by `remove_batch_bound`) comes on top of 67 KiB (a batch removed before a read) or 73 KiB (a full batch).
  DESOFS TEST 36 measures them apart with heapacct's peak (`rise`) on fresh copies of one image after the same warm-up
  of the block cache (the cache must not change during the measurement): A – the walk and the batch with the removal
  "on paper" (`temp::clean_by`), within `WALK_HEAP_MAX`, the worst moment included (j4: a batch of exactly 24 KiB from
  the way down while pages of 255-byte names are read 64 levels down); B – the largest batch's transaction alone; C –
  the whole cleanup within max(A, 73 KiB) + B + 8 KiB – the 8 KiB is the budget for the heap the volume keeps between
  batches (the lists of the blocks the last commit dropped, free node numbers), which B starts without; the walk at the
  batch that made the peak within 73 + 4 KiB, and the volume's dropped lists flat across batches.
- **Exact free-block counts** (DESOFS TEST 36 case k, FILE TEST 10, renametest): DeSoFS is copy-on-write – the old
  copies and a removed file's blocks become free only at the **next** commit. A count is taken right after the same
  commit every time: one byte written again over the same one-byte anchor file (mkdir + rmdir would take a node
  number that may lie in another node-table block each time). Under such a count the layout is checked, not assumed:
  another live node in the removed file's node-table block (a node block left empty is freed – errata E4), the
  directory with the same blocks, the node table as deep (it never shrinks). Then a removed file gives back exactly
  its data and pointer blocks (`Volume::file_blocks`) at the next commit, and renametest's whole run (two writes to a
  full volume included) leaves the volume with exactly the free blocks it had.
  Each count also checks the COW balance of every commit from the volume's counters (`last_commit`): free after = free
  before − allocated + freed, freed = what the commit before dropped (old copies of metadata, the old root block,
  removed files' blocks), and a removal net exactly the file's blocks.

### Dropped subtrees – removing a large file (v0.94.1)

- Copy-on-write drops what the live tree stops using; the blocks become free at the **next** commit (until then the
  older superblock still reaches them). Before v0.94.1 every dropped block was an 8-byte entry: removing 8 MiB held
  16 KiB of entries (70 688 B in one `unlink` with the rest) – memory growing with the file, no upper bound.
- Now a committed subtree a transaction no longer uses – a removed file's data tree, the part a truncation cuts off –
  is **one entry** (`TreeDrop`: the root pointer, its level, the leaf kind, the newest snapshot at that moment and the
  number of blocks the walk counted), kept in a list of its own next to the single blocks (whose 8-byte entries stay –
  a pointer with its SHA-256 is 48 B). Entries per transaction: unlink 1, a cleanup batch up to 32, a truncation up to
  (84 − 1) × 5 = 415 (~29 KiB; before: 8 B per cut block).
- **At the removal** the walk over the subtree only counts what the snapshot rule drops (a subtree born no later than
  the newest snapshot stays whole, so does such a leaf). The count reaches `used_delta` and the entry in one step after
  the whole walk. A read error on the way returns it: the operation fails, the transaction is aborted – `used_delta`
  and both lists belong to it and go with it; the only volume state changed during the walk are blocks of the same
  transaction freed at once, and the abort frees the rest of them, so each comes back exactly once.
- **At the next commit** (step 5, the commit already on the disk) the same walk frees the subtree under the snapshot
  recorded in the entry – a snapshot made in between never holds these blocks (`snapshot_create` is an ordinary commit
  and frees the entry by the old snapshot). A count different from the recorded one is `tree drop mismatch` (a panic
  in the test image). Freeing checks the block map: a block already free is never counted twice (`double_free`, a
  panic in the test image). The walk holds one pointer block per level (at most 20 KiB) in whatever call commits next.
- **A read error while freeing:** what was freed stays free (nothing uses it), the rest of the entry stays used; the
  entry is gone either way, so nothing is freed twice. `[DESOFS] disk N: K blocks of a dropped tree stay used until
  the next mount (read error)`, `tree_leaked`. DeSoFS keeps no block map on the disk: every mount builds it from the
  walk of both superblocks, and after the next commit neither of them reaches the subtree – so these blocks are free
  after the next mount (and after a rescan, which builds the map the same way).
- **Snapshots deleted or restored** end with a rescan (the map, the free count and the waiting single blocks from a
  fresh walk); it also clears the waiting subtrees (the commit before it has already freed them – a safeguard).
  After a mount or a rescan the waiting blocks are a flat list from the walk, as before (known, out of scope).
- Tested in DESOFS TEST 36 case l (memory of 1 MiB vs 8 MiB, snapshots, power loss, read errors in both walks, through
  the VFS, a block freed twice really tried) and by the mutants `dropflat` and `nofreeguard`.

## Cryptography – DeSoCrypto (`common/desocrypto/`)

DeSo OS's own cryptographic library, written for DeSo OS only (no Cargo crate, no outside code). It is a library,
not a service and not a kernel module: whoever needs a hash includes the code (`#[path]`) and calls it directly – no
syscall per operation, and a mistake in it can only hurt the program that uses it. **Full description: `desocrypto/`
(`README.md`, `ALGORITHMS.md` – every module, the rules of the code, the CPU paths, the tests, speed).**

In short:
- SHA-256/384/512, HMAC and HKDF over them, ChaCha20, Poly1305, ChaCha20-Poly1305, AES-128-GCM, X25519, RSA (PKCS#1
  v1.5, PSS) and ECDSA (P-256, P-384) signature **verification**, ChaCha20 with fast key erasure for the generator;
- `core` only – no heap, no syscalls; the same files build in the kernel (overflow checks on) and in ring-3
  programs; no silent wrong results (length limits refused, not wrapped);
- keys wiped when dropped; no branches or table look-ups on secrets; the signature code is not constant time on
  purpose – it sees only public data, and every input is bounded so no check runs long;
- AES-NI / PCLMULQDQ only in programs – the kernel is built with `--cfg desocrypto_no_simd`, because its own code
  never saves XMM (a process's XMM state is saved on every task switch, `fpu.rs`);
- AEAD nonces are the caller's job; test-only code exists only in `--cfg selftest` / `desocrypto_test` builds;
- 4204 checks (RFC, NIST and Wycheproof vectors, Python references) in CRYPTO TEST; not audited, not for production
  use.

Used by DeSoTLS (certificate signatures), DeSoFS (block checksums), the random number generator (below), `netd`,
`sha256sum`; the AEADs, X25519 and HKDF by DeSoTLS's TLS 1.3 connections (`netget https://`).

## Random numbers (`kernel/random.rs`, v0.70.0)

The kernel's generator: a pool of entropy, a ChaCha20 generator with fast key erasure (`desocrypto::rng`) and the
`getrandom` syscall (58). Programs that need many random numbers (`netd`) key their own `KeyErasureRng` from
`getrandom` and reseed it from it every minute; DeSo OS has no `fork`, so a generator's state is never copied into
a second process.

**Sources.** Everything is mixed into the pool (SHA-256); only declared entropy counts. The declared values are a
**trust policy, not a result** – the health checks cannot prove them:

| Source | Mixed | Counted |
|---|---|---|
| UEFI `EFI_RNG_PROTOCOL` – 64 bytes read by DSB before `ExitBootServices` (the RAW algorithm first, otherwise the firmware's default), passed in `BootInfo` with which one it was (magic `DSBOOT13`), copied and wiped there at the very start of `kernel_main` | yes | RAW: ½ bit per bit (256), if the bytes are plausible; the default algorithm (usually a DRBG fed by RDRAND – its source cannot be told): 0 |
| RDSEED – 64-bit words | yes | ½ bit per bit (32 per word), after the start-up check |
| RDRAND | yes | 0 |
| TSC jitter at boot – 64-sample windows of a short memory-touching loop | yes | 1 bit per window that passes the timing check |
| interrupt times – the TSC at every IRQ / MSI, per-CPU mixing words | yes | 1 bit per 64 events whose time difference is not 0 and not the previous one |
| RTC, HPET, CPUID, NVMe serial numbers | yes | 0 |

**Trust policy** (build time, like Linux `random.trust_cpu` / `random.trust_bootloader`): `DESO_TRUST_CPU=0` –
RDSEED counts 0; `DESO_TRUST_BOOTLOADER=0` – the firmware's RAW bytes count 0. A source not trusted is still mixed
into the pool and health-checked; the classes do not change (UEFI RAW and RDSEED stay one, max). With both off only
the timing class counts (the test laptop: jitter 64 of 64 windows – a fraction of a second; KVM: about 16 s of
interrupt times). Shown in `[RNG] ready … trust: cpu on|off, bootloader on|off`, `[RESULT-RNG]` and `sysinfo
counters` (`rng_trust_cpu`, `rng_trust_bootloader`).

**Not counting the same entropy twice.** The firmware's RNG may be the CPU's RDRAND/RDSEED (OVMF does exactly
that), so UEFI and RDSEED form one hardware class counted as max(UEFI, RDSEED). Jitter and interrupt times both
come from the TSC and may be correlated: one timing class, max(jitter, interrupts). Counted = hardware + timing.
The firmware's default algorithm counts nothing at all: OVMF and many PCs implement it as a DRBG fed by RDRAND, and
counting it would let RDRAND in through the back door on a machine without RDSEED.

The interrupt check is deliberately simpler than the jitter one (a difference counts when it is not 0 and not the
previous one): the 64-difference window check would cost thousands of comparisons inside every interrupt handler.
That is why an interrupt counts only 1/64 of a bit. Without RDSEED and a RAW firmware RNG, and with a clock the
jitter check refuses (KVM), the start waits for interrupt times: 16 384 good ones – about 16 s with the 1000 Hz
timer.

**Health checks** (our own simple checks – not the NIST SP 800-90B tests; they catch obvious failures and prove
nothing about quality): 16 healthy words before a hardware source counts anything; the carry flag of every
RDSEED/RDRAND, up to 100 / 10 retries; words 0 and all ones; the same word twice in a row; a word repeated within
the last 64 (which also catches a repeated sequence of up to 32 words). A failed check, or 3 failed reads in a row,
switch the source off until the next boot (`[RNG] RDSEED disabled until reboot: …`); the others carry on. Timing
windows are not counted when one value makes up more than half of the 64 differences or repeats 8 times in a row.

**Readiness.** `random::init` runs right after interrupts are enabled, before the scheduler and before any process
exists. It waits until 256 bits are counted – collecting jitter and interrupt times and printing `[RNG] waiting for
entropy: N/256 bits …` every second – and never pretends. So `getrandom` never blocks. With RDSEED or the firmware's
RNG this is immediate; the time without them depends on the machine.

**The generator.** The whole state is a 32-byte key. Every call: ChaCha20 with that key, nonce 0, counter from 0;
the first 32 bytes become the new key at once, the rest is the output; the block is wiped. The block counter is
32 bits, so a request over 1 GiB is cut into 1 GiB pieces, each a call with its own key – the counter never
wraps. Every key is used for
one call only, so no (key, counter) pair and no output byte repeats. One `SpinLock` (`RANDOM`); interrupts never
take it. A stolen state gives away the output until the next reseed with new entropy, and nothing produced before.

**Reseeding** is checked inside `fill`: every 60 s or after 1024 interrupts, whichever comes first. The interrupt
times and 4 fresh RDSEED/RDRAND words go into the pool; a new key = SHA-256(key ‖ pool) only when the pool holds at
least 128 newly counted bits – smaller reseeds would let someone who stole the state guess each addition ("catastrophic
reseeding", Fortuna). Otherwise the pool keeps collecting.

**Users:** `getrandom` (`deso::getrandom` in programs: any length, 4096-byte syscalls), DeSoFS volume uuids,
`netd` (TCP sequence numbers and ports, DNS ids and ports, ping ids; DHCP transaction ids are seeded from it – they
travel in broadcast frames anyway), `/bin/random`. `sysinfo counters`: `rng_reseeds`, `rng_bytes_out`,
`rng_sources_disabled`.

| | Linux | Windows | RedoxOS | Fuchsia | DeSo OS |
|---|---|---|---|---|---|
| where | kernel | kernel + a generator in every process | `randd` (user space) | kernel | kernel; programs may key their own from it |
| generator | ChaCha20, fast key erasure | AES-CTR-DRBG | ChaCha | ChaCha20 | ChaCha20, fast key erasure |
| trust in RDRAND | not alone | not alone | yes | not alone | counted 0 |
| API | `getrandom()` | `ProcessPrng` | `/scheme/rand` | `zx_cprng_draw` (no rights) | `getrandom` (no right) |
| blocks | only before initialization | no | no | no | never (the kernel waits at boot) |

Tests: RNG TEST (substituted sources that fail on purpose, the counting classes, the start-up check; fast key
erasure, a stolen key, the reseed rules; 1 MiB without a repeated block; `getrandom` edge cases and four processes
at once through `/bin/rngtest`), the first bytes of the two starts in `tests/test.sh` compared, `[RESULT-RNG]`.

## DeSoTLS (`common/desotls/`, v0.74.0 certificates, v0.75.0 TLS 1.3)

DeSo OS's own TLS library, over DeSoCrypto and like it a library (`core` only, no heap, no syscalls) included by the
programs that use it: a TLS 1.3 client and the check of server certificate chains. The rule above all: **either the
server is fully authenticated – certificate chain, CertificateVerify, Finished – or no application data is sent** –
no "insecure" switch, no fallback to an older version, nothing that turns a check off. **Full description:
`desotls/` (`README.md`; `HANDSHAKE.md` – the handshake, records, KeyUpdate, every refusal, netget https://;
`CERTIFICATES.md` – the profile, the order of the checks, path building, the store format, the clock).**

| | Linux | Windows | RedoxOS | DeSo OS |
|---|---|---|---|---|
| TLS | a library in the program (OpenSSL, GnuTLS, rustls); kTLS for records | Schannel in LSASS | rustls in the program | `common/desotls` in the program; the kernel has no TLS |
| CA store | shared files `/etc/ssl/certs` (Mozilla), root-only | system store + Windows Update | webpki-roots compiled into each program | one shared file `/etc/certs/roots` (Mozilla), sealed in ramfs |
| clock | `CLOCK_REALTIME` (NTP); systemd: the build time as a floor | system time (NTP) | `clock_gettime` | syscall 59: the RTC + "plausible" (a heuristic), the build date − 24 h as a floor |

In short:
- the connection (`client.rs`, `record.rs`, `schedule.rs`): TLS 1.3 only, X25519 only, TLS_AES_128_GCM_SHA256 and
  TLS_CHACHA20_POLY1305_SHA256, CertificateVerify with ECDSA P-256 / P-384 or RSA-PSS; HelloRetryRequest, PSK,
  0-RTT and client certificates refused; KeyUpdate both ways, close_notify, a TCP end without it reported as
  truncated; the record and message limits of RFC 8446; `Transport` carries the bytes (netd's TCP in netget), the
  keys stay in the program – netd sees only ciphertext;
- `verify::server(chain, anchors, host, now)`: strict DER, X.509 v3, RSA 2048–4096 / EC P-256 / P-384 keys, PKCS#1,
  PSS (parameters from the certificate) and ECDSA signatures, no SHA-1; the server certificate's subjectAltName must
  match the host (one-label wildcards, the commonName ignored); each CA on the path: valid, cA = TRUE, keyUsage,
  extKeyUsage, pathLenConstraint, DNS name constraints, Mozilla's distrust-after; depth-first path building with
  limits (8 certificates, path 8, 32 signature checks) – no input makes it run long;
- the CA store: `user/etc/certs/roots`, made by `gen-roots.py` from Mozilla's `certdata.txt` (pinned NSS tag, SHA-256
  checked) – 118 anchors; the kernel writes it to `/etc/certs/roots` at boot and seals it (see Files); a damaged
  store is refused as a whole;
- the clock (`drivers/rtc.rs`, syscall 59): RTC once at boot + uptime; "plausible" needs VRT, stable readings, valid
  fields and a date between the build date − 24 h and 2099; the build date is `SOURCE_DATE_EPOCH` or the build
  time (`build.sh`, no git). A heuristic, not proof – NTP (preferably NTS) and a saved last known time come later;
  netget refuses https without a plausible clock, before anything is sent;
- tools `certcheck` (a chain offline, the same code), `certtest`, `tlstest`; 332 checks in CERT TEST, x509-limbo,
  fuzzing and mutations on the host; TLS TEST: RFC 8448 byte for byte, 134 checks against scripted servers, 35
  `netget https://` cases against OpenSSL (`tests/tls-stub.py`) including a man in the middle holding the server's
  keys, 32 of 32 mutations caught on the host.

Not checked: revocation (CRL, OCSP) and Certificate Transparency. Not audited, not for production use.

## A/B start

Two kernel slots on a **"DeSo boot"** partition (type EFI System, 512 MiB, FAT32 with 4 KiB clusters – 512 MiB because
FAT32 needs at least 65 525 clusters): a new kernel is tried once and kept only when the system confirms it started
well; otherwise the next start goes back to the old one by itself. Plan: `claude/V095-PLAN-ver3.md` (v0.95.0, fixes `claude/V0951-PLAN.md` – QEMU
only; recovery and the first installation on real hardware follow).

```
/EFI/BOOT/BOOTX64.EFI   the selector (boot/dssel.rs) – no kernel
/EFI/DESO/A.EFI, B.EFI  the slots: DSB with its kernel (boot/dsb.rs, build/deso.efi)
/EFI/DESO/A.SIG, B.SIG  their signatures (P-256, the package key store; tools/desopkg.py sign-efi)
/EFI/DESO/STATE         8 KiB: two copies of 4096 B (common/bootstate.rs)
```

**The state** (one copy): magic, generation, the active slot, the trial slot (or none), "trial started", the state of
each slot (good / bad / being written), CRC-32. The current state is the valid copy with the greater generation; a
write goes to the other copy with generation + 1 and is flushed before anything relies on it. Each copy fills one 4 KiB
block of the disk: the FAT32 is made with its data area on a 4 KiB boundary (tools/mkab.py, the installer),
and the kernel checks where both copies lie (through `Fat32::data_place`) before every write – each inside one cluster,
on a 4 KiB boundary, the two in different clusters – or writes nothing (`[BOOT] STATE not aligned`). The kernel writes
the copies sector by sector, never through the file system (no directory entry, no time stamp, no allocation).

**The selector** (`bootstate::decide`): no valid copy → recovery (no slot starts – which one is bad is unknown); no
trial → the active slot; a trial not yet started → "started" written (and flushed) first, then the trial – if that
write fails, the active slot; a trial started and never confirmed → rejected (the slot becomes bad, the trial gone),
the active slot. A slot that cannot be loaded (or whose start returns) → the other slot **only if it is good** – never
a rejected trial or a slot being written; none → recovery: a message, then back to the firmware (its next boot option –
e.g. the rescue stick). Before a slot starts, the selector checks its signature (`common/slotsig.rs`, the same code as
`desoupdate`; the public keys are built in from the package key store): missing or wrong counts as "cannot be loaded".
That finds a damaged file, not someone who can write the partition (docs/SECURITY.md 3). It hands DSB the load options `DESOAB1 slot=<A|B> gen=<n> part=<GUID>`; DSB passes them in
BootInfo (`DSBOOT14`; a DSB started directly, from a stick, passes its own partition's GUID with slot 0), `kernel/bootab.rs` keeps them, and `/esp` is that partition or nothing: another disk's ESP is
not ours, and with two partitions of the same GUID (a cloned disk) neither is used – no `/esp`, no action.

**Three sysctl actions** (ABI 1.3, `kernel/bootab.rs`, the SYSCTL handle):

| Action | Who | What |
|---|---|---|
| `SYSCTL_BOOT_OK` | init only (`ERROR_ACCESS_DENIED` otherwise), once every service it started has run 10 s without a restart (`BOOT_OK_STABLE_MS`) and answers now: a right heartbeat answer at most two periods old, no miss (`Beat::fresh`), at least one service running | the start's partition, generation and slot must match the state (else refused): the trial becomes the active slot; on a start that is not A/B, or with nothing to confirm, nothing happens |
| `SYSCTL_BOOT_UPDATE_BEGIN` | the sealed `/bin/desoupdate` (`Process::tool`), nobody else | the other slot marked "being written" (the trial dropped); the text says which. The update belongs to this process; another one is refused (`ERROR_ACCESS_DENIED`) until END or this process's end |
| `SYSCTL_BOOT_UPDATE_END` | the process that began it, `arg` = that slot | good, tried at the next start |

init asks for `SYSCTL_BOOT_OK` once, unless the answer is an error that may pass (no pipe, `ERROR_OUT_OF_MEMORY`,
`ERROR_IO`): then again no sooner than 10 s later, five times in all, with the whole condition checked before each
attempt – a service that hangs in between stops it. After the fifth it says that the start *may* not be confirmed: a
write can reach the disk and still report an error, and the next start reads what is there. Any other refusal is final.

Every action holds one sleeping lock from its first look to its last write, so two at once never start from the same
state. The owner of an update is kept in memory only and let go in `exit_current` after the process's files are closed –
after its last write; after a power loss there is none, and an unfinished slot is simply written again.

**`desoupdate <kernel.EFI> <kernel.SIG>`** (`user/bin/desoupdate.rs`; only the shell gives it the SYSCTL handle):
the signature first (the slot file's own domain line – an index signature never passes for a kernel), then BEGIN, the
file written, flushed, read back in pieces and compared (length and SHA-256; a read error is a failure), the signature file, flushed, then END. A power loss anywhere
before END leaves the slot "being written" – never started; the running slot stays active.

**`/esp` is read-only for programs** (`Mount::closed`): opening for writing, creating, removing, renaming and every single
write are refused (`ERROR_READ_ONLY`) unless the process is the one whose update is running, from BEGIN to END or its end. Asked at
each change, so a handle opened during an update is worth nothing after it. The selector on that partition has no signature
check above it – this is what keeps a program from replacing it. The kernel writes STATE past the file system, as before.

**The version of a kernel** is in its file: a PE section `.dsver` (`common/efiver.rs`, written by DSB) with `version=` and
`build=` (the build time – two builds may share a version). The signature of the file covers it.

**Tests**: UPDATE TEST (`tests/update-test.sh`, 34 checks on a disk image from `tools/mkab.py`, QEMU started again and
again): update, trial, confirmation by init, a trial that never confirms rejected, a damaged signature, a read-back that
differs, a power loss at each step of `desoupdate`, a torn copy of the state, slots that cannot be loaded, recovery
when no slot is good or the state is gone, several updates at once, BOOT_OK and an update at once, a hung service, BOOT_OK
refused again and again, a slot with a changed byte or no signature, a clone of the disk connected; `--mutants`: a selector that never rejects a trial
(`noabfallback`) or does not check signatures (`nobootsig`) and an init that confirms with a hung service (`hungok`) or
asks only once (`okonce`) are caught. The state's format is the same in Rust and Python (the kernel reads what the tool writes).

## Installing

`desoinstall` (`user/bin/desoinstall.rs`, `kernel/install.rs`) puts DeSo OS from the USB stick onto an internal NVMe disk,
into two partitions the user prepared: **"DeSo boot"** (type EFI System, 512 MiB – 8 GiB) and **"DeSo system"** (its own
type, at least 64 MiB). It never makes, moves or resizes partitions. Plan: `claude/V0953-PLAN-ver2.md`. The kernel checks,
holds, formats and writes the boot state; the program checks signatures, asks and copies.

**The stick** from `make-usb.sh` has, next to the `BOOTX64.EFI` it starts from, `/EFI/DESO/DSSEL.EFI`, `DSSEL.SIG` and
`KERNEL.SIG`. The kernel installed is that `BOOTX64.EFI`. DSB passes the GUID of its own partition, so the kernel knows
which disk is the stick.

**Three sysctl actions** (ABI 1.4): `INSTALL_CHECK`, `INSTALL_BEGIN`, `INSTALL_END`. They are heard only from a process the
kernel itself started from `/bin/desoinstall` (`Process::tool`, set at the spawn, not inherited), and that file is
sealed, like all of `/bin`: nobody can change, remove or replace it. The SYSCTL handle alone is not enough.

**CHECK** – every refusal leaves the disk as it was:
- started from the stick, and the target is an NVMe disk that is not the stick;
- the **strict table check** (`gpt::strict`): 512 B blocks; both copies of the table sound and the same; the usable range clear of
  the MBR and both tables; every entry inside it; no GUID twice; no two partitions – any two, not only ours – with a
  common sector;
- exactly one "DeSo boot" and one "DeSo system" (name **and** type), of the right size, on no other internal disk;
- nobody uses them (a mounted volume without users is unmounted by BEGIN);
- "DeSo boot" holds no file that is not DeSo OS's; a FAT32 whose directories cannot be read is refused too – such files cannot be
  ruled out (a partition without any FAT32, as after an installation cut short, is no obstacle);
- **no read error** anywhere on the way: each disk counts its failed reads, so an error counts even where the file
  system code took it for "nothing there".

It also says what is there now: a DeSoFS with its files, a damaged one, an old installation, unrecognised data, or nothing at the start and the end (the middle is not looked at).

**The questions** – both, always, on the keyboard (no option, no pipe): the disk's name, then `ERASE`.

**BEGIN** claims both partitions (`block::claim`), does every check again and compares the result with CHECK's. From here to the end no
other write, flush, format, repair or mount reaches them, nor a write to the whole disk inside them (`part_claimed`). Then, in this order:

1. the old boot state is cleared: the older copy of STATE, flushed, then the current one, flushed, read back (no STATE there – the
   FAT32 boot sector and its copy instead, both read back). An error here ends the installation with nothing else written;
2. "DeSo boot" is formatted (FAT32, 4 KiB clusters on 4 KiB boundaries of the disk), "DeSo system" too (DeSoFS);
3. "DeSo boot" is mounted at `/target` for the installer's process alone (`fs::mount_private`).

The program writes STATE (empty), both slots with their signatures and the selector, flushes and reads everything back (length,
SHA-256). **END** unmounts, checks where both copies of STATE lie and writes the valid one – the last write.

| Power loss | The next start |
|---|---|
| before both copies of the old STATE are cleared | the old system, whole |
| later, before END's write | nothing (the selector, if it is there, says recovery); install again from the stick |
| after END | the new system |

The hold belongs to the process: when it ends in any way (`exit_current` → `install::process_ended`), the mount, the claims and the
permission to write are gone.

**The installed system** (an A/B start, `fs::init_installed`): `/disk` is the one "DeSo system" partition of **the disk it
started from**. None or two of them there – no `/disk`, with the reason in the log; never another disk's.

## Recovery

Everything from the stick; plan: `claude/V0954-PLAN-ver2.md`. For people: docs/GUIDE.md, "When DeSo OS does not start".

**The disk does not start – `desoinstall --repair <disk>`**: STATE, a slot, the selector or the whole FAT32 damaged, one answer for
all of them: "DeSo boot" is made anew, exactly as an installation makes it, with the stick's kernel in both slots.

- `INSTALL_REPAIR_CHECK` (ABI 1.5) does the checks of an installation, then mounts the old "DeSo boot" at `/target` for this process, to
  read. The program shows the version of the stick's kernel and of each slot (only from a file with a good signature, else
  "unknown") and warns when the stick is the older one or that is not known.
- Refused when a sound superblock of the "DeSo system" says a format version or a feature this kernel does not know
  (`desofs::too_new`): the repaired system would start without `/disk`, or with a read-only one. That is asked of the kernel
  that runs, so the kernel to install must be that one: version and build time of the file against `running` in the check's text.
- The questions: the disk's name, then `REPAIR`. BEGIN and END as in an installation, but "DeSo boot" alone is claimed and granted:
  on a locked disk no write can reach "DeSo system", whatever goes wrong. A power loss: repair again.
- Directories that cannot be read are no refusal here – they are what a repair is for; the user is told that somebody else's
  file cannot be ruled out. A foreign file that can be seen is one.

**Files damaged or lost** – the DeSoFS tools, on the unmounted "DeSo system": `desofs check`, `repair`, `snapshot restore`. On a locked
disk nothing may be written when the system started from the stick, so `repair … yes` and `snapshot restore … yes` get a write grant
for one operation (`grants::once`), always in this order: the partition claimed, the partition table checked, the grant, the work
(its writes in the claim's name), the grant taken back, the claim let go – on every way out, a kill and an error too. There is no
moment with the grant and without the claim. `snapshot create` and `delete` on an unmounted volume hold it the same way (`desofs::alone`,
v0.95.5), without a grant: on a locked disk they refuse. Before, two of them at once could each write with its own map of free blocks.
`snapshot restore` takes the claim on every disk since v0.95.4 (`desofs::restore`,
`Volume::mount_held`); before, it only looked once whether the volume was mounted, and another process could have mounted or
written it meanwhile. `desofs mount` from the stick stays read-only there – enough to copy files to the stick's `/disk`.
`desofs format` gets no grant. With both superblocks damaged `repair` refuses and nothing here brings the files back.

**Tests**: RECOVERY TEST (`tests/recovery-test.sh`): a disk installed by `desoinstall`, with files and a snapshot, harmed in every way
above and repaired; versions, formats too new, refusals, a power loss at each step, everybody at the partition during a repair,
a restore and a snapshot made or deleted, `/esp`. `--mutants`: `repairall`, `grantstays`, `restorenoclaim`, `snapnoclaim`, `espopen`,
`binopen`.

### Writing to an NVMe disk

A real SSD is locked: read-only as a whole, always (`drivers/nvme.rs`). At most two of its partitions can be given writes
(`block/grants.rs`): in an installed system its own "DeSo boot" and "DeSo system", during an installation the two confirmed ones, during a
repair "DeSo boot" alone, and for one `desofs repair` or `snapshot restore` "DeSo system" ("Recovery").
Each time the strict table check comes first; one fault anywhere in the table and nothing is written to that disk (an installed system then
runs with `/disk` read-only). Every write passes two range checks – the partition's and the driver's own list. No TRIM, Format or
Sanitize is ever sent.

Nothing switches this off or on: any NVMe controller that is not QEMU's own is locked. The tests take the same way – QEMU's disk
says it is another maker's (`use-intel-id=on`). A disk with 4096 B blocks gets no grant.

**A disk that does not answer.** A command not finished within 10 s, or a controller that reports a fatal state, still belongs to the
controller: a late write would send whatever the shared buffer holds by then to the old address. So the driver gives up
(`Nvme::give_up`):

1. the disk is off – every read, write and flush is an error, asked before anything of its memory is touched;
2. CC.EN = 0, then at most CAP.TO for CSTS.RDY = 0; a controller that does not stop loses bus mastering;
3. its memory (data buffer, PRP list, both pairs of queues) is never used, read or given back until the next start.

No reset, no second try. What the last write did is not known: the program gets an error, never "saved"; DeSoFS turns read-only. After a
restart the volume is as before that change or as after it, since the new superblock is written after its blocks and a flush –
a mount checks the metadata, `desofs check` everything. A controller that fails while it is being set up is stopped the same way and always loses bus mastering, also when
the error comes before it was started.

**The end of the system** (`shell::close_down`, for `halt` and `reboot`), always in this order:

1. files closed: the VFS lock taken for writing for good – what runs ends first, what comes later waits and is never told "saved";
2. disks closed (`block::close`): writes and flushes only of the task that shuts down, asked under each disk's lock;
3. the last sync, of every file system also after one that failed (that one is named on the screen);
4. every NVMe disk told (CC.SHN = 01), under its lock and so after its last operation; waiting for CSTS.SHST = 10 as long as the
   disk says it needs (RTD3E), at least 5 s, at most 60 s. No command follows;
5. the other processors stopped (`smp::stop_others`): an IPI, and an NMI to those that wait with interrupts disabled; each says that it
   stopped. Otherwise they would report the clock, which stands still with CPU 0, as a hang.

Then `halt` says so and stops. `reboot` (`arch/x86_64/reset.rs`) tries one way after another: the cold reset of port 0xCF9 (0x0E – the
computer goes through "off" for a moment, so nothing keeps its old state; 0x06 is the warm one), the reset register the firmware
names in the ACPI table FADT, the keyboard controller, a triple fault. On an AMD processor in this order, elsewhere the
firmware's register first.

A kernel panic sends nothing to a disk.

**Tests**: INSTALL TEST (`tests/install-test.sh`; disks made by `tests/installdisk.py`): the installation and
starts without the stick, an update of the installed system, every refusal, read errors, a power loss at each step on a new disk
and over an installed one, a killed installer, every other way of writing during an installation, an unsound table in an
installed system; no answer to a command (each kind of one commit, a read, a controller that does not stop); `halt` and `reboot`, also with
writers that go on; two namespaces, 4096 B blocks, the normal image. SHA-256 of everything outside the two partitions before
and after, and an independent witness: QEMU's own trace of every start says which commands reached the disk, to which
namespace, and that each write lies inside the partition this step may write (`installdisk.py trace`). The kernel's start must be in the
trace (before it only the selector may write, in "DeSo boot", and the firmware, a damaged GPT), a flush after the last write before the first shutdown
notification, and nothing after that one. The judge is tested itself, with made-up traces (`installdisk.py trace-test`). `--mutants`:
`foreignpartition`, `earlystate`, `otherdisk`, `overlap`, `keepstate`, `noclaim`, `lateio`, `openhalt`, `noshutdown`,
`keepmaster`, `haltone`, `hpetlegacy`, `notickcheck`, `promptlost`. The same script starts with a timer that somebody left unusable, that stands still,
never ticks or stops later, and checks the line being edited under the kernel's messages.

## Packages – desopkg (`user/bin/desopkg.rs`, v0.82)

Programs from the internet on the writable `/disk`; the system itself (kernel, `/bin`, `/etc`) changes only with
`make-usb.sh`. Commands, trust and formats: `docs/pkg/README.md`, `docs/pkg/FORMAT.md`.

- **No journal – generations** (like the DeSoFS superblock): a change builds new version directories
  `/disk/pkg/<package>/<version>-<16 hex>/` next to the old ones (`package` last), then writes one new file
  `/disk/pkg/gen/<m>` naming the whole set. The current generation is the highest **valid** one (grammar, hash, every
  directory's `package` file); until `gen/<m>` is whole the old one is in force. `gc` removes what nothing points to
  (the previous generation stays as a spare).
- **The previous version of each package** stays on the disk: its entry in the generation has `previous=<directory>` and
  `previous_hash=<SHA-256 of its package file>`, and `gc` keeps that directory. `install name=version` of that version
  makes a generation that points to it and names the version left as the new previous one – nothing copied or
  downloaded, so no index, time or network; the copy is checked whole first (every file by its hash, nothing missing or
  extra), and one that is not whole is never used. A missing or damaged spare does not make the generation invalid.
  The solver sees such copies as index entries made from their manifests, so every rule holds. Programs need no new system call: ABI 1.0 is enough.
- **Shared rule**: `user/lib/pkgstate.rs` picks the generation for both desopkg and the shell; the shell caches it
  by the newest file's number and size and looks again when exec says "not found" (a program removed by an update's
  `gc` in the meantime).
- **Trust**: a signed index (P-256), each package pinned by size and SHA-256 and downloaded into memory
  (`user/lib/fetch.rs`, the client `netget` uses), HTTPS to one host, nothing sent before the NTS time.
- **Testing**: PKG HOST TEST and PKG FORMAT TEST (formats, Rust = Python); PKG TEST (`tests/pkg-test.sh`): part 1
  (every command against `tests/repo-stub.py`), part 2 (killed at each crash point K1–K10, the lock, the shell
  against `gc`, damaged files), four power losses (QEMU killed), and `--mutants` (each check switched off must be
  caught). The self-test image's switches (test CA, self-test time, crash points, the shell's pause) do not exist in
  a normal image.

## Resource limits

No program can take resources the kernel depends on – it gets an error or dies itself.

| Resource | Limit | Over the limit |
|---|---|---|
| processes | 1024 (the last 64 only for init and its children: shell, services) | `spawn` → `ERROR_WOULD_BLOCK` |
| frames for processes (pages, page tables, shared memory) | everything except the kernel reserve: 1/16 of RAM, 16–256 MiB | #PF → process killed, `shm_create` → `ERROR_OUT_OF_MEMORY` |
| IPC buffers on the heap (channel queues + pipes) | 16 MiB total (`kbuf`) | `chan_send` / pipe write → `ERROR_OUT_OF_MEMORY` |
| ramfs (heap): file data + 384 B and the name per file / directory | 24 MiB | `ERROR_NO_SPACE` |
| handles per process | 64 | `ERROR_TOO_MANY_HANDLES` |
| mappings per process | 4 GiB (`brk` ≤ 1 GiB), 4096 areas | `ERROR_OUT_OF_MEMORY` |
| kernel heap, all of the above together | programs stop 8 MiB before the 64 MiB maximum; each `gated` call reserves its quota first | `gated` syscalls → `ERROR_OUT_OF_MEMORY` |
| channel queue | 64 messages, 4 KiB + 8 handles each | `ERROR_WOULD_BLOCK` / blocking |
| stack per process | 8 MiB | #PF → process killed |
| shared memory object | 16 MiB | error |
| DMA | 2 MiB per buffer, 16 MiB per device | error |
| `wait_many` | 16 entries; 16 observers per object | error |
| USB disks | 8 | `ERROR_NO_SPACE` |

Limits are global (there are no users yet). Test: `/bin/limtest`.

## Measurement and testing

- **Self-tests:** `tests/test.sh` – 34 self-test suites, a restart phase and a short soak (288 tests) in QEMU (TCG
  or `ACCEL=kvm`, 1–4 CPUs);
  loop mode `LOOP=suite:rounds` repeats one suite (fw_cfg `opt/deso/loop`, `selftest::suite`) until a round fails:
  exceptions, memory, scheduler, ring 3, FPU, devices, FS, syscalls, ELF, processes, SMP, locks, TLB, allocators,
  files, IPC, the rights table, cryptography, the random number generator, DeSoFS, services, USB, network, stress. Every security fix has a test that fails without it. Scheduler tests include: tasks querying
  `with_process` / `task_exists` in a loop during spawn / exit / reap (a marker in the task checked on read – a freed
  task = FAIL); a storm of sleeps and wake-ups across CPUs with a safety deadline (wake-up after the deadline = lost
  = FAIL); exit + reap in a loop with an assertion that reap never frees a task with `on_cpu`; and a mutation test
  (without waiting for `on_cpu` the test must fail).
- **RAM disk** (v0.68.0, `block::FrameDisk`): `desofs ramdisk <MiB>` (sysctl 16) – a writable disk of 4 KiB physical
  frames (taken from the frame allocator one by one, zeroed; the list of their addresses is the only heap it uses –
  8 bytes per 4 KiB), named `ramN`, registered like any disk. 1–1024 MiB, at most 4, refused when less than a
  quarter of the free memory (and at least 64 MiB) would stay free. Not removable – its frames come back at the next
  start. Meant for real hardware, where every disk is read-only: DeSoFS and the soak test run there.
- **Soak on real hardware** (v0.68.0, `kernel/userspace/soak.rs`): a build with `DESO_AUTOSOAK=S` runs the soak before
  init with `<S>:<seed>:hw` – a RAM disk (256 MiB with ≥ 1.5 GiB free, else 96 MiB), the services killed are those
  init runs (network cards, USB controllers, `echo`; not `edu`), the network check is a ping of netd's gateway (a
  download only when QEMU's test server answers), a service may take 60 s to come back (real DHCP), the USB check
  is the boot stick's `EFI/BOOT/BOOTX64.EFI` against the SHA-256 of its first reading (first 256 KiB, the whole file
  at checkpoints). Then boot goes on to the normal init; the verdict stays on the screen. `tests/soak.sh` with
  `SOAK_DISK=ram` uses a RAM disk in QEMU (`:ram`, still with the test server and stick), which is how the short
  soak in `tests/test.sh` runs.
- **Soak test** (v0.67.0): `tests/soak.sh` (default 1 hour with KVM, `DURATION=8h`, `SEED=`) starts QEMU with the
  fw_cfg phase `soak <seconds> <seed>`; the boot tests are skipped and the kernel runs `init test /bin/soak
  <seconds>:<seed>` with the handles the real init gets (`kernel/tests/soak_run.rs`), so everything goes through the
  real paths – syscalls, init restarting services, `desofs` through `sysctl`, the network through netd. `/bin/soak`
  is a controller with three worker processes (the same program; a control channel each, all randomness from the
  seed):
  - **files** – DeSoFS on `/disk` (the disk formatted first; only a writable virtio disk 0 is accepted): create,
    append, overwrite, patch, truncate, move (copy + delete – `rename` is not a syscall), delete, read, empty
    directories; at most 500 files of up to 256 KiB in 3 levels, 16 MiB in all. The model keeps (size, seed) per
    file – the content is computed from the seed, so the model stays ~12 KiB for hours; every changed file is read
    back and compared. A snapshot every 5 minutes (6 kept), each with its own frozen copy of the model.
  - **svcnet** – kills `net0`, `usb0` or `echo` every 30–90 s. Back = init lists a new pid and a higher restart
    count, and the service works (ping + a 1 MiB download from the host's `http-stub.py` with the right SHA-256 /
    `DATA.BIN` of the test stick read and checked on whichever `/usbN` it came back as / an echo answer) within 30
    s; the times go into min / average / max, and per service an average three times (+ 2 s) that service's first
    period average fails (each service against itself – v0.68.0; a network card on a real DHCP server takes 16–32 s,
    a USB controller 0.2 s); every checkpoint prints min / avg / max per service. Between kills:
    downloads, ping, echo, USB reads.
  - **procs** – spawn / wait (exit codes), kill, pipes, channels, shared memory, mmap / munmap.
  - **Checkpoints** – a baseline after the warm-up (a quarter of the run, at most 5 minutes), then every 30
    minutes and at the end: "pause" to every worker; each finishes its operation, checks all it owns (every file
    and directory listing against the model, every snapshot through its read-only view, every service, one round
    of each process test), answers "paused" with its handle count and heap end, and waits. Then: zombies and dead
    tasks 0; `sysinfo counters` and handles against the baseline – tasks, processes, IPC buffers, ramfs equal; free
    frames within 1 MiB and the kernel heap within 512 KiB (both without the console scrollback), neither worse at
    three checkpoints in a row; handles of the controller, every worker and every service equal; a worker's heap
    end not more than 1 MiB higher; `desofs unmount` (the views go too) → `desofs check` = "0 errors, 0 warnings"
    (complete) → `desofs mount`. A pin that still holds the volume makes the unmount fail – reported, not raced.
  - **Output** – a heartbeat once a minute and a line per service kill (the kernel's "nothing printed" watchdog waits
    150 s in a soak start); a failure prints `[SOAK] ERROR worker=… seq=… …` with the last 64 operations of that
    worker (a ring in memory, not millions of log lines); the end is `[RESULT-SOAK] seconds seed ops_files
    snapshots kills recover_ms net_mib procs checks leaks errors`. `soak.sh` exit codes: 0 PASS, 1 FAIL, 2 HANG (no
    new line for 5 minutes – QEMU stopped, CPU state from the QEMU monitor in the log), 3 QEMU ended by itself, 4
    too long. `tests/test.sh` ends with a 2-minute soak (snapshots every 15 s, kills every 10–20 s, 1 MiB of files).
- **Syscall fuzzer:** `/bin/sysfuzz [children] [calls]` – children (8 in parallel) call random syscalls with random
  and extreme arguments (0, -1, 2^64−1, kernel addresses, near-overflows, a real buffer with a wrong length, random
  handle numbers, nonexistent numbers → `ERROR_NOT_IMPLEMENTED`). Children start with no handles (`spawn_ex` with an empty map), so
  they can only harm themselves; `exit`, `spawn`/`spawn_ex` and `kill` are skipped. A child stuck in a blocking call
  is killed after 4 s, which also exercises cleanup of a process in the middle of a syscall. Requirement: the kernel
  survives, and no frames leak.
- **Descriptor fuzzing:** `/bin/usbparse` (see USB).
- **Autostress** (`DESO_AUTOSTRESS=60`) – shell scripts, prime counting, IPC jobs (process pairs: shared memory +
  channel, child killed while waiting), USB reads (`usb-stress`: the largest file ≤ 64 MiB on the first `/usbN`,
  checksums compared between passes), on all CPUs. Compare mode (default) and full-load mode
  (`DESO_STRESS_POOL=P`). Report: locks per call site, CPU-time profile of kernel entries (`prof.rs`), spinlock
  spinning, idle polling statistics, leaks.
- The last line, **`[RESULT]`**, is for automatic comparison of builds (humans read the screen, programs read this
  line): `ver mode idlepoll cpus ms scripts primes ipc idle pingpong_ns chan_msgs chan_mbs chan16_ms shm16_ms usb: …
  pass`. Additional lines: `[RESULT-SVC]` (service benchmarks), `[RESULT-USB]`, `[RESULT-RIGHTS]` (the rights
  gate).
- On real hardware (16 threads, 60 s), compare mode runs roughly 390–430 thousand scripts.

## Future: the DeSo AI agent

Long-term vision: a system in which an agent helps maintain and develop software, and computers exchange fixes.
Three layers:

```
DeSo OS Core     kernel + drivers           changed only by a human (after reviewing the diff)
DeSo OS Apps     .eso applications          installed with a manifest, sandboxed by handles
Agent network   a DeSo AI agent on every   exchange of fixes and applications between computers
                computer
```

**Principles:**

- **Nothing AI-specific in the kernel.** The kernel provides general mechanisms – handles with rights, channels,
  shared memory, `spawn_ex` – used by every program, the agent included.
- **The agent is an ordinary user-space program** with only the handles it was given (by init / the user). There
  is no "administrator mode" in the kernel; what it was not given, it cannot touch.
- **A `.eso` application = ELF + manifest:** version, required handles (e.g. "channel to the network service",
  "directory /home/x read-only"), a hash of the sources. The installer shows the permissions, and `spawn_ex` grants
  exactly those.
- **Reproducible builds** – the same sources produce the same binary, so a fix from another computer can be
  verified (build it yourself and compare the hash) instead of trusting a binary.
- **Kernel changes are approved by a human** after reviewing the diff; the agent may propose and test (QEMU,
  `[RESULT]`), not deploy on its own.

**Already in place:** rights that can only be reduced, handle transfer in messages, a sender id filled in by the
kernel, children with selected handles, user-space services, machine-readable test results.
**Not implemented yet:** networking, VFS isolation (today a process sees the whole file tree through paths – a
sandbox needs directories as handles), signatures, the `.eso` format.

## The GUI (`kernel/screen.rs`, `kernel/guiinput.rs`, `user/services/windowd.rs`, v0.86)

Full description: [`gui/README.md`](gui/README.md) (in plain words) and [`gui/PROTOCOL.md`](gui/PROTOCOL.md)
("gui 1.0" byte by byte). In short:

- **The kernel keeps the screen.** Nobody maps the framebuffer. The window service draws the desktop into its own
  buffer and asks the kernel to copy a rectangle (`SYS_SCREEN_PRESENT`, ABI 1.1); the kernel copies only from that SHM
  object's own frames, clipped, the format converted, and **only while the GUI is shown** – a hung or hostile window
  service cannot paint over the console, and there is no mapping to take back.
- **One owner.** init holds the SCREEN root (slot 8, it never draws or reads – `ERROR_NOT_PERMITTED`); the service
  with `grant screen` gets a copy (slot 9) without `R_DUP` and `R_TRANSFER`. The first copy that presents, reads or
  waits owns the screen (others `ERROR_BUSY`); its end brings the console back. (The plan had a separate right
  `R_PRESENT` and a separate input handle; `R_ALL` already uses all 8 bits and init hands handles out by `spawn_ex`,
  so the right is WRITE on a copy, the owner is "the first copy that uses it", and the input is read through the same
  handle – RECV.)
- **The switch** (Ctrl+Alt+F1 console, Ctrl+Alt+F2 GUI) is recorded in `input::handle_key` (the PS/2 interrupt or
  usbd's `input_inject`) and done by the kernel task `screen-switch` under a sleeping lock (`KMutex`) that a present
  holds from checking the mode to the end of its copy – nothing of the GUI lands on the screen after the console was
  drawn. The copy runs with interrupts on. While the GUI is shown the console keeps its text but writes no pixel. A
  panic stops the other processors (`smp::halt_others`) and takes the console back without the lock.
- **Present never waits for the console.** The framebuffer's address, size and format are read from the console once
  at boot (`screen::init`) and kept; present and `screen_info` use that copy. Asking the console each time failed a
  working owner with `ERROR_NO_DEVICE` whenever the console was busy longer than its 50 ms limit – redrawing the
  whole screen after Ctrl+Alt+F1 takes that long under QEMU TCG (the intermittent SCREEN TEST failure of v0.91.9 –
  v0.92.3: screentest ended, "owner 0").
- **A switch goes before the next present.** The screen lock lets whoever comes first in, and an owner presenting in a
  loop takes it again microseconds after letting it go – before the woken switch task runs. So the switch task marks
  itself busy (`SWITCHING`) before it takes a wish, and a present that sees a wish or a switch under way waits for it
  (at most 2 s – a stuck switch task does not stop the GUI).
- **The input queue** (`guiinput.rs`, read with `SYS_SCREEN_EVENT` / `wait_many`): 256 events, 64 only for keys and
  buttons; movement and the wheel merged with the event right before them; a button change never merged; down /
  delivered / dropped per key, so the window service never gets a release without a press; resync with SYNC first
  when even the reserve is full; SHOWN / HIDDEN notices; the producers never wait.
- **The window service** (`windowd`, manifest `gui.svc`, `tests gui` – started by `init testgui` only among the test
  modes): a background, the windows bottom to top (frame, title bar, close cross, the content copied from the
  program's buffer mapped read-only), a software cursor; up to 16 damage rectangles a frame, the whole screen past half
  of it; keys to the focused window, a click focuses and raises, the title bar drags, the cross sends CLOSE_REQUEST;
  while a button pressed in a window is held everything goes to that window (an implicit grab); a KEY / BUTTON that
  does not fit into a program's channel is followed by RELEASED once it has room;
  8 windows a connection, 64 in all, 64 MiB of buffers a connection, the 16th bad message closes the connection. A
  restarted `windowd` starts clean.
- **Programs** use **desogui**, the SDK's window library (`sdk/desogui`; connect, create, damage, events; drawing: fill, pixel, line, rect, circle, text
  and scaled text in the DeSo Console font). The first one is `/bin/clock` (a clock in a window).

Tests: SCREEN TEST (`kernel/tests/screen.rs`, `/bin/screentest`) and GUI TEST (`kernel/tests/gui.rs`,
`/bin/guitest` through `init testgui`, checked on the real framebuffer).

## Sound (`user/drivers/audiod.rs`, v0.88)

Full description: [`audio/README.md`](audio/README.md) and [`audio/PROTOCOL.md`](audio/PROTOCOL.md) ("audio 1.0"
byte by byte). In short:

- **audiod is the driver**, in Ring 3, one per HD Audio controller (`audio.svc`: class 040300, up to 2 – `audio0`,
  `audio1`), like netd and usbd. The kernel has no sound code: it gives the claimed controller as any PCI device –
  register pages (`dev_map`), an MSI vector (`irq_bind`), DMA buffers mapped in the device's IOMMU domain
  (`dma_alloc`) – and takes it back when audiod ends (MSI off, bus mastering off and read back, the domain blocked
  and the stop confirmed, only then the pages; "Cleanup after a service" above).
- **Start:** the controller reset first (streams and rings a previous driver left are stopped, CRST 0 → 1), CORB /
  RIRB with 256 entries, the codecs' audio function groups walked: analog output pins (speaker, line out, headphones
  – the firmware's default configuration) and the converter behind each, through mixers / selectors; digital pins
  (HDMI / DisplayPort) skipped. A controller with no analog output (a graphics card's display audio) ends with exit
  code 78 – "no driver", not restarted.
- **One output stream**, 48 kHz / 16 bits / stereo, stream tag 1 for every output found. Every BDL is checked before it
  is programmed (1–32 entries, inside the 256 KiB stream buffer, 128-byte aligned, adding up to the stream size).
  At start one stream runs over silence until 8 periods are done – the DMA, the position and the interrupt checked.
- **Interrupts:** MSI; the kernel gives Ring 3 drivers no INTx, so without MSI audiod polls every 5 ms.
- **Headphones (v0.89):** a headphone jack that detects plugs (pin capability, a jack in the default configuration)
  switches the speakers off while something is plugged in – only the pins' output bits change. The codec announces
  a change with an unsolicited response in the RIRB (GCTL.UNSOL, SET_UNSOLICITED_ENABLE on the pin, INTCTL.CIE – the
  RIRB interrupt wakes audiod, also when nothing plays); the jack is read (GET_PIN_SENSE) 100 ms after the last one,
  and again at every OPEN. Without MSI the RIRB is looked at every 250 ms. An announcement is never taken for a
  command's answer (one function, `rirb_entry`, decides for both paths); a jack read without an answer switches
  nothing (`jack_state`), and a pin that does not confirm SET_UNSOLICITED_ENABLE makes audiod read the jack instead.
- **Programs** talk "audio 1.0" (`connect audio0`): OPEN (S16_LE, Hz, 2 channels, a buffer in bytes), DATA (frames in
  channel messages – a program never gets the controller's memory), DRAIN, VOLUME 0–100, POSITION (frames u64 in a
  message, never through shared memory), ERROR; one program at a time. audiod keeps the program's queue and a ring of
  8 periods of 512 frames in the DMA buffer; finished periods are counted and refilled. Volume goes onto the
  converters' output amplifiers, 100 = their 0 dB, never above. `tone` and `play` use `user/lib/sound.rs`.

Tests: AUDIO TEST (`kernel/tests/audio.rs`, `/bin/audiotest` through the real init; QEMU `intel-hda` +
`hda-output`, once more with `msi=off` – audiod polling), AUDIO WAV TEST (`tests/audio-wav.py` – the tone in QEMU's recording), `tests/audio-mutants.sh`.

## Future: graphics

UEFI framebuffer (current) → virtio-gpu in QEMU → possibly Intel GPUs (open documentation); NVIDIA is out.
The window service (`windowd`, v0.86) composes the desktop in Ring 3; the kernel copies what changed (above). Next:
a terminal in a window, more programs with windows; later virtio-gpu and vsync.
