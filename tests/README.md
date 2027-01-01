# tests – running the self-tests

The tests themselves are built into the kernel (`--cfg selftest`); this folder starts them in QEMU and holds the
helper scripts.  The three "tests" directories: `tests/` (this one – host scripts, QEMU), `user/tests/` (test programs
in user space), `kernel/tests/` (the kernel's whole-system self-tests; a test of one subsystem stays next to its code –
`kernel/README.md`).

```
tests/test.sh              build --selftest and run all suites in QEMU (TCG); result PASS / FAIL
ACCEL=kvm tests/test.sh    the same with KVM
tests/test.sh --no-build   run only
LOOP=desofs:20 tests/test.sh   loop mode: one suite many times (smp lock tlb alloc large nobkl files ipc rights abi startup crypto rng certs desofs screen gui)
tests/make-usb-test.sh     make-usb.sh --with-disk on the host (V080 gate C): its refusals against a fake /sys,
                           the image, and an update from build v1 to v2 started in QEMU (two builds)
tests/sdk-test.sh          the SDK outside the repository: a copy of sdk/ alone builds the template offline, the
                           frozen SDK of ABI 1.0 builds its program, both run on /disk/bin in QEMU (SDK TEST);
                           ACCEL=kvm for KVM
tests/repo-build-test.sh   tools/deso-repo.sh build on the host with the test key, offline: serials (same minute,
                           clock behind), refusals (damaged index, unknown file or empty folder, build failure),
                           the swap killed half-way and put back, the lock (two builds at once, a stale lock);
                           REPO_TEST_FAKE_SDK=1 without the SDK's target
tests/iommu/ivrs-host.sh   the IVRS parser on the host (test.sh runs it before QEMU)
tests/iommu-modes.sh       DESO_IOMMU=require without an IOMMU, require after a failed enabling, off with an
                           IOMMU present – three short QEMU starts (IOMMU MODES TEST); ACCEL=kvm for KVM
tests/iommu-mutants.sh     the DMA isolation rules switched off one at a time (DESO_IOMMU_MUTANT) – each short
                           QEMU start must fail with its line; a control start without a mutant first
tests/reliability-mutants.sh  the reliability rules switched off one at a time (DESO_RELIAB_MUTANT: nolimit,
                           noservices, nocheck, noheartbeat, stoporder) – each full tests/test.sh run must fail in
                           its suite; KVM by default, about 40 min
tests/gui-mutants.sh       the rules of the screen and windowd switched off one at a time (DESO_GUI_MUTANT, 8)
                           – each full tests/test.sh run must fail with its line; KVM by default, about 45 min;
                           a mutant not caught keeps logs/gui-mutant-NAME-FAIL-DATE-TIME.log / .out
tests/audio-mutants.sh     the rules of the sound service switched off one at a time (DESO_AUDIO_MUTANT, 8:
                           nobdlcheck, nostop, nowrap, rawvolume, nocrst, nojackmute, unsolanswer, timeoutempty) – each short QEMU start with only
                           AUDIO TEST must fail with its line; a control start first; ACCEL=kvm faster;
                           a mutant not caught keeps logs/audio-mutant-NAME-FAIL-DATE-TIME.log
tests/mem-mutants.sh       the kernel heap gate's rules switched off one at a time (DESO_MEM_MUTANT, 19: noadmit,
                           noreserve, leakreserve, doublerelease, ungated, smallquota, sleepheld, bigbounded,
                           holdwait, and the large-block area's nolargepath, leaklarge, noflush, freebeforeflush,
                           noguard, doublecount, flushlocked, noalign, norollback, budgetskip) – each short QEMU start with only
                           LARGE TEST and MEM TEST must fail with its line; a control
                           start first; ACCEL=kvm faster; a mutant not caught keeps
                           logs/mem-mutant-NAME-FAIL-DATE-TIME.log
tests/fs-mutants.sh        rename / write_atomic / the cleanup of its temporary files / the name and node cache
                           switched off one at a time (DESO_FS_MUTANT, 13: renamenoncommit, renametwocommits,
                           tmpnoclean, tmpcleanall, renameatnoright, tmponebatch, tmpnodepth, tmpbatchbytes,
                           dropflat, nofreeguard, ncnodeinval, ncnameinval, ncwriteinsert) – each QEMU start
                           with only ABI, DESOFS and FILE TEST
                           (phase "fs") must fail with its line; a control start first; ACCEL=kvm faster
tests/clockhost.sh         CLOCK HOST TEST alone (test.sh runs it before QEMU); CLOCKHOST_FULL=1 – loom checks
                           every interleaving (about 10 million executions, minutes) instead of at most 3 preemptions
tests/lock-mutants.sh      the lock holder watch never says "stopped" (DESO_LOCK_MUTANT, 1: lockstopnever) – LOOP=lock:1
                           must fail with [LOCK TEST] FAIL; a control LOOP=lock:3 without it first (TCG or KVM)
tests/update-test.sh       UPDATE TEST – the A/B start on a disk image from tools/mkab.py, QEMU started again and
                           again (21 checks, logs/test-update.log); --mutants: the selector that never rejects a
                           trial (DESO_BOOT_MUTANT, 1: noabfallback) must be caught; ACCEL=kvm faster
tests/install-test.sh      INSTALL TEST – desoinstall from a stick image onto a disk with other systems' partitions
                           (tests/installdisk.py), starts without the stick, refusals, power losses
                           a disk that does not answer, halt and reboot; QEMU's own trace of the disk's commands
                           (logs/test-install.log); --mutants: fourteen broken rules (DESO_INSTALL_MUTANT);
                           ACCEL=kvm faster
tests/recovery-test.sh     RECOVERY TEST – an installed disk harmed and repaired from the stick: desoinstall --repair,
                           desofs repair, a snapshot brought back, /esp (logs/test-recovery.log); --mutants: six
                           broken rules (DESO_INSTALL_MUTANT); ACCEL=kvm faster
tests/clock-mutants.sh     the old tick rule back (DESO_CLOCK_MUTANT, 1: clockfloor) – a short QEMU start with only
                           CLOCK TEST (phase "clock") must fail; a control start first; KVM only (TCG does not
                           deliver lost PIT interrupts later, so there the old rule counts right)
tests/audio-wav.py FILE    the tone AUDIO TEST played, in QEMU's recording (test.sh runs it after the first start)
tests/soak.sh              the soak test: everything at once, 1 hour with KVM (DURATION=8h, SEED=, ACCEL=tcg,
                           SOAK_DISK=ram – on a RAM disk as on real hardware)
tests/memcal.sh            the kernel heap calibration (a measurement, not a test): /bin/memcal on a quiet system,
                           [MEM-CAL] lines largest first in logs/memcal-result.txt; ACCEL=tcg for comparison
tests/progress-check.sh    the progress line's own checks without QEMU (5: the count, progress_stop, exit codes,
                           the estimates, no line off a terminal) – by hand, not part of test.sh's tests
```

**The progress line** (`tests/progress.sh`, used by `test.sh` and every `*-mutants.sh`): one line at the bottom of the
terminal, redrawn every second – the start that is running (main start, audio without MSI, restart, USB restart, one
stick 1/2 and 2/2, short soak; in the mutant scripts "mutant 4/13 NAME"), its ` PASS` lines so far (only this start's,
whole lines only – the summary still counts the whole logs as before), the suite now running, and the time; with an
estimate from the last full PASS with the same script, `ACCEL` and `SMP` (`logs/progress-SCRIPT-ACCEL-SMPcpu.txt`, one
line per start: tests, seconds; a run updates only the starts it ran) also a bar and "~N s". Only for the eyes: it
reads the logs and writes to the terminal, never changes a result, a log or an exit code, and any error of its own
(an estimates file that cannot be read or written, say) is skipped – at most one line "note: …". No line at all when
the output is not a terminal (a file, a pipe, another script), with `TERM=dumb`, `--verbose` or `NO_PROGRESS=1`
(`NO_PROGRESS=1` also saves no estimates – `gui-mutants.sh` and `reliability-mutants.sh` run their inner
`tests/test.sh` so, a run with a mutant is no estimate). After
each start of `test.sh` one line stays: `KVM 4 CPU  main start: PASS – 437 PASS lines, 612 s` (FAIL with the code,
TIMEOUT, "QEMU code N"; the soak with its time only) – only where the progress line was shown. It
stops after every start, also after a failure or a timeout, and when the script ends (Ctrl+C included); if the
script is killed outright (`kill -9`), the line's loop notices at its next look (within about a second) and ends.

With KVM every script starts QEMU with `-accel kvm,kernel-irqchip=split` (the PIC, the I/O APIC and the PIT are QEMU's, the local
APICs KVM's): without it QEMU 10.2.1 often stood still in the firmware, before the first line of DeSo OS. Only
`clock-mutants.sh` goes without: its mutant shows only with the PIT of KVM, which delivers lost interrupts later.

QEMU runs with `-device amd-iommu,intremap=off` (and `dma-remap=on` where QEMU knows it, `tests/iommu/device.sh`: from 10.2 on
it lets every transfer pass without that; first on the command line; the other PCI devices have fixed slots:
e1000e 00:03, virtio-blk 00:04, NVMe 00:05, edu 00:06, xhci 00:07, a second edu 00:08, a third 00:09, an HD Audio
controller `intel-hda` with an output codec `hda-output` 00:0a – MSI, its sound to `logs/test-audio.wav`; only in the
first start, which runs the suites, and in the audio start without MSI – `msi=off`) – the IOMMU is on for every
suite and the services' devices (e1000e, xhci, edu, intel-hda) live in their own domains. IOMMU TEST (13 checks): detection,
isolation of edu (its buffer reachable, a write and a read outside not – QEMU 8.2 logs no fault for them, 10.2 one without its address; the buffer
still allocated when the domain goes), a claim ended during a transfer (the entry's and the domain's invalidations and
COMPLETION_WAIT, read from a command log), two domains, wrong table answers (test hook: an ambiguous mapping refused, a
group of two handed out once), a mapping failed half-way (test hook, only the test's task: the buffer refused, the pages mapped so far
counted, while a second task takes 4 KiB buffers of the same claim – list, limit counter and pages agree; the claim's
next buffer works, all freed at the stop), the six enabling steps rolled back, a stop the unit
does not confirm (test hook: 00:08.0 quarantined and failed for the rest of the run), a domain switch the unit does
not confirm (test hook: 00:09.0 refused and failed, its entry blocked), nothing left live; USB DISK TEST 3/4 checks
that both are still failed after init ended three times. The modes test.sh never builds are in
`tests/iommu-modes.sh`, the rules switched off in `tests/iommu-mutants.sh` (both: short QEMU starts with fw_cfg
`opt/deso/phase` = `iommu CASE`, `tests/iommu/qemu-phase.sh`). Before QEMU,
IVRS HOST TEST (`tests/iommu/ivrs-host.sh`, `logs/test-iommu.log`) runs `kernel/iommu/ivrs.rs` compiled for the host on
built tables: 9 parts – good shapes, groups, ambiguous answers, every refusal, 40000 randomly damaged tables.
MEM HOST TEST (`tests/memhost.sh`, `logs/test-mem.log`) compiles the kernel heap measurement's arithmetic –
`kernel/memory/heapacct_math.rs`, the very file the kernel includes – for the host with `tests/memhost.rs`: 5 parts at
the edges (u64::MAX − 1 / u64::MAX, i64::MIN / i64::MAX, LIVE below zero and past u64::MAX, a peak above the heap and at
u64::MAX, the overflow counters, LIVE from 4 threads, control C's need per call – a big rise without a clean window
must not be hidden by another call's small one; part 5 also a model of the heap reservation – every interleaving
of 3 tasks reserving (the add, the read of `used`, the read of the CPU lists and the check as separate steps),
allocating from a CPU list or the heap, dropping and freeing must stay within the limit after every step, and two broken
orders – read `used` before adding, drop the ticket before allocating – must be caught), and 6/6: a broken copy (a row need that ignores the call, wrapping additions, an i64 margin, a
wrapping counter, LIVE below zero) must fail in all 5 parts – if a part lets it through, or the copy cannot be made,
the test fails.

RAMFS HOST TEST (`tests/ramfshost.sh`, `logs/test-ramfs.log`) compiles ramfs file data – `kernel/fs/ramfs_data.rs`
(chunks of 64 KiB with holes), the very file `ramfs.rs` includes – for the host with `tests/ramfshost.rs` and checks
it against a plain `Vec`: 1/4 the chunk edges one case each (a write at a chunk's first and last byte, across two
chunks, into a hole, at the end; a truncate inside a chunk and a grow back – zeros, never the old bytes; a truncate to
0 and to exactly a chunk edge; a write of 0 bytes past the end changes neither the length nor the storage), 2/4 20000 random writes / truncates / reads with a fixed seed (every run the same),
3/4 storage (a file grown to 24 MiB stores nothing, a 22-byte write at 600000 under 64 KiB, each write within its bytes
plus the zeros before them in their chunks), 4/4 three broken copies – stale bytes after a truncate, a hole read
without zeros, a grow that fills the gap – must each fail.

CLOCK HOST TEST (`tests/clockhost.sh`, `logs/test-clock.log`) builds `tests/clockhost` (its own Cargo project and
`Cargo.lock`; the first build downloads `loom` from crates.io) around `kernel/time/clockseq.rs` – the very file the
kernel includes for the tick arithmetic and the clock comparison's seqlock – and `kernel/sched/spinrec.rs`: 1/7 the arithmetic on a 64-bit HPET of
100 MHz and a PIT of 1000.152 Hz (2000 jittered interrupts exact; a 10 s gap and then 10 000 late interrupts 10 µs
apart, as KVM delivers them – only the ticks that fell due meanwhile are added, the count exact after; a 60 s gap made
up in at most 7 interrupts, the limit's counters equal to what the test counts itself; exactly 10 000 due is not a cut;
the extreme values saturate with overflow checks on), 2/7 a 32-bit HPET (180 000 interrupts across 5 wraps exact, a
10 s gap across a wrap exact, the wrap risk from half a period – 21 474 ms – and a 50 s gap losing exactly one period,
the loss the risk warns about), 3/7 the seqlock under `loom` – a writer with two windows, a reader with one snapshot,
the interleavings with at most 3 preemptions and every ordering the memory model allows: each snapshot from one
window, 4/7 four broken copies made from the same file (no second read of the number, no odd check, Relaxed instead of
SeqCst, the closing number before the fields) – loom must find a snapshot from two windows in each; a pattern that no
longer matches is a FAIL; 5/7 the record of a CPU's last spin round (`spinrec.rs`, spin.rs's `SPIN_REC` for LOCK TEST 7)
under loom – a read marked consistent has the fields of one write; 6/7 the protocol that record had before (Release /
Acquire on the number, Relaxed fields – made by the script from the same file) must be caught; 7/7 the disk claim (`kernel/block/claimseq.rs`, the
claim of `desofs check` / `repair` / `format`) under loom with a loom `Mutex` as the disk's lock: an owner (claim, two
reads, its own write, the claim given back – the same way after an error or a kill), a mount and an ordinary writer;
then two owners, the first ending right after its claim, and a writer refused and trying again – never two owners,
never an owner and a mount, no foreign write on a claimed disk, both words 0 at the end and the next claim succeeds;
four broken copies made from the same file (the claim read before the lock, a mount that reads before it counts, a
claim that ignores mounts, a write check that ignores the claim) must each be caught. `CLOCKHOST_FULL=1
tests/clockhost.sh` checks every interleaving (the clock's seqlock: 9 861 379 executions, about 4 minutes). The QEMU half is LOCK TEST 9/9 (CLOCK TEST): twice 500 ms without PIT interrupts on CPU 0 – the PIT masked
in the I/O APIC (KVM drops ticks pending on a masked line), then CPU 0 with interrupts off (after which KVM delivers the
lost interrupts one by one – the real case); in each the error (ticks since the start minus HPET since the start, both
from one snapshot) ≤ 5 ms before, at 250 and 500 ms, 1, 10 and 300 ms after, the age of the last update ≥ 450 ms at
500 ms and ≤ 2 PIT periods + 5 ms from 10 ms after, and
a task taking at least 100 000 snapshots on the other CPUs meanwhile – each within 5 ms, the tick count of the update
never going down.

SVC HOST TEST (`tests/svchost.sh`, `logs/test-svc.log`) compiles the service manager's rules –
`user/lib/supervise.rs`, the very file init includes – for the host with `tests/svchost.rs`, on made-up clocks: 1/11
restart delays by the streak and its reset after 60 s of real healthy running (59 999 / 60 000 ms), 2/11 "broken" by
the window (a crash loop, a hang every 2 min, one failure an hour, 4 + 11 min quiet + 1, the edges 599 999 / 600 000 /
600 001 ms), 3/11 the supervision clock (a 20 s stop of init adds 500 ms), 4/11 a right answer (exactly `pong N`, the
current N, no handle – each broken alone is no answer), 5/11 the heartbeat (3 misses in a row, an old number, never
answering = exactly 3× limit, an answer ending the start period, an answer read in the turn its time ran out, closing by
init is no miss), 6/11 states (a kill = `restarting` with the PID alive, the failure written once at `wait`, no start
with a PID alive – every state × event), 7/11 stop (3 s, kill, a PID that does not end 5 s after it – stop failed and
still `stopping`, no failure written by a stop), 8/11 the end of `init test`, 9/11 disjoint roles and the stop / start
lists, 10/11 requests while stopping; 11/11 18 broken copies must each fail.

PCI WAKE TEST (right after IOMMU TEST, before any service claims the network card): what `dev_claim` does to a device
the firmware left asleep – the e1000e 00:03.0 is put in D3hot with memory decoding off, then `pci::Device::wake` must
bring it to D0 (at least 10 ms), write its BARs back unchanged, turn decoding on, and its STATUS register must answer
(not all ones). QEMU 8.2 lets the power state of its e1000e be written but keeps the BARs mapped in D3 (newer QEMU
unmaps them); decoding off is what unmaps them here, as the test laptop's firmware left its sound controllers.

Before anything is built, `test.sh` runs the ABI host test – `python3 tools/abigen.py --test`: the locks, the
description `abi/abi.toml`, the generator, the kernel's syscall numbers and argument registers, `desolib` taking its
constants only from the generated `abi.rs`, every test and argument-order reference in `abi.toml` pointing at something
that exists, the frozen SDK `sdk/compat/abi-1.0` equal to its lock, the package format's `SYSTEM_ABI` = the ABI version, and 36 mutations that must all be caught (4 of them on the kernel heap classes, 2 on the package format's `SYSTEM_ABI`) (`docs/abi/README.md`; `logs/test-abi.log`).
A failure stops the run there.  After the build, NAMES HOST TEST (`logs/test-names.log`) checks the rule programs are
built by (`tools/check-names.sh`: `user/{bin,drivers,services,tests}/<name>.rs` all become `/bin/<name>`, so a name may
be in one folder only, a name is `[a-z0-9_]+`): a good tree passes; a name in two folders, a file that is not a
program and a name with a space or a capital letter are refused; `user/` names exactly the programs in `build/user` –
5 checks, `names host: 5/5` in the summary.  In QEMU, ABI TEST is the kernel's half: its rights table and constants against the
generated `kernel/userspace/abi_generated.rs` and its gate on every handle argument of every row, `/bin/abiprobe` on the
generated constants and the argument order of 32 calls, and the loader's ELF ABI note
rules (every `/bin` program carries this system's ABI, 1.1; 33 hand-built ELF files; exec of 1.0, 1.1, no note, 1.2).
SCREEN TEST checks the screen for the GUI (`docs/ARCHITECTURE.md`, "Screen"): `/bin/screentest` through the real init
with a SCREEN copy – the handles (the root never draws, a copy cannot be copied or sent), drawing pixel for pixel and
the refusals that leave no pixel, the console held busy for 80 ms while the owner presents (the presents go on, the
owner lives), 200 Ctrl+Alt+F1 / F2 switches while the owner presents the whole screen in a loop,
20 Ctrl+Alt+F1 from the QEMU monitor (`sendkey`, through `qemu-hotplug.py`), the owner killed (the console comes back),
the GUI input queue's rules and the input through the handle (`mouse_move` from the QEMU monitor).  GUI TEST checks the
window service (`docs/gui/`): `windowd` with `/bin/guitest` through `init testgui`, read off the real framebuffer – two
windows and their overlap, a click (focus, raise), dragging by the title bar, two buttons at once (all to the window of
the first press), a key only to the focused window, a program killed while drawing, bad messages (the reserved byte,
16 close the connection) and the library's own checks (absurd sizes, its full event queue, its drawing with any
numbers on a window in memory, 91 clipped lines against the same lines drawn whole), `windowd` killed (the
console back, a clean new `windowd`), the cursor at the edges, damage rectangles, 200 key events while the program
does not read (RELEASED once there is room), `/bin/clock` (its window on the screen, a click on its cross ends it with
exit 0).  AUDIO TEST checks the sound service (`docs/audio/`): `/bin/audiotest` through the real init – init
starts `audio0` for the HD Audio controller, audiod resets it, starts CORB/RIRB, finds the codec's analog output,
checks its own BDL check (9 bad lists) and its jack logic (13 cases: which outputs play with headphones in, RIRB
announcements never taken for answers, a jack that does not answer never taken as empty) and runs one output stream with MSI; then "audio 1.0": the version and status
(QEMU's codec has no headphone jack – nothing followed, every pin's output on), `volume -v`,
every refusal and a second program, reserved bytes not 0 and DRAIN / VOLUME / POSITION not 4 bytes, the volume (0 dB
at 100, below at 50, muted at 0, 101 refused), `tone 1000 1000` through the shell (48000 frames), `play` with a good
file and five it must refuse (44100 Hz, not WAV, cut short, data not whole frames, a chunk past the RIFF length), a
program that closes while it
plays (the controller's RUN bit 0 afterwards), `kill audio0` while it plays (the program gets ERROR_CLOSED, init
restarts audiod, the new one reports and resets the stream left running), 16 bad messages close a connection; after
init ended: the controller free, bus mastering off, the MSI vector and every DMA frame back.  AUDIO WAV TEST
(`tests/audio-wav.py`, on the host, `logs/test-audio-wav.log`): the tone in `logs/test-audio.wav` – 1000 Hz ±1 %,
1000 ms ±5 %, both channels equal, no gap over 1 ms.  STARTUP TEST checks
the start contract from the program's side (`docs/abi/STARTUP.md`: `/bin/starttest` and a program in plain machine
code at the edges of the load range, the argument and file limits); SERVICES TEST the service protocols' versions
through the real init (`docs/abi/SERVICES.md`: `/bin/prototest` against init, netd and fake services, and the client limits of desolib: a silent or closed fake manager / netd).  PKG FORMAT TEST checks desopkg's formats
(`docs/pkg/FORMAT.md`): `/bin/pkgtest` judges the vectors `tools/desopkg.py` made at build time with
`user/lib/pkgfmt.rs` – the same verdict and reason for each – reads the image's `/etc/desopkg` and runs every `/bin`
program through `common/elf.rs` against the kernel loader; before QEMU, PKG HOST TEST does the same on the host
(`tools/desopkg.py --test`, `tests/pkg/pkgfmt-host.sh`, `logs/test-pkg.log`).  Rename and `write_atomic` (ABI 1.2):
DESOFS TEST 33–35 cut a recorded `write_atomic` by the three power-loss modes of 15–17 (every write point, writes
reordered between flushes, a write or flush failing at each position) in six cases – every image mounted and cleaned
as at boot must hold the old or the new contents by its generation, no temporary file, exact counts; 36 the cleanup
of temporary files (100 in batches of 32 next to look-alike names, power loss between batches, batches where one
transaction would not fit, not even one batch fitting, the kernel's own mount; then f–k: 70 levels of 255-byte names –
one subtree skipped, 65 frames, the same on a read-only disk and at a second mount, cleaned once moved up; 300
subdirectories with at most 3 frames; the position to come back to after a batch committed below and after a
subdirectory ending a page; paths of 15 KiB in batches of 2, a write error and no space at the 3rd batch's commit; a
removed file's blocks back exactly at the next commit with the COW balance of every commit, also through the VFS;
removing large files (case l): 1 MiB and 8 MiB with the same memory, snapshots kept and changed before the next commit,
power loss, read errors while the tree is freed and in the removal's walk, 8 MiB through the VFS, a block freed twice
really tried; heapacct's peak of the walk and the batch
within 80 KiB – the worst moment included – of the largest batch's transaction, and of the whole within the walk at a full batch (73 KiB), the transaction and 8 KiB of volume state kept between batches);
DESOFS TEST 37 – the name and node cache (`ncache.rs`): m1 every hit also checked against the walk through the blocks,
5000 random operations with a fixed seed through the VFS (stat, read, write, truncate, create, remove, rename over an
existing file, a directory moved to another place, mkdir, rmdir, read_dir, stat through a file) against a model, a
snapshot created and deleted and the cache audited (`nc_audit` – every entry against the blocks) every 1000; 0
differences and more than half of the lookups hits; m2 a node number used again for a file and for a directory; m3
failed operations audited on the same volume without a remount – a change looked up again in its own transaction and
aborted (`nc_test_abort`), a rename failing on a read error after it changed the target directory, a write whose commit
fails; m4 snapshot views keep their own state, restore and delete empty the cache; m5 a damaged cached node dropped on
the hit; m6 no budget – the cache off, the same answers; m7 the criterion – stat then read of each of 1000 small files on
one image with the same warm-up: block accesses per operation with the cache below half of those without, the heap rise
not higher.
DESOFS TEST 38 – `desofs check` in pieces, on an image of 400 files of 32 KiB in 10 directories with a snapshot (copied
disk to disk): c1 the question during the walk (0, 0) and every ≤ 256 data blocks, done growing to total, the report
the same as without questions – sound and damaged; c2 stopped at ~10 / 50 / 90 % of the data – "stopped", the disk's
SHA-256 unchanged, not claimed; c3 stopped in the walk; c4 the next check whole; c5 while the check waits in its question
(under the BKL, as the shell): mount, snapshot mount, format, repair, a second check, `sysctl` info / snapshot create /
mount refused ("being checked"), `block::write` / `flush` / `write_as` / `flush_as` / `Held` writes `Busy`, FAT32 mkfs
refused, the disk unchanged; a partition of a claimed disk and a claimed partition refuse foreign writes, the owner
writes; an old claim number never writes again; c6 another disk mounted, written and unmounted during the check; c7 two
disks checked at once by two tasks – the sequential reports; c8 a task takes the BKL in < 100 ms while a check waits;
c9 an unreadable data block – ERROR with its disk block and path, the check ends; an unreadable tree block – the tree
damaged; c10 the N-th allocation of the check's maps refused, N = 1, 2, … until it passes – every time "not enough
memory for check", not claimed, the task's heap back to 0 B (heapacct); c11 2000 rounds each of a check and a mount +
write + unmount on two tasks – never both at once, no write reaches the claimed disk (`CLAIM_LEAKED`); r1 a repair
stopped in its check writes nothing, whole it repairs; i1–i3 Ctrl+C stops the operation of the top of the foreground
stack / of the last line reader (empty stack) / of the kernel shell in < 1 s, nobody is asked to end; i4 a task on top
without an operation is asked to end, the operation below goes on; i5 Ctrl+C after an operation or a line reader
ended does nothing, a stop never passes to the next owner of an entry; i6 all 16 entries taken – the check runs without
Ctrl+C and says so, `kill` still stops it (through `sysctl`); i7 four tasks push and remove foreground entries
100 000 times each at once – the stack empty after (the cases take the stack off first and name what was on it).

FILE TEST 10/10 runs `/bin/renametest` on three RAM disks with DeSoFS (16 MiB, read-only, 64 blocks): every rename
rule with its error code, `renameat`, a sandboxed child, `write_atomic`, `mv` of 8 MiB without a copy (the test's own
copy ends with exactly `ERROR_NO_SPACE`, twice after the same number of bytes), everything in `rt/`, removed at the
end – the volume then has exactly the free blocks it had before; RESTART TEST 2/7 checks that a
temporary file left before the restart is gone after it.  FILE TEST 11/11 – a 128 MiB RAM disk with 96 MiB of
files; `/bin/dsfstest checkkill` (with the SYSCTL handle): a child runs `desofs check` into a pipe, the first `... N %`
line is read while the check still runs, `kill` ends the child (killed) in < 1 s before the check's result, then a
whole check of the disk passes.  FILE TEST 2 (`pipetest`) also checks the two writers'
pattern: no two equal aligned blocks of 8 – 4096 B in the first 256 KiB of a stream, swapped / lost / doubled 128 B
blocks found at the first byte that moved.

After a passing first start QEMU starts once with only AUDIO TEST and `intel-hda,msi=off` (audiod polls, 0 interrupts,
the same checks; `logs/test-audio-nomsi.log`).  After a passing run QEMU starts a second time on the same test disk (RESTART TEST: DeSoFS data must survive a real
restart), a third time without the virtio and NVMe disks (USB RESTART TEST: the writable USB stick becomes /disk by
itself, with its last known good time; `logs/test-usbrestart.log`), twice from an image made by `tools/mkusb.py` – the
code of `make-usb.sh --with-disk` – with nothing else attached (ONE STICK TEST: UEFI boots the image's ESP, `/usb0` is
that ESP read-only, `/disk` its "DeSo system" partition read-write; the second start finds the first one's file and
last known good time, and the ESP is unchanged byte for byte; `logs/test-onestick.log`), then a short soak runs (2 minutes, `soak.sh` on a RAM disk). The end of the output has the summary and the `[RESULT-…]`
lines (services, USB, rights, crypto, random numbers, certificates, TLS, DeSoFS, soak, kernel heap) copied into `docs/RELEASE.md`.
`[RESULT-CLOCK]` (end of the self-tests): the tick count against the HPET since the start of the comparison, both
from one update (`pit_ms`, `hpet_ms`, the difference – more than 200 ms is a FAIL of the run with a `[RESULT-CLOCK]
FAIL` line), `started`, the ticks added beyond one per interrupt (`caught_up_ticks`), the interrupts that added none
(`no_advance` – high after a mask on KVM, where lost interrupts are delivered later), the interrupts the limit of
10 000 cut and the largest rest (`deferred_irqs`, `deferred_max`), the gaps that may have lost 32-bit HPET wrap periods
(`wrap_risk` – > 0 is a FAIL, with `[CLOCK] a gap of about …` lines) and snapshots that never got a consistent state
(`snapshot_fail` – > 0 is a FAIL), the longest gap between timer interrupts and the gaps over 2 ms, the wall clock without the time service's correction against the RTC read then (in QEMU the
host's time), the correction and how many times the wall clock was set; then `[RESULT-CLOCK] gap` lines – the 16
longest gaps of the boot, longest first, with the suite running, the other interrupts CPU 0 took meanwhile, where the
probe NMI found it and kernel addresses on its stack (`addr2line -e build/kernel.elf <address>`).
`[RESULT-MEM]` (run=boot from the self-tests, run=soak from the short soak) is the kernel heap measurement of the
self-test build (`kernel/memory/heapacct.rs`): peak, least free heap and margin above the 8 MiB reserve, the
syscall with the most allocated, control C – `quota_over` (gated / bounded rows whose need – the largest need of one call, each
the smaller of that call's clean-window peak and its rise, with no clean window its rise – is above their `heap_max`;
a measurement of the calls that ran, not a proof), `rise_note` (rows whose largest window or rise is above the quota
while every call's own need is within it: a `[MEM] one bound over quota` line, not a failure – the peak also counts
what other tasks allocated in the window, the rise what other tasks freed of the call's blocks), `ungated_alloc` (`none` rows that allocated), `switch_over` (bounded rows holding more than
1 KiB off the CPU; `[MEM] switch over:` lines – the first 8 such switches with a stack – and `[MEM] bounded over 1 KiB:`
lines – per row, the first allocation that took a bounded call above 1 KiB, with its size and a stack; information,
not a failure), `bounded_sum_kib` (from the measurement, at most 4096), `task_over` / `irq_over` (system kernel
tasks over 256 KiB, interrupts over 64 KiB per CPU), `reserve_over` (gated calls in the kernel reserve beyond their
ticket), `reserved_max_kib`, and `quota_ok` – **`quota_ok=no` in the self-test run is a FAIL of `test.sh`** (the rows
that broke a rule are printed on the screen; the short soak fails the same way in `soak.sh`) –, interrupts,
`live_drift_b`, `overflow`, the heap watch – `heap_largest_sampled_min_kib` / `heap_largest_sampled_min_at` (the smallest "largest block one
allocation could get" – a free block, or the free end plus the heap not mapped yet – seen by looks every 100 ms and
between suites, and where: suite + ms from its start; a sampler misses moments between looks),
`heap_pieces_max`, `heap_samples`, `heap_sample_gap_max_ms`, `heap_largest_at_large_min_kib` / `_at` (what large
allocations, ≥ 64 KiB, found at the moment they asked – no gap), `large_allocs`, `large_live_max` /
`large_live_max_kib` (measured only, no limit; `[MEM] large:` lines: sizes 64K … 16M+ as allocations / frees, who
asked – a syscall, `irq` or `kernel-task` – in which suite, the largest request, block and alignment) – and `reliable`; the `[MEM]` lines above it in `logs/test.log` give every syscall, the
kernel tasks with the highest peak, each CPU's interrupts, `[MEM] gate:` (refusals, waits that ended without
sleeping, tickets given back before an unbounded wait and reserved again, refused after it, given back for good by
wait_many, given back at exit), `[MEM] over quota call:` (the first 8 calls whose own need was above their quota: the
process, a0 / a2 and what a0 is as a handle – a file's path, a pipe, the captured console) and `[MEM] reserve entered:` (who allocated above the line: gated calls, other calls,
kernel tasks, interrupts, and the deepest one). `reliable=no` – `test.sh` prints a warning, the numbers
are not to be used. ALLOC TEST 6/6 checks the measurement itself (10 cases); MEM HOST TEST its arithmetic on the host. LARGE TEST (after ALLOC TEST; `kernel/memory/large.rs`) checks the large-block area – blocks of 256 KiB and more from their own range of addresses, page by page: 1/11 an 8 MiB block from the area, written and read in full; 2/11 freed – frames, range and budget back exactly, every page unmapped (another block alive meanwhile, so a double give-back of the budget shows); 3/11 the guard page before and after two neighbouring blocks unmapped; 4/11 a block written on another CPU and freed here – that CPU answered the shootdown, no frame handed back before it, no shootdown with the area lock held; 5/11 four tasks for 2 s take and free blocks of 256 KiB – 2 MiB with their own patterns – every pattern intact, everything back; 6/11 a mapping that fails after 5 pages (only in the test's task) – rolled back, then the heap (one fallback), while a task on another CPU works on the area with its own patterns and a block K of the test's task keeps its frames, bits and table entry; 7/11 with a spinlock held, and with interrupts off without a lock, a 512 KiB block comes from the heap; 8/11 sizes off the page, alignment 16 B, 4 KiB, 2 MiB kept, 4 MiB not from the area (the heap tried once); 9/11 the page tables – PML4[400] the same in a new process, every level without the user bit, the page not executable; 10/11 the decision in an interrupt – the PIT tick asks `wants` for 512 KiB (nothing allocated there): no, while a task gets yes; 11/11 a table limited so that only 4 entries are free – the fifth block from the heap (one fallback), all back, the limit off and the next block from the area again. MEM TEST (group 52, the last suite; `kernel/tests/mem.rs` + `/bin/memtest2`) checks the
gate: 1/6 it closes at its line, 2/6 every gated call is refused at a full heap, 3/6 the bounded calls work there,
the table and control C, 4/6 32 writers with room for two, 5/6 killed writers, up to 1000 waiters (twice: the second round must not grow the heap), `wait_many`
(exception W1) woken / timed out / killed, the heap back where it was; 6/6 the one budget of the heap and the large-block area – 4 tasks at once (one block each first, so that a task run late is not left without; two take 128 KiB blocks from the heap, two 256 KiB blocks from the area) up to the gate's line and hold them, 3 rounds: the budget equals heap + area (a stable read: budget → heap → area → budget, up to 10 tries), never above 64 MiB, all back after (below where it was + 128 KiB, the smallest block); the same equality before and after MEM TEST and at the end of LARGE TEST, no give-back below zero. Logs: `logs/test.log`,
`logs/test-audio-nomsi.log`, `logs/test-restart.log`, `logs/test-soak.log`; a run that does not pass also keeps a copy
the next run does not overwrite – `logs/fail-DATE-TIME.log` (`test.log`) and `logs/fail-DATE-TIME-PHASE.log` for the
other logs it wrote (`DESO_KEEP_FAIL_LOGS=0` – no copy; the mutant scripts set it, a caught mutant is a failing run). Exit code: 0 PASS, 1 FAIL, 2 timeout, 3 QEMU stopped otherwise or a host test server could not get its ports.

The host test servers use ports 53530 and 58080–58660, inside Linux's range for temporary ports (32768–60999): another
program (a VPN client, a browser) may take one of them by chance, and the run stops before QEMU with "host test servers
not listening". `sudo ss -uanp | grep PORT` shows who holds it. To keep them free – until the next reboot, or for good
in `/etc/sysctl.d/`:

```
sudo sysctl -w net.ipv4.ip_local_reserved_ports=53530,58080-58660
echo "net.ipv4.ip_local_reserved_ports = 53530,58080-58660" | sudo tee /etc/sysctl.d/90-deso-tests.conf
```

A program already holding a port keeps it until it is restarted.

`soak.sh` starts QEMU with the fw_cfg phase `soak <seconds> <seed>`: the boot tests are skipped and `/bin/soak`
(`user/tests/soak.rs`) runs its workers (files and snapshots on DeSoFS, services killed and checked, network, processes
and IPC) with a checkpoint every 30 minutes (leaks, `desofs check`). Log `logs/soak.log`; exit code 0 PASS, 1 FAIL, 2
HANG (no line for 5 minutes), 3 QEMU ended by itself, 4 too long.

`memcal.sh` starts QEMU with the fw_cfg phase `memcal`: the boot tests are skipped and `/bin/memcal`
(`user/tests/memcal.rs`, under init like the soak) formats the virtio disk 0 and makes the heavy syscalls one after
another, each case 5 times – files on DeSoFS and ramfs (64 KiB pieces, 200 files listed in parts), spawn of a small and
the largest program and with many arguments, channels with the largest message and handles, a full pipe, mmap /
munmap 16 MiB, shared memory, `tasks`, `sysinfo`, `wait_many`, the sysctl actions (info, sync, snapshots, unmount /
check / mount, snapshot restore on the unmounted volume, RAM disks of 1, 64 and 128 MiB with the heap before /
after each – `[MEMCAL] ramdisk N MiB: heap +X KiB` – format and repair on one), kill and wait. The kernel's heap measurement keeps, for every syscall
and for the sub-rows `sysctl:<action>` and `unlink:<file system>`, the most heap one call held at once in a clean
window (no other allocation or free during it beyond 16 KiB) and what was still there when it returned:
`[MEM-CAL] SYS_x held_max_b=… clean=… noisy=… kept_max_b=…`; and what a call held when its task left the CPU in the
middle (blocked or preempted): `[MEM-SWITCH] SYS_x held_blocked_max_b=… held_preempted_max_b=…`. The
same lines come from every self-test run and soak (more calls, fewer clean windows). The numbers are the input for
the v0.91 heap quotas. Log `logs/memcal.log`, the lines largest first `logs/memcal-result.txt` (written also when the
run fails); exit code 0 done, 1 FAIL – also when `/bin/memcal` tried every case but some failed (it ends with 2 then,
not 0), 2 HANG, 3 QEMU ended by itself, 4 too long.

| File | What |
|---|---|
| `test.sh` | the test run (above) |
| `soak.sh` | the long soak test (above) |
| `memcal.sh` | the kernel heap calibration (above): own disk images `build-memcal-*.img`, removed at the end |
| `stress-qemu.sh` | the same stress test as on real hardware, in QEMU |
| `mem-mutants.sh` | the kernel heap gate's rules must be caught when switched off: a control start (MEM TEST alone, `opt/deso/phase` = "mem", must PASS 6/6), then for each mutant (`DESO_MEM_MUTANT`, build.sh: the kernel gets `--cfg mem_mutant`) a self-test build and one short start that must fail with its line – `noadmit` (the gate lets every call through – MEM TEST 2/6), `noreserve` (the check forgets the promises – 4/6, a grant above the line), `leakreserve` / `doublerelease` (a killed call's ticket kept / given back twice – 5/6), `ungated` (write treated as `none` – 2/6), `smallquota` (write's quota 16 KiB – 3/6, `[MEM] over quota`), `sleepheld` (wait holds 4 KiB asleep – 3/6, `[MEM] bounded held off the CPU`), `bigbounded` (close's quota 1 MiB – 3/6, the table's sum), `holdwait` (a waiting call keeps its ticket – 5/6, promised while 1000 wait), `budgetskip` (the area's blocks outside the one budget – 6/6, budget ≠ heap + large); the large-block area (LARGE TEST runs first in the same start, the control must pass it 11/11): `nolargepath` (large blocks still from the heap – 1/11), `leaklarge` (frames not handed back – 2/11), `doublecount` (the budget counted off twice – 2/11), `noguard` (no guard pages – 3/11), `noflush` (no shootdown – 4/11), `freebeforeflush` (frames back before the shootdown – 4/11), `flushlocked` (the shootdown with the area lock held – 4/11), `norollback` (a failed mapping not rolled back – 6/11), `noalign` (alignment above 4 KiB ignored – 8/11); logs `logs/mem-mutant-*.log`, a mutant not caught also `logs/mem-mutant-NAME-FAIL-DATE-TIME.log`; ends with a self-test build without a mutant |
| `ramfshost.sh`, `ramfshost.rs` | RAMFS HOST TEST (above): `kernel/fs/ramfs_data.rs` compiled for this computer into `build/ramfshost/`, against a Vec model, and three broken copies that must fail |
| `svchost.sh`, `svchost.rs` | SVC HOST TEST (above): `user/lib/supervise.rs` compiled for this computer into `build/svchost/`, 10 parts, and 18 broken copies that must each fail |
| `clockhost.sh`, `clockhost/` | CLOCK HOST TEST (above): `kernel/time/clockseq.rs` and four broken copies of its seqlock, `kernel/sched/spinrec.rs` and its old protocol, `kernel/block/claimseq.rs` and four broken copies of the disk claim (made into `build/clockhost/gen/`), in a Cargo project of its own with `loom` |
| `progress.sh`, `progress-check.sh` | the progress line of `test.sh` and the mutant scripts (above), and its own checks without QEMU |
| `lock-mutants.sh` | the spinlock holder watch must be caught when it cannot say "stopped": a control (`LOOP=lock:3 tests/test.sh`, no mutant, must PASS), then the mutant `lockstopnever` (`DESO_LOCK_MUTANT`, build.sh: the kernel gets `--cfg lock_mutant`; every holder that has not changed judged "ran") with `LOOP=lock:1` – must fail with `[LOCK TEST] FAIL:` (LOCK TEST 7/7 modes 3 and 4); logs `logs/lock-mutant-*.log`, `logs/lock-mutants.out`; ends with a self-test build without a mutant |
| `clock-mutants.sh` | the clock's tick rule must be caught when the old one comes back: a control start (CLOCK TEST alone, `opt/deso/phase` = "clock", must PASS 1/1), then the mutant `clockfloor` (`DESO_CLOCK_MUTANT`, build.sh: the kernel gets `--cfg clock_mutant`; at least one tick per PIT interrupt, a lead of the PIT kept only to −5 ms) in a self-test build and one short start that must fail with `[CLOCK TEST] FAIL:`; KVM only – on TCG the old rule counts right; logs `logs/clock-mutant-*.log`, a mutant not caught also `logs/clock-mutant-NAME-FAIL-DATE-TIME.log`; ends with a self-test build without a mutant |
| `memhost.sh`, `memhost.rs` | MEM HOST TEST (above): `kernel/memory/heapacct_math.rs` compiled for this computer into `build/memhost/`, and a broken copy that must fail |
| `sdk-test.sh` | the SDK (`docs/abi/SDK.md`): `sdk/` alone copied to an empty temporary directory, an empty environment (new `HOME`, only `PATH`, working directory `/`) – `deso-build.sh new` + `build` of the template, a static ELF with the ABI 1.3 note, no repository path in the program or the log and no build path in the program, nothing in `HOME`, 4 refusals and a program with an interpreter (`PT_INTERP`) refused; `new --window` + `build` of the window template (the library `desogui` built next to `desolib`) and of a second program from it; two misuses of desogui refused by the compiler (a window's width written – E0616, a canvas in memory outliving its buffer – E0597); the frozen SDK `sdk/compat/abi-1.0` alone builds `programs/compat10.rs` with its own `deso-build.sh`; then QEMU (`./build.sh --selftest` first) with a fresh DeSoFS volume, a network card and the programs in the fw_cfg files `opt/deso/sdkprog`, `opt/deso/compatprog`, `opt/deso/guiprog` and `opt/deso/guiprog2` – SDK TEST copies the first to `/disk/bin` through the shell and runs it by name (1/3), then runs compat10 from `/disk/bin` through the real init (2/3), then the two window programs from `/disk/bin` together under `init testgui` (a shell script: the first in the background, the second with `--once`, then `kill gui`): two windows at once, the second's first frame, the first sees windowd end – in that order (3/3) (18 checks, `logs/test-sdk.log`) |
| `make-usb-test.sh` | `make-usb.sh --with-disk` on the host (above): 16 refusals and checks against a fake `/sys`, `/proc`, `lsblk` and `findmnt` (`DESO_SYS`, `DESO_PROC`), the model line shown before the question (5 cases: lsblk model, vendor, both, udev's `ID_VENDOR` / `ID_MODEL` from a fake `DESO_UDEV`, nothing → `?`); `tools/mkusb.py`'s identity check of the opened device on a fake udev directory (11 cases) and on this computer's USB disks; `tools/mkdesofs.py` – image files only (8 cases); the image (`fsck.vfat` when installed; too small refused, a 70000 MiB stick gets a 64 GiB partition 2); build `v1` → start → the ESP updated to `v2` (`DESO_BUILD_TAG`) → partition 2 unchanged → start: `ver` = v2, the file and the LKG kept. Log `logs/test-make-usb.log` |
| `repo-build-test.sh` | the repository build (`tools/deso-repo.sh build`, `docs/pkg/README.md` "Publishing") on the host, offline: `DESO_REPO_TEST=1` (the test key `tests/pkg/test-key.pem` and `user/etc/desopkg/keys.test`, never `~/.deso-keys`), a fresh `OUT` in `/tmp`, the clock set by `DESO_REPO_NOW` – 12 checks: the first build (a file beside `stable/` left alone), two builds in one minute, a clock behind the published serial, a later clock, a damaged index and a missing signature refused, a file the script did not make refused and kept, a failed SDK build leaves the publication, a build killed between the two renames (`DESO_REPO_STOP=swap`) is put back by the next one, a published serial of 2^64−1 refused, an empty unknown folder refused, two builds at once (the second refused while the first holds `OUT/.deso-repo.lock`), a lock left by a gone build taken over. Packages built with the SDK; `REPO_TEST_FAKE_SDK=1` uses a stand-in program instead |
| `iommu-modes.sh` | IOMMU MODES TEST – the `DESO_IOMMU` modes `test.sh` never builds: `require-absent` (`DESO_IOMMU=require`, QEMU without amd-iommu), `require-failed` (require, amd-iommu, the first invalidation made to fail at startup – rolled back), `off` (amd-iommu present, never touched); each: the startup line, `iommu`, edu claimed without a domain – `dma_alloc` `ERROR_ACCESS_DENIED` and "DMA denied" in require (never unprotected DMA), a working unprotected buffer and "DMA unprotected" in off – and `/bin/dmatest` through the syscalls; logs `logs/iommu-mode-*.log`; ends with a self-test build in mode auto |
| `fs-mutants.sh` | rename, `write_atomic`, the cleanup of its temporary files, the name and node cache and `desofs check` in pieces must be caught when switched off: a control start (ABI TEST 3/3, DESOFS TEST 38/38 and FILE TEST 11/11 alone, `opt/deso/phase` = "fs"), then for each mutant (`DESO_FS_MUTANT`, build.sh: the kernel gets `--cfg fs_mutant`) a self-test build and one start that must fail with its line – `renamenoncommit` (the rename never committed – DESOFS TEST rename), `renametwocommits` (a replace as remove + commit + rename + commit – DESOFS TEST 15, a crash between the two commits leaves no target), `tmpnoclean` (no cleanup at mount – DESOFS TEST 33), `tmpcleanall` (every name with a dot taken – DESOFS TEST 36), `renameatnoright` (renameat without WRITE – ABI TEST 1/3, the rights table), `tmponebatch` (the cleanup in one transaction – DESOFS TEST 36, 100 files at once do not fit), `tmpnodepth` (the walk
without its depth limit – DESOFS TEST 36 case f), `tmpbatchbytes` (a batch without its limit in bytes – case j), `dropflat` (a removed file's tree dropped block by block – case l, the memory of 8 MiB), `nofreeguard` (freeing without the block-map check – case l, a block freed twice), `ncnodeinval` (a changed node stays in the name and node cache – DESOFS TEST 37), `ncnameinval` (a changed directory keeps its cached names – DESOFS TEST 37), `ncwriteinsert` (a writing operation fills the cache too – DESOFS TEST 37 m3 / m1) – with these three the kernel runs DESOFS TEST 37 first (earlier steps break too and the suite stops at its first failure), and the first earlier step that also catches the mutant is shown as "also"; `checknostop` (`desofs check` never asks whether to go on – DESOFS TEST 38 c2), `checknoclaim` (a write to a claimed disk let through – DESOFS TEST 38 c5); 15 in all; RESTART TEST stays in `test.sh` (it needs the host's test servers); logs `logs/fs-mutant-*.log`, a mutant not caught also `logs/fs-mutant-NAME-FAIL-DATE-TIME.log`; ends with a self-test build without a mutant |
| `iommu-mutants.sh` | the DMA isolation rules must be caught when switched off: a control start (IOMMU TEST alone must pass), then for each mutant (`DESO_IOMMU_MUTANT`, build.sh: `--cfg iommu_mutant`) a self-test build and one short start – `noattach` (the entry never switched to the domain), `noinval` (no invalidation at the stop), `freefirst` (buffers freed before the block), `noquarantine`, `nodomaininval` (no INVALIDATE_IOMMU_PAGES of the domain), `requirefallback` (require falls back to unprotected DMA – case require-failed), `unitsplain` (the units' lock a plain `SpinLock` again – the BKL rule check names `iommu units` and the run fails); each must fail with its own line; logs `logs/iommu-mutant-*.log`; ends with a self-test build without a mutant; `barefault` (a logged fault without its address is taken on every QEMU) |
| `reliability-mutants.sh` | the reliability rules (v0.84, v0.92) must be caught when switched off: for each mutant (`DESO_RELIAB_MUTANT`, build.sh: the kernel, desolib and init get `--cfg reliab_mutant`) a self-test build and a full `test.sh --no-build` – `nolimit` (desolib waits for init practically without a limit) must fail SERVICES TEST, `noservices` (the reset before a new init does not end the services) and `nocheck` (no final check of what is left) must fail USB DISK TEST 3/4, `noheartbeat` (init sends no heartbeat) and `stoporder` (init stops in table order) must fail SVC TEST; logs `logs/mutant-*.log`; ends with a self-test build without a mutant |
| `gui-mutants.sh` | the GUI's rules must be caught when switched off: for each mutant (`DESO_GUI_MUTANT`, build.sh: the kernel and windowd get `--cfg gui_mutant`) a self-test build and a full `test.sh --no-build` – the kernel: `presentshown` (copied while the console is shown, still answered "hidden" – SCREEN TEST 2 sees the pixels), `nosizecheck` (a buffer smaller than the screen – SCREEN TEST 2), `noconsole` (the owner's end does not bring the console back – SCREEN TEST 4); windowd: `keysall` (a key to every window – GUI TEST's events), `noclamp` (the cursor leaves the screen – GUI TEST 9), `rwmap` (a program's buffer mapped writable – refused by the kernel, so no windows: the rule holds twice), `nograb` (a second button goes where the cursor is – GUI TEST 4), `nolost` (no RELEASED after a dropped key – GUI TEST 11), `nohover` (the close cross does not light up under the cursor – GUI TEST 12); each must fail with its own line; logs `logs/gui-mutant-*.log`, a mutant not caught (a hang included) also `logs/gui-mutant-NAME-FAIL-DATE-TIME.log` / `.out`, which the next run keeps; ends with a self-test build without a mutant |
| `update-test.sh` | UPDATE TEST (docs/ARCHITECTURE.md "A/B start"): `./build.sh --selftest`, `build/deso.efi` signed with the test key (`tools/desopkg.py sign-efi`), an A/B disk image (`tools/mkab.py image`: "DeSo boot" 512 MiB with the selector, slots A and B, their signatures and STATE; "DeSo system"); QEMU from that disk (NVMe, `bootindex=0` – partitions are read on NVMe and USB disks, not on virtio) with the phase `update <step>` (kernel/tests/update.rs) – every start prints the slot it came from and the state, the script checks both: update → trial → init's BOOT_OK (refused first outside init and with a wrong generation) → update again → a trial that never confirms, rejected at the next start → a damaged signature (the state unchanged) → a read-back that differs (the slot stays "being written") → a power loss at each of desoupdate's steps S1–S5 (QEMU killed at "POWER OFF") → states made with `tools/mkab.py` (the newest copy torn, a trial slot and the active slot that cannot be loaded, no good slot and both copies damaged – recovery: the selector says so and starts nothing) → on a new image: 8 BOOT_UPDATE_BEGINs at once, a second desoupdate and a killed one (`race`), a service that hangs at once (`hung`), BOOT_OK and BEGIN at once (`okrace`), a slot with one changed byte or without its signature, a clone of the disk and a foreign ESP connected (`dup`); BOOT_OK refused by the kernel (`oklimit`: five attempts after an error, one after a final refusal; `okretry`: none while a service hangs, confirmed by the third); 34 checks, `logs/test-update.log`.  `--mutants`: `DESO_BOOT_MUTANT=noabfallback` (the selector treats a started trial as never started) must start the unconfirmed trial again, `nobootsig` (no signature check in the selector) a slot with a changed byte, `hungok` (init does not wait for heartbeat answers) must confirm a start with a hung service, `okonce` (init asks once) must not come to the third attempt – 4/4 caught; ends with a self-test build without a mutant |
| `install-test.sh` | INSTALL TEST (docs/ARCHITECTURE.md "Installing"): the self-test build, a stick image from `make-usb.sh --with-disk --image` signed with the test key, disks from `installdisk.py`; QEMU started about 120 times with the phase "install <step>" (`kernel/tests/install.rs`), its NVMe disk one of another maker (`use-intel-id=on`), so locked like a real SSD, and with an empty variable store (so the firmware writes no file to an ESP); after every start the SHA-256 of everything outside the two partitions and of the stick, and QEMU's trace of the disk's commands (`installdisk.py trace`: only reads, writes, flushes, the right namespace, every write inside the partition the step may write; the kernel's start must be there, a flush before the first shutdown notification and nothing after it; before the kernel a write only in "DeSo boot" (the selector) or in the GPT (the firmware)). First the judge itself: made-up traces, good and bad (`trace-test`). Parts: 1 install, start without the stick, `/disk` kept, with a stick and with another disk connected, `desoupdate`; 2 refusals (the whole disk unchanged; read errors with QEMU's `blkdebug`); 3 a power loss at K1–K7, P1, P2 on an empty disk and over an installed system; 4 a killed installer, other writers, an installed system with overlapping partitions; 5 a command sent and not waited for (the blocks, the flush, the superblock, the second flush of a rename; a read; a controller that does not stop): the disk off, no command afterwards, its memory untouched, after the restart the old file or the new one and `desofs check` without errors; `halt` and `reboot` (everything written although one file system fails, one and two disks told, nothing after that, also with writers that go on: every write reported as saved is there; `halt` on the CPU with the clock and on the other one, then 15 s without a line; each way to restart alone); 6 the timer: the HPET has its interrupt, the PIT stands still (repaired), it never ticks (said, the start ends), it stops later (the keyboard does not wait for it); the edited line stays below the kernel's messages; 7 two namespaces, 4096 B blocks, the normal image from a stick (not one write). `--mutants`: `foreignpartition` (seen by the kernel's test and by the trace), `earlystate`, `otherdisk`, `overlap`, `keepstate`, `noclaim`, `lateio`, `openhalt`, `noshutdown`, `keepmaster`, `haltone` (`halt` stops its own CPU only), `hpetlegacy` (the HPET keeps the PIT's interrupt), `notickcheck` (nobody looks whether the timer ticks), `promptlost` (the edited line is not drawn again) |
| `recovery-test.sh` | RECOVERY TEST (docs/ARCHITECTURE.md "Recovery"): the build, stick, disk and starts of INSTALL TEST (`installlib.sh`); a disk installed by `desoinstall`, locked like a real SSD, with a file, a snapshot and a file only the snapshot has, is harmed (`installdisk.py harm`) and brought back. Parts: 1 `desoinstall --repair` with STATE, the slots, the selector, the FAT32 or its directories damaged – the disk starts nothing before, starts with its files after, "DeSo system" has the same SHA-256; 2 the versions said, a DeSoFS of a newer format, a stick whose kernel is not the running one; 3 refusals (the whole disk unchanged); 4 a power loss at K1–K7, P1, P2 of a repair; 5 the guide's order for a damaged superblock (mount, copy to the stick, check, repair), both damaged, a snapshot restored, every other way to the partition during a repair, a restore and a snapshot made or deleted, a kill and an error in them; the last two refused on a locked disk; 6 `/esp`. `--mutants`: `repairall` (a repair formats "DeSo system" too), `grantstays` (the writes of `desofs repair` stay given), `restorenoclaim` (a restore does not hold the partition), `snapnoclaim` (a snapshot made or deleted does not), `espopen` (`/esp` open to every program), `binopen` (`/bin` not sealed) |
| `installlib.sh` | sourced by `install-test.sh` and `recovery-test.sh`: the self-test build, the stick, one start of QEMU, the checks after it; a start without a line from DeSo OS in its first 60 s is ended as "stopped before DeSo OS" – a failure, not tried again (600 s is the limit of the others) |
| `installdisk.py` | the disks of INSTALL TEST: other systems' partitions, "DeSo boot", "DeSo system" and patterns in the gaps, with one thing wrong if asked (`make IMG [WHAT…]`), the SHA-256 of what must never change (`others IMG`), of one partition (`part`), damage to an installed disk (`harm IMG WHAT…`), a kernel file that says another version (`version`) |
| `pkg-test.sh` | PKG TEST (`docs/pkg/README.md`): the normal image holds nothing of the self-test image; witaj built with the SDK for 6 versions, `pkg/make-repo.py` signs the test repositories; eleven starts of QEMU (`./build.sh --selftest`) on one DeSoFS volume and one on another with `repo-stub.py` and `dns-stub.py` – phase `pkg b1` (part 1 on a fresh volume), `pkg b2` (desopkg killed at every crash point, the lock, the shell paused before exec while `gc` removes its program, damaged indexes and generations), `pkg p1`…`p4` (desopkg hangs at K2h, K6, K7h, K9, the kernel says POWER OFF and the script kills QEMU), `p5`…`p8` (the same at K7, K7h, K8, K9 of going back to the previous version), `pkg p9`, and `pkg b3` on a fresh volume (part 3: the previous version of a package from the disk – the server stopped, no index); `/bin/pkgtest` drives desopkg through init and the shell (`logs/test-pkg-b.log`).  `--mutants`: eight self-test builds with one check of desopkg off (`DESO_PKG_MUTANT`), each must fail the phase `pkg m` a normal build passes |
| `repo-stub.py` | the package repository of PKG TEST: HTTPS at tls.deso:58480 (test CA), control at 58481 (`/scenario?name=`, `/hits`, `/reset`); scenarios from `pkg/make-repo.py` (also `evil` – a package with a bad path – and `s50`…`s59`, the same index with higher serials) and transfer modes `long`, `short`, `badlen`, `redirect` |
| `iommu/` | IVRS HOST TEST: `ivrs-host.rs` – `kernel/iommu/ivrs.rs` compiled for this computer with IVRS tables built in the test (the QEMU shape, select / range / alias groups, one unit in IVHD 0x10 and 0x11, two units, 7 header and 6 length refusals, 5 broken ranges, 40000 random damages, readable reasons); `ivrs-host.sh` builds it into `build/ivrs-host/` and runs it; `qemu-phase.sh` – the short QEMU start shared by `iommu-modes.sh` and `iommu-mutants.sh` |
| `pkg/` | desopkg's formats on the host (PKG HOST TEST): `pkgfmt-host.rs` – `user/lib/pkgfmt.rs` compiled for this computer, `pkgfmt-host.sh` builds it and judges 3318 vectors of `tools/desopkg.py` (318 written by hand, 3000 random mutations) – the same verdict and reason id or FAIL – with every key file and signature of them also through `common/slotsig.rs`, the A/B start’s reader – and `pkgsolve-host.rs` (the dependency solver, 31 cases); `witaj/` – the test package (an SDK program), `make-repo.py` – the test repositories; `test-key.pem`, `other-key.pem` – **test keys only** (the self-test image trusts `deso-test-1`) |
| `mkdesofs.py` | DeSoFS in Python: the reference image for the kernel tests; `--format` = `tools/mkdesofs.py` (the production formatter) with a fixed uuid / time |
| `mkfat32.py` | the FAT32 image of the emulated USB stick |
| `mkgpt.py` | the writable test USB stick of USB WRITE TEST: GPT with an ESP (a marker in every sector – the test checks nothing in it changes) and a "DeSo system" partition, primary and backup GPT |
| `dns-stub.py`, `http-stub.py` | small DNS and HTTP servers on the host for the network tests and the soak |
| `udp-stub.py` | a UDP echo server on the host for NET TEST (`/bin/udptest`, nettest's address-change checks) and the soak: echo, 1472-byte answer, bursts, an answer from a foreign port, silence, a per-sender count |
| `ntp-stub.py` | 32 NTP servers on the host (one per port) for NTP TEST (`/bin/ntptest net`): correct, shifted, silent, Kiss-o'-Death, forged, late and malformed answers, servers in 1960 and 2040; checks every query byte for byte, counts packets (in all and per server) and repeated Transmit values |
| `http_pages.py` | the HTTP/1.1 answers both `http-stub.py` and `tls-stub.py` serve: chunked bodies, 1xx, 204 / 205 / 304, trailers, Connection, refused answers, the end after a whole answer |
| `tls-stub.py` | HTTPS servers on the host for TLS TEST (Python `ssl` = OpenSSL): good and bad certificates, TLS 1.2 only, no X25519, the framing pages, and men in the middle that change, replay, cut, join or re-key records with the server's keys or break the record with close_notify; port 58471 never answers a SYN (a dead server for nettime's NTS-KE limit) |
| `nts-server/` | a test server on the host in Rust on **rustls** and RustCrypto **aes-siv** (independent of DeSoTLS / DeSoCrypto) – built by `test.sh` (`cargo build`, its own `Cargo.lock`; the first build downloads its crates): the TLS exporter and ALPN for TLS TEST (58500–58502), 27 NTS-KE responses (58510–58536), 15 kinds of NTP-with-NTS answers (58540–58554, reached through NTS-KE at 58570–58584), counters at 58539; for NTS TEST 15 time servers – NTS-KE at 58600–58614 with a chosen certificate, NTP at 58630–58644 with a chosen time (the host's, shifted, or fixed) |
| `stubnet.py` | shared by the Python servers above: a busy port is retried for 5 s (our ports lie in Linux's range for outgoing ports, 32768–60999), and `$STUB_READY/<name>` tells `test.sh` that all ports are bound – QEMU starts only after all host servers (these five and `nts-server/`; in `soak.sh` its three) are listening, otherwise the script stops with exit code 3 and shows who holds the ports |
| `tls/` | the test certificates and keys of `tls-stub.py` and `nts-server/` (`gen-test-certs.py` makes them; `gen-nts-certs.py` the chain with intermediates of the time service's tests – `nts-root`, `nts-good`, `nts-intshort`; test keys only) |
| `qemu-hotplug.py` | plugs and unplugs USB devices during the test (QEMU monitor); the monitor's replies go to `logs/hotplug-monitor.log` |
