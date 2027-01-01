# DeSo OS Changelog

Format: newest on top. Dates in Central European time.

## v0.95.8 — 2027-01-01 (a sure start after a restart, a clean end)

Plan: `claude/V0958-PLAN.md` (T1–T3 yes). ABI 1.5, unchanged. DeSo OS was installed on a real SSD for the first time on this day, with v0.95.7: it starts from
it, its files survive a restart, the other system on the disk is untouched. Four things QEMU had not shown:

- **A start after a warm restart could stand still at "Initializing PS/2 controller + keyboard..."** – the first place that waits for a
  tick, in a `hlt` that nothing ends when the timer's interrupt does not come. Why it does not come there is not proven. Now the
  HPET's "legacy replacement", which takes the PIT's interrupt and was never looked at, is switched off; then the
  kernel waits for 3 real interrupts (not ticks: one interrupt may add several), repairs what it can, or says "The timer does not tick"
  with the state of the parts, before a disk is touched. The PS/2 waits end by the HPET, and by a number of turns should it stand still; the controller is asked every 50 us.
- **`reboot` is a cold reset** (`arch/x86_64/reset.rs`): port 0xCF9 with 0x0E, the firmware's reset register (ACPI FADT), the keyboard
  controller, a triple fault, one after another; before, only the last two. Elsewhere than on AMD the firmware's register goes first.
- **`halt` stops every processor.** Before, only its own: when that was CPU 0, the clock stood still and 10 s later the others filled the
  screen with a `[WATCHDOG]` report. The tests switched QEMU off after 1 s; now they listen for 15 s.
- **The shell's prompt stays below the kernel's messages**, with what was typed. Before, it was left above them and the cursor stood in an
  empty line until Enter.
- `desoinstall` without a disk: "if DeSo OS is there but does not start: ..." – the line is shown for every usable disk.
- IOMMU TEST takes a fault record without its address only where the script says that QEMU logs them so (review of v0.95.7); the judge of
  these records is tested itself.
- New mutants: `hpetlegacy`, `notickcheck`, `haltone`, `promptlost` (INSTALL TEST), `barefault` (IOMMU).
- Results (docs/RELEASE.md): INSTALL 107/107 and 14/14 mutants, RECOVERY 89/89 and 6/6, UPDATE 34/34 and 4/4, IOMMU mutants 8/8 (KVM), `test.sh` 52/52
  (TCG and KVM).

## v0.95.7 — 2027-01-01 (the tests on a newer QEMU and Rust)

A new computer for the tests: Linux Mint 27, QEMU 10.2.1, Rust 1.101. The kernel does the same as before. ABI 1.5, unchanged.

- **IOMMU TEST failed on QEMU 10.2: "isolated edu wrote into a frame outside its buffers".** From 10.2 on QEMU's AMD-Vi translates the DMA
  of a device only with its new option `dma-remap=on`; without it every transfer passes, whatever the tables say. `tests/iommu/device.sh`
  (new) turns it on where QEMU knows it, for every test with an IOMMU. An older QEMU gets the same arguments as before.
- That QEMU logs every IO_PAGE_FAULT with address 0 and as a read. The test takes such a record when the device is right; that the memory
  outside was not touched is checked as strictly as before.
- **The judge of QEMU's traces forgot a command once more** (review of v0.95.6): after a shutdown notification, or after a stop, a later
  stop set the count of commands back to zero. Now only the first stop does. `trace-test`: 34 made-up traces, 26 of them bad.
- `fetch_update` of the atomic types is `try_update` in newer Rust (17 warnings with 1.101): renamed. Needs Rust 1.95 or newer.
- **With KVM, QEMU 10.2.1 often stood still in the firmware**, before the first line of DeSo OS: 15 of 36 starts on the new computer. With
  `kernel-irqchip=split` (the PIC, the I/O APIC and the PIT in QEMU, not in KVM) 6 of 6 started, and so did 6 of 6 without KVM. Every script
  that starts QEMU with KVM uses it now, `run-qemu.sh` too; only `clock-mutants.sh` does not, its mutant shows only with the PIT of KVM.
- INSTALL TEST and RECOVERY TEST end a start that has not said a line from DeSo OS in 60 s ("stopped before DeSo OS") instead of waiting
  600 s. It is a failure, never tried again.
- **MEM TEST 6/6 had a race of its own:** a task that the scheduler let run late found the whole budget taken by the other three and held
  nothing. Now each of the four takes one block first and waits for the others; the rest they still take against each other.
- README, GUIDE: newer desktops mount a stick in `/run/media/$USER/`.
- Results (docs/RELEASE.md): INSTALL 98/98, RECOVERY 89/89 and IOMMU mutants 7/7 (KVM), `test.sh` 52/52 (TCG and KVM).

## v0.95.6 — 2026-12-30 (corrections from a review)

Review of v0.95.5 (f0a0f2e). ABI 1.5, unchanged.

- **An NVMe controller that fails while it is set up always loses its access to memory.** Before, an error found before the controller was
  started (registers that cannot be mapped, an unknown command set, a page size) left bus mastering on. New mutant `keepmaster`.
- **The judge of QEMU's traces had two blind spots** (`tests/installdisk.py trace`): everything before the kernel's first stop of a controller
  passed as the firmware's, also when the kernel never started, and commands between two shutdown notifications were forgotten. Now
  the kernel's start must be in the trace (or must not, where the start is to end before it), a write before it only in "DeSo boot" (the selector's mark
  of a trial) or in the partition table (the firmware repairs a damaged copy), a flush
  must come after the last write and before the first notification, and nothing after it. `trace-test` gives the judge 30 made-up
  traces, 23 of them bad; both tests begin with it.
- A comment in the driver about locked disks, from the time before grants.
- Results (docs/RELEASE.md): INSTALL 98/98 and 10/10 mutants, RECOVERY 89/89 and 6/6 mutants (KVM), `test.sh` 52/52 (TCG and KVM).

## v0.95.5 — 2026-12-30 (ready for a real NVMe disk)

Plan: `claude/V0955-PLAN-ver2.md` (Z1–Z3 yes). ABI 1.5, unchanged. QEMU only so far.

- **Writes to a real SSD are possible** – only to its "DeSo boot" and "DeSo system", in the five cases of docs/GUIDE.md, "Is my data safe?".
  The constant `REAL_NVME_GRANTS` is gone, and so is the tests' own way to lock QEMU's disk (`opt/deso/nvmelock`): the disk of the
  tests now says it is another maker's (`use-intel-id=on`) and goes the way of a real one.
- **A disk that does not answer in time is off until the next start** (`kernel/drivers/nvme.rs`, `give_up`). Before, the error came back but the
  command stayed with the controller, and the next operation used the same buffer, PRP list and queues: a late write could have
  sent new data to the old address, a late read could have changed the next one's data. Now the controller is stopped (at most CAP.TO,
  then bus mastering goes) and its memory is never touched again. The same for a controller that fails while it is set up.
- **`halt` and `reboot`** (`shell::close_down`): files closed first, then the disks, then the last sync, then every NVMe disk told that the power
  goes (CC.SHN). Before, a program could still be told "saved" after the last sync, and an SSD counted every end as an unsafe
  shutdown. The messages now reach the screen: `halt` and `reboot` never return, so their text was never shown.
- **`sync` goes through all file systems**, also after one that fails. Before, the rest were skipped.
- **`desofs snapshot create` and `delete` on an unmounted volume hold it** from the first look to the last write. Before, two at once could each
  write with its own map of free blocks. With only a snapshot view mounted they now say "unmount first".
- Tests: after every start of INSTALL TEST and RECOVERY TEST QEMU's own trace is read – which commands the disk got, for which
  namespace, every write inside the partition that step may write. New: commands not answered (each kind), `halt` and `reboot` with
  writers that go on, two namespaces, 4096 B blocks, the normal image; everybody at a volume while a snapshot is made or deleted. Four mutants:
  `snapnoclaim`, `lateio`, `openhalt`, `noshutdown`. Results
  (docs/RELEASE.md): TCG and KVM 52/52, INSTALL 97/97 and 9/9 mutants, RECOVERY 88/88 and 6/6, UPDATE 34/34 and 4/4, mem-mutants 19/19,
  fs-mutants 15/15, SDK 18/18, PKG 7/7.
- `desoinstall` asks for `ERASE` and `REPAIR`. Before, these two words were Polish, in a system that speaks English.
- Section comments in the changed files: one line instead of three.

## v0.95.4 — 2026-12-29 (recovery from the stick; /bin, /etc/services and /esp closed to programs)

Plan: `claude/V0954-PLAN-ver2.md` (O1–O3 yes). QEMU only, `REAL_NVME_GRANTS` stays off. **ABI 1.5** (one addition).

- **`desoinstall --repair <disk>`**: a disk that does not start any more gets its "DeSo boot" made anew from the stick – STATE, both slots, the
  selector, the FAT32. "DeSo system" gets no write at all. The disk's name, then `NAPRAW`. Takes the place of the planned `desoupdate
  --target`, which is gone from the program. New action `SYSCTL_INSTALL_REPAIR_CHECK` (23).
- **A kernel file says its version and build time** (`common/efiver.rs`, section `.dsver`, inside what is signed). A repair shows the stick's and
  the disk's, warns when the stick is older, and refuses when the DeSoFS has a format or a feature this kernel does not know. The file
  must be the build that is running, not only the same version – its checks are what was asked.
- **Files repaired from the stick on a locked disk**: `desofs repair … yes` and `snapshot restore … yes` get writes to "DeSo system" for that one
  operation, inside its claim. Before, both were refused there.
- **`desofs snapshot restore` holds its partition** from the first look to the last write, on every disk. Before, it looked once whether the volume
  was mounted: another process could mount or write it meanwhile. (`repair`, `check` and `format` always held it.)
- **All of `/bin` and `/etc/services` sealed**, files and directories (before: six programs). A manifest added to `/etc/services` counted once init had
  died and was started again.
- **`/esp` is read-only for every program** but the sealed `/bin/desoupdate` while its update runs, asked at every write;
  `SYSCTL_BOOT_UPDATE_BEGIN` / `END` only from that program. Before, any program could replace the A/B selector, which nobody checks.
- From the review of v0.95.3: "nothing found" says that only the start and the end were looked at; the copy of the old FAT32 boot sector is read
  back too; a FAT32 with unreadable directories refuses an installation (files of others cannot be ruled out).
- **`/disk` is the stick's when the system started from a stick** (`kernel/block/usbdisk.rs`, rule 0), also with a DeSoFS on the internal disk – there
  a copy goes before a repair. Before, no `/disk` at all then: the stick was read-only and there was nowhere to copy to. The internal
  volume never becomes `/disk` of such a start; a stick without a "DeSo system" gets none on that computer.
- `desofs repair` and `snapshot restore` without `yes` remind of a copy first. docs/GUIDE.md: "When DeSo OS does not start" – the
  selector has pointed there since v0.95.0, the chapter was missing.
- Tests: RECOVERY TEST (`tests/recovery-test.sh`, five mutants); INSTALL, UPDATE, SVC and CERT TEST for the new refusals; the harness of INSTALL
  TEST moved to `tests/installlib.sh`. Results (docs/RELEASE.md): TCG and KVM 52/52, RECOVERY 83/83 and 5/5 mutants, INSTALL 65/65 and 6/6, UPDATE
  34/34 and 4/4, mem-mutants 19/19, fs-mutants 15/15, SDK 18/18, PKG 7/7.

## v0.95.3 — 2026-12-25 (the installer: DeSo OS from the stick onto an internal disk)

Plan: `claude/V0953-PLAN-ver2.md` (I1–I3 yes). QEMU only – writing to real SSDs stays switched off (`REAL_NVME_GRANTS`). **ABI 1.4**
(additions only).

- **`desoinstall`** (`user/bin/desoinstall.rs`, `kernel/install.rs`): from the USB stick into two prepared partitions of an NVMe disk, "DeSo
  boot" and "DeSo system"; nothing else on the disk is written. Without an argument it lists the disks and changes nothing. Two
  questions, always: the disk's name, then `USUN`, after it said what is there now.
- **Three sysctl actions**: `SYSCTL_INSTALL_CHECK` / `BEGIN` / `END` (20–22), only for the process the kernel started from the sealed
  `/bin/desoinstall`. The old boot state is cleared before anything else is written, the valid one is written last: a power loss leaves the
  old system, the new one, or a disk that starts nothing.
- **An installed system has its `/disk`**: the "DeSo system" partition of the disk it started from, never another disk's, never a
  stick's. Before, `/disk` was only ever a whole disk or a stick's partition.
- **Writing to a locked NVMe disk** (`kernel/block/grants.rs`): at most its two DeSo partitions, after a strict check of the whole
  partition table (overlaps, impossible entries, GUIDs, both copies), each write checked by the partition and again by the
  driver.
- **Programs with rights are sealed**: `/bin/desoinstall`, `desoupdate`, `init`, `sh`, `services`, `netconfig`. Before, a program could replace
  `/bin/desoupdate` and the shell would have given the replacement the SYSCTL handle.
- **A claim covers the whole disk's writes too**: while a partition is claimed, a write to the disk it lies on is refused.
- **`make-usb.sh`** adds the selector and the signatures of selector and kernel (your key in `~/.deso-keys/`; without it the stick is made as
  before, without the installer). DSB always passes the GUID of the partition it started from.
- FAT32's formatter puts clusters on 4 KiB boundaries of the disk.
- Tests: INSTALL TEST (`tests/install-test.sh`, `tests/installdisk.py`, `kernel/tests/install.rs`) and six mutants.
- Results (2026-12-28): `tests/test.sh` 52/52 on TCG and KVM, INSTALL TEST 63/63 and 6/6 mutants, UPDATE TEST 34/34 and 4/4, memory mutants
  19/19, SDK 18/18, PKG 7/7 (docs/RELEASE.md).

## v0.95.2 — 2026-12-25 (BOOT_OK tried again, one rule for key files, desopkg keeps each package's previous version)

Plan: `claude/V0952-PLAN.md` (P1 dropped – nobody has an older version installed; P2, P3 yes). ABI 1.3, the A/B state's
format and the A/B rules unchanged.

- **init asks for BOOT_OK again after an error that may pass** (`user/services/init.rs`): no pipe, `ERROR_OUT_OF_MEMORY`
  or `ERROR_IO` – the next attempt no sooner than 10 s later, five in all; before every one the whole condition again
  (every service up 10 s, at least one, each answering its heartbeat). Any other refusal is final, as before. After the
  fifth one line: the start *may* not be confirmed and the next one *may* go back (a write can reach the disk and still
  report an error). Before, one passing error cost a good kernel its confirmation.
- **The A/B start reads key files by desopkg's rules** (`common/slotsig.rs`): the whole file first – the header, 0–16
  keys, valid and different ids, three fields, a point on the curve, `end`, nothing after it, the text rules – and one
  wrong line anywhere means no key counts. Before, the first line that began like the wanted key was enough. Still no
  allocation. The host test gives both readers every "keys" and "sig" vector (PKG HOST TEST 7/7). It found one more
  difference at once: a high-S signature of a slot passed the selector, desopkg refuses it – refused by both now
  (`tools/desopkg.py sign-efi` always made low-S ones).
- **desopkg keeps the version a package had before** (`user/bin/desopkg.rs`): `desopkg install <name>=<that version>` goes
  back to it from the disk – no server, no index, no time from the network needed. The generation names it (`previous=`,
  `previous_hash=`, docs/pkg/FORMAT.md 5), `gc` keeps its directory. Nothing is copied: the new generation points to
  the old directory, and the version left becomes the previous one, so forward again works the same way. One spare per
  package, whatever happens to other packages; `reinstall` keeps it, `remove` drops it.
  - The copy is checked whole before it is used: its `package` file by the hash in the generation, every file by size
    and SHA-256, nothing missing, nothing extra. Not whole = never used: a message, then the repository.
  - The rules are the same as for a download: dependencies (from the disk too, if that is where they are), "would
    break", conflicts, ABI, a program already in `/disk/bin`. Several packages, some from the disk and some downloaded:
    one new generation or none.
  - The question says "from the disk, no download"; `desopkg info` has the line `previous`.
- **Tests**: UPDATE TEST 34 checks (new steps `oklimit`, `okretry`), 4 mutants (new `okonce`: init asks once). PKG TEST 7
  checks: part 3 (`pkg b3`, a fresh volume), eight power losses (were four), mutants 8 (new `prevhash`: the copy not
  checked; `prevgc`: `gc` deletes it). Part 2's crash points of a download use 1.0.1 – 1.1.0 is on the disk by then.
  24 new vectors (generations, key files). All passed on the first run (docs/RELEASE.md); 455 tests in `tests/test.sh`.

## v0.95.1 — 2026-12-24 (A/B start: the review's fixes)

Plan: `claude/V0951-PLAN.md` (N1: these fixes are v0.95.1, so desopkg's kept version becomes v0.95.2, the installer
v0.95.3, recovery v0.95.4; N2: the selector checks signatures). The state's format, the A/B rules and ABI 1.3 unchanged.

- **The selector checks a slot's signature before every start** (`boot/dssel.rs`): `A.SIG` / `B.SIG` over the whole file,
  with the public keys built in (`build/boot-keys` = the keys desopkg trusts; a self-test build has only the test key).
  Missing or wrong = the slot does not start, the other one does if it is good. One implementation for the selector
  and `desoupdate`: `common/slotsig.rs` (no allocation; the file is hashed as a stream, no copy of it).
  It finds a damaged file; it does not stop someone who can write the partition (docs/SECURITY.md 3).
- **One action, one update at a time** (`kernel/bootab.rs`): a sleeping lock around every whole action (look at the
  owner, read the state, write it), so BOOT_OK and BOOT_UPDATE_BEGIN at once can no longer start from the same state
  and lose one write. An update belongs to the process that began it: a second BEGIN, and an END from anyone else, get
  `ERROR_ACCESS_DENIED`. It ends with END or with the process – in `exit_current`, after its files are closed, so after
  its last write. In memory only: after a power loss the next update begins as before.
- **BOOT_OK only when the services answer** (`user/services/init.rs`, `Beat::fresh`): besides 10 s without a restart, each
  running service needs a right heartbeat answer at most two periods old and no miss, and there must be a running
  service. Before, a service that hung at once passed: "running" after 10 s, found by the heartbeat only later.
  A confirmation comes a little later than before (the first question of the default heartbeat is asked after 10 s).
- **Two partitions with the start's GUID** (a cloned disk connected): neither is used – BOOT_OK and updates are refused.
  `/esp` of an A/B start is its own partition or nothing: before, `mount_esp` went on to any other EFI System partition.
- **The selector gives its memory back**: the file's buffer right after the firmware loaded it and on every way out, the
  load options and a loaded but not started program too.
- **`desoupdate`** reads the written file back piece by piece (64 KiB, no second copy of 14 MiB); the length must match
  too, a read error is a failure, never the end of the file.
- **Tests**: UPDATE TEST 30 checks (was 21): 8 BEGINs at once, a second desoupdate, one killed in the middle, BOOT_OK and
  BEGIN at once, a hung service, one changed byte in a slot, no signature file, a shorter / longer file and a read error
  at the read-back, a clone and a foreign ESP connected; mutants 3 (new `nobootsig`, `hungok`). SVC HOST TEST: the
  freshness rule and 3 more broken copies (18).
- **First UPDATE TEST run** 29/30: the kernel's part of `dup` passed, the comparison of the whole images did not. The
  writer is the firmware (OVMF without a variable store keeps "NvVars" on a FAT partition – confirmed: the second run found that file);
  the check now covers everything DeSo OS could write (`tools/mkab.py sum`: STATE, the slots, signatures, the
  selector, the partition table, all of DeSo system) and logs the names in the root of DeSo boot. Tests only. Second run 30/30.

## v0.95.0 — 2026-12-24 (A/B start: two kernel slots, a trial, confirmation by init, the way back)

Plan: `claude/V095-PLAN-ver3.md` (with the additions written into it on 24.12), decisions D1–D3 approved. QEMU only –
the installer (v0.95.2), recovery (v0.95.3) and the first installation on real hardware come later.

- **"DeSo boot"** layout (docs/ARCHITECTURE.md "A/B start"): `/EFI/BOOT/BOOTX64.EFI` = the new selector, `/EFI/DESO/A.EFI`
  and `B.EFI` = DSB with its kernel, `A.SIG` / `B.SIG`, `STATE` (8 KiB, two copies of 4096 B with CRC-32 and a
  generation – `common/bootstate.rs`, shared by the selector, the kernel and the tests; the same format in Python,
  `tools/mkab.py`). 512 MiB, FAT32 with 4 KiB clusters (FAT32 needs at least 65 525 clusters).
- **Selector** `boot/dssel.rs` (a second UEFI program of the same crate, `build/dssel.efi`): the rules of
  `bootstate::decide` – a trial runs once ("started" written and flushed first; a failed write starts the stable
  slot), a trial that never confirmed is rejected (bad), a fallback only onto a good slot, no valid copy or no good slot
  = recovery (a message, back to the firmware). It passes `DESOAB1 slot= gen= part=` in the load options; DSB reads
  them into BootInfo (`DSBOOT14`: `boot_slot`, `boot_generation`, `boot_partition`).
- **Kernel** `kernel/bootab.rs`: the start's slot, generation and partition kept; three sysctl actions (**ABI 1.3**):
  `SYSCTL_BOOT_OK` (17, init only: the trial becomes active – partition, generation and slot must match),
  `SYSCTL_BOOT_UPDATE_BEGIN` (18, the other slot "being written"), `SYSCTL_BOOT_UPDATE_END` (19, good, tried at the next
  start). The state is written sector by sector in place – never through the file system – after checking that each
  copy fills one 4 KiB block of the disk (`Fat32::data_place`), with a flush after each copy. `/esp` is the start's own
  partition on an A/B start (`fs::mount_esp`). GPT partitions carry their unique GUID (`block::partition_id`).
  `SYS_SYSCTL` may also answer `ERROR_IO` and `ERROR_NOT_SUPPORTED`. The three actions reserve 32 KiB at the heap gate.
- **init** confirms the start (`SYSCTL_BOOT_OK`) once every service it started has run 10 s without a restart; silent
  on a start that is not A/B.
- **`desoupdate <kernel.EFI> <kernel.SIG>`** (new program): signature (the package key store; the slot file's own
  domain line `DESO-EFI-SIGNATURE-V1` – `pkgfmt::verify_efi`, `tools/desopkg.py sign-efi`), BEGIN, the file written,
  flushed, read back (SHA-256), its signature, flushed, END. Only the shell gives it the SYSCTL handle. `--target`
  (repair another disk) comes with recovery.
- **ABI 1.3**: `abi/abi-1.3.lock`, generated files, `SYSTEM_ABI` (1, 3) in `tools/desopkg.py` and `user/lib/pkgfmt.rs`,
  the ABI note 1.3 (sdk-test), abigen's mutations moved to 1.3 / 1.4; docs/abi/README.md, docs/pkg/FORMAT.md.
- **UPDATE TEST** `tests/update-test.sh` (+ `kernel/tests/update.rs`, phase `update <step>`): 23 starts of QEMU from an
  A/B image, 21 checks – update, trial, BOOT_OK (refused outside init and with a wrong generation), a trial that never
  confirms rejected, a damaged signature, a read-back that differs, a power loss at each step S1–S5 of desoupdate, a torn
  copy, slots that cannot be loaded, recovery; `--mutants`: `noabfallback` (`DESO_BOOT_MUTANT`, build.sh) must be
  caught. The 454 tests of `tests/test.sh` unchanged.
- **Fix after the first UPDATE TEST run** (every A/B start panicked: "memory allocation of 8 bytes failed"):
  `bootab::init` runs before the heap exists and built the partition GUID as a `String` – it now prints it field by
  field. The test runs of `tests/test.sh` never saw it (DSB started directly, no A/B start). `tests/update-test.sh`
  stops a start at the first `PANIC` line (before: it waited the whole limit) and the limit is 240 s (was 600 s).
- **Second run** (19 of 23 failed: "the start's partition … is not here"): the kernel reads partition tables only on NVMe
  and USB disks, not on virtio-blk – the test disk is now NVMe (`-device nvme`), as on the real computer. The kernel
  unchanged.
- **Third run** (the disk seen, the state read; stopped by hand, every update step failed): the test's shell got the SYSCTL handle in slot 3, not 4
  (the kernel hands out root handles in a row – HW_ROOT first, as for init), so the shell never passed it to
  desoupdate; the test shell now gets HW_ROOT too. A power step whose desoupdate never reaches its stop point now ends
  the run with FAIL (before: it waited for a kill); a start that ends in recovery is stopped at once in every mode
  (before: the firmware's shell waited until the limit). The kernel itself unchanged.
- **Fourth run** (15/21; every power step failed): a process's captured output reaches the kernel only when it ends,
  so the test never saw "desoupdate: HANG" – desoupdate now also writes `/tmp/desoupdate-hang` at its stop point and
  the test waits for that file.
- **mem-mutants 18/19**: `doublerelease` failed MEM TEST 5/6 with "192 KiB still promised" instead of "given back twice"
  (underflow=4 in the same log – the double give-back was there; which check spoke first depended on timing). 5/6 now
  waits for the promises, checks the underflow counter first, then the promises. `tests/sdk-test.sh`: the window
  template's ABI note checked for 1.3 too (it still expected 1.2).
- Results: docs/RELEASE.md (UPDATE TEST 21/21, 454 tests on TCG and KVM).

## v0.94.7 — 2026-12-23 (self-test diagnostics: review fixes, bounded calls over 1 KiB)

Plan: `claude/V0947-PLAN.md`. Self-test builds only – the normal image unchanged; ABI 1.2, 454 tests.

**Review of v0.94.6:**
- `channel::drain_probe`: the largest batch is one value `cost << 8 | messages` raised by `fetch_max` (before: a load
  and two stores – two CPUs could lose the largest, or mix the cost of one batch with the count of another), and only
  the drop of the armed task records it (every channel close in the system called it).
- `heapacct::switch_log`: each place has a READY flag set last (Release); the report reads a place only with it set
  (Acquire) – never half an entry; skipped places are counted (`[MEM] switch / bounded log: N entries not complete`).
- IPC TEST 3/5: the heap the drop holds is read inside the first batch too (its messages off the queue, not yet
  freed), not only after it; both at most 1 KiB, both in the PASS line.

**Bounded calls over 1 KiB** (`heapacct::cross_log`, self-test builds): the first allocation that takes a bounded call
above 1 KiB, once per row (at most 16): row, what it held after, the allocation's size, the task, 12 kernel addresses
from the stack – `[MEM] bounded over 1 KiB:` lines in every run, printed by `test.sh`. A bounded call may hold up to
its quota while it runs (not a failure); the rule (control C) is about being switched out, which happens by chance –
`desofs_unmount` (4 224 B, v0.94.4) and `close` (4 096 B, v0.94.5) were seen once each. These lines say which
allocation it is; the fix follows from them. `desofs unmount` runs in every run already (dsfstest, memcal, soak).

First run (TCG 909 s / KVM 701 s 52/52, 454 PASS; mem-mutants 19/19): one line in both –
`SYS_sysctl:desofs_unmount held_b=4224 alloc_b=4096`, the stack `sys_sysctl → write_fd → PipeEnd::write →
finish_grow`: not the unmount itself but its text going to the output pipe, which takes a new 4 KiB page of its ring
(kept until read). Plan `claude/V0947-PLAN-ver2.md`: `heapgate::sysctl_need` – `sync` and `desofs unmount` reserve
16 KiB like the other actions that write text (`reboot` / `halt` stay bounded – they do not come back). ABI unchanged
(`SYS_SYSCTL` is `split`, `ERROR_OUT_OF_MEMORY` already listed): at a full heap both are refused before doing
anything, as `desofs mount` is. MEM TEST: `sync` is now in the gated list (refused at the full heap); the bounded
sysctl check is an unknown action (`ERROR_INVALID_ARGUMENT`, not the heap).

Second run (with the fix): TCG 913 s / KVM 699 s 52/52, 454 PASS, mem-mutants 19/19; no `[MEM] bounded over 1 KiB:`
line (RELEASE).

## v0.94.6 — 2026-12-23 (LOCK TEST 7/7 mode 4, closing a channel's queue)

Plan: `claude/V0946-PLAN-ver3.md`. ABI 1.2, the scheduler, `activity()` and the panic rule unchanged; 454 tests.

**LOCK TEST 7/7 mode 4** – two causes, both in the test (the verdicts were right):
- KVM, holder on CPU 0: it turned interrupts on before letting go; the PIT interrupt that came at once caught the
  ticks up (+701 at once, v0.94.2) and waited for the BKL – the waiter's window ending meanwhile saw "ran". Now the
  holder lets go with interrupts still off (modes 3 and 4) and turns them on after.
- TCG: the waiter printed its report for 712–797 ms; that window is too long to judge, the verdict stayed "ran" and the
  holder let go before the next full window. Now in mode 4 the holder does nothing until the waiter's own wait has
  judged it "stopped", at most 3 s (`spin::verdict_probe`, self-test builds: armed by the test with the lock's address
  and its own task – task, count := 0, last the address, all SeqCst; a "stopped" verdict of that lock in that task
  adds 1; disarmed after the wait). The PASS line gives the ms until "stopped" and how long the report printed.
- Mutant `lockstopnever` (the watch never says "stopped") in the new `tests/lock-mutants.sh` (control `LOOP=lock:3`,
  the mutant with `LOOP=lock:1`).

**Closing a channel end** (`ChanEnd::drop`, MEM TEST control C "bounded held off the CPU: SYS_close 4096 B" in the
first run of v0.94.5): the queue (at most 64 messages) was collected into one `Vec` – 64 × 56 B = 3 584 B, a 4 KiB
block, held while the messages were freed. Now in batches into an array on the stack (16 places, 896 B of stack, not
heap) while a batch's cost (data + `MSG_OVERHEAD`) stays within 512 B, a bigger message alone; freed outside the
queue lock as before; `kbuf::give`, `watch::take`, `len` and `chans` per batch. Test in IPC TEST 3/5: a full queue (64
messages of 16 B … 4 KiB, every fourth with the end of another channel) closed; right after the first batch
(`channel::drain_probe`, self-test builds: a read of the heapacct scope's `run`, nothing written) the drop holds at
most 1 KiB beyond what it had, with some messages left; channels, kbuf and the task's heap back. Decision while
coding (Dawid): 64 messages, not 200 (`QUEUE_MAX` = 64). With the old code the `Vec` alone is 3 584 B before anything is
freed – above the limit at that point (from the code; not run).

**Diagnostics** (`heapacct::on_switch_out`, self-test builds): the first 8 switches of a bounded call holding more
than 1 KiB – call, bytes, blocked / preempted, task, 6 return addresses – as `[MEM] switch over:` lines.
`desofs_unmount` (v0.94.4, 4 224 B) unchanged until those lines show its stack.

RELEASE limitations: what is mounted by itself (disk 0 and a stick's "DeSo system" partition) – the sentence said only
disk 0.

First run (TCG): 52/52 suites, but the BKL rule check failed – `chan-xfer` (a SpinLock) taken with and without the
BKL: the new IPC TEST 3/5 case sent messages carrying channel ends from a kernel task holding the BKL, while programs
send without it. The case now runs without the BKL (`bkl::unlocked`, as `chan_send` / `close` from programs). The
`[MEM] switch over` lines listed gated calls too (write, readdir, spawn – their ticket covers what they hold); they
now list only bounded calls, the rule of control C (`switch_over=0` in that run).

Second run: TCG 908 s / KVM 701 s 52/52, 454 PASS; `LOOP=lock:50` 50/50 on TCG and KVM; lock-mutants 1/1,
mem-mutants 19/19 (RELEASE).

## v0.94.5 — 2026-12-20 (`desofs check` in pieces, the 64 GiB decision)

Plan: `claude/V0945-PLAN-ver4.md` (D1–D8). ABI 1.2 and the DeSoFS format unchanged.

**Check in pieces** (`kernel/fs/desofs/check.rs`, `mod.rs`; ARCHITECTURE "`desofs check` in pieces"):
- `check(disk, progress)` and `walk_one` ask `progress(done, total) -> bool` every 256 blocks read (the walk with
  (0, 0), the data with the data blocks done and to do; a last call done = total); `false` → "stopped", nothing
  written; `repair` runs the same stoppable check before its one write.
- The whole check without the BKL (`bkl::unlocked`); `repair` writes its superblock with the BKL again. Lock audit
  (grep of `static`, `unsafe`, `crate::` in `check.rs`, `walk_one` / `Scan`): `Dev::open` / `Dev::read` – the block
  layer (per-disk lock, the list of disks); `is_mounted` / `MOUNTED` – atomics; maps, vectors, strings – the heap;
  `sha256`, `Superblock::parse`, `layout` – pure; `LIMIT_NODES` / `LIMIT_SHARED` – atomics (the only statics of
  `check.rs`); `Scan` – no statics; the progress sink – `write_fd` under `bkl::with`. Nothing outside this list.
- Every lack of memory in a check (its maps, the walk's maps) is "not enough memory for check", never damage; a data
  block that cannot be read is an ERROR line "read error" with block, disk block and path – the check goes on.
- `... N %` as it happens: `shell::sysctl` takes a sink, `sys_sysctl` writes each line to the caller's output handle;
  the kernel shell to the console.
- `desofs format` on a disk over 64 GiB says "formatted 64 GiB of N GiB (format 1 limit) - the rest of the disk is not
  used" (D3: the limit stays until 1.0 – FORMAT.md §9, RELEASE limitations).

**The disk claim** (`kernel/block/claimseq.rs`, new; `block/mod.rs`): a word `claim` per disk object; `block::claim`
under the disk's lock (with the count of mounted volumes: `exclusive_enter`), a `Claim` token (private fields, not
`Clone`, `Drop` gives back only its own number under the lock), `Claim::write` / `flush`; every write and flush of
the layer through `on_disk_w` → `write_enter` (the claim asked under the lock the write runs under) → `Busy`.
DeSoFS: `MOUNTED` per disk with `mount_enter` / `mount_leave`; check, repair and format claim the disk; refusals in
words (mount, snapshot mount, info, second check / repair / format). Write-path audit (every call that reaches
`BlockDevice::write` / `write_range` / `flush` / `flush_range`):
- through `on_disk_w`: `block::write` / `flush`, `write_as` / `flush_as`, `write_part` / `flush_part` (USB grants),
  a partition's writes and flushes into its parent, `Held::write` / `flush` (tests), `Claim::write` / `flush`,
  `block::write_owner` (tests);
- moved onto the layer: the kernel shell's raw `disk write` flush and two FAT32 flushes (were `with_device(.., d.flush())`);
- left on `with_device` – only drivers' own self-tests (NVMe read-only check, virtio-blk flush, USB lock tests);
  DESOFS TEST 38 c5 has a case for each path of the first list that a RAM disk can reach (the USB grant path is
  covered by the same `on_disk_w`).
- Mount ↔ check interleavings (SeqCst; the reads of the other word are RMWs, `fetch_add(0)`):

  | order | check | mount |
  |---|---|---|
  | claim < count read < count up < claim read | goes on | refused |
  | count up < claim read < claim < count read | refused | goes on |
  | the two overlap either way | refused | refused (retry works) |

  Never both go on; while the claim is held no write reaches the disk anyway.

**Ctrl+C** (`console.rs`): `INTERRUPTIBLE` (16 words `pid << 1 | stop`, CAS only), `LINE_READER` (CAS pid → 0 at the
process's exit), the kernel shell's task; `interrupt_foreground` – the top of the stack (its operation, else the
process asked to end), an empty stack – the line reader's operation, then the kernel shell's group, then its own
operation. Decision while coding (Dawid): the line reader is also recorded when `readkey` returns Enter – `sh` reads
keys with `readkey`, not `read(0)`. No free entry: the check says "Ctrl+C is not available now (too many
interruptible operations) - stop it with 'kill <pid>'"; `counters` → `interruptible_full`.

**Tests** (454): DESOFS TEST 38/38 "check in pieces" (`test_pieces.rs`: c1–c11, r1, i1–i6); FILE TEST 11/11
(`/bin/dsfstest checkkill`: a 128 MiB RAM disk, the child's check read line by line, killed in < 1 s, checked again);
CLOCK HOST TEST 7/7 (loom on `claimseq.rs` with a loom `Mutex` as the disk's lock – an owner, a mount, an ordinary
writer; two owners, one ending at once, a writer retrying; four broken copies caught). fs-mutants 13 → 15:
`checknostop` (DESOFS 38 c2), `checknoclaim` (c5). Found here before delivery: loom with plain loads reported a check
and a mount both going on (loom's SeqCst is acquire / release) – the reads became RMWs.

Checked here: kernel typecheck (normal, self-test, `checknostop`, `checknoclaim`, an nc mutant, `renamenoncommit`),
`dsfstest` typecheck, CLOCK HOST TEST 7/7 PASS.

First run (TCG 47/52): FILE TEST 11/11 PASS ("... 10 %" after 317 ms, killed 21 ms after kill). Two mistakes in DESOFS
TEST 38, fixed: c6 expected 1 in `files`, which counts the file in each superblock's tree (2); c5 removed its
partitioned RAM disk but not its partition – the partition kept the parent's number, the next disk with that number
(USB TEST's stick sdc) found it among its partitions and its FAT32 partition was "not mounted (no such disk)" → USB
TEST check 17. Not from this version: LOCK TEST 7/7 mode 4 (the known +688 tick step), SCREEN TEST mouse (the
computer in use), MEM TEST control C – `SYS_close` preempted holding 4 096 B (the same kind as v0.94.4's
`desofs_unmount`, open).
Second run (TCG 51/52): DESOFS TEST 38 refused its Ctrl+C cases – "the foreground stack is not empty" at that moment.
The cases now take the stack off (selftest `console::foreground_take` / `foreground_restore`), put back after them
what still lives, and name in the PASS line what was on it (to see whether it is a live process or an entry left
behind).
Third run: TCG 779 s / KVM 542 s 51/52 – only LOCK TEST 7/7 mode 4 (the known tick step, +410 / +701); DESOFS 38/38,
FILE 11/11, fs-mutants 15/15. On KVM the foreground stack held a dead process's entry ("7415 (gone)") before the
Ctrl+C cases – an entry left behind, which would keep Ctrl+C away from `sh` (step 2 needs an empty stack). Cause (from
the code): `push_foreground` / `remove_foreground` ran on several CPUs at once without excluding each other, and a
removal reads the whole stack and writes it back – two at once can bring back an entry just removed (a host model with
4 threads x 100 000 rounds: 2 and 4 runs of 10 left entries). Fixed: changes of the stack one at a time (`FG_CHANGE`, a
spin flag with interrupts off, nothing taken under it; the removal without allocating); the keyboard interrupt still
reads without it. Test: DESOFS TEST 38 i7 (4 tasks x 100 000 at once, the stack empty after; the same host model with
the flag: 0 of 10).

## v0.94.4 — 2026-12-20 (a progress line in the tests)

Plan: `claude/V0944-PLAN-ver6.md` (Dawid's idea: a line like apt's at the bottom of the terminal). Only scripts in
`tests/` – the kernel, the programs, the ABI and the number of tests (451) are unchanged.

- `tests/progress.sh` (new, sourced): `progress_init`, `progress_start LABEL PHASE LOG [new]`, `progress_stop`,
  `progress_save`. A loop in the background redraws one line every second (`\r` + clear to the end): the start, its
  ` PASS` lines (counted from the log's size when the start began, whole lines only – a line still being written
  counts at the next look, a line begun before the start is not this start's), the suite now running ("[X TEST]
  Starting"), the time; with an estimate a bar and "~N s" / "+N s over". The loop only reads; it ends on
  `progress_stop` or when the script is gone (`kill -0` every second).
- `progress_stop` is safe to call again and without a start, always returns 0; the scripts keep their QEMU code in
  their own variable before calling it. The exit codes do not change (checked: PASS, FAIL, SIGINT 130, SIGTERM 143).
- Estimates: `logs/progress-SCRIPT-ACCEL-SMPcpu.txt`, one line per start (`phase tests seconds`), written only after a
  full PASS – the old file read, only the starts of this run replaced, the rest kept, all of it to a `mktemp` file in
  `logs/` and `mv`; the save runs in a subshell, so any failure (no `mktemp`, no room, `mv` refused) is one line
  "note: …" and never another exit code; each run removes only its own temporary file. `LOOP=` runs keep a phase
  `loop` of their own.
- No line when the output is not a terminal, with `TERM=dumb`, `--verbose` / `-v` or `NO_PROGRESS=1`
  (`NO_PROGRESS=1` also saves no estimates: the inner `tests/test.sh` runs of `gui-mutants.sh` and
  `reliability-mutants.sh` use it – a run with a mutant is no estimate); a missing or broken `progress.sh` is
  replaced by empty functions – the tests run the same.
- After each start of `tests/test.sh` one line stays (Dawid's wish after the first run): `KVM 4 CPU  main start:
  PASS – 437 PASS lines, 612 s` – `progress_stop CODE [OK]` (OK 33, the soak 0): PASS, FAIL (code N), TIMEOUT
  (124) or "QEMU code N"; only where the progress line was shown, so a file or a pipe gets the old output exactly;
  `progress-check.sh` 3/5 checks it (PASS, FAIL, none with the line off).
- `tests/test.sh`: a line for the main start (`loop` in loop mode), audio without MSI, restart, USB restart, one stick
  1/2 and 2/2 (one log, each start counts only what it adds), the short soak (time only); `progress_stop` also in the
  EXIT trap (`keep_fail_logs`); `progress_save` on PASS.
- The seven mutant scripts (`fs`, `mem`, `iommu`, `clock`, `gui`, `audio`, `reliability`): "mutant k/N NAME" and the
  time (from the build on; in `gui` / `reliability` from the inner `tests/test.sh` run), an EXIT trap, estimates per
  mutant after all are caught.
- `tests/progress-check.sh` (new, by hand, not counted): 5 checks without QEMU – the count (this start only, whole
  lines, two starts on one log, a line begun before the start), `progress_stop` again / without a start, exit codes
  with and without the line plus nothing left in the background after SIGINT / SIGTERM, the estimates (other starts
  kept, `SMP=2` and `SMP=4` apart, a file that cannot be written only a note), no line off a terminal and `bash -n`.
  It found one mistake before the delivery: `progress_init` kept the previous configuration's estimates (now cleared).

Checked here: `tests/progress-check.sh` 5/5 PASS; the line under a pseudo-terminal (`script`) with and without an
estimate; `bash -n` of every changed script. Results (Dawid's machine): first run TCG 51/52 (MEM TEST control C,
`desofs_unmount` preempted holding 4 KiB) and KVM 51/52 (LOCK TEST 7/7 mode 4 – a +700 tick catch-up counted as
work); second run TCG 849 s / KVM 687 s 52/52, 451 PASS – RELEASE.

## v0.94.3 — 2026-12-20 (DeSoFS name and node cache, SPIN_REC under loom)

Plan: `claude/V0943-PLAN-ver5.md`. A path in DeSoFS was walked from the root every time: v0.94.2's `[RESULT-FS-PROF]`
counted 17.4 block accesses per operation for 1000 small files (stat + read), and every block-cache hit computes the
block's SHA-256 again (834 of 909 ms on TCG). The map's goal for this version: fewer than half the block accesses for a
small file.

**Name and node cache** (`kernel/fs/desofs/ncache.rs`, new; ARCHITECTURE "Name and node cache"):
- two tables per volume and per snapshot view: 256 nodes (number → the node's 256 bytes) and 256 names ((directory,
  name) → (node, type, directory block, entry offset)); `Tx::get_node` and every component of `Tx::lookup` ask them
  first, a miss walks the blocks as before; `entry_node`'s check runs on a hit too; no negative entries (D3);
- only the committed state: only `read_op` puts entries in (`Tx.reading`); a writing operation reads but never puts in,
  and its changes remove what they touch at once – `put_node(n)` node n (and the names of directory n when it is freed),
  `dir_insert` / `dir_remove` every name of that directory; `rescan`, `snapshot_restore`, `corrupt()` / `fail()` clear
  everything;
- 37 frames (18 for nodes, 19 for names) from the block caches' global budget (`cache::reserve` / `release`, now
  `pub(super)`), taken once per mount at the first lookup, under the volume's lock; refused – the volume runs without
  (`nc_off`); `Drop` returns frames and budget; no kernel heap per entry (D1);
- a 64-bit checksum per entry (FNV-1a + a final mix), checked on every hit – a mismatch drops the entry (`nc_bad`) (D2);
- lookup scans the 256 slots of a table, replacement Clock. **Changed from the plan with Dawid's consent:** the plan
  said hashing with chains in the same frames; the entries have no room for a chain (272 / 288 bytes used), so it would
  have cost a 38th frame or 2 KiB of heap in the `Volume`; 256 comparisons cost far less than one block's SHA-256, and
  the criterion counts block accesses;
- counters `nc_node_hits`, `nc_node_misses`, `nc_name_hits`, `nc_name_misses`, `nc_bad`, `nc_inval`, `nc_off` in
  `[RESULT-FS-PROF]` (`restart.rs`) and one line in `desofs info` (`shell.rs`; views skipped).

**Locks, checked again in the code (plan §2a / §2b):** every way to a mounted volume takes `FS_LOCK` for writing and then
the volume's `Mutex<T>` (`resolve*`, `fs::rename`, `with_mounted_desofs`, `with_desofs_at`, `mount_stats`, `sync_each`,
`sync_all`, `unmount*`); before the mount (`temp::after_mount`) and for `desofs` on an unmounted disk the `Volume` is a
local value. grep in `vol.rs`, `temp.rs`, `cache.rs`, `ncache.rs`, `mod.rs`: from `crate::fs` only types and the
lock-free helpers `try_push` and `split_parent` – nothing inside the volume takes `FS_LOCK`; the closures of DESOFS
TEST 37 passed to `with_desofs_at` call only methods of `v` (`nc_audit`, `snapshot_create`, `snapshot_delete`, …). No
`*mut Volume`, `*const Volume` or `static mut` with a volume. Order unchanged: `FS_LOCK` → the volume's mutex → the frame
allocator; the cache adds no edge.

**DESOFS TEST 37/37 "name and node cache"** (`test_ncache.rs`, new; `test.rs` 36 → 37 steps):
- m1 mirror: `verify` on (every hit also walks the blocks and compares – `verify_diff`), **5000** random operations with
  a fixed seed through the VFS on a RAM disk at `/nctest` against a model (stat, read, write, truncate, create, remove,
  rename over an existing file, a directory moved elsewhere, mkdir, rmdir, read_dir, stat through a file); every 1000
  a snapshot created and deleted and `nc_audit()` (every entry against the blocks); 0 differences, hits > 50 %. **Changed
  from the plan with Dawid's consent:** 5000 operations instead of 20 000 (TCG time);
- m2 a node number used again (file and directory); m3 failed operations audited on the same volume without a remount
  – `nc_test_abort(path)` (a lookup, a changed node, a second lookup in the same transaction, then an error and `abort`),
  a rename failing on a read error (`fail_read` on the big directory's pointer block + `cache.reject`) after it changed
  the target directory, a write whose commit fails (`fail_write`); `audit_clean` – none differ, the touched entries gone;
  m4 snapshot views and restore / delete (counts 0, 0); m5 a damaged cached node (`corrupt_node`) – `nc_bad` + 1, the
  right answer from the blocks; m6 no budget (`set_test_limit(used() + 64 KiB)`) – 2000 operations of m1 with the
  cache off; m7 the criterion – `/bench/sNNNN`, 1000 files on 2048 blocks, two fresh mounts with the same warm-up pass
  (cache off), then the measured pass (stat then read of each file) off and on: on × 2 < off, the heap rise with the
  cache ≤ without;
- self-test only in `vol.rs`: `nc_audit`, `nc_test_abort`, `block_accesses`, `NameCache.disabled` / `verify`.

**Mutants** (`build.sh`, `tests/fs-mutants.sh`, 10 → 13; each must fail with "[DESOFS TEST] FAIL: name and node cache:"):
`ncnodeinval` (`put_node` leaves the node), `ncnameinval` (`dir_insert` / `dir_remove` leave the names), `ncwriteinsert`
(a writing operation puts entries in too).

**SPIN_REC** (`kernel/sched/spinrec.rs`, new): the record of a CPU's last spin round (LOCK TEST 7 diagnostics, self-test
image) moved out of `spin.rs` – `SpinRec { seq, f: [AtomicU64; 4] }`, `write` / `read`, every operation SeqCst like the
clock's seqlock (before: Release / Acquire with Relaxed fields – loom showed a torn record under an even, equal number);
no `use` inside, included by `spin.rs` (`mod spinrec { include!(…) }`) and by `tests/clockhost`. **CLOCK HOST TEST 4 → 6
parts:** 5/6 `SpinRec` under loom (a writer with two writes, a reader – every consistent read from one write), 6/6 the
old protocol made by `tests/clockhost.sh` from the same file (6 replacements; a pattern that no longer matches is a
FAIL) must be caught. `tests/test.sh` counts `[0-9]/6`.

**CLOCK TEST** (`kernel/tests/lock.rs`, reviewer's remark on 7a24e8a): before the phase with interrupts off it checks
`interrupts::are_enabled()` (FAIL "CLOCK TEST entered with interrupts off", nothing turned off) and afterwards restores
the saved state instead of an unconditional `enable()`.

**ABI:** `heap_max` of `SYS_RENAME` and `SYS_RENAMEAT` 128 → 64 KiB (peak measured 29 KiB on TCG and KVM, v0.94.1, D2 of
that version); `docs/abi/SYSCALLS.md` and `kernel/userspace/abi_generated.rs` regenerated; `abigen --check` and
`--test` (36/36) pass.

**First run (TCG):** 51/52 – DESOFS TEST 31 (block cache global limit): "the volume holds 152064 B, the budget says
303616" – the difference is exactly the 37 frames of the name and node cache, which come from the same budget (D1) but
the test compared the budget with the block cache alone. The test now counts both (`NameCache::held_bytes`); the 300
KiB limit covers both caches. Code of the caches unchanged. **Second run:** TCG 851 s / KVM 688 s 52/52, 451 PASS;
`fs-mutants.sh` stopped at its control start – the start passed (DESOFS TEST 37/37), but the script still looked for
"DESOFS TEST 36/36" (missed when the step was added); now 37/37.
**fs-mutants, first run:** 10/13 – the three cache mutants were caught, but by earlier steps (`ncnodeinval` and
`ncnameinval` by DESOFS TEST 4 "files": a small write read back short, a removed file still readable; `ncwriteinsert`
by DESOFS TEST 36: "data block checksum does not match" in the cleanup), and the suite stops at its first failure, so
step 37 never ran. **Decided with Dawid:** both – in a kernel built with one of these three mutants DESOFS TEST 37
runs first (`test.rs`), so its own line shows that it catches the mutant; the other steps then run as usual and
`fs-mutants.sh` prints the first earlier step that also catches it ("also").

Tests: 52 suites, **451** (DESOFS 37/37, CLOCK HOST 6/6); fs-mutants 13. Checked here: kernel typecheck (self-test,
normal, the three new mutants and `dropflat`) 0 errors, 0 warnings; CLOCK HOST TEST 6/6 PASS (also with every
interleaving: 9 861 379 executions of the clock's seqlock, 230 562 of `SpinRec`); a host model of `ncache.rs` (200 000
random operations against a map) consistent. Results (Dawid's machine): TCG 851 s / KVM 688 s 52/52, 451 PASS;
fs-mutants 13/13, mem-mutants 19/19 (KVM) – RELEASE.

## v0.94.2 — 2026-12-19 (the system clock follows the HPET)

Plan: `claude/V0941-ZEGAR-PLAN-ver12.md`. On KVM NTP TEST case 4 failed in every run of v0.94.1 (the clock +21 … +31 s
ahead of the host's): `[RESULT-CLOCK]` showed the PIT ticks 32 s ahead of the HPET. Each PIT interrupt added at least
one tick, and a lead of the PIT over the HPET was remembered only down to −5 ms; QEMU/KVM delivers the PIT interrupts
lost during a stretch with interrupts off afterwards, one after another (its default "delay" policy) – after the
kernel had already made those ticks up from the HPET, each late interrupt counted once more. Confirmed before the fix:
v0.94.1 on KVM with `-global kvm-pit.lost_tick_policy=discard` – the ticks −469 ms from the HPET instead of +32 s,
NTP TEST PASS.

**The rule** (`kernel/time/mod.rs` `pit_tick_early`, before the BKL, CPU 0): the interrupt only triggers the update.
`target = TICKS_FIRST + HPET_TOTAL × HPET period (fs) × PIT frequency (mHz) / 10^18` in u128, from the start every
time (rounded down once – the error stays below one tick, never grows); `n = min(max(0, target − TICKS), 10 000)`;
`TICKS` changes only by `fetch_add(n)` here – the only place in the kernel that changes it (checked: no other
`TICKS.fetch_add` / store). An interrupt with nothing due adds 0. More than 10 000 due: 10 000 now, the rest in the next
interrupts (before: the rest above 10 000 was lost). `HPET_TOTAL` – the HPET counter widened to 64 bits by
`hpet_delta(last, now)` (a 64-bit counter: wrapping subtraction, a read "from the future" = 0; a 32-bit one: modulo
2^32). The start (first window on CPU 0 once SMP runs and the HPET works): `TICKS_FIRST` read from `TICKS`,
`HPET_FIRST` = `HPET_LAST` = the read, `HPET_TOTAL` = 0, `CLOCK_STARTED` = 1, the first target from that same
`TICKS_FIRST` – no tick added, no separate `fetch_add(1)`. Before the start (one CPU, no HPET): one tick per interrupt,
as before. `HPET_ACC_US` and its −5 ms floor are gone (only the mutant has them).

**The arithmetic and the seqlock** in a file of their own, `kernel/time/clockseq.rs` – no `use`, included by the kernel
and by the host test: `hpet_delta`, `target_ticks`, `step`, `update`, `tally`, `half_wrap_ms`, `wrap_risk`,
`hpet_us`, `ticks_us`, `ClockSeq` / `Snapshot`. The comparison state (`started`, `TICKS_FIRST`, `HPET_FIRST`,
`HPET_TOTAL`, `HPET_LAST`, the ticks after the update) is published by a seqlock with one writer – the PIT handler
(IF = 0) – and every operation SeqCst (the number and the fields, writer and reader): one total order, so a reader
whose two reads of the number are equal and even saw fields of one window only (the proof in the plan, §4).
`time::clock_snapshot()` – up to 1000 tries, then `CLOCK_SNAPSHOT_FAIL`; `snapshot_error_us` (ticks since the start
minus HPET since the start, both from one update), `snapshot_lag_us` (HPET now minus at the update). `ticks()` /
`uptime_ms()` unchanged.

**Counters:** `CAUGHT_UP` (ticks beyond one per interrupt, as before), `NO_ADVANCE` (interrupts that added none – a
diagnostic: high after a mask on KVM, not a measurement of the late delivery), `DEFERRED_IRQS` (interrupts the limit
cut – only when strictly more than 10 000 was due) and `DEFERRED_MAX` (the largest rest; no sum – one rest passes
through several interrupts), `HPET_WRAP_RISK` (a 32-bit HPET only: a gap of at least half a wrap period by CPU 0's
TSC – whole periods may be missing and cannot be recovered; a risk, not a measurement: the TSC is coarse; the first 4
gaps printed by `[CLOCK] a gap of about N ms on a 32-bit HPET – whole wrap periods (43 s each) may be missing from the
system time` at the end of the self-tests – not from the interrupt). `cpus` shows the error and the age of the last
update and the counters. `clock.rs`: `period_fs()`, `wide()`, `tsc()`.

**`[RESULT-CLOCK]`** from one snapshot: `pit_ms` / `hpet_ms` (both since the start, from the same update), `started`,
`no_advance`, `deferred_irqs`, `deferred_max`, `wrap_risk`, `snapshot_fail` added (the diagnostics of v0.94.1 read
`HPET_FIRST == 0` as "not started" – gone with the snapshot). The run **fails** (`[RESULT-CLOCK] FAIL: …`, via
`selftest::mark_failed` – no suite of its own, the suite count stays 52) when the ticks are more than 200 ms from the
HPET, `wrap_risk > 0` or `snapshot_fail > 0`. `test.sh` prints the FAIL line and the `[CLOCK]` wrap lines.

**LOCK TEST 9/9 – CLOCK TEST** (`kernel/tests/lock.rs` `clock_case`, LOCK TEST now 9 cases): twice 500 ms without PIT
interrupts on CPU 0 – first the PIT masked in the I/O APIC, then CPU 0 with interrupts off (the test's task gets onto
CPU 0 by sleeping 1 ms at a time – a woken task goes to CPU 0 when it is free – at most 2 s, else FAIL; the wait
without the BKL, polling TLB shootdowns). In each: the error `e` from a snapshot ≤ 5 ms before, 250 and 500 ms in,
1 ms after (even if no interrupt came yet), 10 and 300 ms after; the age of the last update ≥ 450 ms at 500 ms and
≤ 2 PIT periods + 5 ms at 10 and 300 ms after; a task (`t-clocksnap`) takes snapshots on the other CPUs the whole time
(at least 100 000; on CPU 0 it gives the CPU away – no pinning exists) – each within 5 ms and the tick count of the
update never going down. The line gives every moment's e and age, the snapshots, the worst |e|, the interrupts without
a tick and the ticks made up meanwhile. Skipped (PASS) with one CPU or no HPET. Why both (the first run of this
version, below): KVM drops the PIT ticks pending on a masked I/O APIC line (`no_advance=0` after the mask in the
"clock" phase – the mutant passed), so only interrupts off on CPU 0 – the real case – makes it deliver the lost
interrupts later; the mask stays for the catch-up itself.

**CLOCK HOST TEST** (new, before QEMU; `tests/clockhost.sh`, Cargo project `tests/clockhost` with its own
`Cargo.lock` and `loom` 0.7 – the first build downloads it, like `tests/nts-server`; `logs/test-clock.log`): 1/4 the
arithmetic (2000 jittered interrupts exact; a 10 s gap and 10 000 late interrupts – the count exact, only the ticks due
meanwhile added; a 60 s gap made up in 7 interrupts, the limit's counters equal to the test's own count; exactly 10 000
due is no cut; the extremes saturate, overflow checks on), 2/4 a 32-bit HPET (5 wraps, a 10 s gap across a wrap, the
risk from 21 474 ms, a 50 s gap losing exactly one period and flagged), 3/4 the seqlock under loom (a writer with two
windows, a reader – at most 3 preemptions, 6 148 executions; `CLOCKHOST_FULL=1` every interleaving, 9 861 379
executions, ~4 min – Dawid's choice: the bounded check in every run), 4/4 four broken copies made by the script from
the same file (no second read of the number, no odd check, Relaxed instead of SeqCst, the closing number before the
fields) – each must give "a snapshot from two windows"; a pattern not found is a FAIL. `test.sh`: `clock host: N/4` in
the summary, counted in the tests (448: 443 + LOCK TEST 9/9 + CLOCK HOST TEST 4/4).

**Mutant** `clockfloor` (`DESO_CLOCK_MUTANT`, `--cfg clock_mutant`; the old rule: at least one tick per interrupt, the
−5 ms floor) in a new `tests/clock-mutants.sh`: a control start (phase "clock" – only CLOCK TEST, then
`[RESULT-CLOCK]`) must PASS, the mutant must fail with `[CLOCK TEST] FAIL:`. KVM only (the script refuses TCG): TCG
does not deliver lost interrupts later, and the old rule counts right there.

**Found, not changed:** the self-test record of LOCK TEST 7's last spin round (`spin.rs` `SPIN_REC`) is a seqlock with
Release / Acquire and Relaxed fields – checked with the same loom model: a torn record under an even, equal number is
allowed by the memory model (not on x86 in practice). Diagnostics only; for a later version.

Decided while coding (Dawid): loom in `test.sh` with at most 3 preemptions (0.25 s), every interleaving on request.

**First run (CLOCK TEST with the I/O APIC mask only):** TCG 868 s and KVM 688 s **52/52, 448 tests PASS**, short soak
PASS both; NTP TEST PASS on KVM; `[RESULT-CLOCK]` TCG `pit_minus_hpet_ms=0` (no_advance 1 590), KVM −1 (no_advance
27 401, deferred_irqs 1, deferred_max 247 – the 10 s mask of LOCK TEST 6). `clock-mutants.sh` (KVM): control PASS,
**`clockfloor` not caught** – after the mask no late interrupt came (`no_advance=0`, `caught_up_ticks=500`). Dawid's
decision: CLOCK TEST gets the second case with interrupts off on CPU 0 (above), the mask stays.

**Second run (both cases):** `clock-mutants.sh` (KVM) control PASS, **`clockfloor` caught** ("if=0: after 1 ms: e =
7958 us"); TCG 881 s and KVM 689 s **52/52, 448 tests PASS**, short soak PASS both, NTP TEST PASS on KVM;
`[RESULT-CLOCK]` `pit_minus_hpet_ms=0` on both (KVM `no_advance=42848`).

Status: typecheck of the kernel (self-test, normal, the mutant) 0 errors / 0 warnings; CLOCK HOST TEST 4/4; TCG, KVM
and `clock-mutants.sh` PASS.

## v0.94.1 — 2026-12-19 (the cleanup with bounded memory, removing a large file without memory growing with it, a stronger mv test)

Plan: `claude/V0941-PLAN-ver11.md` (from the review of v0.94.0: the cleanup's walk kept every pending subdirectory's
full path – its memory grew with the tree; the `mv` test took any failure of `cp` as "no space"; and from the first
run of this version: removing a large file needed memory growing with the file).

**The walk** (`kernel/fs/desofs/temp.rs`) keeps one frame per directory level (the listing position to come back to
and the length of the path before the level) and one path buffer; it goes down into a directory as soon as it meets
it and comes back to the next entry's position (or the next page's after the last entry of a page). At most 64
levels below the root (`WALK_DEPTH`, 65 frames): a deeper directory is not opened and counts as one skipped subtree
(`too_deep`), with `[DESOFS] disk N: temporary-file cleanup skipped K subtrees deeper than 64 levels` at every mount
(read-only ones too – `temp::scan`) and in `desofs info`. A temporary file in such a subtree stays until removed or
moved up (documented in `FORMAT.md` §8, `docs/abi/README.md`, `SDK.md`, ARCHITECTURE).

**A batch** holds at most 32 paths and 32 KiB of heap blocks (`BATCH_BYTES`, counted with `alloc_cost` – the kernel's
allocator rounds up to a power of two up to 32 KiB). A batch heavier than 24 KiB (`READ_RESERVE`) is removed before
the next directory read. `removed` / `batches` count only committed batches (as before). A listing page is 16
entries (was 32). `temp::clean_by` – the cleanup with the removal passed in (the tests: "on paper", or recording the
batches).

**Memory of the walk, every buffer alive at once:** the path buffer 32 KiB, the batch at most 32 KiB, the page being
built (16 names and its vector) 6 KiB, frames and the batch's vector 3 KiB, and inside a directory read 12 KiB of
blocks (the directory block, the node-table block of an entry and a pointer block on the way to it) – 85 KiB
together, so the batch goes before a read when it is over 24 KiB: 77 KiB at most inside a read, 73 KiB outside
(`WALK_HEAP_MAX` = 80 KiB, measured). The path buffer and the frames live through the whole walk: a batch's
transaction comes on top of 67 KiB (removed before a read) or 73 KiB (a full batch).

**Removing a large file** (`kernel/fs/desofs/vol.rs`; MEM TEST's control C found `SYS_unlink` on DeSoFS needing
70 688 B for 8 MiB – the dropped list had 8 B per block, so the memory grew with the file, with no upper bound):
a committed subtree a transaction no longer uses (a removed file's data, what a truncation cuts off) is one entry
(`TreeDrop`: root pointer, level, leaf kind, the newest snapshot then, the blocks counted) in a second list next to
the single blocks. The walk at the removal only counts (the snapshot rule of `drop_block`); the count reaches
`used_delta` and the entry in one step after the whole walk – a read error on the way aborts the transaction with
nothing dropped. The next commit frees the entry by the same walk under the snapshot it recorded (a snapshot made
later never holds these blocks); a count that differs is `tree drop mismatch` (a panic in the test image). A read
error while freeing: what was freed stays free, the rest stays used until the next mount, which builds the block map
from the disk (`[DESOFS] disk N: K blocks of a dropped tree stay used until the next mount`, `tree_leaked`). Freeing
checks the map: a block already free is never counted twice (`double_free`; a panic in the test image). `rescan`
(snapshot deleted / restored) also clears the waiting subtrees. Entries per transaction: unlink 1, a cleanup batch
up to 32, a truncation up to 415 (~29 KiB; before: 8 B per cut block). Unchanged: on disk nothing, and which blocks
are free when. The freeing walk holds one pointer block per level (at most 20 KiB) in the call that commits next.
Known, out of scope: after a mount or a rescan the waiting blocks are still a flat list from the walk.

**DESOFS TEST 36** (no new line): f – 70 levels of 255-byte names (one subtree skipped, 65 frames), f2 – the same on
a read-only disk (counted, the warning kept), f3 – a second mount and the subtree's root (level 65) moved up; g – 300
subdirectories (at most 3 frames); h/i – the position to come back to after a batch committed below and after a
subdirectory ending a page; j – paths of 15 KiB in batches of 2, j2 – a write error at the 3rd batch's commit (2
batches counted, both files of the 3rd there after a new mount, whatever landed), j3 – no space for the 3rd batch
(exactly the filler's blocks come back, then the rest removed), j4 – the worst moment for the memory (a batch of
exactly 24 KiB while pages of 255-byte names are read 64 levels down); k – a removed file's blocks come back exactly
at the next commit, not before, on the volume and through the VFS; l – removing large files: l1 1 MiB and 8 MiB take
the same memory (within 4 KiB, at most 64 KiB – the quota of unlink, the block cache unchanged by reads), l2 snapshots (only the blocks
younger than the snapshot; a newer snapshot or the snapshot deleted before the next commit – rescan: free = the map =
a fresh walk, a new file over the freed blocks intact), l3 power loss at every write point of a removal and two
commits, l3b a read error while freeing (free again after the next mount and after rescan), l3c a read error in the
removal's walk (unlink and a batch of two aborted whole), l4 8 MiB through the VFS, l5 a block freed twice really
tried (the same block, the same subtree, a subtree's root also as a block) – counted once. Memory measured with
heapacct's peak (`rise`) on fresh copies of one image after the same warm-up of the block cache (unchanged during a
measurement, else "not clean"): A the walk and the batch "on paper" ≤ 80 KiB, B the largest batch's transaction
alone, C the whole ≤ max(A, 73 KiB) + B + 8 KiB (8 KiB: the budget for what the volume keeps between batches – the
lists of blocks the last commit dropped, free node numbers; the walk at the batch that made the peak ≤ 73 + 4 KiB; the
volume's lists flat across batches). Exact free-block counts are taken after the same commit
(one byte written again to an anchor file) with the layout under them checked (another live node in the removed
file's node-table block, the directory's blocks and the node table's depth unchanged) and with the COW balance of
every commit from the volume's counters: free after = free before − allocated + freed, freed = what the commit
before dropped, and a removal net exactly the file's blocks. New in `Volume` (self-test only): `file_blocks`,
`file_blocks_after`, `file_dspt`, `node_number`, `node_table_depth`, `dir_blocks`, `last_commit`, `newest_snap`,
`pending_trees_len`, `pending_tree_blocks`, `pending_free_len`, `pending_free_bad`, `map_free`, `walk_free`,
`is_free`, `test_pending_dup`, `expect_double_free`; counters `last_dropped`, `last_freed`, `double_free`,
`tree_leaked`; `test_crash`'s disk can report itself read-only and fail the reads of one block.

**FILE TEST 10 / renametest:** before `cp`, the test copies the 8 MiB file itself – the copy must end with exactly
`ERROR_NO_SPACE` after more than 0 and before 8 MiB, and again with exactly the same number of bytes after the partial
copy is removed (the anchor commit before each; the working directory's size, names and the size of the file the
same before both). renametest works in `<dir>/rt` and removes it whole; the kernel compares the main volume's free
blocks before and after (the same anchor commit, the root's entries and blocks and the node table checked) – they
must be equal.

`tests/fs-mutants.sh`: 10 mutants (`tmpnodepth` – no depth limit, caught by case f; `tmpbatchbytes` – no byte limit,
caught by case j; `dropflat` – a removed file's tree dropped block by block, caught by l1; `nofreeguard` – freeing
without the map check, caught by l5). Version 0.94.1. Tests: TCG 52/52 (443), KVM 51/52 (NTP TEST case 4 – the clock, v0.94.2), fs-mutants 10/10, mem-mutants 19/19 (docs/RELEASE.md).

rename / renameat heap (the review's question): the peak in the first run of this version was 29 KiB on TCG and KVM
(`rise`; `alloc_max` 273 / 272 KiB is the sum of all allocations of the call, not a need) – the quota stays 128 KiB
here, lowering it waits for this version's runs.

Found while coding (asked and decided, not in the plan):
- The commit before a free-block count is the anchor byte, not mkdir + rmdir of the plan: node numbers come back LIFO,
  so the directory would take the removed file's number, possibly in another node-table block.
- The node table's depth is checked under every exact count as well (it never shrinks).
- 80 KiB counted in allocator blocks: the plan's table counted bytes; with the allocator's powers of two the worst
  shape is about 80 KiB, so the page went from 32 to 16 entries and the worst moment is measured (j4); the batch
  limit counts heap blocks. `tx_blocks_max` left out of `Clean` (it read every batch's bound during the measured
  cleanups) – the largest batch's bound comes from measurement B.
- l1 / l4: the upper bound of a removal's memory is the quota of `SYS_UNLINK` (64 KiB), not the plan's 32 KiB – the
  second run measured `SYS_unlink` on DeSoFS at 33 KiB with the call's own overhead; the main condition (8 MiB within
  4 KiB of 1 MiB) unchanged.
- The plan's mutant `rescankeep` (rescan keeps the waiting subtrees) cannot be caught: the commit right before every
  rescan has already freed them and drops none of its own, so the list is always empty there. The clearing stays as a
  safeguard and l2 checks the list is empty; no mutant (10, not 11).

Second run (with the large-file part): TCG and KVM 51/52 – DESOFS 36 case j, measurement C 480 592 B: A, B and C ran
on test_crash's power-loss disk, which keeps every written sector in a heap map, so C counted 20 batches' disk
writes as the cleanup's heap. A, B and C now run on RAM-disk copies of the image (their writes take no heap). Control
C of MEM TEST passed: `SYS_unlink` on DeSoFS peak 33 KiB (was 70 688 B). fs-mutants: the control start failed on the
same line; mem-mutants 19/19.

Third run: TCG and KVM – case j, C 103 760 B over its limit 99 904 B (A 70 144 B, B 25 664 B). The diagnostic run
showed why: at the batch that made the peak the walk held 73 776 B (the table's 73 KiB for a full batch – more than A,
which the old condition C ≤ A + B + 4 KiB took as the walk's most) and that batch's transaction 29 984 B, 4.3 KiB more
than the same batch alone – the heap the volume keeps between batches (the lists of the last commit's dropped blocks,
free node numbers), which measurement B starts without. Decided (Dawid): C ≤ max(A, 73 KiB) + B + 8 KiB, the 8 KiB
being the budget for that volume state, the walk at the peak batch ≤ 73 + 4 KiB, A ≤ 80 KiB unchanged, and the dropped
lists must stay flat across batches (`Volume::state_heap` after each batch). The FAIL line gives the walk and the
transaction at the peak; the cases f–l all run even after one fails (their failures joined in one line). In that run
every other case passed on TCG, case l included. KVM also had NTP TEST case 4 (the clock 21 s ahead of the host's –
nothing of this version; to repeat).

Fourth run: TCG 52/52, 443 tests, short soak PASS; `fs-mutants.sh` 10/10. KVM 51/52 – NTP TEST case 4 again (the clock
29 s ahead of the host's; 21, 25, 29 s in three runs), while v0.94.0 from GitHub passed it on KVM on the same machine
right after (and failed LARGE TEST 5/11 once – a block with another's pattern, an open rare case of the large-block
area). Not explained yet – a guess from the code (KVM re-delivering PIT interrupts after CPU 0 ran with interrupts off,
each counted as a tick after HPET already caught up) is unconfirmed. Diagnostics (Dawid's "dawaj", outside the plan):
the `[RESULT-CLOCK]` line at the end of the self-tests (`rtc::clock_report`) – the uptime's tick count against HPET
since the first tick of both (`time::pit_vs_hpet_ms`), the ticks added for lost PIT interrupts, the longest gap and the
gaps over 2 ms, the wall clock without the time service's correction against the RTC read at that moment, the
correction and how many times the wall clock was set; `test.sh` prints it after `[RESULT-NTP]`. First KVM run with it:
PIT 528 067 ms against HPET 495 016 ms (+33 s), the wall clock 32 s ahead of the RTC, 43 310 ticks added for lost
interrupts, the longest gap 10 s (the clamp), 3 731 gaps over 2 ms, no correction – the uptime's tick count itself
runs ahead. Next diagnostic (Dawid's "dawaj"): the gap log keeps the 16 longest gaps of the boot (was the first 16)
with the suite running when each began; `[RESULT-CLOCK] gap …` lines (longest first: µs, start, suite, other
interrupts, where the probe NMI found CPU 0, kernel addresses on its stack), `test.sh` prints them.

Closing (Dawid's decision, variant A): v0.94.1 closes with KVM 51/52 – NTP TEST case 4 is the old clock error found
with `[RESULT-CLOCK]`: after a gap without PIT interrupts the ticks are caught up from HPET, then the hypervisor
re-delivers the missed interrupts and each counts once more (`HPET_ACC_US` absorbs only 5 ms); the longest gap 10 s in
LOCK TEST 6/7 (the PIT masked on purpose), ~30 ms gaps while CPU 0's PIT interrupt waits for the BKL in DeSoFS
operations. Fixed in v0.94.2 (plan `claude/V0941-ZEGAR-PLAN-ver11.md`); the name and node cache moves to v0.94.3. The
diagnostics stay.

First run of this version (before the large-file part): TCG 49/52, KVM 50/52 – case f3 was a plan error (moving level
66 left an empty level-65 directory, still a skipped subtree), MEM TEST control C caught `SYS_unlink` (above), LOCK
TEST 7/7 on TCG the known rare case.

## v0.94.0 — 2026-12-19 (rename for programs, write_atomic, the cleanup of temporary files)

Plan: `claude/V094-PLAN-ver4.md` (v0.94.0 of the three v0.94 releases; the name and node cache is v0.94.1, `desofs
check` in parts v0.94.2).

**Point 0 – the two-writer pipe test (FILE TEST 2/10).** Writer k's byte at position `seq` is now `k·128 + mix(seq)`
(two rounds of the MurmurHash3 finalizer, 7 bits), no longer `k·128 + seq % 128` – a swap of two 128-byte blocks of
one writer passed unnoticed before. The property is checked, not assumed: in the first 256 KiB of a stream no two
aligned blocks of 8, 16, …, 1024, 4096 B are equal (blocks sorted by a hash, neighbours compared byte by byte –
`pattern_pairs` in the line; a repeat would be a FAIL telling to change the constants), and a 64 KiB buffer with
128-byte blocks 3 and 7 swapped, one lost and one doubled is caught at the first byte that moved. pipetest: 27 → 29
checks.

**ABI 1.2** (`abi/abi.toml`, `abi/abi-1.2.lock` written by `abigen.py --new-lock`; the 1.0 and 1.1 locks unchanged):
- `SYS_RENAME` (65: `from`, `from_len`, `to`, `to_len`; a path call – refused in the file sandbox) and `SYS_RENAMEAT`
  (66: `from_dir`, `from`, `from_len`, `to_dir`, `to`, `to_len`; both handles `DIR` with `WRITE`; paths as `openat`)
  call `fs::rename` (DeSoFS: one transaction, an existing file replaced in it). Without the BKL, heap `gated` 128 KiB.
- **`ERROR_NOT_SUPPORTED` (-95)** – new: the file system cannot (FAT32, ramfs, two file systems). The plan had
  `ERROR_NOT_IMPLEMENTED` there; abigen's rule since ABI 1.0 keeps that code for reserved numbers only ("no such
  call"), so Dawid chose a new constant (2026-12-19). A program treats both alike: it falls back.
- The codes: `rename_error` maps `Unsupported` → `ERROR_NOT_SUPPORTED` and `Busy` → `ERROR_BUSY` for the two new calls
  only; `fs_error` is unchanged (the older calls keep `ERROR_IO` for those – their codes are in the locks). The full
  table (from `fs::rename` / `Volume::rename`, checked in the code): `docs/abi/README.md`.
- `order` of both calls = `FILE TEST: renametest` (not abiprobe: abiprobe runs on the RAM file system, where no rename
  succeeds – agreed with Dawid); abiprobe gets the probe "rename on ramfs: not supported" and the gate of `renameat`.
- `abigen.py`: the mutation "added as the next minor without its lock" moves to 1.3. `--check` (step 4) also compares
  the package format's `SYSTEM_ABI` in `tools/desopkg.py` and `user/lib/pkgfmt.rs` with `abi.toml`'s version (two copies
  written by hand; left at 1.1 they stopped the build – below); two new mutations; `--test` 36/36.
- The package format follows: `SYSTEM_ABI` = 1.2 in `user/lib/pkgfmt.rs` and `tools/desopkg.py` (programs built today
  carry the note 1.2 – with 1.1 there the build stopped at the vector "a real /bin program"). The two vectors "newer
  than the system" (manifest `abi`, the program's ABI note) and the solver's package `lib 2.0.0` of a newer ABI
  (`tests/pkg/pkgsolve-host.rs`) are now computed from `SYSTEM_ABI` (1.3), not written.
- Heap quotas after the first run (TCG and KVM, MEM TEST control C): `write_atomic_at` creates its temporary file with
  `openat` + `O_CREATE` on DeSoFS – a transaction, 25 696 B held, over the 16 KiB of `SYS_OPENAT`. `heap_max` of
  `SYS_OPENAT` and `SYS_MKDIRAT` 16 → 64 KiB, the same as `SYS_OPEN` / `SYS_MKDIR` (the same work, only the start of
  the path differs; `SYS_MKDIRAT`'s 64 KiB is taken from `SYS_MKDIR`, not measured). The heap fields are in no lock.
- `heapacct`'s list of calls over their quota (`OVER`, lock "heapacct over") is an `IrqSpinLock`: the first call over
  its quota without the BKL (`openat`) made it a lock taken with and without the BKL – `[LOCK]` FAIL in the same run.
- The package `witaj` (`tests/pkg/witaj/main.rs` – PKG TEST, `tests/repo-build-test.sh` and the real repository's
  `tools/deso-repo.sh build`) still said `extern crate libdeso`: the rename to desolib (v0.93.1) left it out, and no
  package build ran since – `pkg-test.sh` built 0 of 6 versions, `repo-build-test.sh` 0/12. Now `desolib`.
  `docs/pkg/FORMAT.md`: the system's ABI minor for `abi` is 2 (ABI 1.2).
- Kernel: `kernel/userspace/syscalls.rs` (numbers, `sys_rename`, `sys_renameat`, `rename_error`), `sysrights.rs` (the
  table has 67 numbers; `renameat` with two handle rows), `prof.rs` (names, 80 categories); generated files.
- The ABI note of programs is 1.2 (a 1.1 system refuses them with `ERROR_ABI`); `tests/sdk-test.sh` expects the 1.2
  note; programs for 1.0 and 1.1 run unchanged.

**desolib** (`sdk/desolib/src/fs.rs`): `rename`, `renameat` (in the file sandbox a relative `rename` goes through the
directory handle, like `open`), and **`write_atomic(path, data)`**, `write_atomic_at(dir, name, data)` and their
`_report` variants (`AtomicError { error, temp_left }`):
1. a temporary file `.~<16 hex>.dsotmp` in the target's directory (64 random bits from `getrandom`; an existing name →
   a new one, up to 4 tries – `stat` then `O_CREATE`, as the ABI has no exclusive create; agreed with Dawid);
2. all of the data written into it (64 KiB per call – several transactions, none visible under the target's name);
3. `rename` over the target – one transaction.
After an error the temporary file is removed as a best effort, and the result is always **the first error** – never
the removal's; `temp_left` = the removal failed too. Atomic on DeSoFS; on FAT32 / ramfs the rename gives
`ERROR_NOT_SUPPORTED`, the temporary file goes, the target is untouched – no silent fallback to a plain write (D5).
`errors.rs`: the text and name of `ERROR_NOT_SUPPORTED`.

**`mv`** (`user/bin/mv.rs`): `rename` first; copy + remove only on `ERROR_NOT_SUPPORTED` (or `ERROR_NOT_IMPLEMENTED` – a
system before 1.2); any other refusal is printed and nothing is copied. Directories are still refused, as before.

**The cleanup of temporary files** (new `kernel/fs/desofs/temp.rs`): the name pattern is reserved (`docs/desofs/FORMAT.md`
§8 – nothing in the format changes). `fs::mount_disk` and `desofs mount` call `temp::after_mount` before the volume goes
into the VFS: read-write – a walk over every directory (one listing page of 32 per level), every such file removed in
transactions of at most 32 (`Volume::remove_batch`: one `write_op`, its bound the sum of the removals' bounds),
`[DESOFS] disk N: removed K unfinished temporary files in B batches (M ms)`; a refused batch stops the cleanup with a
warning and the mount goes on; read-only – only counted. Resumable after a power loss (each batch is its own commit; no
state on disk). `desofs info` shows the count and the last cleanup (`temp::last`).

**Durability written down:** `docs/ARCHITECTURE.md` "What is on disk when a call returns" (DeSoFS / FAT32 / ramfs –
after a call, after a power loss, rename, write_atomic) and the same in `docs/abi/README.md`.

**Tests** (52 suites; 438 → **443** tests):
- DESOFS TEST 32 → 36 (new `kernel/fs/desofs/test_atomic.rs`; the kernel's copy of write_atomic on a `Volume`):
  33–35 a recorded write_atomic cut by `test_crash.rs`'s three modes (every write point and torn superblock; 12 random
  subsets per flush interval; a write or flush failing at each position) in six cases (target there or not, 0 B, 1 B,
  64 KiB + 1, 1 MiB, the temporary file in another directory); every image is mounted and cleaned as at boot and must
  hold, by its generation, the old contents (before the rename's commit; the temporary file removed exactly when it
  was committed) or the new ones, with exact counts and the rest unchanged. For 1 MiB the data commits are cut at their
  flushes only and the failures only in the rename's commit (time on TCG); every line gives its time in ms.
  35 also: the first error wins where the two differ (a full volume: NoSpace, and with a removal failing as Busy:
  NoSpace + temp_left). **Correction to the plan's table (§6a):** a failed commit answers `ReadOnly` (`Tx::fail` – the
  volume turned read-only), not an I/O error, so in mode 3 the first error is `ERROR_READ_ONLY` for a program – the
  same code the removal then gets; the test checks the failed step's own error and `temp_left = true`.
  36 the cleanup: 100 temporary files in 3 directories next to 6 look-alike names and a directory named like one – 4
  batches; power loss at every write point of the cleanup (the next mount removes exactly the rest); batches of 32
  where one transaction for all 100 would not fit; not even one batch fitting (stopped, the volume writable, all
  removed after space was freed); the kernel's own mount (`fs::mount_disk`).
- FILE TEST 9 → 10: new `/bin/renametest` (`user/tests/renametest.rs`) on three RAM disks with DeSoFS the kernel mounts
  for it – `/rntest` (16 MiB), `/rntest-ro` (read-only: a switchable RAM disk), `/rntest-small` (64 blocks: its reserve is
  16 blocks, so a rename – which may use the reserve – can run out of space; on a large volume it never does): every
  rename rule with its code, `renameat` across two handles, without `WRITE`, above a handle, with a file handle; a
  sandboxed child (`SYS_RENAME` refused, `renameat`, the library's relative `rename` and `write_atomic` through its
  handle); `write_atomic` new / replace / 0 B / 1 MiB / subdirectory / `_at`, refused on the RAM file system with no
  temporary file left, `ERROR_NO_SPACE` + `temp_left = false` on a full volume; `mv` of 8 MiB on a volume where `cp` of
  it fails for space (so the move cannot have copied – instead of timing the `mv` process), a rename of 8 MiB < 50 ms,
  `mv` from `/` (a copy), `mv` refused for another reason (nothing copied). FILE TEST in the first start has no `/disk`
  (disk 0 is empty until RESTART TEST part 1) – hence the RAM disks (agreed with Dawid).
- RESTART TEST: part 1 leaves `/disk/.~0123456789abcdef.dsotmp` and a look-alike (`…abcdeg…`); part 2's 2/7 checks the
  mount at start removed exactly that one file in one batch and kept the look-alike; `[RESULT-FS] tmp_clean_ms` – the
  cleanup's walk at the remount after the benchmark (1000+ files).
- abiprobe: "rename on ramfs: not supported" (both names unchanged).
- **`tests/fs-mutants.sh`** (new, `DESO_FS_MUTANT` in `build.sh`, `--cfg fs_mutant`): a control start and 6 mutants in
  a new phase "fs" (`opt/deso/phase` = "fs": ABI TEST, DESOFS TEST, FILE TEST alone) – `renamenoncommit`,
  `renametwocommits`, `tmpnoclean`, `tmpcleanall`, `renameatnoright`, `tmponebatch`. Deviation from the plan: the
  control start does not include RESTART TEST (it needs the host's NTS / TLS test servers); the mount path RESTART
  checks is in DESOFS TEST 36 (`fs::mount_disk`), and RESTART TEST still runs in `test.sh`.
- `kernel/fs/desofs/test_crash.rs`: the log's counters visible to `test_atomic.rs` (nothing else changed);
  `test_write::params` public (FILE TEST formats its RAM disks with it).

Docs: `docs/abi/README.md` (ABI 1.2, the rename table, durability), `docs/abi/SDK.md` (write_atomic, the note 1.2),
`docs/abi/SYSCALLS.md` (generated), `docs/ARCHITECTURE.md`, `docs/desofs/FORMAT.md` (the reserved names),
`docs/desofs/README.md`, `kernel/fs/desofs/README.md`, `sdk/README.md`, `docs/GUIDE.md`, `user/README.md`,
`tests/README.md`, `tools/README.md`, `docs/RELEASE.md`, README (0.94.0, 443 tests, ABI 1.2). Tests not run yet.

## v0.93.1 — 2026-12-18 (the program library is `desolib`)

The program library is renamed `libdeso` → **`desolib`** (like `desogui`, `desocrypto`, `desotls`, `desofs`). Name and
paths only – no function, ABI number, argument, right, constant or lock changed; the ABI note of the programs is the
same (it holds "DeSo" and the ABI version, not the library's name).
- `sdk/libdeso/` → `sdk/desolib/`; the crate `desolib`, built to `build/user/libdesolib.rlib` (Rust names a library
  file `lib<crate>.rlib`; the dependency search of `desogui` finds it by that name).
- Programs: `extern crate desolib;` and `use desolib as deso;` – the `deso` alias stays, so the rest of each program is
  unchanged.
- `build.sh`, `sdk/deso-build.sh` (the outside SDK builds into `.desolib/`), `tests/sdk-test.sh`, `tools/abigen.py`
  (the generated `sdk/desolib/src/abi.rs`; `--test` 34/34), the comment in line 2 of `abi/abi.toml` (in no lock),
  STARTUP TEST's lines 1/3 and 2/3 (they name the library), docs.
- Unchanged on purpose: `sdk/compat/abi-1.0/` – the frozen SDK of ABI 1.0 keeps its library's name of that time,
  `libdeso` (its lock, COMPAT TEST); older CHANGELOG / RELEASE entries keep the old name.

## v0.93.0 — 2026-12-18 (kernel directories by subsystem)

Files moved and paths changed – nothing else: no logic, ABI numbers / arguments / rights / constants, program names,
messages or test count changed.

| old path | new path |
|---|---|
| `kernel/user/` (processes, syscalls, IPC – 22 files incl. `stress.rs`, `soak.rs`) | `kernel/userspace/` |
| `kernel/user/test.rs` | `kernel/tests/user.rs` |
| `kernel/user/test_<name>.rs` (33 files) | `kernel/tests/<name>.rs` |
| `kernel/user/test_soak.rs` | `kernel/tests/soak_run.rs` |
| `kernel/block.rs` | `kernel/block/mod.rs` |
| `kernel/gpt.rs` | `kernel/block/gpt.rs` |
| `kernel/user/ublk.rs`, `kernel/user/usbdisk.rs` | `kernel/block/ublk.rs`, `kernel/block/usbdisk.rs` |
| `kernel/time.rs` | `kernel/time/mod.rs` |
| `kernel/time_lkg.rs` | `kernel/time/lkg.rs` |

In code: `crate::user::` → `crate::userspace::`, `crate::time_lkg::` → `crate::time::lkg::`, `crate::gpt::` →
`crate::block::gpt::`, `crate::user::{ublk, usbdisk}` → `crate::block::…`; the test suites are re-exported from
`kernel/tests/mod.rs` under their old names (`crate::tests::files_self_test` …).
- **`kernel/tests/`** – whole-system self-tests only (`#[cfg(selftest)] mod tests;`). A test of one subsystem stays
  next to its code (`fs/desofs/test_*.rs`, `sched/test.rs`, LARGE TEST, the IOMMU tests) – `kernel/README.md`.
- **`kernel/block/`** – everything the kernel sees as a disk or a partition; the USB protocol stays in usbd.
- The tests were child modules of `user` and got its private imports through `use super::*`; each now imports what it
  uses directly (`crate::serial_println`, `crate::sched` …). `without_interrupts` is no longer imported in
  `userspace/mod.rs` (it was there only for the tests).
- Visibility: 6 items from `pub(super)` to `pub(crate)`, each for one test, nothing else:

  | item | file | needed by |
  |---|---|---|
  | `sys_kill` | `userspace/syscalls.rs` | `tests/init.rs` – `kill(init)` refused |
  | `exec_error` | `userspace/syscalls.rs` | `tests/abi.rs` – the error code of a program built for a newer ABI |
  | `free_mount_point` | `block/ublk.rs` | `tests/usbdisk.rs` – filling every free `/usbN` |
  | `Shared::note_ro_fail` | `block/ublk.rs` | `tests/usbdisk.rs` – counted mount failures |
  | `Shared::ro_mounts` | `block/ublk.rs` | `tests/usbdisk.rs` – the user's `desofs unmount` |
  | `Shared::ro_mount_of` | `block/ublk.rs` | `tests/usbdisk.rs` – the record after an unmount |
- `abi/abi.toml`: only the `kernel = "…"` fields (96, the Rust path of each entry – not part of any lock) and two
  header comments; `tools/abigen.py` the same paths. `abigen.py --check`: locks 1.0 and 1.1 OK, generated files =
  the tree (`docs/abi/SYSCALLS.md`, `sdk/desolib/src/abi.rs` byte for byte unchanged); `--test` 34/34 mutations
  caught. `sdk/compat/abi-1.0` unchanged (its comments keep the old paths).
- Paths in comments and current docs updated; older CHANGELOG / RELEASE entries keep the paths of their time.
  `[LOCK]` / panic lines show the new file paths (`file!()`); the `[LKG TEST] Starting …` text is unchanged.
- LOCK TEST (`try_lock_for`) checks the holder's file by its new name (`tests/lock.rs`, was `test_lock`) – the one
  test that compared a file path.
- Checked before delivery: both builds and the 40 mutant builds compile; every function of the test files (326) and
  every suite call are the same before and after.

## v0.92.16 — 2026-12-18 (the pipe's lock follows the BKL rule)

- **`pipe`** was the last plain spinlock taken with and without the BKL (v0.92.14 left it as a known risk: the same
  deadlock as `iommu units`, rarely). Now an `IrqSpinLock`, and so that interrupts are off only briefly:
  - the bytes are a fixed ring of 18 chunks of 4 KiB (`Box<[u8; 4096]>`, data `[start..end]`): written only at the
    end of the last chunk, read only from the start of the first; 16 full + a partly read first + a partly written
    last = 18 for 64 KiB; space freed at the start of a partly read chunk is used again only when the chunk is empty;
    the only chunk, once read empty, stays and is written again;
  - chunks are made (`try_reserve_exact`) and freed outside the lock; under it at most 4 KiB is copied and a chunk
    put in or taken out of a fixed slot – nothing allocated, freed or grown, by the types (fixed-size arrays), not by
    assertions;
  - `write`: a chunk prepared outside the lock if the last one looks full; under the lock the state is looked at
    again – into the last chunk's room, or the prepared chunk into a free slot; if another writer filled the last
    chunk meanwhile, the round is repeated with a new chunk; a prepared chunk not needed is freed outside the lock.
    The `kbuf` budget is taken for exactly the bytes copied, under the lock before the ring changes; a refusal changes
    nothing;
  - `read`: chunk by chunk (at most 4 KiB under the lock each time), copied only into room the result already has;
    the result grows (`try_reserve_exact`, saturating sizes) outside the lock; returns all there is up to `max`, as
    before; two readers of one pipe can now interleave per chunk (there is no order between two readers, as before).
- The check's list of known locks is empty – a pipe breaking the rule fails the run.
- pipetest: one 64 KiB write and one read of all of it; writes of 1 / 100 / 5000 B between 3000 B reads (chunk
  edges); a full pipe in 77 B writes takes exactly 64 KiB; the only chunk used again; two writers on one pipe (1 MiB
  each, first in 1 – 100 B writes on the same last chunk, then 1 – 6000 B with a slow reader – each writer's bytes
  whole and in order); 8 MiB to a sink – `pipe_kbs` (informational). FILE TEST 2/9 checks the `kbuf` budget comes
  back and shows how often a prepared chunk went unused and a round was repeated (the two writers' race).

## v0.92.15 — 2026-12-15 (LOCK TEST diagnosis: only judged windows recorded)

After the review of the v0.92.14 commit. Diagnosis only (self-test builds) – no verdict changes.
- `spin::wait_windows` (v0.92.12) recorded an entry whenever the window's start changed – also after a restart, a
  change of holder or a stretched window: the tick and spin increases could then belong to two CPUs and the verdict
  to the window before. `Watch::step` now says whether it judged a window; an entry is written only then, with the
  same first holder at the window's start and end, its increases taken from that window's own start.
- The review's other point – the `[LOCK] taken with and without the BKL` line printed from inside `SpinLock::lock` –
  stays: the console is a leaf (level 255, nothing taken under it), the same CPU may take it again, and it waits at
  most 20 ms (`OUT_WAIT_US`) before writing anyway; the deadlock reports have always printed from the wait loop.

## v0.92.14 — 2026-12-15 (deadlock BKL ↔ `iommu units`; the BKL rule for spinlocks checked)

- v0.92.13 tests: TCG 770 s – **52/52 suites, 437 tests PASS**, short soak PASS; `mem-mutants.sh` (KVM) 19/19;
  `LOOP=lock:20` (KVM) 20/20. KVM full run: a panic `spinlock 'iommu units': deadlock` during SCREEN TEST.
- **The deadlock:** CPU 0 held `iommu units` in `amdvi::detach` (`DevClaim::drop`, without the BKL, IF = 1); a device
  interrupt came, and `exceptions.rs` takes the BKL for it before it marks "in an interrupt"; the BKL was held by
  CPU 1 in a syscall (`dma_alloc` → `amdvi::map`), which waited for `iommu units`. CPU 0 waited with IF = 0, so the
  PIT clock stopped (the watchdog's "clock stuck"). It broke a rule ARCHITECTURE already had – a lock taken with and
  without the BKL must be an `IrqSpinLock` – and is old (since the IOMMU, v0.90); nothing of v0.92.13 is on its path.
- **Fixed:** `iommu units` is an `IrqSpinLock`, and so is `iommu domain ids` (taken in `attach` with the BKL and in
  `detach` after `iommu units` is let go, without it – the same deadlock one lock further). Nothing under them waits
  for an interrupt (COMPLETION_WAIT stores to memory; time limits from HPET / TSC); worst case 1 s with IF = 0.
- **The rule checked** (self-test builds, plain `SpinLock` only – not `RwSpinLock`, `KMutex` / `KRwLock`, and only
  on the paths a run takes: N = 0 does not prove every kernel lock safe): each take records with the BKL / without it
  with IF = 1 and the first site; a lock with both is reported once per name (each channel, pipe, device has its own
  lock) – `[LOCK] taken with and without the BKL: 'NAME' (with at …, without at …)`; at the end `[LOCK] mixed BKL
  locks: N (kernel), K (known: pipe), M (tests)`, N > 0 fails the run with the names. Atomics only (site by
  compare-exchange, then `fetch_or(AcqRel)` on one word – the CPU setting the second bit sees the other site).
- **The first run of the check** found 7 more kernel lock kinds breaking the rule (TCG and KVM otherwise 52/52):

  | Lock | With / without the BKL | Now |
  |---|---|---|
  | `channel` (each channel) | channel.rs send, receive | `IrqSpinLock` – a message moved in / out of the queue |
  | `channel watch` | channel.rs (self-test table) | `IrqSpinLock` |
  | `iommu seen ids` | iommu/mod.rs claim / release | `IrqSpinLock` |
  | `dcp-audit` | dcp.rs refusal log | `IrqSpinLock` |
  | `block list` | block.rs lookups | `IrqSpinLock` |
  | `dma-buffers` (each device) | device.rs `dma_alloc` / claim end | `IrqSpinLock`, and the buffer made and zeroed **outside** it |
  | `pipe` (each pipe) | pipe.rs read / write | **unchanged – a known risk** (below) |

- `dma_alloc` in three steps: 1. under the lock the DMA decision and the room in the device's 16 MiB limit,
  reserved; 2. without it the frames and their zeroing (up to 2 MiB); a failure gives the reservation back; 3. under it
  the buffer on the list and mapped (a failed mapping keeps it on the list, as before – freed after the confirmed
  stop). Two calls at once cannot pass the limit; the claim cannot end meanwhile (the caller holds it).
- **`pipe` – known, not fixed:** the pipe's lock is still taken with and without the BKL – it can deadlock the same
  way (rarely). Copying up to 64 KiB with interrupts off needs a decision of its own; the check reports it as
  `[LOCK] known, not fixed: 'pipe' …` and it does not fail the run. `docs/RELEASE.md`, "Current limitations".
- LOCK TEST 8/8 (new): a test lock with and without the BKL (IF = 1) – one report, counted as a test lock only; with
  IF = 0 only, or with the BKL only – none; the locks are made anew each run (`LOOP=lock:N`). The LOCK TEST lines
  say /8.
- IOMMU TEST 5/13: `dma_alloc` with the BKL, the claim's end without it (the KVM path). IOMMU TEST 9/13: a second
  task takes 4 KiB buffers of the same claim while the test's own `dma_alloc` fails half-way (`MAP_FAIL_TASK` – only
  the test's task): list, limit counter and mapped pages agree, nothing left after the stop.
- `tests/iommu-mutants.sh`: mutant `unitsplain` (the plain lock again – caught by the check), 7 mutants.
- 52 suites, 438 tests.

## v0.92.13 — 2026-12-15 (one budget counter for the heap and the large blocks; LOCK TEST diagnosis fixed)

After the review of v0.92.12. The last change of v0.92.

- **One budget.** The 64 MiB limit of the heap and the large-block area together was two checks: the heap checked
  `used + large::used()` under `HEAP_LOCK` and raised `used` later, the area reserved its bytes first and then read
  `heap_used()` – both could pass at the same moment and go past 64 MiB by one allocation (seen only in the code; no
  memory was corrupted – the area has its own addresses and the kernel keeps 8 MiB). Now one atomic, `heap::BUDGET`:
  - `budget_take(bytes)` – compare-exchange loop, `false` when `bytes > 64 MiB − now` (no overflow); the counter
    never goes above 64 MiB, not even for a moment; `BUDGET_PEAK` keeps the largest value;
  - `budget_give(bytes)` – a give-back below zero is undone, counted (`BUDGET_UNDERFLOW`) and a panic in self-test
    builds;
  - order: take → resources → the pointer to the caller; at free: the resources back → give;
  - the heap: `Heap::allocate` takes before it looks for a block (the old body is now `allocate_room`), gives back
    if there is none, and `deallocate` gives back after the block is on the free list; the area: `try_alloc` takes
    instead of the old check (`heap_used` removed), the end of `release` gives back (after the shootdown, the frames
    and the range – the rollback comes there too). `heap::USED` and `large::USED` stay as measurements;
  - `[MEM] budget: N KiB now, peak P KiB of 65536 KiB, U given back below zero`.

  Every path, one take → one give (checked in the code before delivery):

  | Path | take | give |
  |---|---|---|
  | area: size 0 or alignment above 2 MiB | – (returns before) | – |
  | area: budget refused | failed | – (nothing taken) |
  | area: no range / no table entry (`placed` = Err) | yes | in that branch |
  | area: no frame or mapping failed after k pages | yes | `release` (rollback) |
  | area: success, later freed | yes | `release` (free) |
  | heap: budget refused | failed | – (report, null) |
  | heap: no block (list and growing failed) | yes | right after `allocate_room` |
  | heap: success, later freed (also after a CPU list) | yes | end of `deallocate` |

  A block waiting in a CPU list is still counted (as in `used`): it is given back when the heap takes it as free.
- **MEM TEST 6/6** (new): 4 tasks at once – two take 128 KiB blocks from the heap, two 256 KiB blocks from the area –
  while the whole budget is below the gate's line (`GATE_LINE`, not to the refusal: the kernel's own allocations need
  the rest), at most 32 MiB each, then hold them; 3 rounds. Checked: the budget at the line (at most 512 KiB short)
  and every task holding a block; `BUDGET = heap::USED + large::USED` with a stable read (budget → heap → large →
  budget, both budgets equal, up to 10 tries 1 ms apart; "no stable read" is a failure, not a pass); the peak ≤ 64 MiB;
  the budget back – below where it was + 128 KiB (the smallest block of the part: a block not given back stays above;
  not equal – the rest of the kernel frees its own memory meanwhile, the first runs ended 528 B and 9216 B lower); no
  give-back below zero. The same equality before and after MEM TEST and at the end of
  LARGE TEST (a give-back lost or doubled on any path of the area stays as a difference).
- Mutant `budgetskip` – the area outside the budget: caught by the equality while the blocks are held.
  `tests/mem-mutants.sh`: 19 mutants, the control needs MEM TEST 6/6.
- **LOCK TEST diagnosis (v0.92.12), two fixes from the review:**
  - a spin round's record is written with interrupts off (`without_interrupts`): an interrupt handler spinning on a
    lock could write the same record in the middle, leaving fields of two writes under an even sequence number;
  - a generation (`ROUND_GEN`, `u64`) instead of clearing: `time::jump_arm` starts a new one for each 7/7 mode, the
    record carries it inside the sequence protocol, `last_spin_round` reports only the current one.
- 52 suites, 437 tests.

## v0.92.12 — 2026-12-14 (LOCK TEST 7/7: diagnosis of the rare wrong verdict, nothing fixed)

LOCK TEST 7/7, "writer that stopped after working", rarely ends with the verdict "ran" for a holder whose CPU spins
with interrupts off (since v0.91.9 on TCG, once on KVM in v0.92.11). A verdict is "ran" when the holder's `activity` –
timer ticks plus spin-wait rounds – changed in a window. This version only records what changed; no verdict, time
limit or test rule is touched. Self-test builds only:
- the waiter's last 8 windows of a long wait, each with the first holder's tick and spin-round increase apart and
  the verdict after it (`spin::wait_windows`);
- per CPU, its last spin round: the name of the lock it waits **for** (`self` in the wait loop – not a lock it holds)
  and when, under a sequence number; read up to 3 times, a record that kept changing is printed "(inconsistent)"
  (`spin::last_spin_round`);
- the largest single step of the tick count (the HPET catch-up adds missed ticks at once) and when – recorded only
  while LOCK TEST arms it for one case (`time::jump_arm` / `jump_take`), so nothing from before the case shows;
- LOCK TEST 7/7's failure lines print the three, with times from the start of the wait.
- `LOOP=lock:N tests/test.sh` repeats LOCK TEST (`tests/README` now lists `large` among the repeatable suites too).

## v0.92.11 — 2026-12-14 (the large-block area closed: fallback counted, interrupt and full-table tests)

After the review of the v0.92.10 commit. Nothing new in the allocator after this.

- `large::wants`: interrupts off is a context that stays on the heap too (the plan said so; v0.92.10 checked only an
  interrupt and a held spinlock – code in `without_interrupts` without a lock would have mapped pages there). The
  function is lock-free (atomics, `rdtscp`, `pushfq`) – LARGE TEST calls it from the PIT tick.
- The heap as a fallback, counted: when the area gives nothing (table, range, alignment, frames, budget) everything is
  rolled back first and then the heap is asked, as before. `large::try_alloc` returns the block or its own reason
  (`Why`), and heap.rs counts it once: the total and that reason's counter – no shared "last reason" two CPUs could
  overwrite. `[MEM] large path: … N fallbacks to the heap (budget, alignment, frames, table, range)`,
  `large_fallbacks=` (the total) in `[RESULT-MEM]`. The first runs showed 4 in the self-test run where LARGE TEST
  causes 3; the counters per reason are there to say where the fourth comes from.
- Before the shootdown at free, self-test builds check `spin::holds_level(LARGE)` – this CPU must not hold the area
  lock (a named panic). Not `held_count() == 0`: freeing a large block with another lock held is allowed (the heap
  shrinks under `HEAP_LOCK`). `spin::holds_level` is new – the per-CPU list the lock-order check keeps.
- LARGE TEST, 11 cases: 6 – the failed mapping only in the test's task (`FAIL_TASK`), then the heap (one fallback),
  with a task on another CPU working on the area and a block K of the test's task whose frames, bits and table entry
  must not change; 7 – also with interrupts off without a lock; 8 – alignment 4 MiB via the global allocator: the heap,
  one fallback; 10 (new) – the PIT tick asks `wants` for 512 KiB once: no in the interrupt, yes in a task (nothing is
  allocated in the interrupt – its heap rise limit is 64 KiB); 11 (new) – a table limited so that only 4 entries are free (`SLOT_LIMIT`):
  the fifth block from the heap, everything back, then from the area again.
- `tests/mem-mutants.sh`: the control needs LARGE TEST 11/11; the mutants' lines say /11.
- 52 suites, 436 tests.

## v0.92.10 — 2026-12-13 (large blocks from their own area: a heap in pieces no longer matters to them)

- v0.92.9 tests: TCG 768 s and KVM 661 s – **51/51 suites, 425 tests PASS** both. The heap watch: the largest block
  at least 6896 / 7023 KiB (looks), 7685 / 7389 KiB (what large allocations found); large allocations by size 64K
  5547, 128K 147, 256K 210, 512K 196, 1M 33, 2M 3, 4M 2. GitHub: v0.92.9.
- `kernel/memory/large.rs`: blocks of **256 KiB or more** (the threshold from those numbers) come from their own area –
  PML4[400], `0xffff_c800_0000_0000`, 256 MiB of addresses – one frame per page, mapped side by side (contiguous in
  addresses only, as Linux's `vmalloc`). A heap broken into pieces no longer matters to them; the frequent 64–128 KiB
  blocks stay on the heap.
  - No recursion into the allocator: a static bitmap of the area's pages and a static table of 512 live blocks; frames
    from the frame allocator. The area's page tables (128 PTs + 1 PD, 516 KiB) are made once when it opens and never
    freed (`paging::prepare_kernel_tables`, `unmap_kernel_range` keeps them): the page tables have no lock of their
    own – the heap maps only under its lock – and two CPUs making the same table at once lost pages (the first KVM
    run: a page fault in ALLOC TEST's `alloc-big`, inside a 640 KiB block). With the tables made, each CPU writes
    only its own block's entries.
  - One budget: whole pages counted with the heap's `used` – gate, reserve, `LIVE` / `PEAK`, the heap's own refusal.
  - Guard pages before and after every block; alignment up to 2 MiB, above refused.
  - Free: marked under the area lock, the lock let go, entries cleared, shootdown on every CPU, only then the frames
    back, last the range (`paging::unmap_kernel_range`, which says per frame whether its shootdown was over).
  - Not from the area: an interrupt or a spinlock held (the heap as before); if the area cannot give a block, the heap
    is asked as before.
  - Enabled after MM TEST (it checks the heap growing with a 4 MiB block).
- LARGE TEST (new suite, after ALLOC TEST; 9 cases) and 9 mutants in `tests/mem-mutants.sh` (`nolargepath`,
  `leaklarge`, `noflush`, `freebeforeflush`, `noguard`, `doublecount`, `flushlocked`, `noalign`, `norollback`); the
  MEM phase runs LARGE TEST before MEM TEST. Two cases of the plan left out: a full table (512 × 256 KiB is twice the
  64 MiB budget – it cannot fill) and an allocation inside an interrupt (only the spinlock case is tested).
- The heap watch: who asked – 64 places, by heapacct's row only (16 places by row and suite filled up in v0.92.9);
  `[MEM] large path:` – blocks from the area, the most at once, frames held at the end, frames handed back before
  their shootdown, shootdowns with the area lock held. The `[HEAP] … failed` line also gives the large blocks' KiB.
- Tests that assumed big blocks on the heap: TLB TEST 5/6 grows the heap with 128 KiB blocks (was 1 MiB – now from the
  area, the heap did not grow); USB WRITE TEST frees its own 1 MiB / 256 KiB buffers before counting frames (frames
  now, not heap pages already mapped); LARGE TEST 4/9's writer keeps its CPU busy until the block is freed (it ended
  first and the freeing task ran on its CPU five times on TCG).
- LARGE TEST's pattern check: a block of 307201 B has its last byte at a multiple of 512 – the check took the last
  byte's own value for a wrong step value (8/9 failed on TCG and KVM; the test's mistake, not the area's).
- The short soak failed with SEED=1797265786 on TCG and KVM (`ipc_bytes 0 -> 71` at checkpoint 1, after `net0` was
  killed; v0.92.9 passes the same seed): one 7-byte message (+ 64 B of overhead) left in a channel queue. To see whose,
  self-test kernels keep a table of the messages waiting in channel queues (`channel::watch`: sender, receiving process
  by the published handle summaries, age, the first 16 bytes) and `counters` lists them as `ipcq_…`; the soak prints
  them when `ipc_bytes` is not back. It showed `pong 95` from echod to init, 32 ms old, gone 3 s later – an answer to
  init's heartbeat on its way at the moment of the look, not a leak (v0.92.10 only moved the timing). The soak's fault:
  it compared `ipc_bytes` at one moment while init talks to the services all the time. Now a checkpoint whose
  `ipc_bytes` is not back looks again every 100 ms, at most 3 s (a line says how long it waited); only what is still
  there then is a leak, listed by `ipcq_…`.
- 52 suites, 434 tests.

## v0.92.9 — 2026-12-13 (the heap watch: looks every 100 ms, what large allocations find, who asks)

- v0.92.8 tests: TCG 766 s and KVM 653 s – **51/51 suites, 425 tests PASS** both; the heap's largest block fell to
  7641 / 8940 KiB after FILE TEST (looks between suites only). GitHub: v0.92.8.
- The first step of the large-block plan: measuring only, the allocator works as before (self-test builds).
  - Looks at the free list every 100 ms from CPU 0's PIT tick, besides the end of each suite; `[RESULT-MEM]`
    `heap_largest_sampled_min_kib` / `heap_largest_sampled_min_at` (suite + ms from its start, `after:<suite>`
    between suites; was `heap_largest_min_kib` / `_at`), `heap_samples`, `heap_sample_gap_max_ms` – a sampler misses
    moments between its looks, so the name says "sampled".
  - Every allocation of 64 KiB or more looks at the heap the moment it asks: `heap_largest_at_large_min_kib` / `_at`.
  - Large allocations counted by size (64K … 16M+, allocations and frees) and by who asked – heapacct's row of the
    current syscall, `irq` or `kernel-task` – and suite, with the largest request, block and alignment; the most
    alive at once (`large_allocs`, `large_live_max`, `large_live_max_kib`, `[MEM] large:` lines). The allocator
    cannot see its caller (no frame pointers), hence "who" by the measurement's context.
  - MEM TEST checks the watch: looks were taken, the large blocks counted by size are those counted by who asked.
- DMA checked: services get device memory from `dma_alloc` (frames), the kernel's virtio-blk and NVMe from
  `alloc_frames` – never from the heap; written down in ARCHITECTURE as a rule.

## v0.92.8 — 2026-12-13 (the report's print time, ALLOC TEST case 7 keeps its CPU, the heap's pieces measured)

- v0.92.7 tests: TCG 764 s and KVM 659 s – **51/51 suites, 425 tests PASS** both (LOCK TEST 7/7 included).
- LOCK TEST 7: the waiter measures how long printing its own deadlock report took (per CPU, spinlocks and rwlocks);
  `spin::wait_looks` returns it and the 7/7 failure line prints it next to the longest pause between two looks – a
  next failure tells whether printing or a CPU standing still made the pause.
- ALLOC TEST case 7 ("both tasks ran on one CPU in 5 tries", KVM once): each task waited for the other with
  `spin_until`, which yields – the first CPU could run both in turn before a woken idle CPU took one. Now
  `busy_until`: the task keeps its CPU (the timer may still preempt it), so the other starts on another one.
- The kernel heap's pieces, measured (self-test builds): after every self-test suite and at the end the kernel looks
  at the free list – the largest block one allocation could get (a free block, or the free end plus the heap not
  mapped yet) and the number of free blocks. `[RESULT-MEM]` gains `heap_largest_min_kib`, `heap_largest_min_at`
  (the suite after which the smallest was seen) and `heap_pieces_max`, before `reliable=`. Measured only, no limit –
  the numbers for the plan of the heap allocator (v0.92.6's DESOFS panic: 44 MiB free, the largest piece 3 MiB).

## v0.92.7 — 2026-12-13 (a lock wait's window too long to judge is not judged)

- v0.92.6 tests: TCG 757 s and KVM 661 s – **51/51 suites, 425 tests PASS** both. GitHub: v0.92.6.
- LOCK TEST 7/7, the intermittent TCG failure ("writer that stopped after working: last verdict ran Some(true), want
  false; 0 "holder now" lines"): the holder worked 500 ms, then its CPU stood still 700 ms (0 timer ticks), and the
  waiter never saw it stop. All three failures in the logs had the waiter on CPU 0; in the passing runs the
  "holder now" line comes at 800–809 ms, and once, with the waiter on CPU 0, at 844 ms after a window of 214 ms –
  the waiter's own looks come late there. The likely cause: after its report at 400 ms the waiter, which prints
  the report itself, did not look again for a long time, so its next window ran from about 400 ms to past the
  holder's 500 ms of work and said "ran"; no window of the right length was left before the lock was let go at
  1200 ms. Not proven – the failure line did not show the waiter's looks.
- kernel/sched/spin.rs: a window that ended more than twice its length after it began is not judged – the verdict
  stays and a new window starts (spinlocks and rwlocks). The longest pause between two looks and the number of
  such windows are kept per CPU (`spin::wait_looks`); LOCK TEST 7's failure line prints them. LOCK TEST 7's window
  check gained a case (a window of 2.5 lengths kept the verdict, the next one judged).

## v0.92.6 — 2026-12-13 (DESOFS TEST 19 hashes its disk in parts)

- v0.92.5 tests: TCG 773 s and KVM 658 s – **51/51 suites, 425 tests PASS** both; GUI mutants 9/9 caught. noclamp's
  first run never reached GUI TEST: the kernel panicked in DESOFS TEST 19/32 – "allocation of 4194304 bytes failed:
  … 440 free blocks (44643 KiB, the largest 3125 KiB)".
- The cause: test 19 (check on sound volumes) copied its whole 4 MiB test disk into one heap block, twice, only to
  compare SHA-256 before and after `check` – the same kind of block as the 8 MiB one of v0.90.16, which
  `desofs::disk_sha256` (64 KiB parts) replaced in tests 17–28; test 19 was missed. Now it uses `disk_sha256` too.
  The other whole-disk copies in DESOFS TEST are of disks of at most 128 blocks (512 KiB).

## v0.92.5 — 2026-12-13 (a switch goes before the owner's next present)

- v0.92.4 tests: TCG 796 s – **51/51 suites, 425 tests PASS**, SCREEN TEST included (the first TCG run without a
  failure since v0.91.9), short soak PASS. KVM 494 s – 49/51: SCREEN TEST round 8 ("Ctrl+Alt+F1 did not show the
  console: switches 18 -> 18 in 2001 ms … screentest alive (Running)") and ALLOC TEST case 7 ("both tasks ran on one
  CPU in 5 tries").
- SCREEN: the screen lock (`KMutex`) lets whoever comes first in. screentest presents in a loop and takes the lock
  again microseconds after letting it go; the switch task, woken on another CPU, comes too late every time – on a busy
  host for over 2 s. kernel/screen.rs: the switch task marks itself busy (`SWITCHING`) before it takes a wish and wakes
  the presents after the switch; a present that sees a wish or a switch under way waits for it (at most 2 s), then
  takes the lock. SCREEN TEST 3/6 prints how many presents waited.
- ALLOC TEST case 7 not touched: the scheduler places the two tasks itself, the test tries 5 times; the same run
  shows the host was slow.

## v0.92.4 — 2026-12-13 (present never waits for the console: the cause of the intermittent SCREEN TEST failure)

- v0.92.3 tests: KVM 51/51 suites, 425 tests PASS, the short soak PASS (recovery 202 / 614 / 921 ms); TCG 50/51 –
  SCREEN TEST round 1; reliability mutants 5/5 caught. GitHub: v0.92.3.
- The cause of the SCREEN TEST failures since v0.91.9 ("Ctrl+Alt+F2 did not show the GUI … owner 0, GUI shown
  false"): `screen_present` asked the console for the framebuffer's size every time, and the console gives up after
  waiting 50 ms. Redrawing the whole console after Ctrl+Alt+F1 (1280×800 and all its text, interrupts off) takes
  longer than that under TCG on a busy host, so a present at that moment got `ERROR_NO_DEVICE`, screentest ended on
  it, its copy of SCREEN with it – nobody owned the screen and the next Ctrl+Alt+F2 stayed on the console. The
  failure line said "screentest draw alive" about init (the task the test watched), not screentest. The same could
  stop a working window service on real hardware.
- kernel/screen.rs: the framebuffer's address, size and format are read once at boot (`screen::init`) and kept;
  present, `screen_info` and `sysinfo screen` use that copy and never wait for the console.
- SCREEN TEST 3/6: first the console held busy for 80 ms (longer than the console's 50 ms) while screentest presents in
  its loop – the presents must go on, the owner live and the GUI stay shown (without the fix it cannot pass, on KVM
  either: the present gives up after 50 ms). A failed switch now says whether the screentest program itself lives, and if not, the end of init's
  output.

## v0.92.3 — 2026-12-13 (the soak waits for a service's streak to reset)

- v0.92.2 tests: KVM 51/51 suites, 424 tests PASS (SVC TEST and USB DISK TEST too), but the short soak failed its
  trend audit – "net0 recovery average 4823 ms this period, 892 ms in its first one - it keeps growing". Not a
  regression of the service: the soak killed the same service every 10–20 s, so init's delay grew with the streak
  of failures (100 ms, 1, 2, 4 s; reset only after 60 s of healthy running), and the soak counted the deliberate
  delay as recovery time. TCG: 49/51 – LOCK TEST 7/7 and SCREEN TEST, the intermittent TCG failures of v0.91.9
  (their diagnostics printed again; not touched by v0.92); SVC TEST passed.
- soak: a service is killed again only 65 s after it came back (init's 60 s that reset the streak, plus 5 s), still
  at most 4 times in 10 min – every recovery it measures is a restart after 100 ms.

## v0.92.2 — 2026-12-13 (SVC TEST: two checks of the kernel side)

- v0.92.1 tests (TCG 598 s, KVM 508 s): 50/51 suites; svctest passed every one of its 111 checks – **a hung netd came
  back by itself in 30.4 s (TCG) / 30.8 s (KVM)**, the criterion of v0.92 – and USB DISK TEST 4/4 passed. SVC TEST
  6/7 failed in the kernel's own reading of the output: it took the first line starting `svctest:` (now the hung
  netd's time, not the result), and it expected `bad manifest (roles: …` where init writes `bad manifest (line 0:
  roles: …`. Both checks fixed; every check of 6/7 run against the two logs of v0.92.1 passes.

## v0.92.1 — 2026-12-13 (two test fixes)

- v0.92.0 tests (TCG and KVM): 49/51 suites, two failures, both in the tests – the supervision itself worked in the
  log (a hung echo found and restarted, a late and a wrong answer counted as misses, stop and stop of a hung echo,
  init's handles at the end below the start).
- SVC TEST (svctest step 16): echod processes were counted from the wrong field of the task list (the last one is
  the CPU, the name is the 7th) – always 0, so "at most one at once" passed empty and "exactly one after the start"
  failed. Now the name field, user tasks only, and "exactly one" during the stop as well.
- USB DISK TEST 3/4, round "hung": the kernel read init's captured output while init was running – it is there only
  after init has ended. usbtest hold now writes usbd's answer to /tmp/usb-hung and the kernel waits for that file.

## v0.92.0 — 2026-12-13 (service supervision: heartbeat, start / stop, order by role)

Plan: `claude/V092-PLAN-ver8.md` (reviews 9.3 → 9.9/10).

- **Rules in one file without system calls:** `user/lib/supervise.rs` – restart delays, "broken", the supervision
  clock and the heartbeat, the states of a service, stop and start order. init includes it; **SVC HOST TEST**
  (`tests/svchost.rs/.sh`, in `test.sh`, 11 lines) compiles the same file for the host and checks it case by case,
  then 15 broken copies that must each fail.
- **Restart:** delays 100 ms, 1, 2, 4, 8, 16, 30 s by the streak (60 s of real healthy running sets it back to 0);
  "broken" by a separate window: 5 failures with less than 600 000 ms between the first and the fifth (was: 100 ms
  doubled to 5 s, 5 failures in 30 s – a service hanging every 40 s would never be broken). A failure is written in
  one place only, when `wait` gives the PID back.
- **Heartbeat:** init sends `ping N` (a reply channel of its own per question, `N` never reset while init lives) on
  the service's connection channel every limit/3 of supervision time; desolib's new `listen_recv` answers `pong N`.
  Only `pong N` with the current `N`, no handle, on that channel is an answer (init closes every handle that came
  with anything else). 3 misses in a row → killed ("not answering"), restarted by the rules. The supervision clock
  adds at most 500 ms per turn of init's loop; misses count after the first answer or a start period of 2× limit.
  Manifest key `heartbeat 6-600 | off` (default 30 s; echo 6 s, time off). `init: heartbeat NAME: …` at the end of
  `init test`.
- **svc 1.1:** `start NAME` (a stopped or broken service, counters cleared) and `stop NAME` (a disk service synced
  first, `stop` on its connection channel, killed after 3 s, a PID that does not end 5 s after the kill → stop
  failed and the state stays `stopping`); new state `stopping`; a kill puts the service in `restarting` until the
  PID is back – never two instances. desolib `svc_start`, `svc_stop` (45 s), `listen_recv`, `Listen`;
  `services start|stop NAME` (the shell gives `/bin/services` its own channel, like `netconfig`); `list` marks a
  service without a heartbeat (`… (PROGRAM) heartbeat off`).
- **Stop by message, not by a closed channel** (a change against the plan): init sends `stop` and then closes the
  connection channel; a service ends on `stop` (`Listen::Stop`) at once. A closed channel alone (init ended) still
  does not end usbd while it has clients – the kernel unmounts its disks first – and in `init test` every service
  waiting 3 s would have added minutes to the self-tests.
- **Order by role** (roles from the manifest, disjoint: `grant net` / `device class 020000` / `grant blk`; more than
  one = bad manifest): stop – network clients, network cards and the others, sync, disk services; start – the
  reverse, network cards before their clients. The end of `init test` stops the services in that order without
  blocking init's loop.
- Services: echod, edud, netd, usbd, audiod, windowd read their connection channel with `listen_recv` and end on
  `stop`; self-test images: netd and usbd `hang` (alive, deaf); echod `hang`, `pause N`, `latepong`, `badpong`,
  `pongs`, `handles`.
- Tests: **SVC TEST 6/7** – `services start` of a broken echo, a hung echo restarted by itself, a slow one not, a late
  answer and an answer with a handle, stop / stop of a hung echo, stop and start at once without a second instance,
  `listen_recv` against an echod of its own (100 bad pulses, no handle left), 5 hang cycles (the 5th broken), a
  client gone before its stop answer, start / stop refused on the program channel, **a hung netd back by itself**;
  the kernel checks the start / stop order lines, the heartbeat summary, init's handles at the end and a 5th bad
  manifest (two roles). **USB DISK TEST** 3/4 gets a round with usbd hung before init is killed (the reset within
  30 s) and **4/4** stops a hung usbd with `/disk` mounted (`services stop usb0`: sync in the log, killed after 3 s,
  requests meanwhile never succeed, no other service missed a heartbeat). SERVICES TEST: `svc 1.1`.
  `reliability-mutants.sh`: `noheartbeat`, `stoporder` (3 → 5). test.sh: TIMEOUT 840 → 1020 s.

## v0.91.12 — 2026-12-13 (a write of 0 bytes to a directory is refused)

- Review of v0.91.11 (9.7/10): `fs::write` with 0 bytes returned 0 for any existing path, a directory too, while a
  write with data to a directory is IsADirectory. Not reachable from programs (`open` of a directory is
  ERROR_IS_DIRECTORY, `write` on a directory handle ERROR_INVALID_HANDLE, no kernel caller writes 0 bytes) – the
  two answers now agree: 0 bytes → 0 only for a file, IsADirectory for a directory.
- FILE TEST 6/9 (ramfs chunks): `fs::write` of 0 bytes past the end leaves the size; a directory is refused with 0
  and with 1 byte.

## v0.91.11 — 2026-12-12 (a write of 0 bytes changes nothing)

- Review of v0.91.10 (9.6/10): a write of 0 bytes at an offset past the end grew a ramfs file to that offset
  (`end = offset + 0` → `set_len`); POSIX: a write of 0 bytes to a regular file returns 0 and changes nothing. The
  host test's model did the same, so it kept the behaviour instead of questioning it. Not new in v0.91.10.
- `fs::write`: 0 bytes → 0, nothing changes, for every file system (ramfs, FAT32, DeSoFS); the file must still exist
  (`stat`). ramfs `write` does the same when called directly.
- RAMFS HOST TEST 1/4: the model writes like ramfs.rs (0 bytes change nothing) and a case checks a write of 0 bytes
  far past the end – length and storage unchanged.
- fdtest (FILE TEST) part 6: through the syscall – `write` 3 bytes, `seek` to 1 000 000, `write` 0 bytes must return 0
  and leave the size at 3; on ramfs, and on DeSoFS when `/disk` opens (the output names which). FAT32 goes through
  the same `fs::write` line but is not checked through a program here.

## v0.91.10 — 2026-12-12 (SCREEN TEST and LOCK TEST 7/7 say why they failed)

- v0.91.9 tests: KVM PASS (413, ramfs host 4/4). TCG three times in a row FAIL in SCREEN TEST (rounds 3, 54, 2 of
  the 200 switches: "Ctrl+Alt+F2 did not show the GUI") and twice in LOCK TEST 7/7 ("writer that stopped after
  working: last verdict ran Some(true), want false" – no "still waits … holder now" line, so the waiter got the lock
  before the 800 ms window). v0.91.8 passed TCG an hour earlier; v0.91.9 changes neither the screen nor the locks nor
  the clocks. Both tests wait for events within a time; the cause is not known.
- SCREEN TEST: a failed switch now prints the last key press (switches before / after, how many ms of the 2000), the
  owner, whether the GUI is shown, whether the switch task runs, and whether `screentest draw` is alive (its state)
  or gone (its exit and output).
- LOCK TEST 7/7: a failed verdict prints how long the waiter waited, the "holder now" lines, and the holder's
  timeline – when it turned interrupts off and let go (by HPET), and its CPU's timer ticks meanwhile (should stand
  still while interrupts are off).

## v0.91.9 — 2026-12-12 (RAMFS HOST TEST: holes and chunk edges in the repository)

- Review of v0.91.8 (9.5/10): the 20 000-operation model check of the ramfs holes was run once outside the
  repository; the chunk edges deserve their own cases. Now RAMFS HOST TEST (`tests/ramfshost.sh` + `ramfshost.rs`,
  run by `tests/test.sh` before QEMU, `logs/test-ramfs.log`): 1/4 chunk edges (first / last byte of a chunk, across
  two chunks, into a hole, at the end, truncate inside a chunk and grow back – zeros, not the old bytes – truncate to 0
  and to a chunk edge), 2/4 20 000 random writes / truncates / reads against a plain `Vec` with a fixed seed, 3/4
  storage (24 MiB grown stores nothing, a 22-byte far write under 64 KiB, each write within its bytes + the zeros
  before them), 4/4 three broken copies (stale bytes after a truncate, no zeros in a hole, a grow that fills the gap)
  each caught. 4 tests more: 413.
- The data part of ramfs files moved to `kernel/fs/ramfs_data.rs` (`FileData`, no kernel dependencies, `include!`d by
  `ramfs.rs` – the host test compiles the same file); no change in behaviour.

## v0.91.8 — 2026-12-12 (ramfs holes: a far write allocates nothing for the gap)

- v0.91.7 tests (TCG): control C named the call – `[MEM] over quota call: SYS_write need_b=623584 by 'sysfuzz' a0=0
  a2=22 a0 is file /fuzz/shared`: a 22-byte write at a random far offset (sysfuzz seeks anywhere), and ramfs filled
  the gap with zeros – 609 KiB in one call against the write's 256 KiB ticket. A real hole in the gate, not a test
  artefact: within the ramfs limit (24 MiB) one write could have taken up to 24 MiB, beyond the 8 MiB reserve.
- ramfs files are sparse: a chunk stores only up to its last written byte, the rest reads as zeros; growing a file
  (a far write, a truncate upwards) adds only empty chunk entries (24 B per 64 KiB). One write now allocates at most
  its bytes plus the zeros before them inside their chunks (< 2 × 64 KiB for MAX_IO). A write that cannot get memory
  gives the length back and returns ERROR_NO_SPACE (was: no failure possible, the zeros were allocated first).
  Checked on the host against a plain `Vec` model (20 000 random writes / truncates / reads, every byte equal; a
  22-byte write at 600 000 stores 10 KiB).
- The ramfs limit still counts lengths (holes included) – unchanged.

## v0.91.7 — 2026-12-12 (control C names the call above its quota)

- v0.91.6 tests: KVM PASS (409, soak PASS, `quota_ok=yes`), `mem-mutants.sh` 9/9 caught. TCG FAIL in MEM TEST 3/5:
  with the per-call rule one `write` shows both estimates of the SAME call at 609 KiB (`need_max_b=623584`,
  `held_max_b=623584`, `rise_max_b=623584`; `kept_max_kib=608` – it stays after the call). v0.91.3–0.91.5 did not see
  it as one call (the 609 KiB rise came with a noisy window, the clean peak was another call's 156 KiB) – the old
  rule hid exactly this, as the review said. Not the captured output nor the scrollback (both fixed earlier), not a
  ramfs file (kept in 64 KiB chunks); the cause is not known yet and only TCG shows it.
- Every call whose own need is above its quota is now described in the report: `[MEM] over quota call: SYS_x
  need_b=… by '<process>' a0=… a2=… a0 is <file path | pipe | console (captured) | …>` (the first 8;
  `heapacct::note_over`, `syscalls::describe_call`). The next TCG run names the write; the fix follows from it.

## v0.91.6 — 2026-12-12 (control C per call; what it promises)

- Review of v0.91.5 (9.1/10): control C took `min(held_max, rise_max)` – two maxima that can come from different
  calls (a call with a big clean window and a small rise, another with a big rise and no clean window: the smaller
  maximum hides the second). Now each call's need is computed when it ends from its own two estimates
  (`call_need` in `heapacct_math.rs`: the smaller of its clean-window peak and its rise, without a clean window its
  rise) and the row keeps the largest (`need_after`, `need_max`); the bounded sum uses it too. The over-quota line
  shows `need_max_b`.
- MEM HOST TEST 1/6 checks the rule (the review's case among others: a 500 KiB rise without a clean window after a
  250 KiB / 1 KiB clean call must count 500); the broken copy of 6/6 also takes a row need that ignores the call.
- Documents say what control C is: a measurement of the calls that ran that finds quotas set too low, not a proof –
  both estimates of a call can be low (another task freeing in its window, within 16 KiB; a call freeing other tasks'
  blocks before it allocates); the protection is the reservation and the reserve (SECURITY, ARCHITECTURE,
  tests/README).
- RELEASE: "kernel without preemption in the middle of a syscall" removed from the limitations – kernel code is
  preemptible outside spinlocks (ARCHITECTURE; `[MEM-SWITCH]` measures preempted calls).

## v0.91.5 — 2026-12-12 (the edu benchmark timed by HPET; ALLOC case 6 without required migration)

- v0.91.4 tests: KVM 50/51 – USER TEST PASS (the frame count works), `quota_ok=yes`; FAIL only ALLOC TEST case 6
  ("no wake-up on another CPU in 1000 sleeps"). TCG: timeout in SVC TEST 7/7 – the kernel edu benchmark
  (`test_svc::kernel_edu_bench`, from the NMI RIPs): CPU 1 held the BKL in the loop waiting for the edu status bit
  with a 1 s limit in PIT ticks, CPU 0 waited for the BKL with interrupts off, so the tick (only on CPU 0) stood at
  110000 and the limit never came; the BKL kept moving (a livelock, not a deadlock). Not new code – first seen now.
- The benchmark is timed by HPET (`clock::stamp` / `elapsed_us`): the 200 ms run and the 1 s limit end whatever
  the tick does; each wait for the interrupt is at most 10 ms, so the loop always checks the limit.
- ALLOC TEST case 6: the scheduler cannot be told where to run a task (no pinning), so a wake-up never seen on
  another CPU is printed in the PASS line ("no wake-up on another CPU seen"), not a failure – as the review of
  c348c6c proposed; the counters across the 1000 sleeps are checked as before.

## v0.91.4 — 2026-12-12 (USER TEST counts the frames the heap maps)

- v0.91.3 tests: TCG and KVM FAIL 50/51 in USER TEST 4/9 only ("faulting processes leaked frames"); MEM TEST and
  the quota check PASS in both – `write` held at most 156 KiB (the scrollback fix worked; its 609 KiB rise is now only
  a note). With the scrollback allocated at boot the heap's layout changed and it grew by a few pages during the
  test; USER TEST compared free frames alone. It now compares free frames + the frames the kernel heap maps (as the
  stress and init tests already do): a growing heap moves frames, a leaking process loses them.

## v0.91.3 — 2026-12-12 (the screen scrollback allocated with the console)

- v0.91.2 tests: TCG FAIL in MEM TEST 3/5 – `write` still kept 608 KiB after one call (`kept_max_kib=608`, held =
  rise = 609 KiB). Not the captured output this time: the screen scrollback (1000 lines) grew by one line buffer
  (columns × 8 B) per line that scrolled off, so one `write` of a few hundred lines to the console added hundreds
  of buffers. All 1000 lines are now allocated when the console is made (`spare` in `drivers/fbcon.rs`); a scroll
  never allocates. The cause is read from the code (the log names only the row): the next run's quota line says
  whether it was the only one.
- v0.91.2 tests: KVM – USB TEST (check 23, 4 HID reports in 400 ms) and SCREEN TEST (mouse movement from the QEMU
  monitor) failed; MEM TEST, the quotas and the rest PASS (`quota_ok=yes`). `mem-mutants.sh`: PASS – 9/9 caught,
  the control start PASS.

## v0.91.2 — 2026-12-12 (captured output in pieces; control C by the smaller bound; MEM TEST leak check by rounds)

- v0.91.1 tests: TCG FAIL in MEM TEST 3/5 – `write` held 609 KiB in a clean window and kept it after the call
  (`kept_max_kib=608`): captured output of kernel-started programs was one growing `Vec`, each doubling copied it
  (300 KiB of output + a short write = a 600 KiB block). Captured output is now kept in 16 KiB pieces
  (`process::OutChunks`, each allocated once at full size): a write adds at most its length plus one piece; at exit
  the pieces are moved to the log, not copied.
- v0.91.1 tests: KVM short soak FAIL – `chan_send` clean-window peak 452 KiB with its own rise 8 KiB (another task
  allocated in the window). Control C now takes the smaller of the clean-window peak and the rise (both upper
  bounds; with no clean window the rise); one bound over and the other within is a note
  (`[MEM] one bound over quota`).
- `mem-mutants.sh` control: MEM TEST "the heap did not come back" (+2178 KiB after 944 waiters). 5/5 now runs a
  second round of the same number of waiters: the heap must not grow again (≤ 512 KiB, else a leak, with the bytes
  per process); what the first round left as capacity is allowed in the final comparison, and printed.

## v0.91.1 — 2026-12-12 (control C by the clean-window peak; MEM TEST 5/5 leaves room for a child)

- v0.91.0 tests: TCG FAIL in MEM TEST 3/5 – control C: `[MEM] over quota: SYS_write held_max_b=159760
  rise_max_b=623584 quota_b=262144`. The write held at most 156 KiB at once; the 609 KiB rise was a long pipe write
  whose buffers the reader freed meanwhile (the rise does not see frees by other tasks). Control C now fails a row
  on its clean-window peak, on its rise only when it had no clean window; a rise above the quota with the peak within
  it is a note (`[MEM] rise over quota`, `rise_note=` in `[RESULT-MEM]`). MEM TEST 3/5 runs one write alone first,
  so `write` always has a measured peak (the `smallquota` mutant stays caught).
- v0.91.0 tests: KVM FAIL in MEM TEST 5/5 (and the control start of `mem-mutants.sh`) – the program started while
  the waiters slept could not start its own child: 1000 waiters + the system were above the limit for ordinary
  programs (1024 − 64 reserved for init). The waiters now stop 16 processes below that limit (n ≥ 800 still
  required); `memtest2 alive` says what failed.

## v0.91.0 — 2026-12-12 (no program can use up the kernel heap: tickets back under the scheduler lock, control C, MEM TEST)

- v0.90.16 tests: TCG and KVM PASS (results in RELEASE, marked as v0.90.16's).
- A waiting call gives its heap ticket back in a hook the scheduler calls right before the task really sleeps,
  under the scheduler lock (`WaitQueue::wait_until_hooked`, `sched::wait_event_hooked`); a wait whose condition
  already holds keeps it (`wait_nosleep`); after a real sleep it reserves again before taking data. Before, the
  ticket went back before the wait started – a call that did not sleep worked without a reservation.
- `wait_many`: approved exception W1 – gives the ticket back for good (`heapgate::wait_last`), allocates nothing
  after the wake; checked by MEM TEST 5/5.
- Control C (`heapacct::quota_check`): every run checked against the quotas – a row over its quota, a `none` row that
  allocated, a bounded row holding more than 1 KiB off the CPU, the bounded sum, system kernel tasks (256 KiB),
  interrupts (64 KiB per CPU), gated calls in the kernel reserve beyond their ticket; the rows are printed,
  `quota_ok=no` fails `tests/test.sh` and `tests/soak.sh`. `[MEM] reserve entered:` counts who allocated above the
  line. `over_quota` renamed `quota_over`.
- MEM TEST (group 51, 5 tests; `kernel/user/test_mem.rs`, `/bin/memtest2`): the line, every gated call refused at a
  full heap, bounded calls there, 32 writers at once, killed writers, 1000 waiters, W1 – woken, timed out, killed.
  Phase `mem` (`opt/deso/phase`).
- `tests/mem-mutants.sh`, `DESO_MEM_MUTANT` (build.sh, `--cfg mem_mutant`): noadmit, noreserve, leakreserve,
  doublerelease, ungated, smallquota, sleepheld, bigbounded, holdwait – each must make MEM TEST fail.
- `docs/SECURITY.md`: the threat model of kernel heap exhaustion. `tests/test.sh` timeout 840 s (was 720).

## v0.90.16 — 2026-12-12 (whole-disk checksums in parts; MM TEST and oomtest follow the new growth)

- v0.90.15 tests: TCG FAIL (47/50), KVM panic. MM TEST 9/10 expected the heap to grow by the whole 4 MiB – since
  v0.90.15 the free block at the end is used first, so it grows by 4 MiB minus that block; the check failed, left
  the 4 MiB block behind, and USER TEST then saw frames "leaked". Fixed: the test expects 4 MiB minus the free end
  (`free_tail_bytes`).
- The new `[HEAP]` line confirmed the cause of the v0.90.14 panic: at the 8 MiB allocation 42 MiB of the heap were
  free, but in 416 pieces, the largest 6.7 MiB, the mapped end at 58 MiB. The block was a copy of a whole test disk
  for its SHA-256 (`disk_sum` in DESOFS TEST 17–28). Now `desofs::disk_sha256` hashes the disk in 64 KiB parts; no
  test needs one heap block of a disk's size.
- FILE TEST 9 (oomtest), part 4: up to 512 sleeping children per push (64 were not enough to take the last 160 KiB
  on TCG – "0 children" in the failure was printed after the cleanup), up to 900 children in all; the message says
  how many there were.
- `irq_read` is `bounded`, 16 KiB (was `none`): it allocated 32 B (`[MEM] none allocated: SYS_irq_read
  alloc_max_b=32`) – not `readkey`, which v0.90.15 made `gated` anyway (it does copy the line).

## v0.90.15 — 2026-12-12 (heap growth uses the free end; quotas of area calls, readkey gated)

- v0.90.14 tests: KVM PASS (404, soak PASS); TCG panicked in DESOFS TEST 24/32 – "memory allocation of 8388608
  bytes failed" (the 8 MiB RAM disk of the FAT32 case), with only ~10.5 MiB of the heap in use. `Heap::allocate`
  grew the heap by the whole block size from its mapped end even when a free block already lay at the end: with
  the end high up (a long-lived block left there after FILE TEST 9 filled the heap) 8 MiB more did not fit below
  64 MiB, and the free room lower down was in smaller pieces. Now only what the end block lacks is mapped (the
  pages merge with it); with a stricter alignment, once more the whole size.
- **Quotas from the code where it gives more than the runs:** v0.90.14 KVM had `over_quota=1` – `shm_map` held
  32 896 B, its quota was 32 KiB. A call that adds a memory area may double the process's area list (4097 × 24 B,
  old and new at once – 144 KiB): `brk` 16 → 160 KiB (as `mmap`), `shm_map` 32 → 256 and `dev_map` 16 → 256 (they
  also grow the list of shared mappings, up to 96 KiB more).
- **`readkey` is `gated`, 16 KiB** (was `none`, as the plan listed it): with a line to redraw it copies the line
  (up to 1 KiB) and keeps two copies while it waits – it allocates, and `none` means nothing. It gives the ticket
  back while waiting (`heapgate::wait`, as a console `read`); `ERROR_OUT_OF_MEMORY` added to its errors. `/bin/sh`
  waits 10 ms and asks again on that error instead of ending (it treated every error as end of input).
- `[MEM] over quota: SYS_x held_max_b= quota_b=` and `[MEM] none allocated: SYS_x alloc_max_b=` name the rows behind
  `over_quota` / `ungated_alloc` (`ungated_alloc=1` in v0.90.14 – most likely `readkey`; the next run says).
- A refused allocation prints `[HEAP] allocation of N bytes failed: used, mapped, free blocks, the largest, at the
  end` before the panic (sizes that could never fit not reported; at most 16 lines) – if it happens again, the log
  says whether the heap was full or broken into pieces.

## v0.90.14 — 2026-12-12 (syscalls reserve their kernel heap quota)

The integration part of v0.91 (plan `V091-PLAN-ver10`, §6.2.4). MEM TEST, the per-run quota check and the mutants
come next.

- **`heap` in `abi/abi.toml`** for every syscall: `gated` (39, with `heap_max` – the calibrated quotas, e.g. `write`
  256 KiB, `read` / `stat` 112, `mmap` 160, `open` / `mkdir` 64, most others 16–48), `bounded` (7: close, wait, kill,
  munmap, seek, screen_present, screen_event – 16 KiB), `none` (15, and the reserved number), `split` (`sysctl`, `unlink`, `unlinkat`).
  `seek`, `screen_present` and `screen_event` are `bounded`, not `none` as the plan listed them: they allocated
  32–128 B in the calibration, and `none` means nothing at all. Newly gated calls got `ERROR_OUT_OF_MEMORY` in their
  errors (`time_set`, `blk_attach`, `getcwd`, `dev_info`, `dev_find`, `input_inject`); `brk` is gated but reports a
  refusal as its unchanged end (a program's allocator reads the result as an address), so it lists no such error.
  The class is not in the locks – ABI 1.0 / 1.1 unchanged.
- **`tools/abigen.py`**: the rules (every call has `heap`; `gated` ⇒ `heap_max` and `ERROR_OUT_OF_MEMORY`, except
  `brk`; `bounded` ⇒ `heap_max`; `none` ⇒ none; `split` only on the three calls), the bounded sum (16 CPUs × the
  largest `bounded` quota + 1024 processes × 1 KiB ≤ 4 MiB, half the kernel reserve), the tables `HEAP_CLASS` /
  `HEAP_MAX_KIB` / `HEAP_SUM` in `abi_generated.rs`, the "Heap" column in `docs/abi/SYSCALLS.md`; 4 new mutations
  (34).
- **The gate** (`kernel/user/heapgate.rs`, `syscall_dispatch`): the hand list `allocates()` and the fixed 128 KiB
  check are gone; a `gated` call reserves its quota once the sandbox and rights gate passed (refused =
  `ERROR_OUT_OF_MEMORY`, nothing done); `sysctl` picks by action (restore 448 KiB, info / check / format / mount /
  snapshot list / mount / delete 256, repair 64, snapshot create 32, stress 16, a RAM disk 16 + 3 KiB × MiB; sync /
  unmount / reboot / halt bounded); `unlink` / `unlinkat` reserve 64 KiB once the mount is known to be DeSoFS
  (`fs::remove_gated`; `FsError::OutOfMemory`).
- **The ticket** lives in the process (`Process::heap_ticket`) and goes back exactly once: at the end of the call, in
  `heapgate::cleanup` – the first thing `exit_current` does (exit, kill, an exception) – or by its Drop when the
  process is freed.
- **Unbounded waits give the ticket back** (`heapgate::wait`): pipe read / write, channel receive / blocking send,
  a line from the console; the same bytes are reserved again after the wake, before any data is taken (refused –
  `ERROR_OUT_OF_MEMORY`, the data stays; a pipe write that had written returns its count). `wait_many` gives it back
  for good (`heapgate::wait_last`) – after the wake it needs no heap, so it is not refused there (the plan had a
  refusal; this cannot fail a call for nothing, e.g. windowd's or usbd's main loop). `readkey` has no ticket – the
  same function is then just the wait. Disk waits keep the ticket.
- **FILE TEST 9** (`/bin/oomtest`, part 4): the heap is pushed to the gate with `mmap` (160 KiB quota) and then with
  sleeping children until `spawn` (16 KiB, the smallest quota) is refused – only then are pipe and channel (32 KiB)
  sure to be refused; with one fixed 128 KiB check for all calls this was not needed. Up to 800 children (was 600).
- `heap::admit` removed (only reservations now); `[RESULT-MEM]` has `over_quota` (gated / bounded rows whose
  clean-window peak is above the quota – reported, not yet a failure) instead of `over_admit`; new line `[MEM] gate:`;
  ABI TEST 1/3 also checks the heap table and the bounded sum.
- **MEM HOST TEST 5/6**: the reservation model has the add, the read of `used`, the read of the CPU lists and the check
  as separate steps (a chunk from a CPU list or the heap, a free to a list or the heap); the limit is checked after
  every step, also between the reads – 20 690 states. `heap.rs` says that `reserve()` and the model change together.
  Still 404 tests.

## v0.90.13 — 2026-12-12 (NTP TEST: the number of ignored kiss-o'-death answers is not fixed)

- **NTP TEST, NTP answers 8 and 9** (`user/tests/ntptest.rs`; case 121 in a KVM run): the server sends an
  unauthenticated kiss-o'-death, then the real answer. Under load the query may go twice (the test already allows up
  to 2 queries) and each copy draws its own KoD, so `nettime` said "3 answer(s) ignored" where the test wanted
  exactly "1". It now takes "N answer(s) ignored (the last: unauthenticated kiss-o'-death (ignored))" with N ≥ 1,
  and still wants code 0 and ", authenticated (NTS)" – a KoD that was believed would still fail. The second time
  this case failed in KVM (the rule: the second time the test is fixed, not repeated). Still 404 tests.

## v0.90.12 — 2026-12-12 (a model check of the heap reservation)

After the second review of v0.90.11 (the reviewer withdrew the point about `before`; the race test in QEMU proves
nothing by luck, so a proof on the build host). Nothing in the kernel changes.

- **MEM HOST TEST 5/6** (`tests/memhost.rs`) also checks a model of `heap::reserve` / `HeapTicket`: every interleaving
  of 3 tasks, one atomic step at a time – add to `RESERVED`, read `used` and check or roll back, allocate the ticket in
  chunks while holding it, drop the ticket, free the blocks. After every step the heap in use plus what accepted tasks
  may still allocate stays within the limit (not used + `RESERVED`, which counts a holder's blocks twice on purpose
  until it drops its ticket); tickets are refused; at the end nothing is promised. Two broken orders must be caught –
  `used` read before adding (the order before v0.90.11) and the ticket dropped before allocating – or 5/6 fails. About
  1 900 states, a fraction of a second. Still 404 tests.

## v0.90.11 — 2026-12-12 (heap reservations: no check against an old `used`)

A fix after the review of v0.90.10, before syscalls reserve (plan `V091-PLAN-ver8`, §5 A).

- **`heap::reserve`** (`kernel/memory/heap.rs`, also the normal image): it read `used` first and added to `RESERVED`
  afterwards – a caller preempted in between could check against an old `used`, while another holder allocated and
  dropped its ticket (`RESERVED` down, its blocks still in use), and get room that was gone. Now the bytes go into
  `RESERVED` first, then `used` is read (acquire) and checked, and on failure they come out again; a holder allocates
  before it drops its ticket and the drop is a release, so the check after the add sees those blocks. Two callers at
  the very edge may both be refused (on the safe side). `USED` is written with release. Comments say why, and that the
  CPU lists' bytes are an unlocked sum (bounded far below the 8 MiB reserve).
- **DESOFS TEST 31**, third part (`reserve_race`): the heap promised away down to 640 KiB of room, 6 kernel tasks × 40
  rounds reserve 192 KiB, allocate it holding the ticket, drop the ticket, keep the blocks a moment, free them; the
  heap in use must never pass the limit minus the filler tickets (+1 MiB for the rest of the kernel), some
  reservations must be refused, and at the end nothing is promised and nothing was given back twice. Still 404 tests.
- `[MEM] detached …` keeps only `grows`, `refused`, `alloc_kib` (`live_kib` / `peak_kib` did not see the index freed
  at unmount – the self-tests' 13 MiB was every test volume's growth added up). `Detach`'s comment says the flag is in
  the task (it follows it across switches). ARCHITECTURE: the reservation order; the untested branch of `grow` (the
  allocator gives more than asked and the cache budget cannot take it) named as untested.

## v0.90.10 — 2026-12-12 (heap reservations; the DeSoFS cache index grows only with room)

The next part of v0.91.0 (plan `V091-PLAN-ver7`, now `ver8`; §4 and §6.2.2). Also in the normal image.

- **Reservations** (`kernel/memory/heap.rs`): `heap::reserve(bytes) -> Option<HeapTicket>` promises heap room before
  the work starts – used − cached + promised + bytes + the 8 MiB reserve must stay ≤ 64 MiB, checked and added in one
  compare-exchange loop on `RESERVED`; the ticket gives the bytes back exactly once, when dropped (a give-back below
  zero is counted, never wrapped). `heap::admit` (the syscall gate) counts the promised bytes too. Nothing allocates
  through it – a promise only. Syscalls do not reserve yet (next part).
- **DeSoFS cache index** (`kernel/fs/desofs/cache.rs`): `BlockCache::grow` takes a reservation for the new slots and
  table before it grows; without room the index does not grow, the insert is refused and the cache goes on replacing
  blocks (Clock) – the cache no longer takes room the gate has promised. The ticket goes at the end of `grow`; the
  index is then ordinary `used`, seen by the gate.
- **Heap measurement** (`heapacct.rs`, self-test build): `Detach` – allocations inside `grow` are the cache's, not
  the calling syscall's (its `held` / `kept` and the calibration window leave them out); `[MEM] detached (DeSoFS cache
  index): grows=… refused=… alloc_kib=… live_kib=… peak_kib=…` and `[MEM] reserve: now_kib=… underflow=…`. The
  window's peak is LIVE-based, and LIVE includes the index too: the owner's detached bytes (signed – the old index
  freed lowers LIVE as well) are taken off each peak (first run: `unlink:desofs` still showed 285 KiB `held` with
  111 KiB `alloc`).
- **DESOFS TEST 31** (the cache's global limit) gets a second part: with the heap promised away in tickets a fresh
  cache's first insert finds no room – the index does not grow, the insert is refused, `grow` reports it; with the
  tickets back the insert works and nothing stays promised. Still 404 tests.

## v0.90.9 — 2026-12-12 (/bin/memcal: errors are not a pass)

- `/bin/memcal` (`user/tests/memcal.rs`) still tries every case when one fails, but ends with code 2 when any case
  failed (0 only with no errors; 1 as before when it cannot start). Until now it always ended with 0, so the kernel's
  MEMCAL TEST said PASS and `tests/memcal.sh` DONE even with errors – "every case was tried" and "every case worked"
  are now two things. `logs/memcal-result.txt` is written either way. The kernel's FAIL line names both codes
  (`kernel/user/test_soak.rs`).

## v0.90.8 — 2026-12-12 (heap measurement before the quotas: kept, switch-out; munmap without heap)

The first part of v0.91.0 (plan `V091-PLAN-ver5`, §4 and §6.2): what the calibration did not say yet. Self-test build
only, except `munmap`.

- **`kept`** (`kernel/memory/heapacct.rs`): a clean window also records the call's own `run` at the end – what its
  allocations still held after it returned (a cache, an object), not a buffer of the call. `[MEM-CAL] … kept_max_b=…
  kept_max_kib=…`. (First taken from LIVE at the end minus LIVE at entry; another CPU's allocation counted in LIVE but
  not yet as noise when the window closed showed up as `kept` of calls that allocate nothing – `uptime` 64 KiB.)
  For `write` / `unlink` / `open` on DeSoFS (held 599 / 537 / 281 KiB) it separates the cache index from the commit.
- **Switch-out** (`heapacct::on_switch_out`, called from `sched::schedule` for a task that is not ending): what the
  current syscall holds when its task leaves the CPU – blocked or preempted. `[MEM-SWITCH] SYS_x switched_calls=…
  held_blocked_max_b=… held_preempted_max_b=…` for every row where it was above 0. Kernel code is preemptible outside
  spinlocks, so a call that holds heap across a switch is not bounded by the number of CPUs – the sum in the plan
  (§5 B) needs these numbers.
- **`munmap` allocates nothing** (`kernel/user/vm.rs`, also the normal image): it changed the area list through a copy
  (`out`, up to 4096 × 24 B = the 96 KiB the calibration found); now it changes the list in place, and every `insert`
  (`mmap`, which may be refused) keeps room for one more area, so the hole a `munmap` cuts needs no heap. The list
  doubles as before but never past 4097 entries (with room for one more, plain `reserve` doubled 4096 to 8192: `mmap`
  192 KiB in the first run).
- `/bin/memcal`: `snapshot restore` on the unmounted volume (every round), RAM disks of 1, 64 and 128 MiB with
  `[MEMCAL] ramdisk N MiB: heap +X KiB` (the frame list: 2 KiB a MiB). `tests/memcal.sh` shows the `[MEM-SWITCH]`
  and ramdisk lines too. Still 404 tests.

## v0.90.7 — 2026-12-10 (kernel heap calibration: how much heap one call holds at once)

The first step of v0.91 (kernel heap quotas). The measurement of v0.90.4 showed that neither `alloc` nor `rise` says
how much heap a syscall holds at once (`spawn` 308 KiB / 4 KiB, `sysctl` 13.8 MiB / 192 KiB), so the quotas will come
from a third number. Self-test build only – nothing changes in the normal image or in what the system does.

- **Clean windows** (`kernel/memory/heapacct.rs`): one call at a time owns a window – LIVE at its entry, the highest
  LIVE while it allocates; any allocation or free by another task or an interrupt during it is noise. With at most
  16 KiB of noise the window is a clean sample: what the call held. Calls that never return or mostly wait do not take
  the window; a window held over 2 s goes to the next call. `[MEM-CAL] SYS_x held_max_b=… clean=… noisy=…` for every
  row, in every run (self-tests, soak).
- **Sub-rows** `sysctl:<action>` (16 actions) and `unlink:<file system>` (desofs, ramfs, fat32, other) – `[MEM]` lines
  for each branch, so the 13.8 MiB of `sysctl` gets a name.
- **`tests/memcal.sh`** (new, not part of `tests/test.sh`): QEMU with the fw_cfg phase `memcal`; `/bin/memcal`
  (`user/tests/memcal.rs`, new) makes the heavy syscalls one after another on a quiet system, 5 times each – files on
  DeSoFS and ramfs, spawn of the largest program, the largest channel message, a full pipe, 16 MiB mmap, the sysctl
  actions (format and repair only on a RAM disk it makes) – and the [MEM-CAL] lines go to `logs/memcal-result.txt`,
  largest first.
- Fixes after the first `tests/memcal.sh`: the `memcal` phase skips the boot self-tests (`skip_boot()`); `/bin/memcal`
  opens the directory with `O_READ`, gives `/bin/args` the most the kernel takes (32 arguments, 4096 bytes), waits
  for W_WRITABLE on pipe write ends, and its child sleeps 5000 ms (the argument is in ms).
- `live_on_alloc` (`heapacct_math.rs`) returns LIVE after the allocation (the window's peak). Still 404 tests; 96 programs.

## v0.90.6 — 2026-12-09 (MEM HOST TEST: the broken copy must be caught by all 5 parts)

From a code review of v0.90.5: `tests/memhost.sh` passed 6/6 when the broken copy of `heapacct_math.rs` failed at
least one part – a part that had stopped checking anything would have gone unnoticed. Now all 5 parts must fail on
it; otherwise 6/6 is a FAIL listing the parts that let it through. Still 404 tests.

## v0.90.5 — 2026-12-09 (heap measurement tests: a real sleep, two CPUs, the overflow counters; MEM HOST TEST)

From a code review of v0.90.4: three cases of ALLOC TEST 6/6 did not require what they were meant to check.

- **Case 6** – a kernel task now really sleeps (1 ms at a time, up to 1000 times) inside its scope until it wakes
  on another CPU; with 2+ CPUs not moving is a FAIL (before: `yield` only, and "not seen" still passed). The test
  task waits in turns – asleep, so a task that slept elsewhere wakes on CPU 0, and busy, so one that slept on CPU 0
  wakes elsewhere. Sleeping allocates nothing, so the scope is still checked to the byte.
- **Case 7** – with 2+ CPUs the two tasks must run on two different CPUs (up to 5 tries; before: one was enough), and
  both must have seen the two blocks held at the same time.
- **Case 9** – also the overflow counters' functions (a task's / an interrupt's, `LIVE`, table, dead tasks) at
  u64::MAX − 1 and u64::MAX, and `LIVE`'s own add and remove (below zero, past u64::MAX, above the heap) – on local
  counters; the real ones at u64::MAX would spoil the run's `[RESULT-MEM]`.
- **One source for the arithmetic:** `kernel/memory/heapacct_math.rs` (saturating additions, `LIVE`'s add and remove,
  the margin, the overflow counters), included by `heapacct.rs`.
- **MEM HOST TEST** (new, `tests/memhost.sh`, before QEMU): that file compiled for the host – 5 parts at the edges,
  including `LIVE` from 4 threads at once – and 6/6: a broken copy (wrapping additions, an i64 margin, a wrapping
  counter, `LIVE` below zero) must fail; a copy that passes, or cannot be made, fails the test. Counted like the other
  host tests: 404 tests (398 + 6), the summary shows "MEM host: 6/6".

## v0.90.4 — 2026-12-09 (kernel heap measurement in the self-test build)

Before the kernel heap gets limits per syscall, kernel task and interrupt, the self-test build measures how much
each of them allocates. It only measures – the normal image is unchanged (`nm build/kernel.elf | grep -ci heapacct`
gives 0 after a plain `./build.sh`) and no allocator decision depends on it.

- **What is counted** (`kernel/memory/heapacct.rs`, in the allocator's `block_size` bytes): per syscall `alloc`
  (bytes the task allocated itself, exact) and `rise` (highest allocated-minus-freed, approximate); per kernel task
  the same over its whole life; per CPU the same for hardware interrupts (never charged to the interrupted task);
  `LIVE` / `PEAK_LIVE` (bytes held by callers and their peak) and `PEAK_USED` (the heap's own `used` peak).
- **Counted exactly once:** only at the two entries of `GlobalAlloc` (after a non-null pointer; before a block goes
  back), never in the per-CPU list refill and drain. The counters live in the task, so a syscall that sleeps and
  wakes on another CPU is counted whole.
- **No silent wrap:** every counter saturates – the overflow counters too – and a result with an overflow (or a peak
  above the heap) is `reliable=no`.
- **The result:** `[MEM]` lines (every syscall used, the 5 kernel tasks with the highest peak, interrupts per CPU)
  and `[RESULT-MEM] … heap_free_min_kib=… reserve_margin_min_kib=… over_admit=… ungated_alloc=… live_drift_b=…
  overflow=… reliable=…` at the end of the self-tests and of the soak; `tests/test.sh` shows both.
- **ALLOC TEST 6/6** (new, one line): 10 cases – a real `write` through `syscall_dispatch` (pipetest), a free before
  an allocation, someone else's free, the timer interrupt, a kernel task's peak, a scope across a switch, two CPUs
  at once, a known sequence (exact numbers), overflow and the arithmetic at u64 / i64 edges, every allocator path
  (list hit, refill, large block, drain) counted once. 398 tests.

## v0.90.3 — 2026-12-09 (lock detector: a verdict never carries over to a new holder)

From a code review of v0.90.2: when a window closed, the verdict was about the holder seen up to its end, but the
next window's snapshot read the holders again – a lock that changed hands exactly then got the new holder recorded
with the old holder's verdict ("ran"), so a frozen new holder could have had the 10 s panic instead of 60 s. Now the
snapshot's mask must be the one the verdict is about (also to or from nobody); otherwise "not judged yet".

- Window check of LOCK TEST 7: 11 cases (new: the holder the same to the window's end, changed just before the next
  snapshot – not judged). The same check fails on v0.90.2's code (run on the build host). Still 397 tests.

## v0.90.2 — 2026-12-09 (lock reports judge the holder by the last window of the wait)

From a code review of v0.90.1: the detector took one snapshot of the holder's work when a wait began, so one timer
tick at the start was enough for "the holder ran" until the end – a CPU the host stopped later still got the 10 s
panic, and a lock that changed hands was judged by its old holder. Now:

- **A window instead of the start:** every half of the time to the report (50 ms … 1 s; 1 s for the usual 2 s
  report) the holder's work is compared with the window's start and a new window begins. The verdict – ran / did
  nothing – is about the last full window; reports give its measured length ("… in the last 1003 ms").
- **A consistent snapshot:** the holders' mask is read before and after their work; when they differ (the lock
  changed hands meanwhile) the snapshot is not taken. A new holder starts over: "the holder changed - not judged
  yet".
- **The rule:** past 10 s panic when the holder ran in the last window (or nobody is known to hold it); when it did
  nothing or is new – at 60 s.
- **"holder now":** after the report, a change of the verdict gets one line with the current holder (at most 8 per
  wait), so the log shows when a CPU stopped or ran again.
- **LOCK TEST 7/7:** the rule (7 cases, no offline CPU needed any more), the window on made-up work and masks
  (10 cases: work only before the window = did nothing, a new holder, a mask that changes during the snapshot, the
  window length), and a fourth live report – a writer that works 500 ms and then stops 700 ms with interrupts off:
  the report says it ran, a "holder now" line that it did nothing. Still 397 tests.

## v0.90.1 — 2026-12-08 (lock reports say who holds the lock and whether its CPU runs; fail logs kept)

Twice a full `tests/gui-mutants.sh` hung on its 7th mutant (v0.86.0, v0.87.2; ended with `rwlock 'ramfs tree':
deadlock`), and both logs were overwritten by later runs. The signs point at the host not running QEMU's CPU, but a
real lock cycle was not ruled out – the detector could not tell the two apart. Now:

- **ramfs `seal()` keeps the lock rule.** It took a file's sleeping mutex under the tree's spinlock (the file's header
  forbids it; a busy file would have slept with a spinlock held). Now the tree only finds the node and clones the
  file; the file is locked and sealed after the tree is let go. It runs once at boot on a file nobody uses, so it was
  not the hang – but a bug.
- **An rwlock names its holder:** the writer's CPU and the place of `write()` (`#[track_caller]`, as spinlocks already
  had), and the CPUs holding it for reading (a mask, one bit per CPU). The 2 s report, for example:
  `[LOCK] possible deadlock: CPU 1 waits 2000 ms for rwlock 'ramfs tree' (writer CPU 2 at kernel/fs/ramfs.rs:307;
  readers on CPU none; writers waiting 1); the holder ran`.
- **Does the holder's CPU run?** (spinlocks and rwlocks) Its timer ticks (the PIT on CPU 0, the LAPIC timer on the
  others) and spins in a lock's wait loop are counted at the start of the wait. "the holder ran" – panic after 10 s
  as before; "the holder did nothing (no timer tick, no spin) - its CPU is not running (host?)" – the panic waits
  60 s, and the wait ends by itself if that CPU comes back. The panic line says which of the two it was.
- **LOCK TEST 7/7** (new): the panic rule (6 cases; the two "did nothing" ones need an offline CPU), then three
  reports on a test rwlock – a writer and a reader (the right CPU, "ran") and a writer spinning with interrupts off
  ("did nothing").
- **Fail logs are kept:** `tests/test.sh` that does not pass copies the logs it wrote to `logs/fail-DATE-TIME.log`
  (and `…-PHASE.log`); `gui-mutants.sh` / `audio-mutants.sh` keep a mutant not caught (or a hang) as
  `…-NAME-FAIL-DATE-TIME.log`. The mutant scripts run `test.sh` with `DESO_KEEP_FAIL_LOGS=0` (a caught mutant is a
  failing run). The next run overwrites none of them.
- **Program names `[a-z0-9_]+` only** (from a code review of v0.90.0): `tools/check-names.sh` and `tools/abigen.py`
  refuse anything else – `build.sh` splits `<name> <path>` at the first space. NAMES HOST TEST 4/5: a name with a
  space and one with a capital letter refused; `names host: 5/5`; 397 tests.
- `docs/GUIDE.md`: the programs' four folders named in one sentence (not "everything in `user/bin/`").

## v0.90.0 — 2026-12-08 (user/ in folders: bin, drivers, services, tests – nothing changes in the system)

`user/bin/` held 95 programs: drivers, services, tools and about 50 test programs side by side. Now:

- `user/drivers/` – netd, usbd, audiod, edud (each claims its device);
- `user/services/` – init and the services without a device: windowd, timekeeper;
- `user/tests/` – the test programs and benchmarks the kernel self-tests run (54, `echod` among them);
- `user/bin/` – the 34 programs for the user.

In the running system nothing changes: every program is still `/bin/<name>` (the initrd list is flat; the same 95
names before and after), the service manifests, protocols and ABI are as they were. The files' contents did not change
(they include `../lib/…` and `../../common/…`, and the new folders are as deep as `bin/`).

- **One name rule:** `tools/check-names.sh` lists the programs of the four folders and stops on a name in two folders or
  a file that is not `<name>.rs` (there is only one `/bin/<name>`). `build.sh` builds the list it prints;
  `tools/abigen.py` keeps the same rule (a name in two folders is an error, never "the first one found") and copies the
  four folders for its mutations.
- **NAMES HOST TEST** (`tests/test.sh`, after the build): a good tree, a name in two folders, a file that is not a
  program, and `user/` against `build/user` – one line per check like the other host tests, `names host: 4/4`;
  395 tests.
- Paths in comments and documents updated (`kernel/initrd.rs`, the `[FS] /bin` line, `user/README.md` with the folders,
  `docs/`); old entries of this file keep the paths they had.

## v0.89.1 — 2026-12-06 (headphones: a jack that does not answer switches nothing)

From a code review of v0.89.0:

- **A jack read without an answer is no longer "unplugged".** GET_PIN_SENSE that timed out (100 ms) counted as an
  empty jack – with headphones in, one lost answer would have switched the speakers back on. Now `jack_state` gives
  three results: plugged, empty, not read; not read switches nothing (the last state stays), the jack is read again
  100 ms later, 3 times in a row at most; counted in the status (`jackunread=`). Not read at start: taken as empty
  (every output plays, as without a jack) and read again.
- **SET_UNSOLICITED_ENABLE must be answered.** A pin that did not answer left audiod waiting for announcements that
  might never come. Now announcements are switched off again (every noted pin, GCTL.UNSOL) and the jack is read every
  250 ms (`jackmode=sense`), with a line in the log.
- The unused mask of pending announcements removed (every jack is read anyway).
- Jack check at start: 13 cases (4 new for `jack_state`); a new mutant `timeoutempty` (an unanswered read taken as
  empty) – `tests/audio-mutants.sh` 8.

## v0.89.0 — 2026-12-06 (sound: headphones plugged in switch the speakers off – the codec's announcements)

On the test laptop the speaker and the headphones played at once. Now a headphone jack that detects plugs is followed
as Linux and Windows do it:

- **Which jack:** a headphone pin with "presence detect" in its capabilities, "jack" in its default configuration and
  no "no presence detect" (the laptop's 0x21; its speaker 0x14 is fixed). QEMU's codec has none – nothing changes there.
- **Switching:** while something is plugged in, the speakers' pins have their output off (only the OUT / HP bits of
  the pin control change, the rest is read and kept); pulled out – on again. Line outputs and headphones stay on.
  The decision is one function without hardware (`route`).
- **Codec announcements (unsolicited responses):** GCTL.UNSOL on (read back), SET_UNSOLICITED_ENABLE on the jack pin,
  INTCTL.CIE – the RIRB interrupt (MSI) wakes audiod also when nothing plays, otherwise it sleeps. The jack is read
  (GET_PIN_SENSE) 100 ms after the last announcement. An announcement that arrives while a command waits is kept,
  never taken for its answer – one function (`rirb_entry`) decides for both paths. After waking, RIRBSTS is cleared
  before the entries are read (at most 4 rounds); a RIRB overflow is counted once and the jack read again. INTCTL is
  set in one place (`set_intctl`), so starting and stopping a stream keeps the RIRB interrupt.
- **Without MSI** the RIRB is looked at every 250 ms (one register); when the controller does not keep GCTL.UNSOL or
  the pin cannot announce, the jack is read every 250 ms. Every OPEN reads the jack again.
- **Cleanup:** a pin is noted before its SET_UNSOLICITED_ENABLE goes out; at the end (also after a failure) every noted
  pin has announcements switched off, then GCTL.UNSOL, then the reset as before.
- **Jack check at start** (like the BDL check): `route` on 5 made-up sets of outputs and `rirb_entry` on 4 made-up RIRB
  entries – `jack check: 9 cases OK`, otherwise `jack check FAILED` and exit 10. Two new mutants, `nojackmute` (the
  speakers always play) and `unsolanswer` (an announcement taken for an answer) – `tests/audio-mutants.sh` 7.
- **Status** (internal): `jack=`, `output=`, `jackmode=none|events|polling|sense`, `jackevents=`, `unsol=`, `rirbover=`,
  `pins=` (each output pin's control read from the codec); the status buffer 512 bytes (in `volume` and audiotest too –
  the line could already be longer than their 256).
- **`volume`** shows the output that plays (`(speaker)`, `(headphones)`); `volume -v` prints the whole status line.
- AUDIO TEST: the jack check line on both audiod starts; audiotest 51 checks (49 before) – no jack followed in QEMU and
  every pin's output on, `volume -v`.
- PCI WAKE TEST: after the final `wake` the card must be in D0 with decoding on, otherwise FAIL (the network tests
  after it need it).
- "audio 1.0" unchanged, ABI unchanged.

## v0.88.5 — 2026-12-06 (PCI WAKE TEST wakes the card again when it fails; the volume answered is the lowest)

From a code review of v0.88.4:

- **PCI WAKE TEST cleans up after a failure.** It put the e1000e in D3hot with decoding off and returned on the first
  failed check – leaving the network card asleep for every network test after it (a dozen failures hiding the one
  that mattered). The checks are now a function of their own (`wake_checks`); `wake` is called once more afterwards in
  every case – nothing to do when they passed.
- **audiod: VOLUME_SET answers the lowest volume really set.** The answer came from the first amplifier only; with
  several converters whose amplifiers have different step counts it could say louder than one of them plays. Now the
  lowest of all (the test laptop has one converter for both outputs – no change there).

## v0.88.4 — 2026-12-06 (sound: the `volume` command; PCI WAKE TEST – the D3 -> D0 path tested)

From a code review of v0.88.3:

- **`/bin/volume`** – `volume` shows the sound service's volume (0–100, "(muted)" at 0), `volume N` sets it; it sends
  only VOLUME (or asks for the status) to the first service that answers "audio 1.0", so it works without playing
  anything – not while another program plays (busy). Exit 0 done, 1 no service or busy, 2 a bad argument, 3 refused.
  AUDIO TEST: audiotest 49 checks (45 before) – `volume 40` through the shell, the same number shown by `volume`,
  `volume 101` refused, `volume 100` (the recorded tone stays at full volume).
- **PCI WAKE TEST** (new suite, right after IOMMU TEST): on the laptop both sound controllers were in D0 with decoding
  off, so `wake`'s D3 path – D0, 10 ms, the BARs written back – had never run. The test puts the e1000e 00:03.0 (its
  power state is writable in QEMU 8.2) in D3hot with memory decoding off before any service claims it; `wake` must
  report D3 and decoding off, leave it in D0 after at least 10 ms with the BARs unchanged and decoding on, and its
  STATUS register must answer. QEMU 8.2 keeps BARs mapped in D3 (newer QEMU unmaps them) – decoding off is what makes
  the registers vanish here.
- 50 suites, 391 tests.

## v0.88.3 — 2026-12-06 (the sound controllers on the test laptop: a claimed device is woken first)

On the test laptop both HD Audio controllers (the graphics card's 01:00.1 and the chipset's 05:00.6) failed at once:
`controller did not enter reset`, five times each, then `broken`. In QEMU the firmware turns every device on; on real
hardware a controller the firmware does not use may be left asleep (D3) or not decoding its registers – then every
register reads as all ones and the reset bit never clears. The kernel only turned decoding on with bus mastering
(`dma_alloc` / `irq_bind`), and audiod resets the controller before either.

- **`dev_claim` wakes the device** (`pci::Device::wake`, as Linux's `pci_enable_device`): power state D0 if it was in
  D3 (10 ms, then the BARs written back), memory decoding on; a change is logged
  (`[PCI] 05:00.6: handed to a service: power state D3 -> D0, memory decoding on`).
- audiod: when the reset fails and the registers read as all ones, it says so.
- On the test laptop the cause was memory decoding: `[PCI] 01:00.1` and `05:00.6: handed to a service: memory decoding
  on` (both were in D0). Then audio1 (05:00.6, codec 10ec:0257): speaker pin 0x14 and headphones pin 0x21, both from
  converter 0x02, MSI, the stream check 8 periods in 170 ms with 8 interrupts; `tone 440` and `tone 1000 3000` heard
  (48000 / 144000 frames, 0 underruns) – with headphones in, from the speaker and the headphones at once (no jack
  detection yet); `kill audio1` – restarted, plays again. audio0 (01:00.1, the graphics card's codec 10de:0099): no
  analog output – "no driver", not restarted.
- `tests/README.md`: the host test ports can be taken by another program (a VPN client held 58638) – how to reserve them.

## v0.88.2 — 2026-12-06 (handle 0 is never "no handle": usbd and timekeeper; `play` cannot underflow)

From a code review of v0.88.1 – the pattern that broke audiod without MSI, looked for everywhere:

- **usbd:** a stick's channel to the kernel was "not attached yet" while 0. A stick whose channel got handle 0 (usbd
  starts without a stdin; only its MSI handle usually takes 0 first) would have been attached again in every loop –
  a new channel and a new `blk_attach` each time – and its channel never closed. Now `Option<u64>`.
- **timekeeper:** the NTP query sockets were closed only when not 0; timekeeper has no device and no interrupt, so its
  first socket can be handle 0 – it stayed open after every synchronisation. Now `Option<u64>`.
- Looked through as well, no change needed: netd (connections have their own `dead` flag), windowd, edud, echod
  (clients counted, not marked by 0), init (its handle 0 is its stdin; channels never get 0), the programs started
  from the shell (stdin is handle 0).
- **`play`:** the "file is cut" message subtracted the data's start from the file size – a file shrunk between the
  two looks would have underflowed it; now `saturating_sub`.
- `docs/ARCHITECTURE.md` (Handles): a new handle takes the lowest free number, 0 included – never "no handle".

## v0.88.1 — 2026-12-06 (sound: `play` refuses cut and damaged WAV files; "audio 1.0" checks its reserved bytes; tested without MSI)

From a code review of v0.88.0:

- **`play` played a cut file as if it were whole.** When the file ended before the length its data chunk gave, the
  read loop just stopped, the program sent DRAIN and printed "frames played" with exit code 0. Now the header walk
  checks everything before the sound service is asked: every chunk must lie inside the RIFF length (`the "data" chunk
  (N bytes) goes past the end of the RIFF data`), the data must be whole frames of 4 bytes (`not a whole number of
  frames`, before it was cut down to them silently) and the file must hold all of it (`the file is cut: the data chunk
  says N bytes, the file has M`) – exit 2, nothing played. A file that still ends early while playing (changed under
  it, a read error) ends with exit 2 and no "played" line.
- **"audio 1.0": every reserved byte must be 0 and every short request exactly 4 bytes.** audiod accepted OPEN with
  bytes 10–11 set, DATA with header bytes 2–3 set, and DRAIN, VOLUME (byte 3) and POSITION of any length from 4 bytes.
  All of these are now `ERROR_INVALID_ARGUMENT` (`docs/audio/PROTOCOL.md`: the rule and the refusal table), so the bytes
  can get a meaning later without old programs being misread. `tone`, `play` and `user/lib/sound.rs` already sent
  zeros; ABI and protocol version unchanged.

Found by the new start without MSI:

- **audiod never answered its first program on a controller without MSI.** It kept "no program" as channel handle 0 –
  but 0 is an ordinary handle number: with MSI the interrupt handle takes it first, without MSI the first program's
  channel got it, so audiod took the program in and went on as if nobody were there (it waited on the connection
  channel only, the program's "version" was never read – audiotest: "version timed out", `ps`: audiod blocked). The
  program is now `Option<u64>`.

Tests:

- AUDIO TEST: audiotest 45 checks (34 before) – OPEN with bytes 10–11 not 0, VOLUME of 5 bytes and with byte 3 not 0,
  DATA with header byte 2 not 0, DRAIN of 5 bytes, POSITION of 8 bytes, all refused (on a connection of their own – the
  refusals count towards the 16 bad messages); `play` of a cut file, of data that is not whole frames and of a data
  chunk past the RIFF length – each refused with its reason and nothing played.
- **AUDIO TEST without MSI**: `tests/test.sh` starts QEMU once more after a passing first start, with `intel-hda,msi=off`
  and only AUDIO TEST (phase `audio`, `logs/test-audio-nomsi.log`); audiod must say `no MSI - polling`, its stream check
  `0 interrupts (polling)`, audiotest sees `mode=polling` with `irqs=0` and passes every check. The kernel's part
  takes the mode from the controller (MSI capability) and accepts a controller without MSI only in the audio phase.
  The summary shows `audio without MSI: 1/1`; 2 more tests (390). When the first connection fails, audiotest says
  how (connect / the answer / the time, the service's state) and shows audiod in `ps`; the audio phase prints the
  warm-up run's result (`[AUDIO TEST] warm-up run: …`).

## v0.88.0 — 2026-12-06 (sound: the HD Audio driver `audiod` in user space, "audio 1.0", `tone` and `play`)

The driver – controller and codecs (QEMU):

- **`/bin/audiod`** – the sound service, one per HD Audio controller (`user/etc/services/audio.svc`: PCI class 040300,
  up to 2 – `audio0`, `audio1`), in Ring 3 like netd and usbd. At start: the controller reset first (streams and command
  rings a previous driver left running are stopped and reported, CRST 0 → 1), CORB / RIRB with 256 entries (one
  command at a time, RIRBCTL's response bit on, RIRBSTS cleared after every answer), the codecs' audio function groups
  walked for analog outputs (speaker, line out, headphones – the pin's firmware configuration – and the converter
  behind it, through mixers / selectors), every node of each output powered up, unmuted at 0 dB, routed, the pin
  enabled (EAPD where it has one), the converter on stream 1 at 48 kHz / 16 bits / stereo; its own BDL check on 9 lists
  it must refuse; then one output stream over silence until 8 periods are done – the BDL, the DMA through the IOMMU,
  the position and the interrupt checked.
- Digital-only controllers (a graphics card's HDMI / DisplayPort audio): `no analog output ... - no driver`, exit 78
  – init shows "no driver" and does not restart it. Codecs that do not answer commands: an error (exit 8), restarted.
- Interrupts: MSI (`irq_bind`); the kernel gives Ring 3 drivers no INTx, so a controller without MSI is polled every
  5 ms – the start line says which.
- DMA: every buffer the controller touches comes from `dma_alloc` (one page for CORB, BDL and RIRB, 256 KiB of stream
  data); every BDL is checked before it is programmed (`bdl_check`: 1–32 entries, inside the stream buffer, 128-byte
  aligned, adding up to the stream size, a multiple of 4 bytes, at most 256 KiB).
- An ordinary end stops every output stream (RUN = 0, read back), the rings and puts the controller into reset; a
  killed audiod is cleaned up by the kernel in the existing order (MSI off, bus mastering off, the IOMMU domain
  blocked and confirmed, only then the pages) and the next audiod resets the controller first.

The protocol and the programs:

- **"audio 1.0"** (`docs/audio/PROTOCOL.md`, `user/lib/audio_proto.rs`): `version` → `audio 1.0`; OPEN (format S16_LE,
  rate in Hz – only 48000, 2 channels, buffer in bytes – a multiple of 4, 4096 … 256 KiB) → OPENED; DATA (frames in the
  message, at most 4092 bytes – the program never gets the controller's memory); DRAIN → DRAINED; VOLUME 0–100 →
  VOLUME_SET with what was really set; POSITION (frames of the program's data taken since OPEN, u64, in a message, never
  through shared memory, never going back; underruns; bytes taken – the program's flow control); ERROR with the ABI's
  code and the refused request. One program at a time (a second one: ERROR(busy) and closed); 16 refused messages
  close a connection; a program that goes stops its stream at once.
- Inside audiod: the program's queue (its buffer) and a ring of 8 periods of 512 frames in the DMA buffer; each
  finished period is counted and refilled (MSI, a 50 ms look as well; without MSI every 5 ms); the stream starts at
  16 KiB queued or DRAIN and stops when everything is played.
- Volume: onto every converter's output amplifier – 100 = its 0 dB step, 1–99 below it in proportion, 0 = mute; never
  above 0 dB.
- **`tone HZ [ms]`** (a sine, half of full scale) and **`play FILE.wav`** (PCM 48000 Hz, 2 channels, 16 bits; anything
  else refused, saying what the file has) – both through `user/lib/sound.rs` (connect to the first `audio0` …
  `audio3` that answers, flow control, DRAIN).
- `run-qemu.sh`: an HD Audio controller always; `SOUND=pa` / `pipewire` / `alsa` to hear it on the host, `SOUND=wav` to
  record `logs/sound.wav` (default `none` – silent).

Tests:

- **AUDIO TEST** (2 parts): QEMU's first start in `tests/test.sh` gets `-device intel-hda` (00:0a.0, MSI) with
  `-device hda-output` and a wav backend (`logs/test-audio.wav`, 48 kHz stereo); `/bin/audiotest` through the real init:
  the version and status, every refusal of "audio 1.0" and a second program, the volume (0 dB at 100, below at 50,
  muted at 0, 101 refused), `tone 1000 1000` through the shell (48000 frames), `play` with a good file and two it must
  refuse, a program that closes while it plays (the controller's RUN bit 0 afterwards), `kill audio0` while it plays
  (ERROR_CLOSED; the new audiod reports and resets the stream left running), 16 bad messages; afterwards the
  controller is free, bus mastering off, the MSI vector and every DMA frame back.
- **AUDIO WAV TEST** (`tests/audio-wav.py`, on the host after the first start): the tone in the recording – 1000 Hz
  ±1 %, 1000 ms ±5 %, both channels equal, no gap over 1 ms.
- **`tests/audio-mutants.sh`** (`DESO_AUDIO_MUTANT`, opt/deso/phase = "audio" – AUDIO TEST alone in a short start):
  `nobdlcheck`, `nostop`, `nowrap`, `rawvolume`, `nocrst` – each must fail with its own line.
- ABI 1.0 / 1.1: unchanged, no new syscall. A new service protocol: "audio 1.0" (`docs/abi/SERVICES.md`).
- Docs: `docs/audio/README.md` and `docs/audio/PROTOCOL.md` (new), `docs/abi/SERVICES.md`, `docs/ARCHITECTURE.md`
  ("Sound"), `docs/RELEASE.md` (limits), `docs/GUIDE.md`, `docs/README.md`, `tests/README.md`, `user/README.md`,
  `kernel/README.md`.

## v0.87.2 — 2026-12-05 (the look of decodesoft.pl; the close cross lights up under the cursor)

- **The look of decodesoft.pl** (its forum headings): a title bar #1B1B1B with a 5 px mark on its left – #007FD0 on
  the focused window, #404040 on the others – and the title 10 px from the left, #C7C7C7 (focused) or #808080; a
  subtle frame #2B2B2B, also as a line under the title bar; the desktop #1E1E1E; a program's own background #1D1D1D (a
  shade lighter than the bar). Before: a blue desktop, a black frame, a whole blue or grey title bar, a red cross
  always.
- **The close cross** is the bar's colour with the title's X; while the cursor is over it, it turns red (#BC2A4D) with
  a white X, and back when the cursor leaves (windowd keeps the window whose cross is under the cursor and draws both
  crosses again when it changes).
- `desogui::theme` (desogui 0.2.1): the palette for programs – `BACKGROUND`, `PANEL`, `PANEL_DARK`, `TITLE_BAR`,
  `FRAME`, `BORDER`, `ACCENT`, `DANGER`, `TEXT`, `TEXT_DIM`, `TEXT_MUTED`; windowd, `clock` and the window template use
  it.
- GUI TEST checks the new look: the bars, the marks (blue on the focused window, grey on the others), the X of an
  unfocused cross; part 12: clock's cross the bar's colour, red under the cursor, back when the cursor leaves, red
  again, then the click closes the window. A new mutant `nohover` (the cross never lights up)
  must fail GUI TEST 12 – `tests/gui-mutants.sh` 9 mutants.
- ABI 1.0 / 1.1 and "gui 1.0": unchanged.
- Docs: `docs/gui/README.md` ("The look"), `docs/abi/SDK.md`, `tests/README.md`.

## v0.87.1 — 2026-12-05 (desogui 0.2.0: a window cannot be misused without `unsafe`; two SDK programs at once)

- **desogui 0.2.0**: every field of a window is private – `id()`, `width()`, `height()`, `x()`, `y()` read them.
  Before, `w.w` and `w.h` were public, and a program could change them and make `pixels()` reach past the buffer
  without writing `unsafe` (found in the review of v0.87.0).
- `Canvas<'a>`: `Canvas::in_memory(&mut buf, w, h)` borrows the buffer, so the compiler keeps the canvas from
  outliving it (before, "the buffer must outlive the window" was only a comment); `Window` is `Canvas<'static>` – a
  window of windowd, as before. `damage`, `set_title` and `close_window` refuse a canvas in memory
  (`ERROR_INVALID_ARGUMENT`) instead of sending window 0 to windowd or unmapping the program's own buffer.
- `clock`, `guitest`, `windowd` and the window template use the new calls.
- `tests/sdk-test.sh`: a second program from the window template; two misuses that must not build – writing a
  window's width (E0616) and a canvas in memory outliving its buffer (E0597). **SDK TEST 3/3**: the two programs run
  together under `init testgui` (a shell script: `sdkwindow &`, `sdkwindow2 --once`, `kill gui`, `wait`) – the
  order of their lines shows two windows on the desktop at once (15 → 18 checks).
- ABI 1.0 / 1.1 and the protocol "gui 1.0": unchanged.
- Docs: `docs/abi/SDK.md`, `docs/gui/README.md`, `docs/gui/PROTOCOL.md`, `tests/README.md`.

## v0.87.0 — 2026-12-05 (desogui: the window library in the SDK; a program with a window built outside the repository)

- **`sdk/desogui`** – the window library, next to `desolib` in the SDK: `Gui` (connect to `windowd`, `svc connect
  gui`), `Window` (create, damage, close; `rect`, `circle`, `line`, `pixel`, `text`, `text_scaled`), `Events` and
  `Event`, `proto` (the "gui 1.0" numbers – `windowd` uses the same), `font` (DeSo Console). The library is 0.x and may
  still change (`desogui::VERSION` = "0.1.0"); the protocol "gui 1.0" underneath is versioned on its own.
- It replaces `user/lib/gui.rs` and `user/lib/guiproto.rs` (removed): `clock`, `guitest` and `windowd` link to
  `desogui` like any other program (`build.sh` builds `build/user/libdesogui.rlib` after `desolib`).
- `Window::in_memory` returns `Option`: `None` for a buffer smaller than w · h (or w · h past `usize`) – before, a
  short buffer was the caller's promise. GUI TEST 7 checks both refusals.
- The font moved with it: `sdk/desogui/font/DeSoConsole-Regular.ttf` and the generated `sdk/desogui/src/font.rs`
  (`tools/fontgen.py`); the kernel console includes the same file (`kernel/drivers/mod.rs`), so there is one copy
  (`kernel/drivers/font.rs` and the `.ttf` beside it removed).
- `sdk/deso-build.sh new DIR --window` – the window template `sdk/template/window.rs`: a 320 × 160 window with text, a
  rectangle and a circle, counts clicks, the cross or Escape closes it, `--once` ends after the first frame;
  `deso-build.sh` builds `desogui` next to `desolib` (same `rustc`, offline).
- **SDK TEST 3/3**: `tests/sdk-test.sh` makes the window template with the SDK alone, builds it (ABI 1.1 note, no build
  path), and SDK TEST runs it from `/disk/bin` through `init testgui … --once` – a window, its first frame on the
  screen, exit 0 (13 → 15 checks).
- Docs: `docs/abi/SDK.md` ("A program with a window"), `docs/gui/README.md`, `docs/gui/PROTOCOL.md`,
  `docs/ARCHITECTURE.md`, `docs/GUIDE.md`, `tests/README.md`, `user/README.md`, `kernel/README.md`,
  `tools/README.md`.

## v0.86.1 — 2026-12-05 (gui.rs: a clipped line lights exactly the pixels of the whole line; the TLB TEST hang looked into)

- `gui.rs` `line()`: the pixel at each step along the longer axis is worked out directly (the midpoint rule in 128-bit
  integers) and only the steps inside the window are visited – a clipped line now lights exactly the pixels the whole
  line would (the earlier clipping to the window and rounding of the clipped ends could miss a line passing within half
  a pixel of the edge, or move it by a pixel there); still any `i32`, no floating point any more.
- `gui.rs` `pixels()`: w · h in `usize` (no 32-bit overflow whatever the sides).
- `guitest`'s drawing check (GUI TEST 7): 91 lines between 14 points around and inside a 64 × 48 window – every edge,
  every corner, steep, flat, diagonal – drawn clipped and drawn whole in a bigger window: the same pixels.
- The one TLB TEST hang of v0.86.0 (KVM): not seen again in `LOOP=tlb:400` (400/400, 207–252 ms a round) nor in
  `LOOP=lock:200` (200/200, LOCK TEST 6 stops the PIT clock on purpose – it is the suite before TLB TEST); CPU 1 did
  not answer even the NMI – most likely the host held its virtual CPU, as with the earlier one-off USB / NTP failures
  under load; not proven, kept as an observation.

## v0.86.0 — 2026-12-05 (the first GUI: the kernel's screen and input, ABI 1.1; the window service)

- **The window service `windowd`** (`user/bin/windowd.rs`, manifest `gui.svc`: `grant screen`, `tests gui`, `files
  none`): the desktop in Ring 3 – a background, windows with a frame, a title bar and a close cross, a software cursor;
  click to focus and raise, drag by the title bar, keys to the focused window, movement to the window under the cursor;
  while a button pressed in a window is held, every button and movement goes to it until all are up; a KEY / BUTTON
  that does not fit into a program's channel is followed by RELEASED once there is room; the reserved second byte of
  every request must be 0;
  only the changed rectangles drawn and presented (16 a frame, the whole screen past half of it); 8 windows a
  connection, 64 in all, 64 MiB of buffers a connection, the 16th bad message closes the connection; a restart is a
  clean desktop. Protocol **"gui 1.0"** (`svc connect gui`; `docs/gui/PROTOCOL.md`); programs use `user/lib/gui.rs`
  (connect, create, damage, events, fill / pixel / line / text in the DeSo Console font); `create()` refuses absurd
  sizes itself (no overflow), its 64-event queue drops movements first and returns RELEASED for a dropped key.
- init: `tests gui` in a manifest – started by `init test` only as `init testgui` (the test program then gets no
  SCREEN copy).
- **`/bin/clock`** – the first GUI program: a round face with three hands, the time and the date (UTC; the uptime and
  "time not set" without a plausible clock), the uptime; drawn every second; the cross, Escape or `q` closes it.
  `gui.rs` draws `rect`, `circle` (outline / filled) and `text_scaled` too. Every drawing function takes any `i32`:
  64-bit arithmetic, clipped to the window first (a line by Liang–Barsky, a circle row by row and column by column
  only where the window is), so `i32::MIN` / `i32::MAX` neither overflow nor take long; `Window::in_memory` and
  `guitest`'s drawing check (radius 0, a corner, the extremes) – GUI TEST 7.
- **GUI TEST** (12 parts, `/bin/guitest` through `init testgui`, checked on the real framebuffer): two windows, a click,
  dragging, two buttons at once, a key only to the focused window, a program killed while drawing, bad messages and the
  library's checks, `windowd` killed and restarted clean, the cursor at the edges, damage rectangles, keys dropped
  while a program does not read, `/bin/clock` drawn and closed by its cross; `[RESULT-GUI]`.
- **`tests/gui-mutants.sh`** (`DESO_GUI_MUTANT`, build.sh – the kernel and windowd get `--cfg gui_mutant`): eight
  rules switched off one at a time, each full run must fail with its line – `presentshown` (SCREEN TEST 2 sees the
  pixels), `nosizecheck` (SCREEN TEST 2), `noconsole` (SCREEN TEST 4), `keysall` (GUI TEST's events), `noclamp` (GUI
  TEST 9), `rwmap` (the kernel refuses the writable mapping – no windows), `nograb` (GUI TEST 4), `nolost` (GUI TEST
  11).
- netd prints its first line ("net0: …, link up/down") in one write – another service starting at the same moment
  (seen with windowd on real hardware) no longer lands in the middle of it.
- **Documentation: `docs/gui/`** – `README.md` (who does what, input, what happens when something goes wrong, compared
  with Linux / Windows / Redox, the limits) and `PROTOCOL.md` ("gui 1.0" byte by byte); the GUI section of
  `docs/ARCHITECTURE.md` is now a summary pointing there; `docs/abi/SERVICES.md` lists `gui 1.0`.

- **ABI 1.1 – the first minor** (`abi/abi-1.1.lock`; 1.0's entries unchanged, `sdk/compat/abi-1.0` untouched): the
  handle kind `KIND_SCREEN`, `SYS_SCREEN_INFO` (62), `SYS_SCREEN_PRESENT` (63), `SYS_SCREEN_EVENT` (64), `wait_many`
  on SCREEN, the `SCREEN_*` and `GUI_*` constants, the slots `SCREEN` (8) and `GUI_SCREEN` (9), `input_inject` kind 3
  (mouse movement). Programs built with `desolib` now carry the note 1.1 (a 1.0 system refuses them); `desopkg`
  takes packages up to ABI 1.1, `desopkg.py pack` writes the programs' ABI into the manifest – packages built from
  now on carry `abi=1.1` and do not install on v0.85.
- **The screen for the GUI** (`kernel/screen.rs`): nobody maps the framebuffer – the window service draws into its own
  buffer and the kernel copies a rectangle (`screen_present`) only while the GUI is shown; init holds the SCREEN root
  (it never draws), a service with `grant screen` gets a copy (slot 9) that cannot be copied or sent; the first copy
  that draws, reads or waits owns the screen, its end brings the console back. Ctrl+Alt+F1 console, Ctrl+Alt+F2 GUI –
  recorded by the key path, done by the kernel task `screen-switch` under a sleeping lock (never in an interrupt); the
  copy runs with interrupts on; a panic stops the other processors and takes the console back. While the GUI is shown
  the console keeps its text but writes no pixel. `screen` (shell) / `sysinfo screen`.
- **The GUI input** (`kernel/guiinput.rs`): while the GUI is shown keys, buttons, the wheel and movement go to the
  owner's queue (256 events, 64 only for keys and buttons; movement and the wheel merged; a dropped key never gives a
  lone release; resync with SYNC first) instead of the console. PS/2 mouse movement is used now; usbd sends USB mouse
  buttons on change and movement (kind 3).
- **SCREEN TEST** (6 parts, `/bin/screentest` through the real init): the handles, drawing pixel for pixel, refusals
  without a pixel, 200 switches while the owner presents the whole screen in a loop, 20 Ctrl+Alt+F1 from the QEMU
  monitor, the owner killed, the queue's rules, the input through the handle (QEMU `mouse_move`). ABI TEST 3/3: this
  system's minor and the next one instead of a fixed 1.0 / 1.1; ABI HOST TEST: 30 mutations (a 1.1 lock line edited,
  a 1.1 entry renumbered, the next minor without its lock). RIGHTS TEST: SCREEN among the objects.
- `docs/ARCHITECTURE.md` "Screen (SCREEN)", `docs/abi/README.md` (ABI 1.1), `STARTUP.md` (slots 8 / 9), `SDK.md`.

## v0.85.1 — 2026-11-29 (IOMMU: the uncertain paths after a review)

No new function; ABI 1.0 unchanged.

- **A domain switch the unit does not confirm fails the device** – `dev_claim` was already refused and the entry set to
  blocked, but the device went back to "free" (unusable only because its requester ID stayed taken). Now it is
  `failed` like a device whose stop was not confirmed: refused by every later claim, shown by `lspci` and `services`;
  its root table is counted as quarantined (it was left counted as a live table).
- **One time limit per IOMMU sequence** – an attach, a mapping or a stop (several commands and the COMPLETION_WAIT)
  takes at most 1 s together; before, each command had its own 1 s, so a stalled unit could hold a dying service
  for several seconds.
- **IOMMU TEST is 13 checks**: 9 a mapping that fails half-way (test hook: `dma_alloc` gives ERROR_OUT_OF_MEMORY, the
  2 pages mapped before the failure counted, the claim's next buffer works, everything freed at the stop); 12 a
  domain switch not confirmed (test hook, a third edu at 00:09.0: refused, failed, entry blocked, one frame kept, a
  second claim refused). USB DISK TEST 3/3 checks that 00:08.0 and 00:09.0 are still failed and refused after init
  ended twice. QEMU (`tests/test.sh`, `tests/iommu/qemu-phase.sh`): `-device edu,addr=09`.
- `dma` / `services`: a failed device reads "failed - the IOMMU did not confirm, never handed out again".
- **Documentation: `docs/iommu/`** – `README.md` (what is protected and what is not, the three modes in plain words,
  how to check it, `failed` and the quarantine, the firmware's USB, Linux / Windows) and `DESIGN.md` (the IVRS table,
  switching a unit on, the device table entries, commands and time limits, a claim, `dma_alloc`, the stop of a device
  and the specification's guarantee, the event log, the tests, the limits); the IOMMU section of
  `docs/ARCHITECTURE.md` is now a summary pointing there; `docs/README.md` and `README.md` list it.

## v0.85.0 — 2026-11-29 (DMA isolation of service devices: AMD-Vi IOMMU)

Goal: a device a service drives reaches by DMA only the buffers the kernel gave that service. Plan:
detection (A) → the IOMMU on, every device passed through (B) → isolation (C). ABI 1.0 is unchanged. Not full hardware
isolation: no interrupt remapping yet.

- **Detection (no change in behaviour)**: the kernel reads the ACPI IVRS table (`kernel/iommu/ivrs.rs` – units, IVHD
  0x10 / 0x11 / 0x40 with the highest type per unit, select / range / alias / special / ACPI device entries, checksum and
  every length checked), maps each unit's registers and reads the Extended Feature Register, and works out for each
  PCI device which unit translates it, under which requester ID, and which devices share that ID (a group – a service
  will get a group whole or not at all; an unclear table answer will refuse the device). One startup line says what
  was found – `detected … not enabled yet`, `absent`, `failed: <reason>` or `disabled by build` – always with "DMA of
  services is NOT isolated" until isolation exists; then one line per device a service may claim: unit, ID, group,
  PCI Express and Function Level Reset (needed later to confirm that a device stopped its DMA).
- **`iommu`** (shell and `sysinfo`): the mode, the units and their registers, special devices, every PCI device.
- **`DESO_IOMMU=auto|require|off`** (build.sh, default `auto`): `off` – the kernel does not touch the IOMMU
  (diagnostics); `require` will refuse DMA buffers without a working IOMMU once isolation exists.
- `acpi::raw_table` – a table's bytes even with a bad checksum, so the parser can say why IVRS is unusable.
- QEMU in `tests/test.sh`: `-device amd-iommu,intremap=off` first (a PCI device realized before it would not be behind
  it); it takes the first free slot, so e1000e (00:03), xhci (00:07), virtio-blk (00:04), NVMe (00:05) and edu (00:06)
  have fixed slots now.
- **The IOMMU on, every device passed through** (`kernel/iommu/amdvi.rs`): per unit a 2 MiB device table (every entry
  valid, no translation, read and write allowed), a command buffer and an event log; the control register as the
  firmware left it, minus everything the kernel switches itself, plus the unit's IVHD flags and a 1 s invalidation
  time-out. Commands: COMPLETION_WAIT (bounded wait for the unit's store), INVALIDATE_DEVTAB_ENTRY,
  INVALIDATE_IOMMU_PAGES, INVALIDATE_IOMMU_ALL (or one by one without it). Six steps (memory, device table, command
  buffer, event log, translation on, the first invalidation), each bounded in time; any failure switches every unit
  off again and frees the memory – state `failed`, never half on. A blocked device: paging mode 1, no rights, a level-1
  table of entries that are not present – every access an IO_PAGE_FAULT (an all-zero table is denied silently by
  QEMU 8.2). A kernel task reads the event logs every 100 ms (the first 16 faults
  logged, then every 1000th; an overflowing log restarted). Kernel devices (NVMe, virtio-blk) stay passed through; services' devices get domains (below). New lock levels `IOMMU` (226, a leaf) and `IOMMU_IDS` (228, the DomainID allocator, taken under 226).
- **IOMMU TEST** (6 checks): IVRS, active, the `iommu` command; registers found off and now on (translation, command
  buffer, event log); every PCI device mapped to one unit, edu alone under its own ID; PCI Express read (edu plain
  PCI, e1000e PCIe); **edu blocked**: its DMA write does not reach memory (an IO_PAGE_FAULT, when logged, must name
  edu, a write and its frame – QEMU 8.2's emulated IOMMU blocks without logging one), passed through before and after; **each of the six enabling steps made to fail** is rolled back (units off, memory
  back), then enabled again. Every other suite now runs with the IOMMU on.
- **Isolation of service devices**: `dev_claim` gives the device (its requester ID as the unit sees it) its own
  domain – a DomainID and a 4-level I/O page table that starts empty; `dma_alloc` maps the buffer at its physical
  address (ABI 1.0 unchanged), read and write, confirmed by the unit. The device reaches nothing else. A device without
  a clear unit is refused, a device of a group already claimed is `ERROR_BUSY`. `dma_alloc` decides in one place:
  isolated, unprotected (no working IOMMU, mode auto / off) or denied (mode require – `ERROR_ACCESS_DENIED`).
- **End of a claim**: bus mastering and MSI off, "Transactions Pending" logged (it tracks reads only), the entry
  blocked, INVALIDATE_DEVTAB_ENTRY + INVALIDATE_IOMMU_PAGES of the domain + COMPLETION_WAIT – only a confirmed stop
  frees the buffers and tables (AMD 48882 §2.4.11.2: no affected DMA in flight before a later COMPLETION_WAIT ends).
  Not confirmed: buffers and tables quarantined for good, the device `failed` (`OWNER_FAILED`, `lspci` says so),
  refused by every later claim until a restart. Without an IOMMU: as before (like Linux) – the state is "DMA
  unprotected" anyway.
- **IOMMU TEST is 11 checks**: 8 wrong table answers (a self-test hook replaces what IVRS says: an ambiguous mapping
  is refused, two devices seen under one ID – a group – go to one claim only and the group is free again after it);
  the stop (6) now also checks what the unit was told – INVALIDATE_DEVTAB_ENTRY of the entry, INVALIDATE_IOMMU_PAGES of
  the domain, COMPLETION_WAIT after both (a command log in self-test builds) – and isolation (5) that a buffer only the
  claim holds is still allocated when the domain is detached.
- **`tests/iommu-modes.sh`** (IOMMU MODES TEST, 3 short QEMU starts): `DESO_IOMMU=require` without an IOMMU and after
  an enabling made to fail at startup – `dma_alloc` `ERROR_ACCESS_DENIED`, "DMA denied", `/bin/dmatest` refused at its
  first buffer, the rest working; `DESO_IOMMU=off` with an IOMMU present – never touched, edu's DMA works unprotected,
  `/bin/dmatest` passes. New fw_cfg phase `iommu CASE` (only IOMMU TEST, or one mode case).
- **`tests/iommu-mutants.sh`** (`DESO_IOMMU_MUTANT`, build.sh): six rules switched off one at a time – no entry switch
  at `dev_claim`, no invalidation at the stop, buffers freed before the block, no quarantine, no INVALIDATE_IOMMU_PAGES
  of the domain, require falling back to unprotected DMA – each must fail with its own line, after a control start
  that must pass.
- **Package test vectors: a rare failed build fixed** – the vector "the same signature through der_raw" encoded s
  without its DER leading zero when a random s was shorter than 32 bytes and started with a byte >= 0x80 (about one
  build in 256): the generator's own check stopped `build.sh --selftest` ("intended ok, the Python check says
  sig_encoding"). s now gets the leading zero exactly when its top bit is set.
- **xHCI firmware handoff before isolation**: on the Legion the firmware (legacy USB in SMM) still drove two xHCI
  controllers with DMA of its own when usbd claimed them; the empty domain blocked it (6 IO_PAGE_FAULTs), the BIOS
  never let go (usbd's handoff timed out, ~10 s each) and CPU 0 sat in SMM long enough for the watchdog to report the
  clock stuck. Now `attach_device` first does the USB Legacy Support handoff itself while the controller is still
  passed through (OS Owned, up to 1 s for BIOS Owned to clear, else taken by force, SMIs off – like Linux's
  `quirk_usb_handoff_xhci`), one `[IOMMU] … xHCI firmware handoff before isolation: …` line; usbd then finds it
  handed over.
- **`services`** prints how the DMA of the services' devices is protected (new `sysinfo` topic `dma`: "isolated by
  the IOMMU", "NOT isolated", "denied", one line per claimed or failed device); `iommu` shows live domains, page-table
  frames, mapped pages and quarantined frames.
- IOMMU TEST is now 10 checks (a second edu at 00:08.0 in QEMU): 5 isolation (own buffer works; a write and a read
  outside do not reach memory), 6 claim ended during a transfer (entry blocked and confirmed, the late write lost,
  everything back, claimable again), 7 two domains (edu A cannot write into edu B's buffer), 8 the six enabling steps
  rolled back, 9 stop not confirmed (test hook) → frames quarantined, 00:08.0 failed and refused, 10 no domain, table
  or mapping left. SVC TEST (edud, dmatest), USB and NET now run with their devices in domains.
- The check after init ends (`reset_userspace`) counts only leftovers: more claimed devices, USB disks or channels, or
  fewer free MSI vectors, than before the first init. Fewer is fine – a channel of the suite before, still closing at
  the snapshot, made USB DISK TEST 3/3 fail once ("0 channels alive (were 1)").
- **IVRS HOST TEST** (`tests/iommu/ivrs-host.sh`, before QEMU, `logs/test-iommu.log`, 9 parts): the parser compiled
  for the host – the QEMU shape, select / range / alias groups, one unit in 0x10 and 0x11, two units (explicit beats
  "all", a device in both or with two aliases is ambiguous), 7 header and 6 length refusals, 5 broken ranges, 40000
  randomly damaged tables without a panic, every reason readable.

## v0.84.0 — 2026-11-28 (IPC and service reliability)

Failures of services must not hang programs, leave old services behind or damage data. ABI 1.0, the kernel's IPC
and the frozen `sdk/compat/abi-1.0` are unchanged.

- **Client limits in desolib**: `svc_list`, `svc_kill`, `svc_narrow` (and `_via`) give `ERROR_TIMED_OUT` after
  5 s when init does not answer – before, they waited until Ctrl+C; every request to init (also
  `svc_connect`) waits for room in init's queue at most 5 s; `udp_open_via` waits for netd at most
  10 s (above netd's own DNS + ARP path). The reply end is closed, a late answer dropped; the
  service is neither told nor killed. A closed service is still `ERROR_CLOSED` at once.
- **netget / desopkg (`fetch`)**: netd's answer to the connection request within 30 s (`CONNECT_WAIT_MS`), and at
  most 60 s without any message before the answer is whole (`IDLE_MS`) – a netd or server that went silent ends the
  transfer (exit 2 before an answer, 3 after part of it) instead of holding it forever.
- SERVICES TEST: `/bin/prototest` against a silent fake manager (narrow and kill after 5 s, `udp_open_via` after
  10 s, a full queue: connect after 5 s), a closed one (at once), and the real netd (a closed client's UDP socket is
  freed).
- **USB DISK TEST 2/3: usbd killed during writes to /disk** (DeSoFS on the writable QEMU stick): a writer puts each
  version of a file to `tmp` and renames it to its own name; usbd is killed mid-way. The writer must stop with an
  error (not hang), /disk must go (LKG: no volume) and come back read-write after init restarts usbd (`desofs check`
  first), every version whose rename returned is there, and every file is exactly one version.
- **init ends → a clean user space** (`user::reset_userspace`): before the kernel starts the next init it syncs every
  file system (each result logged), ends the programs, unmounts the USB volumes while usbd still serves them, ends
  the services and then usbd, and checks that no user process is left and that devices, MSI vectors, USB disks and
  channels are back to what they were before the first init – anything left starts the kernel shell instead of a
  second set of services. Before, the old services stayed as orphans next to the new ones. A process's role is set
  at spawn from the handles init gave it. init (self-test image only) panics on `/tmp/init-panic`.
- USB DISK TEST 3/3: init ends by a panic, then killed, with usb0, net0, echo and /disk running – nothing left after
  the reset, the next init gets usbd, netd and echod once each and /disk read-write with a file written just before
  (no sync), the LKG read again; a resource left on purpose stops the restart. USB DISK TEST is now 1/3–3/3.
- **`tests/reliability-mutants.sh`** (new): each rule switched off (`DESO_RELIAB_MUTANT` → `--cfg reliab_mutant` for the
  kernel and desolib, self-test builds only) must fail its suite in a full run – `nolimit` SERVICES TEST,
  `noservices`, `nocheck` USB DISK TEST 3/3. A fourth mutant (usbd ended before the stick's volumes are unmounted)
  showed that the order cannot be observed: usbd and netd end on their own as soon as init's channels close, before
  the reset starts, so /disk goes the way of a pulled stick – harmless with DeSoFS (every operation committed before
  it returns; 2/3 kills usbd during writes). The mutant was dropped. For the same reason `noservices` was first not
  caught (every service of the test ended by itself): 3/3 now gives the test program the clock handle, so it counts
  as a service that stays (it waits for the test's signal) and only step 4 ends it; the reset logs how many volumes it unmounted
  while usbd still served them (`ResetReport`, ublk `served()`). An explicit stop for services is needed only once a
  file system buffers writes.
- The usbd-killed-during-writes path (2/3) needed no code change: it passed as written (KVM: the writer stopped with
  an error 7–12 ms after the kill, the committed versions all there).
- `tests/test.sh`: the default QEMU timeout 600 → 720 s; the desopkg format host test runs after the build (it takes
  the reserved names from `build/user`, which an interrupted earlier build leaves empty – a false FAIL). (the new waits; TCG was at about 510 s).
- The two limits are the library's own (not ABI constants: `abi.toml` describes the kernel's ABI, and the ABI host
  test refuses a public constant written by hand in desolib).

## v0.83.0 — 2026-11-28 (stabilization)

No new subsystem: small fixes, things seen on the test laptop, and the leftovers of the v0.82.1 review.

- **`tools/deso-repo.sh`**: a folder the script did not make – an empty one too – stops the build like an unknown
  file (`desopkg.py published` lists directories now; before, an empty folder passed the check and only the last
  step, emptying `x86_64.old`, failed). One build per `OUT` at a time: `OUT/.deso-repo.lock` (a folder holding the
  builder's pid, put in place by one rename – rename refuses a non-empty target, so of two builds only one gets it,
  and a lock is never seen without its pid); a second build is refused while the first runs, a lock left by a killed
  build (its pid gone) is taken over, and one taken over by another build in between is put back. The lock is
  outside `OUT/deso`, never uploaded. `tests/repo-build-test.sh` 9 → 12 checks (an empty unknown folder, two builds
  at once, a stale lock); mutations caught: directories not listed (10/12), no lock (11, 12), a stale lock never
  taken over (8–12), the lock never released (5–7, 9–12).
- **`make-usb.sh`**: the model shown before the question is lsblk's vendor and model together (a stick that reports
  only a vendor showed "?"), else udev's `ID_VENDOR` / `ID_MODEL` (the USB descriptor), else "?"; also on the line of
  an update. `tests/make-usb-test.sh`: 5 model cases on a fake `lsblk` and udev directory (`DESO_UDEV`).
- **Time stamps on the screen**: every kernel line on the screen console starts with the time since the timer started
  in seconds with milliseconds (`[15.728] `) – how long each step of the start takes, readable on a laptop with no serial port; the serial
  copy (the log the tests read) is unchanged. CON TEST 5/10 checks the stamp.
- **No COM1** (most laptops): `[CON] no serial port (COM1) - typing only on the keyboard` instead of
  `[CON] WARNING: serial input not available`; the warning stays for a port that is there and still cannot take input.
- **Comments**: version and stage tags (`v0.80`, `V080 stage C`, `review of stage B`…) removed from the code in 29
  files – the history is in this file; what a comment says stays.

## v0.82.1 — 2026-11-28 (the repository build: serials and a safe swap)

After the review of v0.82.0 (9.8/10): two fixes in the release tool `tools/deso-repo.sh`. The kernel, ABI 1.0,
desopkg and the package formats are unchanged.

- **Serial**: the new index gets the UTC minute `YYYYMMDDHHMM`, but always above the serial of the index already
  published in `OUT` (`max(minute, previous + 1)`). Before, two builds in one minute got the same serial, and a system
  that had taken the first refused the second ("serial … again, but with other contents") until the next build. The
  published index is checked first (its signature with the image's key, its packages against it); a damaged one or a
  missing signature stops the build instead of counting as "nothing published". A serial past 2^64 − 1 is refused.
- **No `rm -rf "$OUT/deso"`**: only `OUT/deso/stable/x86_64` is replaced, and only when it holds nothing but the
  script's own files (the index, its signature, the packages the index lists); anything else stops the build, listed
  and left alone. The new files are built in a temporary folder, copied to `x86_64.new` and checked there, then
  swapped in by two renames (`x86_64` → `x86_64.old`, `x86_64.new` → `x86_64`); the old folder is emptied file by
  file (only index, signature and packages), never by a recursive delete. A build stopped between the renames is put
  back by the next one (`x86_64.old` → `x86_64`). Other files in `OUT/deso` (e.g. a test file) stay.
- `tools/desopkg.py published DIR --keys KEYS [--now …]`: the state of a published folder and the next serial (used
  by the script).
- **`tests/repo-build-test.sh`** (new, host, offline, the test key): first build, two builds in one minute, a clock
  behind the published serial, a later clock, a damaged index and a missing signature refused, an unknown file refused
  and kept, a failed SDK build leaves the publication, a build killed during the swap put back, a serial at 2^64 − 1
  refused – 9 checks. Test hooks (`DESO_REPO_NOW`, `DESO_REPO_SDK`, `DESO_REPO_STOP=swap`) work only with
  `DESO_REPO_TEST=1`. Mutations caught: the serial from the clock alone (2/9, 3/9), no unknown-file check (6/9), no
  signature check of the published index (5/9), no putting back after a stopped swap (8/9), the live folder deleted
  before the swap (8/9), the old `rm -rf "$OUT/deso"` (1/9 and more), no overflow check (9/9).
- Version 0.82.1 (`Cargo.toml`, `Cargo.lock`, the README badge); `docs/pkg/README.md` "Publishing", `tools/README.md`,
  `tests/README.md`, `docs/RELEASE.md`.

## v0.82.0 — 2026-11-27 (desopkg: programs from the internet)

Plan: V082 ver 4.6 (accepted) and V082-B ver 1 (accepted). Stages A, B1, B2 and C, one release. Details:
`docs/pkg/README.md`, formats: `docs/pkg/FORMAT.md`.

### Release
- Version 0.82.0 (`Cargo.toml`, `Cargo.lock`, the README badge); `docs/RELEASE.md` – the v0.82.0 report; README: 45
  suites, 353 tests, desopkg in the feature list. "Current limitations": a new "Packages (desopkg)" part; the lines
  "no package format yet" and "no signatures, versions or installer yet" removed.

### Stage C – the real repository
- **DecodeSoft's key**: `user/etc/desopkg/keys` holds the public key `decodesoft-2026-01` (P-256) – every normal image
  trusts it; the private key stays on the build machine (`~/.deso-keys/`), never in the project.
- **`tools/deso-repo.sh`**: `key` (once: the key pair, the public half into `user/etc/desopkg/keys`; an existing key
  is never replaced) and `build [OUT]` (witaj 1.0.0 and 1.0.1 built with the SDK, packed, the index signed with a
  serial from the UTC time and checked again, into `OUT/deso/stable/x86_64/` – outside the project, to upload).
- **`https://decodesoft.pl/deso/stable/x86_64/`** serves the first index (serial 202611272157, valid 30 days) and
  `witaj` 1.0.0 / 1.0.1. On the Legion: refresh, install 1.0.0, update to 1.0.1, a downgrade back to 1.0.0, update
  again, verify, a restart (the program runs before the network is up), remove.
- `docs/pkg/README.md`: "Publishing"; what PKG TEST's power losses do and do not show (QEMU killed, not a lost disk
  cache – DESOFS TEST 15–18 cover that; no real power cut on hardware). `tests/pkg-test.sh --mutants` no longer
  copies the end of the QEMU log for an expected failure.
- The mutant "order" writes one early generation file and replaces it with the real one: without a crash it behaves
  like a normal desopkg, so the crash point K6 is what catches it.

### Stage B2 – crashes, power losses, the lock, mutants
- **PKG TEST part 2** (`tests/pkg-test.sh`, phase `pkg b2` on part 1's volume): desopkg stopped as if killed at every
  crash point – K1 (after the lock), K2 / K2h / K3 (before, in the middle of and after writing an index file), K4, K5,
  K6 (half a version directory), K7, K7h (half a generation file), K8, K9, K10. After each: the old or the new
  generation in force whole, the programs start through the shell, the next command sweeps what was left. The lock:
  beside a living holder another desopkg gets code 4; a dead one's lock is taken over; two new ones started at once
  beside a stale lock are never both inside (three rounds) and neither removes the lock the other holds. A damaged
  newest index gives way to the previous one; generation files with the wrong number, another version, a program the
  manifest does not have or a wrong hash do not count (one written correctly by hand does).
- **The shell against gc**: the shell paused between finding a package program and starting it (`/tmp/sh-pause`,
  self-test image only) while two installs and their `gc` remove the directory – it looks again and starts the new
  version (two tries); a bad ELF in a valid generation is reported at once (one try), `reinstall` repairs it.
- **Power losses**: four starts of QEMU end with desopkg hanging at K2h, K6, K7h and K9; the kernel says
  `POWER OFF at …` and the script kills QEMU (`kill -9`); the next start checks the disk and the shell, then the next
  point. Phases `pkg p1` … `pkg p5`.
- **Mutants** (`tests/pkg-test.sh --mutants`, TCG): `DESO_PKG_MUTANT=sig|serial|expires|paths|order|hash` builds a
  self-test image with one check switched off (`--cfg pkg_mutant`, only with `--selftest`); each must fail the short
  phase `pkg m` that a normal build passes. New scenarios in `tests/pkg/make-repo.py`: `evil` (a package with the path
  `share/../../…`), `s50`…`s59` (the same index with higher serials).
- desopkg: the crash point K9 is now inside `gc` (after the generation files, before the directories) –
  `pkgstate::gc` takes a callback; `sh` is built with `--cfg selftest` in the self-test image (the pause only).
- Output: line 1/2 of PKG TEST no longer says "OK PASS"; `[RESULT-PKGB]` is `checks= generation= big_ms= ms=` (it
  had "ms ms="); new `[RESULT-PKGB2]` and `[RESULT-PKGP]`.

### Stage B1 – desopkg and the shell
- **`/bin/desopkg`**: `refresh`, `install <name>[=<version>]`, `update [<name>…]`, `remove`, `reinstall`, `list`,
  `search`, `info`, `verify`; exit codes 0 OK, 1 usage, 2 refused, 3 network / time, 4 disk / lock / memory, 5
  aborted. Generations `/disk/pkg/gen/<n>` (the highest valid one is current), version directories
  `/disk/pkg/<package>/<version>-<16 hex>/` (`package` written last), accepted indexes `/disk/pkg/index/<serial>`;
  `gc` keeps the current and the previous generation, two indexes and the highest generation file. A package is
  downloaded into memory (exactly its size from the signed index, `try_reserve_exact`). Production trusts only the
  NTS time and `/etc/certs/roots`.
- `user/lib/fetch.rs` (the HTTP(S) client, `netget` uses it), `pkgstate.rs` (shared with `sh`), `pkgsolve.rs` (31
  cases on the host); `url` may have a port.
- **The shell** runs programs of the current generation by name after built-ins, `/bin` and `/disk/bin`; `argv[0]`
  is the full path; a program removed meanwhile is looked up again (up to 3 tries); `help` and Tab list them.
- **PKG TEST part 1** (`tests/pkg-test.sh`, phase `pkg b1`): `tests/repo-stub.py` (HTTPS with the test CA, control
  port), `tests/pkg/witaj/` built with the SDK, `tests/pkg/make-repo.py`; refused before connecting without the NTS
  time, then install, run, update, downgrade, dependencies, refusals, remove, verify, reinstall, refused indexes and
  transfers, no memory, a 30 MiB package. The normal image holds nothing of the self-test image.

### Stage A – formats
- `docs/pkg/FORMAT.md`: the package (`DESOPKG 1 M D`, manifest, data), the signed index (ECDSA P-256, low-S, strict
  DER, the domain line `DESO-INDEX-SIGNATURE-V1`), the generation file, the accepted index, `/etc/desopkg/keys` and
  `repo`. `user/lib/pkgfmt.rs` and `tools/desopkg.py` implement them independently; **PKG HOST TEST** (Rust = Python
  on 3294 vectors) and **PKG FORMAT TEST** (45th suite: the vectors in user space, `/etc/desopkg`, every `/bin`
  program through `check_program`). Names the system keeps: `user/lib/cmdnames.rs`, shared by `sh` and desopkg.

## v0.81.1 — 2026-11-22 (two fixes from the v0.81.0 report)

- **netd: a connection whose first SYN gets no answer moves to another local port.** The short soak's rare
  "tcp: 10.0.2.2:58080: timed out (no answer)" right after `net0` was killed is now explained and reproduced: a netd
  killed with a connection open never closes it, QEMU's user network keeps it, and a SYN from the same local port is
  then ignored – a restarted netd does not know its predecessor's ports and picked the same one (an experiment with
  the port forced: 15 007 ms and the time-out; another port: 3 ms). Now, when the first SYN of a connection gets no
  answer at all (1 s), the retries go out from a new local port with a new sequence number (the retry timing and the
  15 s limit stay as they were); `netd-status` counts them (`tcp_synmoved=`). A NAT router that keeps an old mapping
  after a restart is handled the same way. NET TEST (nettest): a connection from port 50123 left open, netd killed,
  the new netd forced to port 50123 again – connected from another port in about a second (a self-test-only request
  `testport N`; netd is built with `--cfg selftest` in the self-test image). Mutation (no move): the 15 s time-out,
  caught.
- **exec reads a program into frames, not into one kernel-heap buffer.** A program file (up to 8 MiB) went whole
  into one heap block; on a fragmented heap a large program could fail to start. Now `fs::read_each` hands the file
  over 4 KiB at a time under the same lock `read_file` holds (one consistent read – `ConcurrentFs::read_each` for
  ramfs and the locked file systems), exec keeps it in physical frames (`ProgramFile`), and the loader reads the ELF
  headers, the ABI note and each segment through `elf_loader::Source` (`common/elf.rs`: `parse_with`, the same checks
  as `parse`; the boot loader is unchanged). STARTUP TEST 3/3: exec of an 8 MiB file uses no heap block of 1 MiB or
  more (it saw 64 KiB; a self-test counter of the largest allocation). Mutation (the old whole-file read added back):
  "took a 8192 KiB block", caught.

## v0.81.0 — 2026-11-22 (ABI 1.0 + SDK)

Plan: V081 ver 5 (accepted; D1–D5 = a). Stages A–D, one release. What a program may rely on is written down once
(`abi/abi.toml`, frozen in `abi/abi-1.0.lock`), every program carries the ABI it was built for in an ELF note, the SDK
(`sdk/`) builds programs outside the repository, and the SDK of ABI 1.0 is kept frozen and run on every later system.

### Release
- Version 0.81.0 (`Cargo.toml`, `Cargo.lock`, the README badge); `docs/RELEASE.md` – the v0.81.0 report; README: 44
  suites, 344 tests. "Current limitations": exec reads a program whole into one kernel-heap buffer; a `PT_INTERP`
  header is not defined by ABI 1.0 (the loader does not read it, the SDK refuses one).

### Stage D – the start contract, service versions, the frozen SDK
- **`docs/abi/STARTUP.md`** – the start contract of ABI 1.0 written down: the file (ELF64 `ET_EXEC`, no interpreter,
  W^X, any address in the load range, the sizes), the first instruction (`rsp % 16 == 0` at `argc`, other registers
  undefined, DF = 0, a clean x87/SSE state), the stack (argc, argv[], NULL, an empty envp, auxv = `AT_NULL` only, the
  strings; 16 KiB growing to 8 MiB with a guard page), the slots (0–2 stdio, 3 the service channel or nothing, 4+ only
  what the starter hands over) and the end (exit codes, a panic = 101, the wait status of a kill or an exception).
  What the 1.0 loader does with a `PT_INTERP` header is left undefined (it does not read it) – the SDK refuses one.
- **STARTUP TEST** (new suite, loopable): `/bin/starttest` (`desolib`) checks its own start stack, slots 0–15 with and
  without a channel in slot 3 and a stack grown to 7 MiB; `main`'s 42 = exit code 42, a panic = "panic: …" + 101; a
  program in plain machine code (no `desolib`, no note) checks the stack and DF itself at 0x100000, 0x400000 and
  ending exactly at `USER_LOAD_MAX` (a page outside refused); 32 arguments / 4096 bytes start, one more is refused; a
  file of exactly 8 MiB starts, one byte more is refused. `desolib`: `Args::argv()` (the `argv` array; `argc` is the
  word before it).
- **`docs/abi/SERVICES.md`** – the service protocols with their own versions: `svc 1.0` (init's service manager:
  `connect`, `narrow`, `list`, `version`), `net 1.0` (netd: `status`, `resolve`, `ping`, `arp`, `tcp`, `udp`, `listen`,
  `version`), `time 1.0` (`SYS_TIME` / `SYS_TIME_BOUND`; timekeeper internal); what is internal without a promise. The
  rules: `version` answers `<protocol> <major>.<minor>`; within a major only new requests; a service from before
  `version` answers it as an unknown request = 1.0; a client never panics on an answer.
- **`version` in init and netd**: init answers `svc 1.0`, netd `net 1.0`. init now answers an unknown request (or a
  known one with extra words) with `unknown request` before closing the reply handle – it used to close it without a
  word (svctest updated). `desolib`: `svc_version()`, `svc_version_via(svc, timeout_ms)`, `net_version(c,
  timeout_ms)`, `parse_version(answer, protocol)` – an old manager (the reply closed, the service channel open) or an
  old netd (`netd: unknown request`) = 1.0; garbage or an answer with a handle = `ERROR_IO` (its handles closed), a
  channel closed half-way = `ERROR_CLOSED`, no answer = `ERROR_TIMED_OUT`.
- **SERVICES TEST** (new suite): `/bin/prototest` through the real init – old clients unchanged, `svc 1.0` and `net
  1.0`, unknown requests and fields answered with the channels alive; against fake services (prototest itself in slot-3
  mode): an old one = 1.0, newer ones (1.7, 1.3, 2.0) read as they are, garbage / `svc 01.0` / `net 1.x` / an answer
  with a handle = `ERROR_IO`, closed half-way = `ERROR_CLOSED`, silent = `ERROR_TIMED_OUT` after the client's limit.
- **`sdk/compat/abi-1.0` – the SDK of ABI 1.0, frozen**: `deso-build.sh`, `desolib`, the template and
  `programs/compat10.rs` (the start, calls, handles, files, time, the service protocols). Never edited:
  `sdk/compat/abi-1.0.lock` holds the SHA-256 of every file and a total, `tools/abigen.py --check` refuses a changed,
  added or removed file (ABI HOST TEST 1/5; `--new-compat abi-X.Y` writes a lock once; 3 new mutations – 28 in all).
  `tests/sdk-test.sh` builds compat10 from a copy of the directory alone with its own `deso-build.sh`, and **SDK TEST
  2/2** runs it from `/disk/bin` through the real init with a network card (QEMU gets an e1000e).
- **`deso-build.sh` refuses a program with an interpreter** (`PT_INTERP`) – sdk-test checks it with a copy of the SDK
  whose linker script adds one (13 checks).
- Test fixes from the gate: STARTUP TEST makes its 8 MiB file without an 8 MiB kernel buffer (the program's first page
  and one byte at the end) and names the reason of a failure – on a 4-CPU TCG run the test's buffer plus exec's own
  read of the file did not fit; NTP TEST case 49 (four servers at once, two times seen failing under KVM with 7
  queries instead of 5) counts the queries per port – the stub reports them (`per=`): the silent server exactly 2,
  the Kiss-o'-Death one and each answering one 1, one more only when an answer was lost on the way and the one retry
  went out.
- **`wait` returns only once the child is gone** (found by IPC TEST, handletest check 29, once under KVM with 4 CPUs):
  the child left its status for the parent and only then finished its exit (`sched::exit`) – a parent woken on another
  CPU could still see it in `dcp inspect` / `ps` right after `wait`. Now `wait` takes the status and waits for the
  child's task to be dead (microseconds) before it returns, as on Linux, where `wait` itself removes the zombie. Part
  of ABI 1.0 from the start: `SYS_WAIT` in `abi/abi.toml` (the text of its result – the lock is unchanged) and
  `docs/abi/STARTUP.md`. handletest checks `dcp inspect` right after `wait` again without waiting; waittest: 60
  children by pid, `WAIT_ANY` and `WNOHANG`, none in the task table right after `wait` – SVC TEST makes waittest's
  children pause 20 ms between leaving their status and ending (a self-test hook), so the window is hit every time:
  without the fix the first child is caught (on 2 CPUs the race alone did not show in 20 rounds of IPC TEST).
- IPC TEST's frame check counts the kernel heap's growth like NET TEST does (its pages and the page-table page that
  maps them): the heap returns pages lazily, and a run where it grew by one step (32 pages, in ipcbench – found in
  `LOOP=ipc` runs) was reported as "frames leaked 33" while nothing leaked.

### Stage A fixes after the review (9.5/10)
All three remarks were right, checked in the code first:
- **Every handle argument through the gate.** `table::HANDLE_ARGS` listed only the first handle of a row
  (`SYS_BLK_ATTACH` has three). Now every handle argument is listed; abiprobe puts a missing handle into the first one,
  and ABI TEST 1/3 drives the kernel's gate (`sysrights::check_with`) with each handle argument of each row in turn
  missing, of a wrong kind, short of each right and of a condition's right, the others valid (32 handle arguments, 122
  cases; generated table `GATE` in `kernel/user/abi_generated.rs`) – a program cannot reach the later handles with real
  ones before them.
- **The argument order.** The host check compared only how many argument registers the kernel reads. Now every call
  with 2 or more arguments says in `abi.toml` where its order is tested (`order`): 32 calls get an abiprobe case with
  values chosen so that swapping any two arguments changes the result (each prints "abiprobe: order ok SYS_..." and
  ABI TEST checks all are there; children `abiprobe nofiles` / `abiprobe slot5` for spawn and spawn_ex), 9 calls that
  need a privileged handle name the suite program that uses them with real values (devtest, dmatest, usbtest,
  inputtest, blktest, dsfstest, timetest), `SYS_READKEY` says why it cannot be told apart.
- **Test names that exist.** `test` is a list of references (`abiprobe:gate`, `abiprobe:<probe label>`, `<SUITE> TEST`,
  `<SUITE> TEST: <program>`) and the host test checks each one: the probe label is in abiprobe, the suite is printed
  by the kernel, the suite runs the program, the program calls the function. This found six suites that never
  existed (PROC, DEV, IRQ, DMA, INPUT TEST, "DESOFS / shell tests") – now the real ones (SVC, NOBKL, IPC, USB, INIT,
  LKG TEST with their programs) – and `SYS_WAIT_MANY` described as returning an index while it returns a mask of the
  ready entries (the text fixed; the lock holds only "value", unchanged).
- Host test: 25 mutations (a test that does not exist, a suite that does not exist, a suite that does not run the
  program, a program that does not call the function, a 2-argument call without `order`, an order case missing in
  abiprobe). Kernel mutations, each caught by ABI TEST: the gate checks only the first handle, the gate ignores the
  conditions, swapped arguments in write, seek, dup2, statat, munmap, wait_many, sysinfo.
- `docs/abi/SYSCALLS.md` has a column for the argument order. The ABI 1.0 lock is unchanged (`test` and `order` are not
  part of it).

### Stage C – the SDK outside the repository
- **`sdk/` is the whole SDK** – copy it anywhere: `desolib`, `link.ld`, `template/main.rs` and `deso-build.sh`:
  `new DIR` (a program from the template) and `build FILE.rs [-o DIR] [-n NAME]` (the library from `desolib/` and the
  program with `rustc` alone and the same options as `build.sh` – no cargo, no packages, no network; refuses a program
  that is not a static ELF or has no ABI note for the library's version; `--remap-path-prefix`, so the SDK's and the
  program's paths do not end up in the file). Needs `rustc` 1.85+ with `x86_64-unknown-none` and binutils. A change
  against the plan: no cargo (the plan had `cargo --offline`) – `build.sh` has built `desolib` with `rustc` alone since
  stage B, and the library is compiled with the same `rustc` as the program, so no "same compiler as the system" rule
  is needed (the system's ABI is its system calls). `abi/abi.toml` stays the one source of the ABI – the SDK has only
  the generated `abi.rs`.
- **`docs/abi/SDK.md`**: from zero to a program on `/disk/bin` (rustup, `new`, `build`, the program's shape, copying
  it through the stick's ESP – `/usb0` – to `/disk/bin`, the ABI check), compared with Linux, Windows, macOS, Redox.
- **`tests/sdk-test.sh`** (11 checks, `logs/test-sdk.log`): `sdk/` alone in an empty temporary directory, an empty
  environment (new `HOME`, only `PATH`, working directory `/`) – `new` + `build` of the template, a static ELF with the
  ABI 1.0 note, no path of the repository in the program or the log, no build path in the program (without
  `--remap-path-prefix` the temporary path is in it – checked), nothing written to `HOME`, 4 refusals; then QEMU with a
  fresh DeSoFS volume and the program in the fw_cfg file `opt/deso/sdkprog` (phase `sdk NAME`): **SDK TEST** copies it
  to `/disk/bin` through the shell, runs it by name with two arguments, finds the same bytes on the disk and the name
  in `help`.

### Fixes after the reviews of stage B (9.7/10) and of the stage A fix (9.8/10)
- **The owner "DeSo" is reserved.** The loader knew our note only by the exact name `DeSo\0`: a damaged name (`DeSo`
  without its NUL, `DeSoX`, junk in the padding, a longer name) looked like another owner's note, was skipped, and the
  program ran as a program from before ABI 1.0. Now a name that starts with `DeSo` must be exactly `DeSo\0` with zero
  padding, or the program is refused with `ERROR_ABI`; other types of the `DeSo` owner are kept for later versions
  (shape checked, skipped). A changed letter (`DeSx\0`) cannot be told from another owner – documented; a signature
  covers that. ABI TEST 3/3: 26 -> 32 note cases. Kernel mutations caught: the old exact comparison, no padding check.
- **abiprobe leaves nothing behind.** It removes the directories of its order cases before and after them, whatever
  they gave (a failed case left `/abiprobe-order` for the next run, which then failed on mkdir); ABI TEST 2/3 checks
  that none is left. Handles were never at risk – the kernel closes them when the process ends.

### The console font: DeSo Console
- The framebuffer console draws with **DeSo Console**, an 8x16 pixel font of DeSo OS in the style of Orbitron (wide,
  square letters with cut corners, caps 9 pixels tall), instead of Terminus. The same 234 characters (ASCII, Latin-1,
  the Polish letters, €, box drawing, arrows, blocks). The source is the TTF `kernel/drivers/DeSoConsole-Regular.ttf`;
  `tools/fontgen.py` turns it into `kernel/drivers/font.rs` pixel for pixel (and refuses a glyph off the pixel grid),
  `--check` compares. Å fixed in the TTF: its ring was one row too high (the top wrapped to the bottom of the
  cell as a stray dot) – now a ring on rows 0–2. The font is under the project's license (GPL-3.0-or-later) – the OFL exception for Terminus is
  gone from README and the file header.

### Stage B – desolib as a crate, the ABI note in every program
- **`desolib` (`sdk/desolib`)**: the program library is one crate now, built once by `build.sh`
  (`build/user/libdesolib.rlib`), and all 82 programs link to it (`#[macro_use] extern crate desolib; use desolib as
  deso;` – no `#[path]` copy of the library left). Modules `sys`, `errors`, `handles`, `fs`, `chan`, `svc`, `net`,
  `time`, `dev`, everything also at the crate root; `abi.rs` – the constants, generated from `abi/abi.toml` (the
  library's hand-written copies are gone; the host test refuses a constant defined by hand); `unstable` behind
  `--cfg feature="unstable"`, empty. `user/lib/deso.rs` and `user/lib/abi_generated.rs` are gone.
- **The ABI note**: desolib puts a `DeSo` note of type 1 (u16 major, u16 minor, u32 flags = 1.0, 0) into every
  program; `sdk/desolib/link.ld` (was `user/user.ld`) gives it its own `PT_NOTE` in the read-only segment. `build.sh`
  refuses a program without it.
- **The loader reads it before mapping anything** (`elf_loader::abi_of`): no note = a program from before ABI 1.0 =
  1.0; a newer minor, another major, flags ≠ 0, the note twice, a damaged note (also another owner's), a `PT_NOTE`
  outside the file / overflowing / misaligned / over 4 KiB / on the headers / overlapping another one, more than 4 →
  `ERROR_ABI` ("needs DeSo OS ABI 1.1, this system 1.0"). It also refuses overlapping `PT_LOAD` segments. `ver` shows
  the ABI ("DeSo OS v0.80.1 (x86_64, UEFI, ABI 1.0)"). `kernel/user/abi_generated.rs` is in every build now (the loader
  takes its ABI version from it).
- Tests: ABI TEST 3/3 – every `/bin` program carries ABI 1.0, 26 hand-built ELF files (every rule above, the note at
  the end of the file and before the code, between valid foreign notes), overlapping segments, and through exec (1.0
  and no note run, 1.1 refused with `ERROR_ABI` and the reason). Host test: 19 mutations (a constant copied by hand,
  a constant not described, the library not re-exporting `abi`). Six loader mutations, each caught by ABI
  TEST 3/3: the note ignored, a damaged note taken as none, a second note accepted, a newer minor accepted, flags
  accepted, a program without a note refused. Migration check: the same 82 programs before and after;
  sizes move by whole 4 KiB pages at most (8 programs over 10 %: `dmatest`, `shmtest`, `sleep`, `sysfuzz` one page
  more; `rngtest`, `synctest` one page less; `sh` −16 KiB, `soak` −28 KiB – library code a program does not use is no
  longer compiled into it); all outputs the suites compare (hello, args, privtest, ls, cat, primes, netconfig, ver) pass.
- Docs: `docs/abi/README.md` (the library, the note format and the loader's table), `sdk/README.md`, ARCHITECTURE,
  README, `user/`, `kernel/`, `tools/`, `tests/` READMEs.

### Stage A2 – the names: "deso"
- **The project's name in text is "DeSo OS"** (like DeSoFS, DeSoCrypto, DeSoTLS): `ver`, kernel and program messages,
  the README, the documentation. File and folder names keep no space.
- **Every name in the system says "deso"**: the program library `user/lib/deso.rs` (`mod deso`, `deso_main`; the
  `desolib` crate in stage B), the protected system directory `/.deso` and the last known good time in
  `/disk/.deso/lkg`, the build variables `DESO_*` (`DESO_AUTOSOAK`, `DESO_AUTOSTRESS`, `DESO_TRUST_CPU`,
  `DESO_BUILD_TAG`, …), `build/deso.efi`, the boot crate `deso-boot`, the stick's ESP label `DESO`, the partition
  name "DeSo system" (its type GUID `1A0E2E7D-DE32-4C13-9442-9FCB2649CA02` is unchanged – DeSo OS finds the partition by
  the GUID, so an older stick still works), and in the tests the QEMU fw_cfg names `opt/deso/…`, the host names
  `*.deso` (test certificates made again), the markers `DESO.TST` / `DESO-ESP`.
- No migration: an older stick's `/disk/.desoos` is an ordinary directory now and its last known good time is not
  read – make the stick again with `make-usb.sh --with-disk`.
- `tests/test.sh` refuses the old name anywhere in the tree except the history (old CHANGELOG / RELEASE entries).
- ABI 1.0 is unchanged (no entry had the old name) – its lock still passes.

### Stage A – the ABI description and its guard
- **`abi/abi.toml` – the one source of truth** for what a program may rely on, written from the code as it is:
  62 system call numbers (61 stable; 21 reserved – a call removed long ago, `ERROR_NOT_IMPLEMENTED`, never used again),
  each with its arguments in order (name, type: `handle` / `ptr_in` / `ptr_out` / `len` / `u64` / `i64` / `flags`,
  meaning), result, documented errors, the rights row (handle arguments, kinds, rights, conditions, path calls),
  status, `since`, `test_class` and where it is tested; 125 constants (errors, handle kinds and rights, flags, slots,
  `sysctl` operations, limits) with their type, value and the kernel path that must hold the same value; the loader's
  limits (load range, program file, image, arguments, stack).
- **ABI 1.0 frozen** in `abi/abi-1.0.lock`: one readable line per entry with its SHA-256, and a total. Within a major
  version only additions, each a new minor with its own lock; a lock is never rewritten, so a lock update can never
  approve a break (`docs/abi/README.md`).
- **`tools/abigen.py`** (Python 3 standard library, its own small TOML reader): checks the description, generates
  `docs/abi/SYSCALLS.md`, `user/lib/abi_generated.rs` (constants for programs) and `kernel/user/abi_generated.rs` (the
  kernel's half of the test), guards the locks with a diff in plain words (`ABI BREAK: SYS_READ argument 1: lock
  'buf:ptr_out', now 'len:len'`, `ABI ADD WITHOUT VERSION: …`).
- **`ERROR_ABI` (-200)** is in ABI 1.0 from the start (exec of a program built for a newer ABI – the ELF note comes in
  stage B); DeSo-only error codes start at -200.
- **The load range is part of ABI 1.0**: a program's segments must lie in [0x100000, 0xFFF80000000] – below its
  largest heap (1 GiB above the image) and a 1 GiB gap before the `mmap` area. Before, the loader accepted segments up
  to just below the stack, where a program's heap or the `mmap` area could reach them; every program is linked at
  0x400000, so nothing changes for them.
- Tests: `tests/test.sh` runs `python3 tools/abigen.py --test` on the host before building (`logs/test-abi.log`) – the
  locks, the description (no holes, typed arguments, handle arguments = rights rows, errors are `ERROR_*`, every stable
  entry tested), the generator (deterministic, = the files in the tree), the code against the description (the
  kernel's syscall numbers and the argument registers each dispatch arm reads; every constant of `deso.rs`) and 18
  mutations, all caught. **ABI TEST** in QEMU: the kernel's rights table byte for byte, the table's size, the reserved
  numbers, 174 syscall numbers and constants through their kernel paths; `/bin/abiprobe` (raw syscalls on the
  generated constants, 111 probes): every rights-table row with a handle that does not exist, a handle without rights,
  reserved numbers, bad pointers, the ordinary calls with known results, a child exiting with 7. `abi` is a loop-mode
  suite. Kernel-side mutations, each a separate build: a rights row changed (ABI TEST 1/2: the differing line shown),
  a kernel constant changed (`MSG_MAX`), two arguments of a call swapped in the kernel (`getrandom` – caught by
  abiprobe) – all caught.
- Docs: `docs/abi/README.md` (what ABI 1.0 is, the rules, adding a call, the tests), `docs/abi/SYSCALLS.md`
  (generated), ARCHITECTURE, README, `docs/README.md`, `tools/`, `tests/`, `user/` READMEs.

## v0.80.1 — 2026-11-21 (fixes after the review of v0.80.0)

Plan: V0801 ver 2 (accepted). Three fixes, no change to the architecture or the production kernel.
- **The `/bin/netconfig` rule tested on real handles**: USB DISK TEST gives a shell an administration channel (slot 3)
  and a program channel (slot 5), as init does (`SpawnOptions::chans`, kernel tests); `/bin/netconfig`'s request
  arrives on the administration channel only, while `/disk/x/netconfig`, `/disk/bin/mynetconfig`,
  `/disk/netconfig/privtest` and `privtest` (`privtest send`) send on the program channel only. Mutation caught: the
  old rule (any path ending in `netconfig`).
- **`tools/mkusb.py` checks the serial number of the opened device**: open (`O_EXCL`) → `fstat` → major:minor of the
  descriptor, size, and the serial from the udev record of that major:minor (`ID_SCSI_SERIAL`, else `ID_SERIAL_SHORT`
  – what lsblk shows) against `--expect-serial` → only then any write. A missing record, a missing, empty or doubled
  field – refused, never the device number alone. `make-usb.sh` passes the serial and refuses a stick without one.
- **`tools/mkdesofs.py` formats image files only**: the target is checked on an `O_PATH` descriptor (a link followed
  to what it names) before it is opened for writing, and the write descriptor must be the same file; a block or
  character device, or a link to one, is refused – also with `--force`, which only allows overwriting a non-empty
  image file and never lifts the 64 GiB limit or the size checks. A new image needs `--blocks` and is created with
  `O_EXCL`; nothing is cut or written before the checks; a refused new image leaves no file. A stick's DeSoFS comes
  only from `make-usb.sh --with-disk` (`tools/mkusb.py` calls the library function after all its checks).
- Tests – `tests/make-usb-test.sh`: 11 identity cases on a fake udev directory (same, other serial, swapped device
  number, other size, no record / field, empty, twice, `ID_SCSI_SERIAL` first, no expected serial), this computer's
  USB disks (the udev serial = lsblk's), 8 `mkdesofs.py` cases (new, non-empty without / with `--force`, a character
  device, a link to it, a block device, 65 GiB with `--force`, a new image without `--blocks`), a stick without a
  serial refused. Mutations caught: the serial comparison skipped, the regular-file check skipped.

## v0.80.0 — 2026-11-20 (one USB stick: start + DeSoFS; programs from the disk)

Plan: V080 ver 10 (accepted). One stick prepared on Linux by `make-usb.sh --with-disk`: partition 1 the ESP (DeSoOS
only reads it), partition 2 "DeSoOS system" with DeSoFS – the only place DeSoOS ever writes on a USB disk. Four
stages, each with its own gate; on the Legion (stage C gate) the last known good time and a file written on the stick
were there after a restart, and pulling the stick out did not stop the system.

### Release
- Version 0.80.0 (`Cargo.toml`, `Cargo.lock`, the README badge); `docs/RELEASE.md` – the v0.80.0 report.
- Fix (the first TCG run of the release build): PANIC "memory allocation of 65536 bytes failed" in DESOFS TEST again
  – a test RAM disk's 64 KiB content block not found on the 64 MiB kernel heap after the earlier suites had fragmented
  it (DESOFS TEST holds several disks of up to 16 MiB plus image copies at once). Test RAM disks (`block::RamDisk`)
  now keep their contents in 4 KiB physical frames like `desofs ramdisk` – nothing but the frame list on the heap –
  and give them back when removed; USB DISK TEST removes its two RAM disks (its frame check caught them).

### Stage A – writing to a USB stick (usbd, ublk, the block layer)
- **The partition type "DeSoOS system"** `1A0E2E7D-DE32-4C13-9442-9FCB2649CA02` (`gpt::DESOOS_SYSTEM`).
- **ublk protocol, 48-byte requests**: WRITE (2), FLUSH (3), REG (4) next to READ; every request carries the disk's
  **generation** (a counter that never repeats a value – a stick removed and another one plugged in under the same
  number starts with no registration); `blk_attach` takes the write protection usbd saw (MODE SENSE: unknown = never
  written).
- **Registrations** – at most one per disk, created and withdrawn only by the kernel (`block::control`): **probe**
  (exactly one FLUSH, no WRITE – before anything may be written, "is SYNCHRONIZE CACHE confirmed?"), **rw** (WRITE in
  [start, start + len) and FLUSH), **format** (both only with the session's identifier). Session identifiers and
  generations: `checked_add`, a counter that would overflow refuses instead of wrapping.
- **Three independent locks** against a write outside the partition: the partition object (its range and a write
  grant – without one a partition of a USB disk is read-only), ublk (its registration, every 64 KiB piece,
  `checked_add` / `checked_mul`, a request across the boundary refused whole), usbd (its own copy of the registration,
  the generation, write protection – before every WRITE(10) / SYNCHRONIZE CACHE(10)). The disk as a whole stays
  read-only.
- **Writes in 64 KiB pieces** (at most 128 blocks – the 16-bit count of WRITE(10) suffices; LBAs above 2³² refused,
  never truncated): success only when every piece is confirmed (usbd: CSW status 0, residue 0); one failed piece fails
  the whole write. FLUSH only after every earlier piece was answered, never reported as done when it was not. A FLUSH /
  REG that timed out: its late reply is discarded (a short "stale" list), slots quarantined as for reads.
- **usbd**: WRITE(10), SYNCHRONIZE CACHE(10), MODE SENSE(6) (the only medium-changing commands – a compile-time
  assertion keeps out FORMAT UNIT, MODE SELECT, WRITE SAME, UNMAP, ...), `bot_dir` (data out, the CSW residue),
  status counters `stor_writes stor_wbytes stor_flushes stor_refused`, `usblist` shows the write protection; test flags
  only in the self-test image (`--cfg selftest`: the third lock off, a failed WRITE / FLUSH, a late FLUSH reply).
- **Disk identity** (review of the first commit): every disk object gets a `uid` that never repeats; a partition
  reaches its parent by number and `uid`, so a partition of a removed stick never reaches a new stick that got the
  same number (the test: an operation holding the old partition, the stick replugged with the same layout and rw
  granted – `NoDevice`, the new stick unchanged). Request ids after the 32-bit counter wraps skip every id a reply
  may still come for (busy / quarantined slots, the stale list – full = the disk is gone, never dropped).
- **USB WRITE TEST** (the 40th suite, 3 parts): `/bin/blkwtest` – a writable fake stick for the kernel side; real usbd
  with a writable QEMU stick (`tests/mkgpt.py`: GPT, ESP + "DeSoOS system") – a real SYNCHRONIZE CACHE, the ESP never
  changes, usbd's lock alone, a stale generation, usbd's errors, a held probe reply; the stick unplugged and usbd
  killed during writes – back with a new generation and no registration, every sector old or new. The emulated USB
  devices: 6 (the writable stick on port 4); `qemu-hotplug.py` keeps the monitor's replies in
  `logs/hotplug-monitor.log`; the test timeout is 600 s. Mutations caught (10): each lock's range check off
  (the partition's seen by ublk's refusal counter), usbd taking a stale generation, a failed FLUSH reported as done, a
  counter that wraps, a failed piece ignored, usbd flushing without a registration, a partition reaching its parent
  by number only (the old partition object then wrote to the new stick), request ids reused after the wrap.

### Stage B fix – who holds /disk comes from the mount table (code review)
- **A read-only mount tried too early** (review): a partition was marked "tried" before a free `/usbN` was found, so
  with all 16 names taken (or one failed mount) it was never mounted until the stick was replugged; also a mount point
  freed later started nothing. Now only a result counts: no free `/usbN` is no attempt, a failed mount is retried
  after the settle window (3 times at most), and an empty `/usbN` directory left by an unmount is free again.
- **A stale owner of /disk** (review): the owner came from a remembered flag. After /disk was unmounted some other way
  the flag stayed – /disk free, but nobody got it, and the rw registration of the stick stayed on. Now the records
  are checked against the mount table before each decision (`fs::mounted_disk`): a stale one is dropped, the
  registration withdrawn, the LKG back to "no volume", and the choice made again; the same for `/usbN`.
- **`desofs unmount`** of /disk or `/usbN` on a stick: the registration goes at once, and the partition is left alone
  until the stick is plugged in again (mounting it back by itself 1.5 s later would write to a stick that may be
  pulled out – udisks and Windows behave the same).
- Tests – USB DISK TEST 1/2: all `/usbN` taken → nothing mounted, then each freed name used; `desofs unmount` of a
  `/usbN` and of /disk → not back by itself, registration gone at once, LKG without a volume, back after a replug;
  /disk or `/usbN` unmounted some other way → mounted again. Mutations caught (4): an attempt counted with no free
  `/usbN`, the owner from the record, the registration left after the unmount, a partition the user unmounted mounted
  again.

### Stage B – a USB stick's "DeSoOS system" partition as /disk
- **Who gets /disk** (`kernel/user/usbdisk.rs`, rule E): the internal disk (the first PCI disk, by identity) keeps
  /disk while it holds a recognised DeSoFS – even damaged; otherwise, with /disk really free, exactly one USB
  candidate (a "DeSoOS system" partition with a DeSoFS marker) gets it; two or more – none (also two on one stick);
  the others read-only under /usbN (a volume never mounted twice); /disk never taken away; decided anew after every
  change, once the USB disks were quiet for 1.5 s.
- **The way to rw** (rule D2, one generation): write protection off → ≤ 64 GiB → probe → `desofs check` (at every rw
  mount, never an automatic repair) → rw registration + grant → mount; any failure – read-only with the reason.
- **The last known good time on a stick** (rule D): a volume without the LKG file or with an older one marks the time
  in memory for saving; the stick removed – "no volume", the time stays in memory.
- **`desofs format` on a USB partition** (rule F): only "DeSoOS system", ≤ 64 GiB, not mounted, write protection off,
  probe, a format session ended on every way out.
- **Disk identity**: the counter never wraps (`block::register` refuses when it is used up – every caller handles it);
  a DeSoFS volume reads / writes / flushes with its disk's identity (`read_as` / `write_as` / `flush_as`).
- A DeSoFS volume on a disk that takes no writes (a USB partition without a grant) is read-only from the mount on,
  not only after its first failed commit.
- **USB DISK TEST** (the 41st suite): `/bin/blkdtest` – two fake sticks with a write cache and power loss; every rule
  above; power loss at each of 12 writes of an operation – the old or the new version; real usbd with the writable
  QEMU stick. **USB RESTART TEST** – a third QEMU start without virtio and NVMe (`logs/test-usbrestart.log`): the stick
  becomes /disk by itself with its LKG. Also in USB DISK TEST: a stick whose FLUSH is refused and a volume with a
  bad data block – /disk only read-only. Mutations caught (9): no pending save for a volume without the LKG file /
  with an older one, the internal disk's DeSoFS ignored, the first of several candidates taking /disk, /disk in use
  ignored, `desofs check` skipped, the probe skipped, the format session left open, any USB partition formattable.
- Fix (found at gate B): the block cache tests in DESOFS TEST never removed their RAM disks (~20 MiB of heap per
  round). After enough rounds, or with a fragmented heap, TCG runs ended with "memory allocation of 65536 bytes
  failed" (also on code from before stage B). The disks are now removed when each test ends; `LOOP=desofs:12`
  passes 12/12 rounds.

### Stage C – `make-usb.sh --with-disk`: one stick with a disk
- **`./make-usb.sh --with-disk /dev/sdX`** erases a USB stick and makes partition 1 the ESP (128 MiB, FAT32 `DESOOS`,
  `BOOTX64.EFI`) and partition 2 "DeSoOS system" with an empty DeSoFS (the rest, at most 64 GiB; anything over it left
  unallocated and reported) – /disk in DeSoOS. Safety, every unclear answer stops: a whole removable USB disk (not a
  partition, loop, dm or md), 200 MiB – 256 GiB, 512-byte sectors, not a system disk, nothing mounted, no swap, no
  holders (LVM / RAID / dm-crypt); model, size, serial and partitions shown, an existing "DeSoOS system" partition named
  ("your DeSoOS data will be lost"), the device name retyped; after the build every check again and the same
  major:minor, serial and size, else nothing is written; the writer opens the device with `O_EXCL` and checks
  major:minor and size once more. `--dry-run` only checks. `--image FILE SIZE_MIB [--efi FILE]` writes the same layout
  into a file (no sudo).
- **`tools/mkusb.py`** (new) – the one code path for a stick and an image: GPT (random GUIDs, both headers), the FAT32
  ESP built in Python (no `sgdisk`, `mkfs.vfat` or `mtools` needed, no root for an image), DeSoFS; old tables cleared
  first, the GPT written last, then everything read back – both GPT headers, `BOOTX64.EFI` through the FAT, both DeSoFS
  superblocks.
- **`tools/mkdesofs.py`** (new) – the production DeSoFS formatter (random uuid, the current time, only the blocks of the
  format in the kernel's order, refuses over 64 GiB); `tests/mkdesofs.py --format` now calls it with the fixed uuid /
  time, and DESOFS TEST still compares it with the kernel's `desofs format` byte for byte.
- **Updating** such a stick is unchanged: `./make-usb.sh /media/$USER/DESOOS` replaces `BOOTX64.EFI` only.
- **`DESOOS_BUILD_TAG`** (build.sh, up to 8 letters / digits): a build's own name, shown by `ver`.
- Tests – **ONE STICK TEST** (`tests/test.sh`, a fourth and fifth start, `logs/test-onestick.log`): QEMU with only an
  image from `tools/mkusb.py`; UEFI boots its ESP, `/usb0` = the ESP read-only, `/disk` = partition 2 read-write, both of
  the same disk; start 2 finds the file and the LKG of start 1; the ESP unchanged byte for byte. **`tests/make-usb-test.sh`**
  (gate C): 15 refusals / checks of `make-usb.sh --with-disk` against a fake `/sys`, `/proc`, `lsblk`, `findmnt`; the
  image (`fsck.vfat`); an update from build `v1` to `v2` started in QEMU – partition 2 unchanged, `ver` = v2, the file and
  the LKG kept. 331 tests (the count tests/test.sh prints).
- Review of the stage B fix: a working read-only mount clears the partition's earlier failures (`ro_fail`).

### Stage D – programs from the disk
- **The shell runs programs from `/disk/bin`**: a name that is neither a built-in, a `/bin` program, an information
  command nor a kernel-only command is looked up in `/disk/bin` – copy a program there (`cp /usb1/prog /disk/bin/`)
  and type its name. A program on the disk never hides a name of the system; `help` lists them separately and Tab
  completes them. A path with `/` works as before.
- **Same rights as a `/bin` program**: stdio and the program channel – the shell's SYSCTL, SETTIME and HW_ROOT handles
  are never passed on. The network administration channel now goes to `/bin/netconfig` only, not to any file named
  `netconfig` (before, `/disk/x/netconfig` would have got it – found while writing this stage).
- **Pulling the stick out while a program from it runs** is safe: exec reads the whole file first; the program runs to
  its end, the next start says "command not found".
- **`/bin/privtest`** (new): prints the kinds of the handles it got and tries SYSCTL and SYS_TIME_SET (both must be
  refused).
- Tests – USB DISK TEST 1/2: programs copied to `/disk/bin` with the shell's `cp` and run by name; copies named
  `primes`, `mem`, `echo`, `run` never run instead of the system's; `/bin/privtest`, `/disk/bin/privd` and
  `/disk/x/netconfig` started by a shell holding SYSCTL, SETTIME and HW_ROOT get the same handles and are refused both
  calls; a program from the stick keeps running after the stick is pulled (2.5 s), then "command not found". Mutations caught (3):
  `/disk/bin` searched before `/bin`, a system name looked up on the disk, the shell's SYSCTL passed on. Not covered by a
  test: the `/bin/netconfig` rule (the test shell has no service channels to tell the two apart).
- tlstest: the TCP connection of an exporter case is tried up to three times (a connection to the same host port right
  after the previous one was refused twice in hundreds of runs – "exporter without ALPN offered: no connection"); the
  failure now says netd's answer. The TLS part is never retried.
- `docs/RELEASE.md` "Current limitations": USB writes, the FLUSH guarantee of a stick, `desofs check` at mount,
  programs from the disk.

## v0.79.0 — 2026-11-15 (NTS + the last known good time + the time service)

Stages A–D, each with its own gate; the last one passed on the Legion: the time service set the clock from all three
real operators (Cloudflare, Netnod, PTB – agreeing within 36 ms, T ± 1027 ms, correction +1243 ms).

### Release
- Version 0.79.0 (`Cargo.toml`, the README badge).
- Without a system volume (the Legion's read-only SSD) the kernel's `[TIME] set ...` line and the time service's
  result say "kept in memory only (no system volume)" instead of "NOT SAVED" (that one stays for a write that
  failed), as `date` already did. Plan: NTS (RFC 8915) and the last known good time;
stage A = the cryptography and TLS parts NTS needs, checked against vectors and an independent TLS before anything
uses them.

### Stage D – the time service (`/bin/timekeeper`), SYS_TIME_SET, SYS_TIME_BOUND
- **The time service** – init's `time` (`user/etc/services/time.svc`), `user/bin/timekeeper.rs`: NTS to three servers
  of three operators from a list built into the program (Cloudflare, Netnod, PTB; one entry per server with its
  operator_id – a vote follows the entry, never a name, an address or anything a server sends; no argument or message
  adds a server). At start and every hour: NTS-KE where the cookies ran out (backoff 10 s, ×1.5, at most 5 days, reset
  only by an NTS-KE followed by a good answer), NTS queries to all at once, each good answer an interval T ± U
  (δ = (T4 − T1) − (T3 − T2), T = T3 + δ/2, U = ⌈δ/2⌉ + ⌈root delay/2⌉ + ⌈root dispersion⌉ + 1 s), a quorum of at
  least two operators whose intervals ± 1 s meet (the largest group; a tie = nothing), the envelope of their intervals
  → `SYS_TIME_SET`. Its lines go to the console.
- **Bootstrap without a plausible clock**: the certificates of NTS-KE need only `notAfter >= B` (B from the kernel:
  max(the LKG in memory, the build date)), and DeSoTLS keeps the chain that server sent in that handshake; after the
  NTS answer the **same chain** is checked again, fully, over that server's [T − U, T + U] (every certificate and the
  anchor valid over the whole span, the name from the list) – a failure wipes the server's keys, cookies and chain and
  it has no vote. **Recovery** from an unreadable LKG file (reason 8) is this same bootstrap (the file state, not the
  verdict, decides; B never the build date while a higher LKG is in memory or the file is good).
- **Kernel – `SYS_TIME_SET` (60)**, the new SETTIME handle (kind 13, init's slot 7, `grant settime`; WRITE + DUP, no
  TRANSFER): servers 2..=3, U ≤ 10 s, T − U not before the build date, T + U not after 2099, no overflow – else
  ERROR_INVALID_ARGUMENT; T + U below the LKG – ERROR_NOT_PERMITTED; L = ⌊T − U − 2 s⌋ raised and saved when higher;
  an unreadable LKG file written anew with max(L, the LKG in memory) even when that is not higher (the repair write;
  only a successful write makes it good); a pending save retried; then the wall clock = max(T, LKG) – one atomic
  correction (`rtc::WALL_ADJ`, ms), the uptime and every timeout untouched, the RTC never written. Once set, the RTC's
  own reasons (1–6) no longer count. Every call in the kernel log, every refusal in the DCP audit (`CLOCK_SET` in
  `dcp`). **`SYS_TIME_BOUND` (61)**, no right: exactly 40 bytes – B, the LKG in memory, the build date, the source,
  the file state, why unreadable, flags (recovery, not saved, plausible) – one picture under the same lock as
  `SYS_TIME_SET`. `date` tells when the time service last set the clock.
- **init**: manifest grants `settime` (slot 7), `net` (a service channel narrowed to connections and UDP, slot 3) and
  `roots` (the CA store opened for reading, slot 8); `tests off` – not started by `init test`; in test mode the test
  program gets SETTIME when init has it (only the kernel's NTS TEST gives it).
- **DeSoTLS**: the time rule of a chain is `verify::When` – `At(t)` (as before), `Bootstrap(b)`, `Over(a, b)`
  (`verify::server_when`, `verify::server_over`); `Config::bootstrap`; `chain::PeerChain` (at most 8 certificates,
  24 KiB) filled in the Certificate message, wiped on any failure, handed over by `Client::take_chain`.
  `user/lib/ntske.rs` – NTS-KE over a netd connection, shared by nettime and the time service (nettime's output
  unchanged).
- **Tests**: NTS TEST (39th suite, 7 steps) – `/bin/synctest` (42 checks: intervals, quorum, envelope, tie, operators,
  backoff, span, kept chain); the kernel alone (refused numbers, L, never lower, the clock never below the LKG, repair
  write, a failed repair retried, the clock stepped while two programs read it – each reading one clock or the other,
  sleeps untouched); the right (`timetest set`: 18 refusals in the DCP audit, nothing changed; `timetest bound`: len
  39 / 40 / 41 / 4096 and bad addresses); timekeeper against `tests/nts-server` (15 new servers with chosen
  certificates and times – two operators set the clock; one server, disagreement, one operator twice, a tie, NTP
  redirected to another entry – nothing; 1.8 s apart – U ≥ 0.9 s + their own); recovery (one operator alone –
  nothing; a chain not valid yet – no vote; two of three repair the file); the second check (not valid yet, after the
  CA expired, an intermediate ending inside T ± U while valid at T, an intermediate expired); the bound (reason 7 – B =
  LKG; reason 8 with a higher LKG in memory – B = that LKG). CERT TEST 307 → 332 checks (the three time rules on real
  chains with an intermediate). RESTART TEST: part 1 damages the LKG and the time service recovers it, part 2 reads it
  back at boot (good, NTS, no reason 8). RIGHTS TEST: the new row with a real SETTIME handle. 317 tests;
  `tests/test.sh`'s QEMU limit 300 → 480 s.
- New test certificates (`tests/tls/gen-nts-certs.py`): a root with two intermediates – `nts-good` (until 2060) and
  `nts-intshort` (its intermediate ends 2030-01-01).
- New: `docs/time/TIMEKEEPER.md`; `docs/time/{README,NTS,LKG}.md`, `docs/desotls/{CERTIFICATES,HANDSHAKE}.md`
  updated.

### Stage A – AES-SIV, ALPN, TLS exporter
- **DeSoCrypto 0.7.0 – AES-CMAC (RFC 4493) and AES-SIV (RFC 5297)**, `common/desocrypto/aes_siv.rs`:
  AEAD_AES_SIV_CMAC_256, the AEAD every NTS server must support. 32-byte key = K1 (S2V / CMAC) + K2 (CTR), up to 126
  associated-data components, `aead_seal / aead_open` with components [aad, nonce] as NTS uses them; `open` puts the
  ciphertext back on a wrong IV (no plaintext of a forged message stays). AES-NI in programs, the bitsliced circuit
  otherwise and in the kernel. CRYPTO TEST 4204 → 4719 checks: RFC 4493 / RFC 5297 vectors, 0–3 components × lengths
  0–1000 against a Python reference and `cryptography`'s AESSIV, the 126-component limit, every kind of tampering;
  8 mutations all caught.
- **DeSoTLS 0.3.0 – ALPN and the exporter** (for NTS-KE): `Config::alpn` offers one protocol the server must confirm
  (exactly one name, ours – otherwise illegal_parameter / decode_error / no_application_protocol); `Client::export`
  – the TLS 1.3 exporter (RFC 9846 §7.5, from exporter_secret; RFC 8446 called it exporter master secret). netget
  unchanged (no ALPN). TLS TEST: tlstest 134 → 159 checks (the RFC 8448 session: exporter_secret = the RFC's
  "exp master", NTS keys = values computed in Python from the RFC's messages, limits; seven ALPN answers), tlstest net
  87 → 91 cases – **against rustls**: the keys DeSoTLS exports equal the ones rustls exported on the same connection
  (NTS label and context, and label "test" / context "abc"), a server without ALPN refused, no ALPN offered → keys
  still equal.
- **`tests/nts-server/`** (new, host only): a small Rust program on rustls (an independent TLS 1.3) – `tests/test.sh`
  builds it with cargo (its own `Cargo.lock`; the first build downloads its crates from crates.io) and starts it on
  ports 58500–58502. Stage B adds NTS-KE and NTP with NTS to it.

### Stage B – NTS-KE and NTP with NTS (read only)
- **`user/lib/nts.rs`** (new, no I/O): NTS-KE records (request; the response checked record by record – Next Protocol
  and AEAD exactly once and exactly {0} / {15}, cookies 16–1024 bytes with a length divisible by 4, at most 8,
  Server / Port Negotiation used, Error and Warning refused, unknown critical refused, nothing after End of Message,
  at most 65 536 bytes); the NTS extension fields (Unique Identifier, cookie, placeholders, Authenticator with
  AES-SIV under C2S); the placeholder count (min(7, 7 − r), fewer above 1200 bytes, never above 1469); the cookie pool
  (each cookie leaves it for good when sent); the answer checked in the order Origin → stratum 0 (only an NTS NAK with
  our Unique Identifier counts) → Unique Identifier and Authenticator (exactly once, S2C; fields after it ignored)
  → the header checks of ntp.rs.
- **`nettime --nts [--anchor ca.pem] [server[:port] ...]`**: NTS-KE over DeSoTLS (port 4460, ALPN, certificate against
  the CA store, the server's close_notify required), then NTP with NTS to the negotiated server; an NTS NAK uses the
  retry with the next cookie. "authenticated (NTS)" – and still nothing set (only the time service may, stage D). A
  clock that is not plausible: refused before anything is sent (exit 2). nettime now includes DeSoTLS (~350 KB, like
  netget).
- `tests/nts-server` grew NTS-KE (27 responses: correct, every refusal, 65 536 / 65 537 bytes, Server Negotiation
  through a name, no ALPN) and NTP with NTS (15 kinds of answers) on RustCrypto aes-siv, with counters (requests,
  cookies seen twice, Authenticators that failed at the server, longest request, placeholders).
- NTP TEST: `ntptest` 115 → 182 checks (NTS library), `ntptest net` 75 → 138 cases (nettime --nts against the rustls
  server), a third part: an implausible clock refuses NTS before connecting; 301 tests. `tests/test.sh`'s QEMU limit
  240 → 300 s (the main run takes ~195 s on the build host).
- New folder **`docs/time/`**: `README.md` (the clocks, plausibility, sources and trust), `NTS.md`.

### Stage B fix 3 – strict NTS-KE records, Authenticator padding, wiping (code review)
- `user/lib/nts.rs`, NTS-KE: the Critical Bit as RFC 8915 §4.1 demands – set on End of Message, Next Protocol, Error
  and Warning, not set on New Cookie (AEAD and the negotiations either way); End of Message must be empty, Error and
  Warning exactly 2 bytes. Before, End of Message with a body or without the bit, Next Protocol without the bit, a
  critical cookie and Error / Warning of other lengths passed (Error and Warning were refused anyway – now with the
  reason "wrong length / Critical Bit").
- NTP answers: the Authenticator's padding (after the nonce, after the ciphertext, the additional padding) must be
  zeros (§5.6) – none of these bytes is covered by the Authenticator itself.
- The decrypted part of an answer is zeroed on every way out of `check_response` (`nts::Wiped`, a guard that wipes in
  `Drop`) – before, the two returns after a successful decryption (the header checks of ntp.rs failing, a KoD) left
  it on the stack.
- DeSoTLS: `Client::wipe()` – every secret, the record keys and the bytes of all buffers zeroed; `nettime` calls it
  after each NTS-KE (its client is a `static`, which kept the last session until the next `connect`), and zeroes its
  NTS-KE response buffer. netget is unchanged: it ends right after the connection, and the kernel zeroes every page
  before another program gets it.
- Tests: `ntptest` 182 → 200 checks (12 NTS-KE responses with a wrong Critical Bit or length – and AEAD, Server and
  Port Negotiation with the bit, accepted; zero padding with a 13-byte nonce and a 22-byte ciphertext accepted, a
  non-zero byte in each of the three paddings refused; `Wiped` at the end of a scope and on an early return), TLS
  TEST 159 → 162 (a session with decrypted data not yet read: `wipe` leaves nothing, the exporter refuses after it).
  7 mutations, all caught – the first version of the TLS test missed one (the application buffer not wiped: it held
  no data yet), so it now reads part of a record before `wipe`.
- `docs/time/NTS.md`: the NTS-KE table gives the Critical Bit rule of every record in its own column (must be set /
  must not be set / either) – the Error row could be read as the opposite of the code (review of fix 3).
- The Legion run of fix 2 (real servers): Cloudflare (stratum 3, ~12 ms), Netnod (stratum 1, 45 ms) and PTB
  (stratum 1, ~43 ms) – all authenticated with NTS, the median of the three agreeing to the second; a server that does
  not answer on 4460 given up after 6000 ms while the others gave the time; "no address yet (waiting for DHCP)" before
  the lease.

### Stage B fix 2 – a dead NTS-KE server, messages (from the Legion run)
- On the Legion (real hardware, real servers) Netnod and PTB answered with NTS, authenticated, stratum 1, ~50 ms – but a
  mistyped name (`time.cludflare.com`, a real domain whose server does not answer on 4460) held the whole run for
  ~16 s: the TCP connection had no limit in `nettime` (netd waits 1 + 2 + 4 + 8 = 15 s for a SYN-ACK), and NTS-KE runs
  one server after the other. Now the name lookup and the connection get 3 × `-t` (6 s by default) – closing the
  channel ends the attempt in netd.
- `nettime`'s failure line: no "()" when no address is known yet, no "(0 queries of N ms)" when nothing was sent.
- netd: a name lookup before DHCP has answered says "no address yet (waiting for DHCP)", an address set by hand without
  a DNS server says so – both said "no DNS server (DHCP gave none)" (the first `nettime --nts` on the Legion ran while
  DHCP was still working).
- `tests/tls-stub.py`: port 58471 never answers a SYN (its accept queue is kept full). `ntptest net` 138 → 140 cases
  (the dead server alone: given up within 3 × `-t`, the right lines; before a good server: the time still comes),
  nettest 132 → 135 checks (lookup with no DNS set by hand; right after going back to DHCP never "no DNS server").
  3 mutations, all caught (no connection limit – 15 014 ms; old netd message; "()" back).

### Stage B fix – host test servers and busy ports
- A KVM run right after a TCG run failed NTP TEST with "the stub's counters after a reset: None": `ntp-stub.py` could
  not bind port 58124 (Address already in use) and the run still went on into QEMU. The test ports (53530,
  58080–58590) lie inside Linux's default range for outgoing ports (32768–60999), so any program on the host can hold
  one for a moment as the source port of its own connection.
- New `tests/stubnet.py`: the Python servers retry a busy port for 5 s (`tests/nts-server` the same) and report
  when all their ports are bound. `tests/test.sh` (and `tests/soak.sh` for its three) starts QEMU only when all of them are listening; otherwise it
  stops at once with exit code 3, naming the servers and the sockets on the test ports (`ss`).
- `tests/test.sh` now waits for every host server it stopped (ntp-stub and nts-server were missing from the `wait`)
  and clears `logs/test-soak.out` each run, so a run without the soak no longer shows the previous `[RESULT-SOAK]`.

### Stage C fix – the reserved check under the operation's lock (code review)
- `kernel/fs/mod.rs`: the check for `/.desoos` was made with its own short hold of the VFS lock, before the operation
  took the lock again – a volume mounted at `/disk` in between (from the shell) could have got a write. Now every
  changing operation checks under the same lock that picks the volume and runs it: `with_fs_change` / `resolve_change`
  (write, create, mkdir, truncate), `try_concurrent_change` and the write lock of `write_file` / `append_file`, inside
  `remove`, and in `rename` – once under the read lock and again after it takes the write lock. Handles were never the
  problem: an open file keeps a path and every write picks the volume again.
- LKG TEST 7 → 8 steps – new step 7: a volume mounted at `/disk` in the gap before each of 10 changing calls takes the
  lock (self-test hook `fs::RACE_HOOK`) – all refused, the volume unchanged; a program's handle opened on ramfs before
  the volume is mounted over `/disk` (`/bin/timetest stale`, new) writes nothing. 4 mutations (the check before the
  lock in each path), all caught. 310 tests.

### Stage C – the last known good time (LKG)
- **`kernel/time_lkg.rs`** (new): a lower bound for the wall clock that survives a restart – `/.desoos/lkg` on the
  system volume (the DeSoFS volume mounted read-write at `/disk`; none: in memory only, from the build date). A 56-byte
  record (`DESOLKG1`, version, source, reserved, time, SHA-256 over the rest), read at boot and at every mount of
  `/disk`; written atomically and durably (temporary file, read back, sync, `rename`, sync – each DeSoFS operation is
  one transaction, so after a power loss there is the old record or the new one); never lowered; a failed save keeps
  the raise in memory ("NOT SAVED") and the next raise saves it. Nothing in a normal build raises it yet – stage D
  connects the only source (an authenticated time from NTS); no syscall takes a time.
- **The clock's verdict** (syscall 59, `date`, netget, nettime, certcheck) gains reason **7** "clock earlier than the
  last known good time" (margin 0 s) and **8** "last known good time unreadable" (a read error, wrong length, magic,
  checksum, version, source, after 2099 – never a quiet fall-back to the build date). Order: 1–4 and 6, then 8, then
  5, then 7. The build date keeps its 24 h tolerance as reason 5.
- **`/.desoos` reserved** in the VFS on every DeSoFS volume: write, truncate, create, mkdir, remove, rename (out of,
  onto, into, of the directory), mount on or inside – refused to programs and to the kernel's own file functions
  (`FsError::Reserved` → ERROR_NOT_PERMITTED; opening for writing refused at once). Decided on the resolved volume and
  node, not on the path's text; the kernel writes there only through the volume (`fs::with_desofs_at`). Reading
  stays allowed.
- `date` (and sysinfo `date`) shows the LKG, its source and the file's state; the boot log prints it (`[TIME]`).
- **LKG TEST** (new, 38th suite): the state the boot left (nothing raised by the suites before); the verdict on 16
  made-up states; the record on a volume (68 cases: every covered byte, version, source, after 2099, read and stat
  errors, a temporary file left); power loss at every sector of every write of a save and a write failing at every
  position (317 crash images – always the old record or the new); the live system on a RAM volume at `/disk` (raise,
  never lower, reason 7 and netget https refused before sending, a damaged file → reason 8, no volume → "NOT SAVED"
  then saved); `/.desoos` protected – 20 kernel calls and 30 attempts from a program (`/bin/timetest protect`, new)
  refused, other names writable; sysfuzz with the LKG on `/disk` changes nothing. RESTART TEST 6 → 7 steps: an LKG
  saved two days ahead by the first start is read back at boot, the clock refused with reason 7, netget https
  refused, the file still protected. 309 tests.
- New document `docs/time/LKG.md`; `docs/time/README.md`, `docs/desotls/CERTIFICATES.md` (reasons 7 and 8),
  `docs/desofs/README.md` (`/.desoos`), ARCHITECTURE, RELEASE limitations.

## v0.78.2 — 2026-11-12

### Changed – the summary's words are tested exactly (review of v0.78.1)
- The verdict in `nettime`'s summary ("agrees to the second with …" / "is about N s ahead of …" / "is about N s
  behind …") is now built by one library function, `ntp::OffsetText { ms, against }`, from the difference in
  **milliseconds** (not a value rounded before); `nettime` prints it and has no formatting of its own for it. The
  boundary is `round_secs`: |ms| < 500 – "agrees to the second", exactly 500 ms and more – "about 1 s".
- Why not through the real clock: the clock counts whole seconds and a test cannot know where within its second
  it is (and under TCG it drifts), so a server 1.5 s off gives −2 or −1 s depending on the moment – a test of that
  would be random and could not tell the old rounding from the new. The function is tested instead: −1500 / +1500 /
  −500 / +500 / −499 / +499 / 0 / −3 600 400 ms against one server, and against the median of 3. `ntptest` 106 → 115
  checks; the earlier `round_secs` checks and the 75 `ntptest net` cases stay. Output unchanged.

## v0.78.1 — 2026-11-12

### Fixed – how `nettime` shows its results (review of v0.78.0)
- **Dates before 1970** were shown as 1970-01-01: `nettime` cut a negative Unix time to 0 before formatting it,
  although the era rule is right for ±68 years around the build date (back to ~1958). New library function
  `format_utc_signed` (signed seconds; `format_utc` now uses it); `nettime` shows a server in 1960 as 1960.
- **Rounding of a difference to whole seconds** was not symmetric: +1500 ms gave +2 s but −1500 ms gave −1 s.
  Now `ntp::round_secs` rounds half a second away from zero for both signs. Only the shown seconds changed – the
  median, "disagrees" and exit code 4 always worked on milliseconds.
- Tests: `ntptest` 91 → 106 checks (dates 1958 / 1960 / one second before 1970 / 2040, rounding ±1500 / ±500 /
  ±499 ms), `ntptest net` 73 → 75 cases (a server in 1960 – `ntp-stub.py` port 31, now 32 servers on
  58123–58154; four answers with exactly half near the median – exit 0, two "disagrees"). A failing `getrandom`
  (exit 2, nothing sent) is not tested: the kernel's generator never fails once it runs, and a selftest-only
  switch for it was decided against – the path is checked in the code only.

## v0.78.0 — 2026-11-12

### Added – NTP: the time from the network, read only
- **`nettime [-t ms] [server[:port] ...] [net0]`** (new tool) asks one to four NTP servers (default
  `time.cloudflare.com`) and tells how far this machine's clock is from the answer. It is the first real user of the
  UDP sockets of v0.77 – no new syscall, no new service, no daemon; it needs the `udp` right.
- **It changes nothing.** Plain NTP is not authenticated, so `nettime` does not set the RTC or the clock, does not
  change whether the clock counts as plausible and raises no lower bound (LKG). Exit code 0 means "a well-formed
  answer came", not "the time is trusted". NTS (authenticated, v0.79) will be the first source that may change
  something.
- **`user/lib/ntp.rs`** – the protocol without any I/O (RFC 5905 / the client side of RFC 4330), to be reused by
  NTS: the query, the checks on an answer, the arithmetic.
  - Query: 48 bytes – version 4, mode 3, poll 0, precision 0x20, everything else zero except the Transmit field,
    which is 64 random bits from `getrandom` (IETF "NTP client data minimization": nothing about this machine or its
    clock leaves it, and the value is the query's one-time identifier). No random numbers – nothing is sent (exit 2),
    no weaker stand-in.
  - Checks, in this order: (1) length ≥ 48, mode 4, version 3 or 4, **Origin = our Transmit** (a forged or late
    answer fails here); (2) stratum 0 = Kiss-o'-Death in its own branch – its Receive / Transmit fields are undefined
    and not read: DENY, RSTR, RATE end the questions to that server, other codes are refused, and a KoD with a wrong
    Origin is just a forgery (RFC 8633); (3) an ordinary answer: LI ≠ 3, stratum 1–15, Receive and Transmit ≠ 0,
    Transmit not before Receive, root delay (signed 16.16) ≥ 0 and < 16 s, root dispersion < 16 s, and
    `root_distance_proxy` = root delay / 2 + root dispersion ≤ 1.5 s (DeSoOS's own limit – RFC 5905's MAXDIST of 1 s
    is for the full root distance, which one query cannot compute). Extension fields after the 48 bytes are not read.
  - Arithmetic: delay = (T4 − T1) − (T3 − T2) with T1 / T4 from uptime (refused when negative or above 10 s); the
    server's time when the answer arrived ≈ T3 + delay / 2 – an estimate that assumes a symmetric path (the error from
    asymmetry is at most delay / 2; the server's own error is unknown). The clock counts whole seconds, so the
    difference is "about N s".
  - NTP era: the 32-bit seconds wrap on 2036-02-07; the era is the one nearest to the build date. Right within
    ±68 years (2^31 s) of the build date only – beyond that the same bits mean a date 136 years away.
- Several servers are asked **at once**, each on its own socket: the whole run takes at most 2 × `-t` (one query,
  one retry with a **new** Transmit value – an answer to the first query is then no longer taken) however many
  servers; at most 2 packets per server. A wrong answer is skipped and counted, the wait goes on. With 2–4 answers:
  the median, and who is more than 2 s from it ("disagrees"); with ≥ 3 answers and fewer than half within 2 s of the
  median – exit 4, no verdict. Two answers that differ are both shown without a verdict.
- `-t` 100–10000 ms (default 2000), digits only. Exit codes: 0 answer, 2 usage / no `udp` right / unknown name / no
  random numbers, 3 no usable answer, 4 the servers do not agree.
- Default server: `time.cloudflare.com` (it also speaks NTS – the same server in v0.79). Not `pool.ntp.org`: the
  NTP Pool asks systems that ship a default to get their own vendor zone.
- **Found by the new tool:** the clock DeSoOS shows is the RTC read once at boot plus uptime, and under QEMU TCG
  uptime runs slow – the clock was 2–3 s behind the host after about 3 minutes. Nothing corrects it yet (see
  RELEASE, limitations).
- Tests: **NTP TEST** (suite 37; 300 tests): `/bin/ntptest` – 91 checks of the library (every refusal, the order
  of the checks, the delay, the era at 1970 / 2036 / the edges of ±68 years, the median) and `ntptest net` – 73 cases
  of `nettime` against the new `tests/ntp-stub.py` (31 servers on the host: correct, +1 h / +10 s / +20 s, silent,
  Kiss-o'-Death, forged, late, 13 malformed, a server in 2040; it also checks every query byte for byte and counts
  packets and repeated Transmit values); from the kernel's side: the hardware RTC minus the clock is the same before
  and after, and so is the clock's verdict. `[RESULT-NTP]` line. 9 mutations of the library and the tool (no Origin
  check, wrong era, Kiss-o'-Death ignored / checked late / without Origin, the delay's sign, LI 3, negative root
  delay, a verdict from two answers) are all caught.
- `tests/test.sh` starts `ntp-stub.py` (ports 58123–58153); `tests/dns-stub.py` answers `ntp.desoos`; the kernel
  shell's `date` help points to `nettime`.

## v0.77.1 — 2026-11-11

### Fixed – sockets kept the old address after an address change
- A UDP socket or TCP connection kept the local address it was opened with: after `set` (a new address or only a
  new mask), going back to `dhcp`, or a DHCP lease that changed or was lost, netd went on sending from an address
  it no longer had (possibly someone else's now), and answers to it never came back.
- netd now remembers the address and mask the sockets were opened with and compares them after every DHCP step,
  request and operation step. When they really change, every socket on a non-loopback address ends:
  - **UDP** – the port is freed and the program's channel closed (the next receive or send: `ERROR_CLOSED`);
  - **TCP** – the connection state is dropped **without a RST** (the old address may already belong to another
    machine); an open connection gets the empty message (like `ECONNRESET`), then the channel closes; one still
    connecting gets `tcp: host:port: aborted - the local address changed`; connections a listener has not accepted
    yet are dropped, listeners stay (bound to a port, not an address).
- A DHCP renewal with the same address and mask changes nothing. Loopback (127.0.0.0/8) sockets are never touched.
- The console says `net0: address A/p -> B/q: closed N UDP socket(s), aborted M TCP connection(s)`; `status` gained
  `udp_cfgclosed=` and `tcp_cfgclosed=`.
- Tests: nettest – sockets survive a renewal (echo, still open, counters 0); `set` to a new address closes UDP
  (`ERROR_CLOSED` on receive and send) and aborts TCP (empty message, closed); `set` with only a new mask does the
  same; back to `dhcp` closes UDP; `udp=0` and the counters after each; a new socket from the new address works.
  DHCP Changed / Lost go through the same comparison (QEMU's DHCP server cannot be made to change or refuse a
  lease – not tested separately). nettest 118 → 132 checks.

## v0.77.0 — 2026-11-11

### Added – UDP sockets for programs
- netd spoke UDP only for itself (DHCP, DNS). Now a program asks `udp host port` (needs the new **`udp`** right) and
  its channel becomes a connected UDP socket: `udp a.b.c.d:port from a.b.c.d:lport`, then one message = one
  datagram, both ways; only datagrams from exactly that address and port reach it (`udp_foreign` counts the rest).
  For NTP (v0.78) and NTS (v0.79); UDP stays in netd – no new syscall, no sockets in the kernel.
- Limits and rules: at most `UDP_MAX` = 1472 B (MTU 1500 − 20 − 8; DF set, no IPv4 options) – the library refuses
  more and netd enforces it itself (`udp_toolong`); the local port uniform in 49152–65535 (14 random bits, no
  modulo bias, RFC 6056), checked and reserved in one step in a register shared with the DNS resolver (whose port
  choice had a modulo bias – now the same rule); outgoing checksum always (0 sent as 0xFFFF), incoming 0 accepted
  and a wrong one refused; fragments refused before UDP parsing and counted (`udp_fragmented`; `NetError::Fragment`
  now carries the protocol of its checked header); 255.255.255.255, the subnet's broadcast from the current address
  and mask, multicast / reserved, 0.0.0.0 and port 0 refused; ICMP errors ignored; a datagram that finds the
  program's channel full is dropped (`udp_dropped`); closing the channel or the program dying frees the port.
  `status`: `udp= udpmade= udpin= udpout= udp_dropped= udp_foreign= udp_toolong= udp_fragmented= udp_noport=`.
- Two numbers differ from the accepted plan, both forced by existing limits: **8 sockets** (not 16) – each socket
  is one of netd's 14 client connections (the kernel's wait list holds 16 handles); the receive queue is the
  channel's **64 messages** (not 16) – netd cannot see how many unread messages a channel holds.
- Rights: init hands programs of the shell and `netconfig` `udp` with their network connections; a narrowed channel
  only when asked – `svc_narrow("net udp")`, `nofiles --udp` (combines with `--listen`).
- `udpsend [-t ms] host port text` (new tool): one datagram, the answers until the time runs out; exit 0 answer,
  2 refused / usage, 3 silence. Library: `UDP_MAX`, `udp_open_via`, `udp_send`.
- Tests: **`/bin/udptest`** (46 checks, started by nettest – NET TEST 6) against the new `tests/udp-stub.py`:
  echo (text, 256 byte values, empty, by name), 1472 / 1473 B (library and straight into the channel), 100
  numbered datagrams each after the echo of the one before, a burst of 200 (measured), a full channel (64 arrive),
  a foreign port dropped, 8 sockets with distinct random ports and the 9th refused, freeing (also after a kill),
  7 refused destinations, rights, `udpsend` codes; nettest: the subnet broadcast follows the mask (/24, /16 by
  hand); netparse 59 → 66 checks (datagrams 0–1472 B with DF, checksum 0 → 0xFFFF, checksum 0 / wrong, UDP
  fragments, the broadcast from the mask); the soak's network worker sends UDP echoes (`udp_echoes=`).
- Local ports (TCP too) are never one of the last 256 handed out. With the uniform choice a new connection could
  take a port used seconds before, which QEMU's slirp still remembered – its SYN went unanswered: the KVM soak
  failed once with "tcp: 10.0.2.2:58080: timed out (no answer)" (the old choice walked forward and reused a port
  only after a full round). The cause is likely, not proven – the seeded soak passes now, and is watched.
- Fixed in the test server: `tests/http-stub.py` ended its reset pages (`/reset`, `/cl-reset`, `/nocl-reset`,
  `/chunked-reset`, `/chunked-rst-after`) with a FIN and then a RST – socketserver shuts the socket down
  (`SHUT_WR`) before closing it. When netd handled the FIN before the RST arrived, netget saw a clean end: nettest
  51 (`/nocl-reset` must exit 3) failed twice on a busy TCG host. The pages now close with the RST themselves.
- Docs: ARCHITECTURE (UDP sockets, rights, requests, tools, tests, comparison with Linux / Windows / Redox),
  README, RELEASE limitations, `tests/README.md`, `user/README.md`.

## v0.76.1 — 2026-11-11

### Fixed – Content-Encoding with parameters was accepted
- `user/lib/http.rs` checked Content-Encoding with the transfer-coding rule, which allows parameters, so
  `Content-Encoding: identity;level=1` passed – also in a 304, where only the syntax is checked. A content coding is
  a plain token (RFC 9110 §8.4); only transfer codings take parameters (RFC 9112 §7). Now each Content-Encoding
  element must be a token – "bad Content-Encoding field", exit 4.
- Tests: `/bin/httptest` 636 → 666 checks (Content-Encoding with parameters in 200 and 304 refused, a 304 with
  `Transfer-Encoding: gzip;q=1, chunked` still accepted – every split); TLS TEST 2 84 → 87 cases (`/ce-params`,
  `/304-ce-params` – exit 4 with "bad Content-Encoding"; `/304-te-params` – "HTTP 304").
- Docs: `docs/desotls/HANDSHAKE.md` (the framing table), ARCHITECTURE, README.

## v0.76.0 — 2026-11-11

### Added – netget speaks HTTP/1.1, with chunked answers
- On the test laptop Google sent its whole page and `netget` still ended with exit 3: an HTTP/1.0 answer without a
  length, closed without close_notify. Now `netget` asks `GET … HTTP/1.1` (`Host`, `User-Agent`,
  `Accept-Encoding: identity`, `Connection: close` – one request per connection) and most servers frame the answer
  themselves – Content-Length or `Transfer-Encoding: chunked`.
- `user/lib/http.rs` (new) – the answer parser, without I/O and heap, fed in any pieces with the same result
  (RFC 9110, RFC 9112 §6.3): 1xx skipped (at most 4; 101 and 1xx with framing fields refused); 204 and 304 end with
  their head (204 with Content-Length or Transfer-Encoding refused; in 304 those fields and Content-Encoding are
  metadata of the 200 not sent – syntax only); 205 without content; `Transfer-Encoding` exactly `chunked`, one
  field, not in HTTP/1.0, never together with Content-Length (refused – curl, WinHTTP and Redox let it win);
  Content-Encoding other than identity in an answer with content refused; chunks of 1–16 hex digits, extensions
  skipped but checked (RFC 9112 §7.1.1, quoted strings), CRLF exactly, totals with `checked_add`; trailers kept
  apart and never framing – fields needed before the content and fields named by Connection refused there;
  Connection a list of tokens (at most 32, no end-to-end fields); any byte after the end – an error.
- After a whole answer `netget` waits at most 2 s for the connection's end (new – before, a server that kept the
  connection open held it forever): close_notify / FIN – 0; FIN or reset without close_notify, or silence – 0
  with a warning; more data – 4; a broken record or an alert – 5, never taken for a missing close_notify. The time
  and speed in the summary stop at the whole answer. `-v` also prints skipped 1xx heads and the trailers.
- Tests: NET TEST 5/7 – **`/bin/httptest`** (636 checks: 63 answers and a 40 000-byte chunked body, each fed whole,
  byte by byte and in random pieces with the same result; 4600 mutations – never a panic, the body handed out equals
  the parser's count); NET TEST 6/7 – nettest against the new HTTP/1.1 pages of `tests/http-stub.py` (chunked,
  100 Continue, cut before the last chunk, reset before and after it, Transfer-Encoding with Content-Length, a
  server that stays silent – 113 checks); TLS TEST 2 – 35 → **84 cases**: the same and every refused answer over
  https, a chunked answer through the men in the middle that cut, join and re-key records, and a new one
  (58467) that breaks the record with the server's close_notify after a whole answer (exit 5). The pages are in
  `tests/http_pages.py`, shared by both servers. 297 → 298 tests.
- Fixed in the test server: `tests/tls-stub.py` ended its "reset" pages with a FIN – `wrap_socket()` had detached the
  socket it reset – so the https reset cases of v0.75.1 tested a FIN without close_notify; now they reset.
- Docs: `docs/desotls/HANDSHAKE.md` (netget: the framing table, chunked, trailers, the end after an answer, the
  tests), ARCHITECTURE (netget, comparison with Linux / Windows / Redox), RELEASE limitations, README, the folder
  READMEs.

## v0.75.3 — 2026-11-10

### Fixed – a long command lost its start on the screen after Enter
- A line wider than the editing window stayed shown scrolled after Enter, so the screen kept `tget -v …` for
  `netget -v …` (seen on the test laptop). Now both line editors print such a line again whole after Enter – the
  terminal wraps it.
- The window was 80 columns on every screen; now it is the screen console's width (`console::columns()`: the
  framebuffer's columns, 80 without one; `/bin/sh` asks with sysinfo `columns`) – on a 1920-pixel screen 240
  columns instead of 80. The serial port gets the same output: a line wider than a serial terminal wraps there and
  its redraws mix rows (a serial terminal does not report its size).
- Tests: CON TEST 8 – the long line printed whole after Enter (a short one not), the same 200 characters unscrolled
  at 240 columns; INIT TEST 4 – a 305-character `echo` through `/bin/sh` is on the screen whole after Enter.
- Docs: ARCHITECTURE (the line editor), README, RELEASE.

## v0.75.2 — 2026-11-10

### Fixed – the shell cut commands at about 70 characters
- The line editor of `/bin/sh` and of the kernel emergency shell refused every character after 80 columns minus the
  prompt (69 characters at `desoos:/$ `), so a long command – e.g. `netget -o … https://…?bytes=10000000` on the test
  laptop – could not be typed. Now a line holds up to 4096 characters and scrolls sideways inside the 80-column
  window: the part around the cursor is shown, the rest is kept; history, Tab, Home / End and Ctrl+U work on the
  whole line. Sideways scrolling instead of wrapping onto the next line: the same output goes to the framebuffer
  (wider) and the serial port (often 80 columns), so a wrapped layout would differ between them.
- CON TEST 8: a 200-character line (the end shown while typing, the start after Home, moving right scrolls),
  4096 characters at most, the long line submitted whole.
- Docs: ARCHITECTURE (the line editor), README, RELEASE "Current limitations".

## v0.75.1 — 2026-11-10

### Fixed – a TCP reset looked like the peer's FIN
- netd closed a program's TCP channel the same way after a reset or a time-out as after the peer's FIN, so a
  program could not tell a cut connection from a finished one: `netget http://` took an answer without a length
  ended by a reset for a whole one (exit 0), and https could not say "reset". Now netd sends an **empty message**
  before closing the channel after a reset or a time-out (data never arrives as an empty message – the socket
  protocol's ECONNRESET); `netd.rs` keeps the connection until that message fits into the channel.
- `netget`: a reset before the answer is complete – also http without a length – is "cut short" (exit 3); after an
  answer complete by its Content-Length, a warning and exit 0 (as curl and Go; for https the length is inside the
  authenticated stream). DeSoTLS 0.2.1: `Kind::Reset` next to `Kind::Truncated` (the transport's `Err`).
- Tests: NET TEST – `/short` ends without the reset message, `/reset` with it, `netget http://` of `/nocl-reset`
  exits 3 and of `/cl-reset` 0 (`tests/http-stub.py`); TLS TEST – `/nocl-reset` 3, `/cl-reset` 0 over https
  (`tests/tls-stub.py`; 33 → 35 cases); the library test of a reset expects `Kind::Reset`.
- Docs: ARCHITECTURE (the socket protocol), `docs/desotls/HANDSHAKE.md` (the end of a connection, netget's framing
  and exit codes, TLS TEST).

## v0.75.0 — 2026-11-09

### Added – DeSoTLS 0.2: TLS 1.3, netget https://
- `common/desotls/client.rs` – the TLS 1.3 client (RFC 8446): ClientHello (X25519, TLS_AES_128_GCM_SHA256 and
  TLS_CHACHA20_POLY1305_SHA256, signature_algorithms without PKCS#1 and signature_algorithms_cert with it, a random
  session id), the ServerHello checks, EncryptedExtensions, Certificate (the chain through `verify::server`),
  CertificateVerify (ECDSA P-256 / P-384, RSA-PSS rsae; the signed content 64 × 0x20 ‖ context ‖ 0 ‖ transcript
  hash), Finished in constant time, our Finished, then application data, KeyUpdate both ways (only the sender's
  direction; update_requested answered once), close_notify, a TCP end without it reported as truncated.
  HelloRetryRequest is never accepted – the five cases have their own alerts and messages; PSK, 0-RTT, client
  certificates refused; every error sends its alert and leaves the connection dead. `Transport` carries the bytes;
  no heap, no syscalls; `Client` ~120 KiB in a static.
- `record.rs` (record protection, nonce = iv XOR record number, TLSInnerPlaintext, limits 2^14 / 2^14 + 256, the
  number never wraps) and `schedule.rs` (HKDF-Expand-Label, Derive-Secret, handshake / master / traffic secrets,
  Finished, KeyUpdate; every secret wiped when dropped).
- `netget https://` with `--cipher aes|chacha`, `--anchor ca.pem`, `--key-update`: the clock must be plausible and
  the CA store readable before anything is sent; the request goes only after the server's Finished; a summary line
  with the cipher suite, group, signature and CA. New exit code 5 – TLS refused (certificate, clock, handshake,
  record, server alert); 1 – 4 as before.
- `common/desotls/tls_tests.rs` (134 checks) and `/bin/tlstest`: RFC 8448 §3 byte for byte (our ClientHello record,
  every secret, key and iv, the server's CertificateVerify by the RFC's key, our Finished = the RFC's client
  verify_data; vectors from tlslite-ng's copy of the RFC, the expected values computed with Python's hashlib / hmac),
  records in pieces and joined, KeyUpdate generations computed independently, every HelloRetryRequest row, broken
  ServerHellos, changed server flights, refused records. 32 hand-made mutations on the host – all caught.
- TLS TEST (suite 36): the library, then `init test /bin/tlstest net` – 33 `netget https://` cases against
  `tests/tls-stub.py` (Python `ssl` = OpenSSL; certificates in `tests/tls/` from `gen-test-certs.py`): both cipher
  suites, RSA and ECDSA, 1 MiB, KeyUpdate answered by OpenSSL, the framing cases, and the refusals (unknown CA,
  expired, not yet valid, another name, a broken signature, a man in the middle with another CA, TLS 1.2 only, no
  X25519) with no request reaching the server; a man in the middle holding the server's keys (its keylog, a
  ChaCha20-Poly1305 in pure Python) changes the Finished or the CertificateVerify, changes or replays a record,
  cuts the stream into 1–7 byte pieces, joins records, inserts three server KeyUpdates. Then a clock made not
  plausible (`rtc::FORCE_IMPLAUSIBLE`, self-test build only): netget refuses before connecting. `[RESULT-TLS]`.
- `tests/dns-stub.py`: `tls.desoos` (10.0.2.2). DeSoCrypto 0.6.1: `rsa::PublicKey::new_for_test` (1024-bit keys for
  RFC 8448's trace, only in test builds).

### Changed – netget's HTTP framing (also http://)
- Strict: a status line "HTTP/1.x NNN", "name: value" lines (no space before the colon, no folded lines),
  Content-Length at most once (also refused when repeated with the same value – curl and Go accept that) and a
  decimal number, no Transfer-Encoding (we ask with HTTP/1.0), more bytes than Content-Length refused – also when
  they come in a later record. Malformed answers exit 4. https without a length needs the server's close_notify.
- NET TEST: the "https refused" check became a bad-option check (HTTPS is tested by TLS TEST).

### Docs
- `docs/desotls/HANDSHAKE.md` (new): the handshake, every refusal, the key schedule, records and limits, KeyUpdate,
  the end of a connection, netget https://, the tests. README (features, 36 suites, 297 tests, netget), ARCHITECTURE
  (DeSoTLS, netget), RELEASE "Current limitations" (TLS 1.3 only, X25519 only, no resumption / ALPN / client
  certificates, HTTP/1.0), `docs/desotls/` README and CERTIFICATES, `docs/desocrypto/`, folder READMEs.

## v0.74.4 — 2026-11-09

### Fixed – a wildcard against an excluded subtree deeper than it reaches
- `common/desotls/name.rs`: `wildcard_covers_any` refused "*.example.com" under a CA that excluded
  a.foo.example.com – a subtree below a name the wildcard stands for, although "*.example.com" stands only for
  one-label names (foo.example.com) and none of them lies inside it. Now only an excluded name with exactly one label
  before the wildcard's domain hits it. Safe before too (a valid certificate refused, never a bad one accepted);
  excluded example.com and com were and are refused by `any_subtree` (the wildcard as written).
- Tests: 50 new checks (257 → 307) – `any_subtree` and `wildcard_covers_any` each on their own for eight excluded
  subtrees, `check_constraints` for the wildcard and for plain names (the wildcard rule never applies to them);
  7 new chains in `certs.bin` (115 → 122, regenerated: new random keys, the same old cases). On the host 7
  mutations of the rules (no one-label rule, never covered, no `any_subtree` for wildcards, no dot boundary,
  case-sensitive suffix, the wildcard rule for plain names, no wildcard check) – all 7 caught.
- `docs/desotls/CERTIFICATES.md`: a section "Wildcards and excluded subtrees" with the table of cases.

### Changed – documentation: the layers diagram brought up to date
- `docs/ARCHITECTURE.md`, "Layers": the diagram showed an AUDIO service and a page cache that do not exist; now it
  shows what there is – the file systems (ramfs, DeSoFS, FAT32) and the DeSoFS block cache, the serial,
  framebuffer and RTC drivers, the random number generator and the wall clock, audio and GUI marked as later, and
  DeSoCrypto / DeSoTLS as libraries (not services). The table below it: DeSoFS instead of "a future native FS",
  no page cache; rows for the generator and clock and for the two libraries.

## v0.74.3 — 2026-11-08

### Changed – documentation: DeSoCrypto and DeSoTLS get their own folders in `docs/`
- `docs/desocrypto/` – `README.md` (what the library has, who uses it, how it compares with Linux / Windows /
  RedoxOS, where the code and the tests are) and `ALGORITHMS.md` (every module and its API, the rules of the code,
  AES-NI / PCLMULQDQ and the kernel, the tests, speed figures).
- `docs/desotls/` – `README.md` (what the library does so far and next, where things are) and `CERTIFICATES.md` (the
  X.509 profile, the order of the checks, path building, a table of every refusal with the text `certcheck` prints,
  the CA store file byte by byte, the clock verdicts and syscall 59's layout, the tests with the x509-limbo results).
- `docs/ARCHITECTURE.md` – the two sections shortened to a summary with a pointer (the full text moved, not lost); one
  outdated sentence fixed on the way (the signature checks are used by DeSoTLS since v0.74).
- Pointers in `docs/README.md`, `README.md`, `common/desocrypto/README.md`, `common/desotls/README.md` and the
  comment in `common/desotls/mod.rs`. No code changed.

## v0.74.2 — 2026-11-08

### Changed – the build date without git
- `build.sh` no longer looks at git at all: the build date is `SOURCE_DATE_EPOCH` when someone sets it, otherwise the
  build time (as Android does) – the most recent date possible, so the strongest floor for a plausible clock, and
  the same in every directory, whether the sources came from a clone, a ZIP or anywhere else. A commit date could be
  old or set by hand; it served only reproducible builds, which `SOURCE_DATE_EPOCH` still allows.

## v0.74.1 — 2026-11-08

### Fixed – the build date came from a git repository above the project
- `build.sh` took the last commit of any git repository the project lies in: on the test machine the project is not
  a repository, a directory above it is, and its last commit (2025-06-08) became the build date – the lower bound of
  a plausible clock was older, so weaker, than meant (nothing was refused wrongly). Now the commit counts only when
  `git rev-parse --show-toplevel` is the project directory itself; otherwise the build time is used (and printed).

## v0.74.0 — 2026-11-08

### Added – DeSoTLS 0.1: certificate chains, the trusted CA store, the wall clock (no TLS yet)
- `common/desotls/` – a new library over DeSoCrypto (`core` only): `der.rs` (strict DER), `x509.rs` (one
  certificate: v3, keys RSA / EC P-256 / P-384, signatures PKCS#1 / PSS with the certificate's parameters / ECDSA with
  its curve's hash, extensions), `name.rs` (host names, one-label wildcards, DNS name constraints), `verify.rs`
  (`verify::server` – depth-first path building with every check of the profile: validity, basicConstraints,
  pathLenConstraint without self-issued intermediates, keyUsage, extKeyUsage, name constraints over everything
  below a CA except self-issued intermediates, Mozilla distrust-after; limits 8 certificates, path 8, 32 signature
  checks, 256 names, 64 subtrees), `roots.rs` (the store file), `pem.rs`. Fail closed: what is not understood is
  refused; nothing turns a check off.
- The CA store: `user/etc/certs/gen-roots.py` builds `user/etc/certs/roots` from Mozilla's `certdata.txt`
  (NSS_3_133_RTM, SHA-256 pinned): the 118 anchors trusted for server certificates, with their distrust-after
  dates. The kernel writes it to `/etc/certs/roots` at boot and seals it.
- ramfs sealed nodes (`fs::seal`): a sealed file cannot be written, truncated, replaced or removed, a sealed
  directory gets no entry and loses none, a directory holding something sealed is not removed; the VFS refuses
  opening for writing, renaming from / to / into and mounting over it – `FsError::Immutable` / `ERROR_NOT_PERMITTED`
  for every process and the kernel's shell. Sealed: `/etc/certs/roots`, `/etc/certs`, `/etc` (`/etc/services`
  stays writable).
- The wall clock: syscall 59 `time(out)` – Unix seconds, whether the clock is plausible (RTC VRT bit, two agreeing
  readings, fields in range, not before the build date − 24 h, not after 2099) and the build date. `build.sh`
  takes the build date from `SOURCE_DATE_EPOCH`, else the last git commit, else the build time, and prints it;
  `date` shows the verdict. A heuristic – documented as such.
- `/bin/certcheck <chain.pem|cert.der> [host] [--time S] [--anchor ca.pem]` – checks a chain offline with the same
  code (exit 0 OK, 1 refused with the reason, 2 usage / file / clock).
- DeSoCrypto 0.6.0: `ecdsa::check_public_key` (the key alone – the server's key is checked when its certificate is).
- `/bin/certtest` and CERT TEST (suite `certs`, loopable) – 6 steps; `[RESULT-CERTS]`.

### Tests
- 35 suites, 294 tests. CERT TEST: 257 DeSoTLS checks in the kernel and in `/bin/certtest` – DER edge cases, times,
  host names and wildcards, PEM, the store format, 115 made-up chains (`vectors/certs.bin`, `gen-certs.py`: every
  rule right and wrong, each limit at and past its value; the impossible certificates made by editing DER and
  signing again) and 12 real server chains (`vectors/real.bin` from the rustls/webpki test data, `gen-real.py`);
  `/etc/certs/roots` equal to the image and sealed, the real chains against it; the seal attacked 21 ways from a
  program and 15 from the kernel; 15 made-up clock readings, syscall 59 against the kernel; `certcheck` on a real
  chain (OK, wrong host, expired, no certificate, missing file).
- DeSoCrypto: 4204 checks (were 4188) – `check_public_key`.
- On the host before the release: x509-limbo (5341 server / DNS cases: 4944 agree; the differences are listed in
  docs/RELEASE.md – CRL tests, CA/B-Forum conformance rules not enforced, name constraints of non-DNS types
  refused), 3 million mutated certificates (no panic, none accepted), 56 hand-made mutations of the rules (55
  caught, 1 equivalent).

## v0.73.1 — 2026-11-08

### Fixed – DeSoCrypto 0.5.1: the shortest HMAC tag depends on the hash (after a review of v0.73.0)
- `Hmac<D>::verify` accepted a truncated tag of 16 bytes for every hash – right for SHA-256 only. RFC 2104 §5 asks for
  at least half the hash: now `Hmac::<D>::MIN_TAG_LEN = D::OUT_LEN / 2` (SHA-256 16, SHA-384 24, SHA-512 32 bytes).
  `MIN_TAG_LEN = 16` stays for `HmacSha256` (unchanged behaviour). Nothing in the system used `verify` with SHA-384/512
  (HKDF does not verify tags, TLS will compare full Finished values).
- Tests (4188 checks, were 4181): SHA-384 24 bytes accepted, 23 and 16 refused; SHA-512 32 accepted, 31 and 65
  refused, 64 accepted; SHA-256 16 accepted, 15 refused; the three minimums. The mutation that puts the constant 16
  back is caught by the SHA-384 check (23 bytes accepted) and, with that check removed, by the SHA-512 one (31 bytes).

## v0.73.0 — 2026-11-08

### Added – DeSoCrypto 0.5.0: signature verification (the first step towards TLS)
- `sha512.rs`: SHA-512 and SHA-384 (FIPS 180-4) – one core with 64-bit words, the state wiped when dropped.
- `hash.rs`: the hashes behind one interface – `Digest` for generic code, `HashAlg` / `Hasher` for a hash chosen at
  run time. `hmac.rs` / `hkdf.rs` work over any of them (`Hmac<Sha384>`, `hkdf::expand_with::<Sha512>`); the SHA-256
  API (`HmacSha256`, `hmac_sha256`, `extract` / `expand` / `hkdf`) is unchanged.
- `bignum.rs`: big numbers up to 4096 bits with Montgomery multiplication – for public data only, not constant time.
- `rsa.rs`: RSA signature verification – PKCS#1 v1.5 (the whole expected block built and compared; DigestInfo with
  NULL only) and PSS with explicit parameters (`PssParams::tls(h)` = TLS 1.3's rule); n 2048–4096 bits, odd e with
  3 ≤ e < 2^32, the signature exactly as long as n and below it.
- `ecdsa.rs`: ECDSA signature verification on P-256 (SHA-256) and P-384 (SHA-384) – one hash per curve; the public
  key checked (uncompressed, coordinates < p, on the curve), strict DER, 1 ≤ r, s < n, the result not at infinity.
- `Error::InvalidKey`, `Error::InvalidSignature`. Only verification: nothing signs, nothing decrypts with RSA.
- `/bin/cryptotest`: a third line – `sha512 K KiB/s, verify rsa2048 N/s, p256 N/s, p384 N/s`; `[RESULT-CRYPTO]`:
  `sha512_user_kbs`, `rsa2048_verify_ops`, `p256_verify_ops`, `p384_verify_ops`.

### Tests
- 4181 checks (were 2429), in the kernel and in `/bin/cryptotest`: SHA-384/512 FIPS 180-4 examples and padding edges;
  RFC 4231 for HMAC-SHA384/512; HKDF-SHA384/512 against Python `cryptography`; modular powers of 64–4096-bit numbers
  against Python integers; RSA (keys and signatures from `cryptography`, several PSS parameter sets, a 2049-bit key,
  crafted almost-right blocks, s = 0 / n, wrong lengths, keys outside the rules); ECDSA (the key with private value 1,
  digests e > n / e = n / e = 0, high s, DER variants, keys off the curve or with x + p).
- Wycheproof: `common/desocrypto/vectors/wycheproof.bin` (237 KB), built by `vectors/gen-wycheproof.py` from a pinned
  Wycheproof commit (every JSON file checked by SHA-256) – ECDSA P-256 and P-384, RSA PKCS#1 2048/SHA-256, PSS
  2048/SHA-256 and the PSS "misc" sets with SHA-256/384/512: every "valid" case verifies, every "invalid" and
  "acceptable" (MissingNull) case is refused. The RSA 3072 / 4096 sets (2178 checks with the shipped ones) were run on
  the host only.
- 36 mutations of the new code on the host: 33 caught, 3 equivalent (the long-form DER length, an infinite result and
  the HKDF empty salt length are each also caught by a later check or give the same result).

## v0.72.1 — 2026-11-08

### Fixed – the test program and the documentation, after a review of v0.72.0 and a first run on the test laptop
- `/bin/cryptotest` prints the AES-GCM results (`aesni`, `pclmul`, `aesgcm`, `aesgcm_soft`) on a second line: on the
  test laptop's screen (240 columns) the one long line was cut off before them.
- `cryptotest xmm <n> [seconds]`: the XMM test can run longer (0.4 s by default), so several can be started by hand in
  the shell with `&` and really run at the same time – by hand each 0.4 s run ended before the next one started.
- `common/desocrypto/README.md`: a sentence about test-only code and `desocrypto_no_simd` that had been run together,
  split in two. `docs/RELEASE.md` (v0.72.0): the speed conclusion made precise – AES-GCM is faster than
  ChaCha20-Poly1305 under KVM with native AES-NI / PCLMULQDQ; TCG emulates those instructions, so its numbers do not
  show hardware AES. No change to DeSoCrypto itself.

## v0.72.0 — 2026-11-08

### Added – DeSoCrypto 0.4.0: AES-128-GCM
- `aes.rs`: AES-128 encryption (FIPS-197) – AES-NI where the CPU has it, otherwise bitsliced (four blocks in eight
  64-bit planes, the Boyar–Peralta S-box circuit – no tables); the key schedule through the same circuit. A last group
  of 1–3 blocks and a tail under 16 bytes go through a local array.
- `ghash.rs`: GHASH (SP 800-38D) – PCLMULQDQ on bit-reversed values with a shift reduction, otherwise bit by bit with
  masks.
- `aes_gcm.rs`: AES-128-GCM `seal` / `open` in place; 12-byte nonce, 16-byte tag, at most 2^36 − 32 bytes; `open`
  checks the tag first – a wrong tag leaves the buffer untouched; no nonce generator, a strong warning about reuse.
- AES-NI and PCLMULQDQ detected and chosen separately (`Features::detect`, `limit` only switches off). The hardware
  paths are inline assembly (the soft-float target cannot hold vector values in Rust code) and clear their XMM
  registers. The kernel is built with `--cfg desocrypto_no_simd` (`build.sh`): no AES-NI / PCLMULQDQ code in it – it
  runs with CR0.TS = 1 and does not save XMM for itself.
- Wiped: round keys (bytes and planes), H, E_K(J0), key-stream blocks, the GHASH state, the computed tag in `open`.
- `[RESULT-CRYPTO]`: `aesni`, `pclmul`, `aesgcm_user_kbs`, `aesgcm_soft_kbs`. `cryptotest xmm <n>` – the XMM test.

### Tests
- 2429 checks (kernel – software path – and `/bin/cryptotest` – every AES-NI / PCLMULQDQ combination the CPU allows,
  all equal): FIPS-197 C.1 and A.1; the circuit S-box for all 256 inputs; 1–5 blocks; GF(2^128) products (0, 1, all
  ones, patterns) and GHASH of 0–1000 bytes against SP 800-38D written on Python integers; NIST (McGrew–Viega) Test
  Cases 1–4; every length 0–95 and 1000 inside guard bytes, with and without aad; aad of 1 / 15 / 16 / 17 bytes; a
  wrong tag / aad / nonce / key / ciphertext bit – Mismatch and the buffer unchanged. Expected values from Python
  (AES from its definition, GF(2^128) on integers) and the `cryptography` library.
- CRYPTO TEST 5: four `cryptotest xmm` processes at once – a pattern of their own in xmm0–xmm15 checked after every
  yield, and AES-GCM on the hardware paths compared with the software result every round.
- Mutations, each caught by the test meant for it: one AES-NI round fewer (aes 3), a wrong AES-NI round key (aes 3),
  one S-box gate changed (aes 1 – the 256 inputs), a wrong Rcon (aes 2 – A.1), a wrong GHASH reduction (ghash 13 – the
  first product that needs it), no bit reflection in GHASH (ghash 27), data from counter 1 (aes-gcm vectors 2 – Test
  Case 2), the lengths in the wrong order (aes-gcm vectors 2), no aad padding (aes-gcm vectors 4 – Test Case 4),
  `open` decrypting before the tag check (aes-gcm tamper 7 – the first non-empty buffer). Also: the kernel without
  FXRSTOR – caught by CRYPTO TEST 5 ("xmm0 changed across a yield") as well as FPU TEST. 34 suites, 288 tests.

## v0.71.0 — 2026-11-08

### Added – DeSoCrypto 0.3.0: Poly1305, ChaCha20-Poly1305, X25519; the generator's trust policy
- **Trust policy** of the random number generator, set at build time: `DESOOS_TRUST_CPU=0` – RDSEED counts 0,
  `DESOOS_TRUST_BOOTLOADER=0` – the firmware's RAW bytes count 0 (both default 1). A source not trusted is still mixed
  in and health-checked; UEFI RAW and RDSEED stay one class (max). Shown in `[RNG] ready`, `[RESULT-RNG]`,
  `sysinfo counters` (`rng_trust_cpu`, `rng_trust_bootloader`).
- **Poly1305** (RFC 8439 §2.5, `poly1305.rs`): limbs 44/44/42 bits, products in u128, the upper bound of every product
  and sum written in the code and asserted in test builds; the final reduction with a mask.
- **ChaCha20-Poly1305** (RFC 8439 §2.8, `aead.rs`): `seal` / `open` in place; `open` checks the tag first – with a
  wrong tag the buffer stays exactly as it was; at most 2^38 − 64 bytes. No nonce generator: reusing a nonce with the
  same key is a serious security failure, and the documentation says so.
- **X25519** (RFC 7748, `x25519.rs`): five 51-bit limbs, the Montgomery ladder with a mask swap, the inverse by a
  fixed exponent; an all-zero result (a low-order point) always refused, as TLS 1.3 requires (RFC 8446 §7.4.2).
- Wiped with volatile writes: the Poly1305 key and state, the AEAD's counter-0 block and one-time key, the X25519
  clamped scalar and ladder state; `wipe_words64`. The documentation states that copies in registers and on the stack
  are not covered and that the code is not formally verified, not audited for timing and not for production use.
- `[RESULT-CRYPTO]`: `aead_user_kbs`, `x25519_user_ops`. The `MAX_PIECE` comment corrected (2^24 + 1 blocks).

### Tests
- 486 checks in DeSoCrypto (in the kernel and in `/bin/cryptotest`): `wipe` on 0–4096 bytes; Poly1305 RFC 8439 2.5.2,
  the A.3 edge cases, limbs at their maximum, byte-by-byte input, the final reduction of h = p − 1, p, p + 1, 2^130 − 1,
  2^130, 2^131 − 1, 2p − 1; AEAD 2.8.2 and lengths 0–1000 with and without aad, a wrong tag / aad / nonce / key and
  one flipped ciphertext bit (first, middle, last byte) – Mismatch and the buffer (in the middle of a larger array,
  guards included) byte for byte unchanged; X25519 RFC 7748 5.2, 1 and 1000 iterations, Alice / Bob, the seven
  low-order points (also with the top bit set), field multiplication, squaring, inverse, addition and subtraction on
  1, 2, p − 1, p, 2^255 − 20, 2^255 − 1, `cswap`. Expected values from Python big integers (the RFC formulas, no
  limbs) and the `cryptography` library.
- RNG TEST 1: the trust policy (an untrusted RDSEED / RAW mixed but counting 0, both off start from timing only, the
  classes still max). A build with both off started from jitter alone (TCG: 256 timing bits, 16 ms) and passed.
- Mutations, each caught by the test meant for it: Poly1305 r mask (poly1305 vectors 1), no final reduction
  (poly1305 vectors 7), `open` decrypting before the tag check (aead tamper 7 – the first non-empty buffer), no aad
  length (aead vectors 1), no aad padding (aead vectors 1), lengths in the wrong order (aead vectors 1), no clamp
  (x25519 vectors 1), no zero check (x25519 low order 1), a wrong ladder step (x25519 vectors 1), `trust_cpu=0` still
  counting RDSEED (RNG TEST 1). 34 suites, 287 tests.

## v0.70.1 — 2026-11-07

### Fixed – entropy counting (DeSoCrypto 0.2.1), after a review of v0.70.0
- The firmware's RNG counted 256 bits whatever algorithm it used – also the default one, which on OVMF and many PCs
  is a DRBG fed by RDRAND, so on a machine without RDSEED RDRAND got in through the back door. DSB now asks for the
  RAW algorithm first and tells the kernel which one it got (`BootInfo.rng_seed_kind`, magic `DSBOOT13`): only RAW
  counts (½ bit per bit, plausible bytes); the default algorithm is mixed and counts 0. `[RNG] ready` and
  `[RESULT-RNG]` say which.
- `KeyErasureRng::fill` promised any length, but the ChaCha20 block counter is 32 bits: a request over 1 GiB is now
  cut into pieces, each a call with its own key – no counter can wrap.
- The simpler check on interrupt times (than on jitter) is described in the code and in ARCHITECTURE, with why an
  interrupt counts only 1/64 of a bit.

### Tests
- RNG TEST 1: RAW bytes count 256, the default algorithm 0, implausible RAW bytes and no bytes 0. DeSoCrypto: a long
  request cut into pieces equals separate calls (125 checks). Mutation caught: the firmware's bytes counted without
  looking at the algorithm (RNG 1). 34 suites, 287 tests.

## v0.70.0 — 2026-11-07

### Added – the kernel's random number generator (DeSoCrypto 0.2.0)
- **ChaCha20** (RFC 8439) in DeSoCrypto: the block function and the stream XOR (a wrapping counter is refused);
  **`rng::KeyErasureRng`**: ChaCha20 with fast key erasure – the whole state is a 32-byte key, replaced by the first
  32 bytes of every call's stream before any output; `reseed` = SHA-256(key ‖ input); `wipe` in `mod.rs`.
- **`kernel/random.rs`**: an entropy pool (SHA-256) and a generator from it. Sources: the firmware's
  `EFI_RNG_PROTOCOL` (64 bytes read by DSB before ExitBootServices, `BootInfo` magic `DSBOOT12`, copied and wiped at
  the start of `kernel_main`), RDSEED, RDRAND, TSC jitter at boot, interrupt times (per-CPU, IRQ and MSI), and RTC /
  HPET / CPUID / NVMe serial numbers. Declared entropy (a trust policy, not proven by the checks): UEFI and RDSEED ½
  bit per bit, RDRAND 0, jitter and interrupts 1 bit per 64 samples, identity data 0. Sources that may share a
  generator count once: max(UEFI, RDSEED) + max(jitter, interrupts).
- Health checks (our own, not NIST SP 800-90B): 16 start-up words before a hardware source counts, the carry flag
  and bounded retries, words 0 / all ones, the same word twice, a word repeated within 64; a failure or 3 failed
  reads switch the source off until reboot. Timing windows with a dominant or repeating difference count nothing.
- **The kernel waits at boot** (before the scheduler and any process) until 256 bits are counted, saying so every
  second if it must; it never pretends. Reseeding: checked in every request after 60 s or 1024 interrupts
  (whichever first), only with at least 128 newly counted bits.
- **`getrandom(buf, len, flags)`** – syscall 58: up to 4096 bytes, `flags` 0, no right needed, never blocks;
  `desoos::getrandom` (any length). Spinlock level `RANDOM` (227).
- `netd`: TCP sequence numbers and ports, DNS ids and ports, ping ids from its own `KeyErasureRng` keyed from
  `getrandom` (reseeded every minute) – instead of xorshift seeded from the uptime, the pid and the MAC, which
  anyone knowing the start time could predict; DHCP transaction ids seeded from `getrandom`.
- DeSoFS volume uuids from the generator. `/bin/random [n]` – n random bytes in hex. `sysinfo counters`:
  `rng_reseeds`, `rng_bytes_out`, `rng_sources_disabled`.

### Tests
- DeSoCrypto: ChaCha20 RFC 8439 2.3.2, 2.4.2, A.1 (1–5), A.2 (2); lengths around the block, the last counter value,
  a wrapping counter refused; the generator against the same construction in Python (124 checks).
- RNG TEST 1 sources: substituted sources (constant, zeros, all ones, a repeating sequence, never succeeding) are
  switched off and count nothing; the start-up words count nothing; RDRAND counts 0; the classes are max, not sum;
  no start below 256 bits; a clock with equal steps counts 0; the firmware bytes check. 2 the generator: the key
  replaced on every call, a stolen key predicts until a reseed and gives nothing earlier, no reseed below 128 new
  bits, due after 60 s or 1024 interrupts, 1 MiB without a repeated 16-byte block. 3 `getrandom` from user space
  (`/bin/rngtest`: lengths 0 / 4096 / 4097, a wrong flag, null / kernel / code addresses; four processes at once –
  all samples different), `/bin/random`. `tests/test.sh` compares the first bytes of the two starts;
  `[RESULT-RNG]`.
- Mutations caught: no key replacement (RNG 2), a reseed without the 128-bit threshold (RNG 2), RDRAND counted
  (RNG 1), no repetition checks (RNG 1), a start without 256 bits (RNG 1), classes added up instead of max (RNG 1),
  a wrong ChaCha20 constant (CRYPTO). 34 suites, a restart phase and a short soak, 287 tests.

## v0.69.0 — 2026-11-07

### Added – DeSoFS block cache
- Verified blocks are kept between operations, one cache per mounted volume or snapshot view. Key = (address,
  SHA-256 from the parent's pointer): nothing is ever invalidated – an address used again carries another checksum.
- **Every hit is checked like a disk read**: SHA-256 computed again, the header (kind, level, generation, address,
  volume uuid) checked; a copy that fails is dropped and the block read from the disk. `desofs check` / `repair`
  and the mount walk always read the disk.
- What enters: blocks read from the disk after their checks; a commit's blocks only after its second flush –
  nothing uncommitted, nothing from a failed commit. The order of writes and flushes is unchanged, and so is the
  format.
- Memory: contents in physical frames, the index on the heap; one global budget for all volumes – min(1/16 of
  memory, 64 MiB), frames plus the heap blocks of the index – reserved atomically before allocating; no growth while
  free memory is below 1/8 or the kernel reserve; unmount gives everything back. Replacement: Clock, metadata
  enters referenced, data not (a large file read once leaves first).
- Time measurement (`vol::Prof`): TSC timestamps around disk reads, SHA-256, header checks, sealing, the commit's
  writes, both flushes and whole operations; `[RESULT-FS-PROF]` per benchmark phase in `tests/test.sh` (also cache
  hits, misses, stale, failed checks, evictions). Cost 0.04–0.1 %.
- `sysinfo counters`: `fs_cache_bytes`.

### Tests
- DESOFS TEST 29 hits (a second read reads nothing from the disk; a commit's blocks serve the next read), 30 an
  address used again (the key on its own; delete / write rounds on a 128-block volume – every read right, no stale
  copy reaches the checksum check), 31 the global limit (1 MiB through 300 KiB: never more held, frames + index,
  every byte back at unmount), 32 a failing first / second flush caches nothing of that commit; every cached copy
  of a file damaged in memory – each hit caught by the SHA-256, read again from the disk, contents right.
- Mutations caught: the key without the checksum (30), inserting before the second flush (32), no limit (31), a
  hit without the SHA-256 (32). 33 suites, a restart phase and a short soak, 284 tests.

## v0.68.0 — 2026-11-06

### Added – the soak test on real hardware
- `desofs ramdisk <MiB>` (both shells; sysctl action 16, `arg` = size): a writable disk in memory (`ramN`, 1–1024
  MiB, up to 4), made of physical frames – the kernel heap holds only their addresses. Refused when less than a
  quarter of the free memory (at least 64 MiB) would stay free. Not removable (gone at power-off). On a computer whose
  disks are read-only this is where DeSoFS can be used: `desofs format N yes`, `desofs mount N` (at `/desofs`).
- `DESOOS_AUTOSOAK=<seconds>` (`./build.sh --autosoak=S`, `DESOOS_AUTOSOAK=3600 ./make-usb.sh …`): before init the
  kernel runs the soak on a RAM disk (256 MiB with enough memory), then shows a green PASS / red FAIL and starts the
  system as usual. Nothing is written to the computer's own disks.
- `/bin/soak` takes what the machine has: it kills the services init runs (network cards, USB controllers, `echo`;
  `edu` never), pings netd's gateway (downloads only when QEMU's test server is there), allows 60 s for a service to
  come back on real hardware (a real DHCP server takes ~16 s), and checks the boot stick's `EFI/BOOT/BOOTX64.EFI`
  against the SHA-256 of its first reading when the test stick is not there. Its first lines say what it chose.
  Volume, disk number and mount point follow the RAM disk (`/desofs`).
- `tests/soak.sh`: `SOAK_DISK=ram` – the soak on a RAM disk in QEMU (fw_cfg phase `soak <s> <seed> ram`).

### Fixed (found by the first soak on the test laptop, before this release was tested)
- The "recovery keeps growing" rule compared the average of all services together: the first period had only USB
  and `echo` kills (~0.3 s), the next ones `net0` waiting for a real DHCP server (16–32 s), and the soak failed at
  its first checkpoint although nothing got slower. Now every service is compared only with its own first period;
  each checkpoint prints min / avg / max recovery per service.

### Tests
- The short soak in `tests/test.sh` runs on a RAM disk (the long `tests/soak.sh` keeps the virtio disk), so both
  paths are covered; a `DESOOS_AUTOSOAK=120` kernel was run in plain QEMU (no test server, no test stick): PASS,
  then the normal shell. 33 suites, a restart phase and a short soak, 280 tests.

## v0.67.0 — 2026-11-05

### Added – the soak test (long "everything at once" run)
- `tests/soak.sh`: QEMU with the same devices as `tests/test.sh` (own 512 MiB disk), the boot self-tests skipped
  (fw_cfg phase `soak <seconds> <seed>`), the kernel starts `init test /bin/soak <seconds>:<seed>`. Default 1 hour
  with KVM; `DURATION=8h`, `SEED=` (always printed – the same seed repeats the run), `ACCEL=tcg`. Exit codes: 0 PASS,
  1 FAIL, 2 HANG (no line for 5 minutes – QEMU stopped, monitor dump in the log), 3 QEMU ended by itself, 4 too long.
  Log `logs/soak.log`, the last 50 lines and the `[RESULT-SOAK]` line on screen.
- `/bin/soak`: three workers at once, all from one seed –
  - files: create, append, overwrite, patch, truncate, move (copy + delete), delete, read, empty directories on
    DeSoFS (`/disk`), at most 500 files of up to 256 KiB in 3 directory levels; the model keeps only size and seed
    per file (content computed from the seed), every changed file read back and compared (SHA-256); a snapshot every
    5 minutes (at most 6 kept, the oldest deleted), each with its own frozen copy of the model;
  - svcnet: kills `net0`, `usb0` or `echo` every 30–90 s; a service counts as back only when init shows a new pid
    and restart count AND it works (ping + a 1 MiB download with the right SHA-256 / `DATA.BIN` of the test stick
    read and checked / an echo answer) – within 30 s, the time is recorded (min / average / max); between kills:
    downloads, ping, echo, USB reads;
  - procs: spawn / wait with exit codes, kill, pipes there and back, channels, shared memory, mmap / munmap.
- Checkpoints (a baseline after the warm-up, every 30 minutes, at the end): every worker finishes its operation,
  checks everything it owns (all files against the model, every snapshot through its read-only view, every service,
  one round of each process test) and confirms; then zombies 0, kernel counters and handles against the baseline
  (tasks, processes, IPC buffers, ramfs equal; free frames within 1 MiB, kernel heap within 512 KiB and not up three
  checkpoints in a row; handles of the soak and of every service equal; the workers' own heap not growing),
  `desofs unmount` → `desofs check` (0 errors, 0 warnings, complete) → `desofs mount`.
- A heartbeat line every minute, a line per service kill; an error prints `[SOAK] ERROR worker=… seq=… …` and the
  last 64 operations of that worker.
- `sysinfo counters` (also the shell command `counters`): kernel numbers for programs – free frames (after emptying
  the task stack cache), kernel heap used / mapped, the console scrollback inside the heap (`heap_console`, a cache
  of at most 1000 lines – the soak does not count it as a leak), tasks, dead tasks, processes, zombies, IPC buffers,
  ramfs, and the memory (heap + areas) of every process.

### Fixed (found by the soak test)
- Page tables left empty by `munmap` (and by a shrinking `brk`) were kept until the process ended. `mmap` moves on to
  fresh addresses, so a long-running process that keeps mapping and unmapping collected one table per new 2 MiB –
  about 4 frames a second in the soak. Now the empty page tables, directories and PDPTs of the unmapped range are
  freed (then a CR3 reload drops the cached entries on this CPU; other CPUs reload CR3 whenever they leave the
  process).

### Tests
- `tests/test.sh` ends with a short soak (2 minutes, `logs/test-soak.log`) after the restart phase – the soak itself
  keeps working; `[RESULT-SOAK]` in the summary.
- FILE TEST 4/9 (`memtest`): 512 areas of 4 MiB at fresh addresses, one page touched in each – the free frames stay
  put while the process runs (the old code lost 516 frames there – mutation caught).
- The kernel's "nothing printed" watchdog waits 150 s in a soak start (heartbeat once a minute) instead of 30 s.
- 33 suites, a restart phase and a short soak, 280 tests.

## v0.66.1 — 2026-11-04

### Changed – documentation only, no code change
- The main folder holds only `README.md`, `CHANGELOG.md`, `LICENSE` and the build files. `ARCHITECTURE.md` and
  `RELEASE.md` moved to `docs/`; the DeSoFS format to `docs/desofs/FORMAT.md` (with `docs/desofs/README.md`);
  `docs/README.md` lists the documents.
- `ROADMAP.md` removed: what was done is in this file, the current limitations are now the section "Current
  limitations" at the top of `docs/RELEASE.md` (brought up to date: snapshots exist, DeSoFS speed figures).
- The font license (`FONT-LICENSE.txt`) is now the header of `kernel/drivers/font.rs` – the SIL OFL allows its text
  as a human-readable header of the font file; the rest of DeSoOS stays GPL-3.0-or-later.
- A `README.md` in the main code folders – what the folder holds and where to start: `kernel/`, `kernel/fs/desofs/`,
  `user/` (was only a title), `tests/`, `common/desocrypto/` (updated).
- Paths in comments and documents follow the move (`docs/ARCHITECTURE.md`, `docs/desofs/FORMAT.md`).

## v0.66.0 — 2026-11-03

### Added – DeSoFS snapshots (stage 5, format 1 unchanged)
- `desofs snapshot create <disk> <name>`: the whole volume frozen in one commit (a new root entry copying the live
  one; nothing copied). Up to 31; names of 1–24 bytes without `/`, spaces or control characters, not `.` / `..`.
- `desofs snapshot list <disk>`: name, generation and the blocks only that snapshot holds (what deleting it gives
  back – once the previous superblock is overwritten, two commits later).
- `desofs snapshot mount <disk> <name>`: a read-only view at `/snap/<name>`; holds the snapshot against delete;
  `desofs unmount` takes it down too.
- `desofs snapshot delete <disk> <name> [yes]`: the entry removed, then R3 – the block map computed again by the
  mount walk over both superblocks, so a block comes back only when neither superblock reaches it from any root.
- `desofs snapshot restore <disk> <name> [yes]`: every file back to the snapshot (disk unmounted first); every
  snapshot, newer ones too, stays; the old live state is kept while the previous superblock still points at it.
- `desofs info` lists the snapshots. In both shells; sysctl actions 11–15, the name passed as pointer + length and
  checked by the kernel (other actions must pass none).

### Tests
- DESOFS TEST 25–28: create, views, refused names (empty, 25 bytes, `/`, space, `.`, `..`, NUL, control, DEL) and
  the 32nd snapshot without a write; R1 – a removed 1 MiB file held by a snapshot survives filling the whole volume;
  R3 – delete gives back exactly the blocks only the snapshot held; restore (live = snapshot byte for byte, every
  snapshot stays); power loss at every write and every superblock sector of create / delete / restore, each twice in
  a row so both superblock slots are hit (70 crash images: the live tree and every snapshot of the state before or
  after, no reachable block free).
- INIT TEST 9 (`dsfstest`): snapshots through `/bin/sh` (create, a duplicate and a bad name refused, list, view,
  delete / restore refused while mounted, restore, delete) and raw sysctl names (bad, too long, unmapped, given to
  an action without one).
- RESTART TEST 5/6: a snapshot made before the restart is listed afterwards and its view holds the old state.
- Mutations caught: R1 off, delete without R3, restore without "yes", a writable view, `used_blocks` not lowered on
  delete. 33 suites and a restart phase, 279 tests.

## v0.65.1 — 2026-11-03

### Fixed (found in a code review)
- `chdir` checked the directory first and pinned its mount only afterwards: an unmount between the two left the
  process in a directory whose file system was gone, without a pin. Now the pin is taken first; path and pin change
  together, the old pin is dropped after.
- `sysctl` checked the output handle only after the action – `desofs format <disk> yes` with a bad handle formatted
  the disk and then returned the error. The handle (existing, `WRITE`, a pipe's write end / a file open for writing /
  the console) is now checked before anything runs.
- The 64 KiB output limit is now strict: the truncation line fits inside it.

### Changed
- `desofs info`: "counted 12" instead of "counted Some(12)"; `desofs mount` of a disk already mounted: "disk 0 is
  already mounted at /disk" (another disk at the same place: "... already in use by another disk") instead of "mount
  point busy".

### Tests
- INIT TEST 9/10: `chdir` stops (test builds only) after taking its pin and before its check while the test unmounts
  – refused with "in use"; sysctl format + yes with the right `SYSCTL` handle but a missing output handle, a pipe's
  read end, a file opened read-only, a directory handle – refused, the whole disk's SHA-256 unchanged; mount twice,
  info wording. Mutations caught: the old `chdir` order, the output handle checked after the action (the error codes
  stay the same – the disk check catches it). 274 tests.

## v0.65.0 — 2026-11-03

### Added – `desofs` in the normal shell
- `desofs info | format | mount | unmount | check | repair` in `/bin/sh` started by init: sysctl actions 5–10
  behind the `SYSCTL` handle (argument = disk number, bit 32 = "yes" for format / repair, checked by the kernel –
  without it nothing is written even when a program calls sysctl directly). The kernel runs the same code as the
  emergency shell. A shell without the handle, and every program started from the shell, gets "not allowed" /
  `ERROR_INVALID_HANDLE`.
- sysctl output is limited to 64 KiB; more ends with "... output truncated: N bytes more".

### Changed – a mount in use is not unmounted
- Every mount counts pins: open files, directory handles and processes' current directories on it (taken when the
  file / directory is opened or the directory changed, dropped with the handle, at process exit and when a child
  that inherited it ends). `unmount`, `desofs unmount` and `desofs format` refuse while there are any: "in use (N
  open files / directories) - nothing changed" – before, a handle (which remembers a path) would have reached
  whatever was mounted there next. Unmounting a whole disk is all or nothing. The caller's own current directory
  does not block it; after a successful unmount it is "/". The kernel shell moves its directory only after a
  successful unmount.

### Tests
- INIT TEST 9/10 (`/bin/dsfstest`, started with the `SYSCTL` handle, on a 1 MiB RAM disk): raw sysctl format + yes
  with a missing handle number, the console, a pipe, a directory handle; sh without the handle and a shell started by
  the shell; format / repair without "yes"; bad arguments – the whole disk's SHA-256 unchanged. Then format, info,
  mount, check (refused while mounted, then 0 errors), repair through sh; unmount refused under an open file, an open
  directory, another process's current directory and a child's inherited file, and allowed once each is closed or
  the process killed; format refused under an open file (the file still reads); the caller's own directory.
  Mutations caught: "yes" ignored by the kernel, unmount ignoring pins, `chdir` without a pin, the handle check
  removed from both the rights table and `sys_sysctl` (either one alone still refuses). 33 suites and a restart
  phase, 274 tests.

## v0.64.1 — 2026-11-03

### Fixed – formatting never runs under a mounted file system
- The kernel-shell `desofs format` ignored a failed unmount of `/disk` / `/desofs` (`unmount` syncs first and stays
  mounted when that fails) and formatted anyway – a FAT32 `/disk` whose buffers could not be written would have been
  overwritten under itself (found in a code review); `mkfs` had the same pattern. Now both unmount only the file
  systems on the target disk (`fs::mounts_of_disk`, `fs::unmount_disk`) and stop with "cannot unmount … nothing
  changed" when one cannot be unmounted; `desofs::format::format` and `fat32::mkfs` themselves refuse a mounted disk
  (or one with a live DeSoFS `Volume`). New `FileSystem::disk()` (FAT32, DeSoFS, `Locked`).
- `desofs` help: disk 0 mounts at `/disk`, others at `/desofs`.

### Removed
- The kernel-shell `mkfs` command (FAT32 formatter): DeSoOS formats disks only as DeSoFS (`desofs format`). Existing
  FAT32 volumes (`/esp`, USB sticks, an old `disk.img`) are still read and written as before; `fat32::mkfs` stays
  only for tests. `/bin/sh` answers `mkfs` with "command not found"; the mistyped-command hint test now uses
  `dsofs` → `desofs`.
- Test: DESOFS TEST 24 (a mounted DeSoFS and a live `Volume` refused by format and `fat32::mkfs`; FAT32 with a failing
  flush – the shell's `desofs format` stops, the file system stays mounted, the whole disk's SHA-256 before = after).
  Three mutations (the shell ignoring the failed unmount, either function without its own guard) each make it fail.
  33 suites and a restart phase, 273 tests.

## v0.64.0 — 2026-11-02

### DeSoFS stage 4 – `/disk` as DeSoFS, programs, a real restart
- **Mounting at start:** `fs::mount_disk` – disk 0 with the DeSoFS marker in either superblock (whatever its
  checksum) is handled only by DeSoFS rules: read-write, read-only with the reason, or not mounted with the reason –
  never a fallback to FAT32; without the marker FAT32 as before; never a format. `desofs format 0 yes` mounts the new
  volume at `/disk` at once (and at every start); `desofs mount 0` → `/disk` (other disks `/desofs`); `desofs
  unmount` unmounts every DeSoFS mount.
- **New syscall 57 `readdir_part(dir, path, len, buf, buflen, cursor)`** – a directory in parts through a directory
  handle (rights row like `readdirat`; sandbox: only below the given handle). DeSoFS: the byte position of Format 1;
  ramfs / FAT32: an index. `read_dir_at` now returns each entry's position, so a part resumes exactly at the first
  entry that did not fit. Library: `readdir_part`, `dir_for_listing`; **`/bin/ls`** reads in parts. Profiler: 58
  syscall categories.
- **Restart test:** `tests/test.sh` starts QEMU a second time on the same test disk (fw_cfg
  `opt/desoos/phase=restart`). RESTART TEST part 1 (last step of the normal run, only on an empty disk 0 in the
  automatic mode) formats disk 0 and writes a fixed set; part 2 (the second start, every other test skipped) checks
  the automatic mount, every byte, the 300-entry directory in parts, `sha256sum` and `ls` on `/disk`, a new file, and
  `desofs check` (0 errors, complete). Logs: `logs/test.log` and `logs/test-restart.log`.
- **`[RESULT-FS]`** – 8 MiB in 64 KiB pieces written and read, 1000 files of 100 B created and read, `desofs check`
  time; `test.sh` adds `accel=`, `cpus=`, `mem=`, `restart_s=`.
- Tests: DESOFS TEST 23 (automatic mount: sound / damaged / FAT32 / marker over FAT32 / empty disk untouched), FILE
  TEST dirtest + `readdir_part` (42 entries through a 64-byte buffer, wrong position, too small a buffer, no READ
  right, above the handle, in the sandbox), RESTART TEST 1–5. 33 suites and a restart phase, 272 tests. Mutations: a
  FAT32 fallback under a broken DeSoFS, a part resuming past entries left out – each caught.
- Docs: ARCHITECTURE (mounting, `readdir_part`, restart test), ROADMAP (stage 4 done, speed as a known gap), README.

## v0.63.1 — 2026-11-02

### Fixed – repair after an incomplete check
- `desofs check` skipped the relation check above 16 M node numbers and the E3 comparison above 65 536 shared blocks
  with only a warning, while the superblock still counted as fully sound – `desofs repair` could then copy a state
  that was not checked in full (found in a code review). Now each superblock in the report says whether every check
  ran (`complete`); a skipped check marks it incomplete ("data OK as far as checked (INCOMPLETE)", INCOMPLETE in the
  result line), and repair refuses: "the check was incomplete (a limit was reached) - repair refused; nothing changed".
- Test: DESOFS TEST 21 lowers both limits (test builds only) so the reference image reaches them – check warns and
  says INCOMPLETE, repair refuses and the disk is unchanged. Three mutations (repair ignoring completeness, either
  limit not marking incompleteness) each make it fail.
- Docs: ARCHITECTURE, ROADMAP (known gaps), README.

## v0.63.0 — 2026-11-02

### DeSoFS stage 3 – check, repair, directories in parts
- **New: `kernel/fs/desofs/check.rs`.** `desofs check <disk>` – reads only, refuses a mounted volume ("unmount
  first"). Each superblock reported apart: its checksum, its metadata tree, its data. For every sound tree: SHA-256 of
  every data block of every file and directory (live and snapshots), directories and relations (each node listed
  once, right type and parent, node 1 nowhere, no orphans, no cycles), data shared through two pointer blocks with
  identical pointers (E3), `used_blocks` (a WARNING, not an error). ERROR / WARNING / INFO lines, errors with the
  file's path, at most 64 error lines, progress every 10 %.
- `desofs repair <disk> [yes]` – the whole check first; then a copy of the one fully sound superblock (same root,
  generation = highest valid + 1) into the other slot and a flush. The good superblock is only read; without `yes`
  only the plan ("the changes of generation N are lost" when the newer state is the damaged one). Refuses: nothing to
  repair, no sound tree, a sound tree with damaged data, generation at its maximum, a read-only disk, a mounted volume.
- **Directories in parts:** `read_dir_at(path, cursor, max)` in `FileSystem` / `ConcurrentFs` / `Locked` / VFS, new
  `FsError::BadCursor`. DeSoFS: cursor = logical block × 4096 + entry offset, must be the start of an entry. Default
  (ramfs, FAT32): a list index. The kernel-shell `ls` reads in parts of 1024.
- `walk_one` (one superblock's tree with fresh maps), a count of mounted volumes per disk.
- Tests: DESOFS TEST 19–22 (32 suites, 264 tests) – check on sound volumes (writes nothing), ten damage cases, repair
  of either tree with every refusal and an interrupted repair at every superblock sector, directories in parts with
  removes and creates in between. Seven mutations of the new code, each caught.
- Docs: ARCHITECTURE (check, repair, directories in parts), ROADMAP (stage 3 done, known gaps), README.

## v0.62.0 — 2026-11-01

### DeSoFS stage 2b – power-loss tests
- **New: `kernel/fs/desofs/test_crash.rs`** (DESOFS TEST 15–18). A test disk records every write (address,
  512-byte sectors) and flush of one operation; crash images are rebuilt from the log over the image before the
  operation, the way a disk cache behaves: flushed data stays, anything after the last flush may land or not, in any
  order, sector by sector.
  - 15: a crash after every write and inside every superblock write (torn superblocks) – 21 operations on a 96-block
    volume (directories, a file from depth 0 to 2 with a hole, overwrite, shrink, rename with replace, a directory
    moved, removes; blocks freed earlier are reused), and a 64-block volume at the edge of full (an operation refused
    for space writes nothing);
  - 16: random subsets of the unflushed sectors or of whole writes (fixed seed);
  - 17: a write or a flush failing at each position of four operations – the operation fails, the volume turns
    read-only and refuses a create; any part of the unflushed writes may have landed;
  - 18: the reference image's snapshot through crashes – no write of any operation touches one of its blocks.
  Every image must mount read-write with exact counts, at generation g or g + 1 with the matching contents; at a
  flush and inside / after a superblock it must also take a new file, pass the allocator check and survive a remount.
  Mutation: without the flush between the new blocks and the superblock the test fails.
- Tests compare file contents byte for byte instead of by SHA-256 (faster, same strength).
- `tests/test.sh`: default timeout 240 s (was 180 s) – the new tests add time in TCG.
- Docs: ARCHITECTURE (power-loss tests), ROADMAP (stage 2b done, known gaps), README (32 suites, 260 tests).

## v0.61.0 — 2026-11-01

### DeSoFS stage 2a – writing
- **New: `kernel/fs/desofs/vol.rs`** – a mounted DeSoFS volume as a `FileSystem`: stat, read_dir, read, write,
  truncate, create, mkdir, remove, rename. Every operation is one copy-on-write transaction committed before it
  returns: new blocks written bottom-up with their checksums, flush, superblock to the slot with the older generation,
  flush. Blocks the new tree drops become free one commit later (the older superblock still reaches them); after a
  mount the older superblock's own blocks are freed by the first commit. Blocks a snapshot may hold are never freed
  (R1). File depth grows and shrinks to the smallest that holds the size; holes; directories reuse deleted entries.
- **Space:** every operation computes an upper bound of the blocks it can allocate and refuses before changing
  anything; a reserve (min(max(64 blocks, 1/64), 1/4 of the volume)) is kept for remove, truncate and rename – the
  computed worst case is 30 blocks.
- **Errors:** a write or flush error, or a directory entry that does not match its node, turns the volume read-only;
  a bad data block fails only that read; no panics on allocation failure.
- **New: `kernel/fs/desofs/format.rs`** – `desofs format` (chapter 14): blocks 0–15 zeroed first, refuses a read-only
  disk and a whole disk with a partition table (GPT, or an MBR with partitions; a FAT boot sector is not one).
- **rename in the VFS:** `FileSystem::rename` and `ConcurrentFs::rename` (default "unsupported"), forwarded by
  `Locked`, `fs::rename` (same file system only, mount points busy). DeSoFS: replaces a file or an empty directory,
  refuses moving a directory into itself, file onto directory and back, a non-empty target. The kernel-shell `mv` uses
  it and falls back to copying.
- **Errata E4** (`docs/DESOFS-FORMAT.md`): no node block without nodes (an empty pointer instead); the walk checks it.
- The walk also returns the blocks only the older superblock reaches and the free node numbers of the live tree.
- **Kernel shell:** `desofs format <disk> [yes]`, `desofs mount <disk>` (→ `/desofs` until reboot), `desofs unmount`.
- `tests/mkdesofs.py --format BLOCKS` writes the state after `desofs format`; the reference image grows to 128 blocks
  (room for writes).
- Tests: DESOFS TEST 8–14 (32 suites, 256 tests): kernel format equal byte for byte to the Python one; files, 300-entry
  directories, every rename rule, a full disk with the reserve, the reference snapshot never overwritten, the VFS with
  `/bin/sha256sum` reading from DeSoFS, a disk failing at each write position. After every operation the walk accepts
  the volume with exact counts, the contents equal a model, no operation exceeded its bound and no block reachable from
  a superblock is free in the allocator (checked by mutation: freeing one commit too early is caught). Also errata E4
  in test 5.
- Docs: ARCHITECTURE (DeSoFS stage 2a), ROADMAP (stages renumbered: crash tests v0.62.0, check v0.63.0, `/disk`
  v0.64.0, snapshots v0.65.0), README, `docs/DESOFS-FORMAT.md` (E4).

## v0.60.0 — 2026-11-01

### DeSoFS stage 1 – format 1 closed, read-only check of a volume
- **Format 1 specification:** `docs/DESOFS-FORMAT.md` – closed after seven review rounds (design version 8, errata
  E1–E3): copy-on-write, two superblocks, SHA-256 of every block in its parent's pointer, free space derived from the
  trees at mount, commit after every operation, snapshots specified for later. The binary layout does not change in
  stages 1–4; problems found while implementing go to numbered errata.
- **New: `kernel/fs/desofs/`** – `layout.rs` (on-disk structures and their checks: superblock, pointer, header,
  node, root entry, directory block) and `mod.rs` (`probe(disk)`): reads both superblocks, walks every tree reachable
  from them and decides read-write / read-only / refused. One-byte-per-block map with the role of every block (free,
  reserved, data, metadata kind and level), one bit per block for the root being walked, shared metadata re-read and
  checked with the new pointer (errata E1). Read only – no allocator, no writing, no files yet. Maps allocated
  fallibly; a hostile image is refused, never a panic.
- **Kernel shell: `desofs info <disk>`** – superblock, generation, next commit slot, nodes, snapshots, used blocks
  (stored and counted), the mount decision. `format`, `check` and `repair` answer "not yet".
- **New: `tests/mkdesofs.py`** – an independent Python implementation of the format that builds the reference image
  (two superblocks, a snapshot, a file with a hole, a subdirectory, a shared pointer block); `build.sh --selftest`
  runs it and embeds the image (python3 now needed for the self-test build).
- Tests: **DESOFS TEST** (new suite, 7 tests, 93 cases; also `LOOP=desofs:N`) – the reference image accepted
  byte for byte; superblock rules (17), pointers and headers (15), tree structure incl. data/metadata conflicts in both
  orders and loops (8), nodes and root entries (31), two superblocks incl. shared metadata re-read with a wrong birth,
  checksum or kind (7), directory blocks (15). Checked that the suite catches three deliberately removed rules.
  32 suites, 249 tests.
- Docs: `docs/DESOFS-FORMAT.md` (new), ARCHITECTURE (new section DeSoFS), ROADMAP (Next 5 with the stages, Known
  gaps), README.

## v0.59.1 — 2026-11-01

### DeSoCrypto 0.1.1 – two fixes from a code review
- **Test-only code out of normal builds.** `Sha256::assume_length` / `HmacSha256::assume_length` (pretend a length
  counter, for the 2^61-byte limit tests) were public in every build – any program including the library could skip
  the length check. They now exist only with `--cfg selftest` (the kernel's test build) or `--cfg desocrypto_test`,
  which `build.sh` passes to `cryptotest` alone; `--check-cfg` knows both names.
- **Keys wiped completely.** HMAC cleared the key and `ikey`, but the inner SHA-256 state (a hash of the key – as
  good as the key for forging tags) stayed in memory, and so did `okey` when an object was dropped without `finish`.
  Now `Sha256` and `HmacSha256` clear their whole state on drop (`Drop`, volatile writes; `Sha256::wipe`), the inner
  hash in `finish` is wiped, and SHA-256 no longer copies a partial block to the stack before compressing it.
  Stack temporaries (the message schedule) are still not wiped – documented as a limit.
- Docs: ARCHITECTURE (DeSoCrypto rules), ROADMAP (Known gaps), README, `common/desocrypto/README.md`.

## v0.59.0 — 2026-11-01

### DeSoCrypto v0.1.0 – DeSoOS's own cryptographic library
- **New: `common/desocrypto/`** – a library for DeSoOS only, shared by the kernel and programs (included with
  `#[path]`, no Cargo crate, no outside code). Only `core`: no heap, no syscalls, results in caller memory.
  - `sha256` – SHA-256 (FIPS 180-4): `Sha256::new / update / finish` (any number of pieces, also empty) and
    `sha256(data)`; more than 2^61 − 1 bytes is `Error::LengthOverflow`, never a wrapped length.
  - `hmac` – HMAC-SHA256 (RFC 2104): any key length (also empty; over 64 bytes hashed first), `verify` with a
    constant-time compare, truncated tags of 16–32 bytes.
  - `hkdf` – HKDF-SHA256 (RFC 5869): `extract` (empty salt = 32 zero bytes), `expand` (at most 8160 bytes –
    `OutputTooLong`; PRK under 32 bytes – `KeyTooShort`; the output untouched on an error), `hkdf`.
  - `hex`, `equal_ct`, `Error`, `VERSION`; key material wiped after use.
- **New program `sha256sum [file...]`** – one line per file in the Linux format (`<hex>  <name>`), standard input
  without arguments, exit 1 if a file cannot be read.
- **New program `cryptotest`** – all library tests in user space plus the speed of SHA-256 and HMAC.
- Tests: **CRYPTO TEST** (new suite, 4 tests; also in loop mode, `LOOP=crypto:N`) – 92 checks from
  `common/desocrypto/tests.rs` (FIPS 180-4 / NIST, RFC 4231, RFC 5869 vectors; lengths around the block edges; every
  split of a message; the length limit with a pretended counter; wrong tags, too long outputs, too short keys) run in
  the kernel (overflow checks on) and in `cryptotest`; `sha256sum` against the kernel's own result; speed in
  `[RESULT-CRYPTO]` (printed by `tests/test.sh`). `tests.rs` is not part of the library – only the tests include it.
  31 suites, 242 tests.
- Docs: ARCHITECTURE (new section "Cryptography – DeSoCrypto"), ROADMAP (Next 4: DeSoCrypto and DeSoTLS plan, Known
  gaps), README, `common/desocrypto/README.md`.

## v0.58.1 — 2026-11-01

### Service sandbox and manifests tightened (a fourth code review)
- **`files none` now also means "no files handed over later".** A sandboxed process could not open a path, but a
  client could still send it a file or directory handle over its service channel. Now a process in the file sandbox
  keeps only the file / directory handles it was started with: a message carrying a `FILE` or `DIR` handle is
  removed from its queue and dropped, and `chan_recv` gives `ERROR_ACCESS_DENIED` (checked before the size checks, so
  such a message can neither be taken nor block the queue; the refusal is in `dcp audit`). `nofiles --dir` still
  works – the directory is given at start.
- **Init: a refused device is not retried.** Every `dev_claim` error except "no device" was treated as "busy" and
  retried every 100 ms – a device a kernel driver owns (`ERROR_ACCESS_DENIED`) was tried forever. Now only `ERROR_BUSY`
  is retried; anything else is "cannot claim device … - not started" and the service is broken.
- **Manifests:** a key (`name`, `title`, `program`, `device`, `instances`, `files`) or a grant given twice is refused,
  and so is a service name already used (also by a class instance such as `usb0`). A class manifest whose devices
  would exceed the 16 services is not started at all instead of being cut off silently; more devices than
  `instances` are reported.
- **Boot:** a manifest that cannot be written to `/etc/services` is reported (`[FS] cannot write …`) instead of
  ignored.
- `echod` answers a refused message with `"refused"`.
- Tests: SVC TEST 6/7 – a directory and a file handle sent to `echo` are refused and echo keeps answering; four bad
  manifests (unknown grant, a key given twice, a name already used, a kernel-owned device) each refused with its
  reason, the device one reported once (no retrying).
- Tests: FILE TEST 9/9 waits (up to 5 s) for the killed `oomtest` children to be reaped before checking that the
  kernel heap is back – on fast KVM it was measured before the reaper freed their area lists (not a leak).
- Docs: ARCHITECTURE (file sandbox, manifests), ROADMAP.

## v0.58.0 — 2026-11-01

### Service manifests: every service gets exactly what its manifest grants
- Init's services were fixed in its code, and two grants were given by program name (`if path == "/bin/usbd"` →
  INPUT, BLK). Every service also had full file access, though none of them uses files.
- Now init reads **`/etc/services/*.svc`** once at its start (built into the kernel image from
  `user/etc/services/`, written to ramfs at boot). Keys: `name`, `title`, `program`, `device class <hex>` / `device
  pci <bb:dd.f>`, `instances`, `grant input|blk`, `files none|all`. Nothing is given by program name any more.
  Unknown key or grant, a missing name / program / files line → "bad manifest (line N: …)", not started; the other
  services start.
- **All shipped services run without file access** (`files none` = `SPAWN_NO_FILES`): `edu`, `echo`, `usb` (usbd:
  device + input + blk) and `net` (netd: device only). A taken-over driver can no longer read or change files.
- `echod` answers `"files"` with what opening `/bin/sh` gives (`ERROR_ACCESS_DENIED` under `files none`).
- Tests: SVC TEST 6/7 – services from manifests, echo opening a file gets `ERROR_ACCESS_DENIED`, a manifest with an
  unknown grant is refused with its line number while the others start; USB TEST and NET TEST pass with the drivers
  sandboxed.
- Build: `build.sh` embeds `user/etc/services/*.svc` (`ETC_SERVICES` in the generated initrd list).
- Docs: ARCHITECTURE (service manager: manifests), README, ROADMAP (DCP 9 done).

## v0.57.3 — 2026-11-01

### Directory listings bounded by what the caller can take (found by a third code review)
- `readdir` on a FAT32 directory built three full copies before checking the caller's buffer: the list of entries
  with names, the VFS list, and the whole text. A crafted directory of 65 536 short names (the FAT maximum) made
  that ~13 MiB – more than the kernel's 8 MiB heap reserve, though the caller can take at most 64 KiB.
- Now FAT32 entries are read one at a time (`for_each_entry`; lookups, "is it empty" and the name check of a new
  entry build no list of all entries; long names on the stack), and a listing takes at most as many entries as can
  fit (`read_dir_max`): `readdir` asks for buffer / 7 + 1 (a line is at least 7 bytes), a larger directory is
  `ERROR_BUFFER_TOO_SMALL` before any list is made, and the text stops at the buffer. The lists that remain grow with
  fallible allocation (FAT32 and ramfs). Sorting compares names character by character (no lowercase copies per
  comparison).
- Tests: FS TEST 12/12 – a directory of exactly 65 536 entries written on the test disk: a listing limited to 100
  stops with "too many", lookups go through all 65 536 to the last entry and to a missing name, and the kernel heap
  is back where it was.
- Reading a directory in parts with a cursor (like Linux `getdents`) changes the syscall – planned with DeSoFS.
- Docs: ARCHITECTURE (sizes from a disk), ROADMAP.

## v0.57.2 — 2026-11-01

### The last kernel allocations sized from outside made fallible
- **Sizes read from a disk:** reading a whole file (exec, the kernel shell's `cat` / `cp`) allocated the size the
  file system reported in one go – a pendrive whose directory entry claims a 4 GiB file made the kernel ask for 4
  GiB and panic. FAT32 cluster chains (a 4 GiB file with 512 B clusters is 8 million entries) and directory buffers
  were sized the same way. Now all of them use fallible allocation (`ERROR_NO_SPACE`), and a directory longer than
  FAT allows (65 536 entries, 2 MiB) is refused as corrupt before any buffer is made.
- **Captured output** of programs the kernel starts (self-tests, the supervisor) keeps at most 1 MiB per program;
  the rest is counted as written and dropped.
- Not changed: `sysinfo` / `dcp` texts and the other kernel-internal buffers are bounded by the process limit and
  `MAX_IO` (at most a few hundred KiB) and sit behind the heap reserve – no change needed.
- Tests: FS TEST 12/12 (new) – a FAT32 volume patched on disk: a file whose entry claims 3.75 GiB is read whole →
  `ERROR_NO_SPACE`, a directory chain of 4 102 clusters (over 65 536 entries) → corrupt. Without the change the first
  check crashes the kernel. 238 tests.
- Docs: ARCHITECTURE (sizes from a disk), ROADMAP (0.J done), README.

## v0.57.1 — 2026-11-01

### The two biggest ways to fill the kernel heap fixed at the source
- **Pipe writes are copied in 4 KiB pieces.** `write` to a pipe copied up to 64 KiB from the program into the kernel
  at once and kept that copy while waiting for room – a thousand waiting writers held 64 MiB, the whole heap. Now a
  waiting writer holds 4 KiB. An invalid address in the middle of the buffer gives a short write (the bytes before
  it), like a reader that goes away.
- **ramfs counts files and directories in its limit,** not only their data: 384 B plus the name per node (an empty
  file with a short name costs the heap ~400 B). Empty files used to grow the heap without bound; now ~59 000 of them
  fill the 24 MiB and the next one is `ERROR_NO_SPACE`.
- `mmap` finds a free range by binary search from where the last area ended (with thousands of areas every call
  scanned the whole list).
- Tests: FILE TEST 9/9 (`oomtest`) now fills the heap the way several programs could at once – empty files up to the
  ramfs limit, 2 560 IPC messages, then children with thousands of memory areas each until the heap reserve (~170
  children); then mmap, pipe, channel and spawn are refused, the system keeps running, and everything comes back.
  Faster than before (~7 s instead of ~9–14 s on TCG). 12 rounds in loop mode: 12/12.
- Docs: ARCHITECTURE (resource limits, pipe ends), ROADMAP (0.J2 done).

## v0.57.0 — 2026-11-01

### Kernel heap reserve: a program can no longer crash the kernel by filling its heap
- The kernel heap is 64 MiB, and an empty heap is a kernel panic (the stable Rust toolchain has no fallible
  `Box` / `Arc`). A review of every way a program can grow it found four (each limited by its own budget, but not
  together): many processes each with up to 4096 memory areas (~96 KiB of area list per process), blocked pipe
  writers each holding a 64 KiB copy, empty files and directories (the ramfs limit counts only file data), and the
  sum of all budgets (ramfs 24 MiB + IPC buffers 16 MiB + objects + processes) exceeding the heap.
- Now the last **8 MiB of the heap belong to the kernel**: every syscall that makes the kernel allocate for the
  caller (read, write, open, spawn, pipe, channel, send / receive, mmap, shared memory, directory handles, devices,
  sysinfo, tasks, mkdir...) is refused with `ERROR_OUT_OF_MEMORY` beforehand while the heap is within the reserve
  (`heap::admit`, lock-free). Exit, close, wait, kill, sleep, unlink and munmap always work, so programs can still
  give memory back.
- The selftest RAM disk keeps its contents in 64 KiB pieces: after the heap had been full, its 16 MiB in one block
  no longer fitted (the heap's free space is fragmented by blocks allocated meanwhile) – found by the new test.
- Tests: FILE TEST 9/9 (new) – `/bin/oomtest` fills the kernel heap with empty files (~125 000) until `open` gives
  `ERROR_OUT_OF_MEMORY`; then pipe, channel, mmap, spawn and mkdir are refused, getpid / uptime / sleep work, the
  kernel keeps running; after the files are removed the heap is back (to within 2 MiB) and everything works. Without
  the reserve this test crashes the kernel. 237 tests.
- Docs: ARCHITECTURE (kernel heap reserve, no multi-MiB heap blocks), ROADMAP ("Next" 0.J with the review and the
  next steps, known gaps), README.

## v0.56.1 — 2026-10-31

### Lost exit status of an orphan fixed; `test.sh` refuses to run twice
- **The rare "199 of 200 orphans reaped" failure of NOBKL TEST was a kernel bug, not a test race.** An exiting
  process reads its parent (`ppid`) and then hands its exit status to it. If the parent finished exiting in
  between – after handing this child over to init – the lookup found no parent and the status was dropped: init
  never saw that orphan. Now the child reads `ppid` again in that case and goes to the new parent. The window is a
  few instructions, so it needed a slow host (QEMU TCG on a busy machine): the loop mode reproduced it on the build
  server in 7 – 60 rounds of `LOOP=nobkl`; with the fix 90 + 110 rounds passed, and the new path was taken 3 times in
  110 rounds (each time an orphan that would have been lost).
- **`tests/test.sh` checks that no other test or QEMU is running** (host port 58082 still listened on) before it
  rebuilds `build/` and replaces the test disks, and stops with "another test or QEMU is already running" instead
  of QEMU's "Could not set up host forwarding rule". Connections of a previous run left in TIME_WAIT do not count,
  so `tests/test.sh; ACCEL=kvm tests/test.sh` still works.
- Docs: ARCHITECTURE (zombies), README (running tests), ROADMAP (stability).

## v0.56.0 — 2026-10-31

### Loop mode for the self-tests
- **`LOOP=nobkl:400 tests/test.sh`** – the boot suites run once, then only the named suite runs round after round
  until a round fails (USB, network, stress and the other suites are skipped). For rare failures that show up once
  in hundreds of runs – until now that took a modified kernel. Suites: `smp`, `lock`, `tlb`, `alloc`, `nobkl`,
  `files`, `ipc`, `rights` (SVC TEST is not repeatable: the `edu` test device keeps state from the first round).
  An unknown name fails the run and lists the suites.
- The kernel reads the request from the fw_cfg file `opt/desoos/loop` (only in automatic test mode); each round
  prints `[LOOP] suite round i/N`, the end `[RESULT-LOOP] suite=… rounds=… passed=… min_ms=… avg_ms=… max_ms=…`.
  In loop mode the default timeout is 3600 s.
- `tests/test.sh` now also shows the `[RESULT-RIGHTS]` line (rows, refusals, gate cost) and the loop result.
- First use: `LOOP=nobkl:60` reproduced the rare "199 of 200 orphans reaped" failure of NOBKL TEST in round 9 –
  the next fix.
- Docs: README (loop mode), ARCHITECTURE (self-tests), ROADMAP ("Next", stability).

## v0.55.1 — 2026-10-31

### Small fixes from the second code review
- **FAT32: at most 0x0FFFFFF5 clusters.** Cluster numbers from 0x0FFFFFF7 on are the "bad cluster" and "end of chain"
  markers, but a crafted or damaged boot sector (BPB) could describe a volume with more clusters, so a data cluster
  could be read as a marker. Such a volume is now `file system corrupt` and does not mount.
- **Shared memory mapping:** the page list for `shm_map` is allocated with fallible allocation
  (`ERROR_OUT_OF_MEMORY` instead of a kernel panic when the kernel heap is full).
- Tests: FS TEST 11/11 – a sparse 2 TiB test disk whose BPB numbers 0x10000000 clusters does not mount; FILE TEST
  7/8 – `sandtest` checks the `dcp audit` depth limit: a refusal 16 generations down is seen, 17 down is not.

## v0.55.0 — 2026-10-31

### FAT32 stays inside its partition; `dcp audit` shows the whole tree (after a code review)
- **FAT32 partition bounds:** only the partition's start was taken from the MBR, so a FAT32 boot sector (BPB)
  claiming a larger volume than the partition – damaged or crafted – made reads and writes run into the next
  partition (only the end of the whole disk was checked). Now the partition length is kept, a BPB larger than the
  partition is `file system corrupt` (the volume does not mount), and every sector address is checked against the
  volume before it reaches the disk (no overflow on `start + lba`). A partition table entry running past the end
  of the disk ends with the disk.
- **`dcp audit` – descendants, not only children:** a program saw refusals of itself and its children; a
  grandchild's refusal (a program started by a program it started) was invisible. Each audit entry now keeps up to
  16 ancestors of the refused process as they were at that moment, and a program sees every entry it is an
  ancestor of. PIDs are never reused, so an old entry never shows up for a newer process.
- Tests: FS TEST 11/11 (new) – a FAT32 volume in partition 1 of an MBR disk filled up while partition 2 holds a
  marker (the marker stays), a partition shorter than the volume and a BPB larger than the partition refused;
  FILE TEST 7/8 – `sandtest` checks that a grandchild's refusal (through a plain child) is seen by the grandparent.
  236 tests.
- Docs: ARCHITECTURE (FAT32 volume bounds, DCP "who sees what"), ROADMAP (0.D and 0.F done, known gaps updated).

## v0.54.0 — 2026-10-31

### Process memory hardened (after a code review)
- **Area limit:** at most 4096 areas (VMAs) per process. Until now only their total size was limited (4 GiB), so
  a program mapping 4 KiB at a time could make about a million areas and fill the kernel heap – a kernel panic.
  Now the next `mmap` (or a `munmap` hole that would split an area) is `ERROR_OUT_OF_MEMORY`; the area list grows
  with fallible allocation, so a full kernel heap is `ERROR_OUT_OF_MEMORY` as well.
- **Freed address ranges are reused:** `mmap` addresses only grew and `munmap` never gave them back, so after ~28 000
  rounds of 4 GiB `mmap` + `munmap` a long-running program would have run past the mmap range. Now `mmap` takes
  the next free gap (next fit, with a guard page above every area) and starts again from the bottom of the
  range at its end (`MMAP_END`, below the stack).
- **`PROT_NONE`:** `mmap(len, 0)` reserves a range with no access – every access kills the program (#PF), a
  kernel copy into it is `ERROR_INVALID_ADDRESS` (until now it behaved like read-only). `PROT_WRITE` without
  `PROT_READ` is `ERROR_INVALID_ARGUMENT`.
- Areas are kept sorted (lookup by binary search) and their total size is a counter, not summed on every call;
  `munmap` skips untouched stretches whole (no page table there) instead of walking every page.
- Library: `MMAP_BASE`, `MMAP_END`.
- Tests: FILE TEST 4/8 (`memtest`, 37 checks): 4 KiB areas until `ERROR_OUT_OF_MEMORY` at the limit and back after
  `munmap`, a hole at the limit refused, 60 000 × 2 GiB `mmap` + `munmap` (117 TiB – more than the whole range) with
  a reused page zero again, `PROT_NONE` (a kernel copy refused, a child reading it dies).
- Docs: ARCHITECTURE (process memory), ROADMAP (review findings in "Next", the rest in "Known gaps").

## v0.53.0 — 2026-10-29

### Directory handles: a program sees one directory only
- Until now a program either could open any path, or (in the file sandbox) only the files the shell handed it.
  New handle kind **12 `DIR`** (`dir_open(path, flags)`, rights `READ` – read and list, `WRITE` – create, change,
  remove) and six syscalls relative to it: `openat`, `readdirat`, `statat`, `mkdirat`, `unlinkat` (51–56 with
  `dir_open`). The kernel resolves the path against the directory: absolute paths and any `..` above it are
  `ERROR_ACCESS_DENIED`; `sub/../x` stays inside; `""` / `.` is the directory itself.
- The rights table checks them like every other syscall; a row can now say that a right is needed only when a
  flag is set (`openat`: `READ` when opening for reading, `WRITE` when for writing; the writable mapping uses the
  same mechanism). `sysinfo rights` shows the conditions (`+reg:bit:right`); RIGHTS TEST and `rightstest` test each
  condition on its own.
- Shell: **`nofiles --dir <dir> <program>`** (read and write) and **`--dir-ro <dir>`** (read only) – the program
  gets the directory handle; the user library retries a refused relative `open` / `readdir` / `stat` / `mkdir` /
  `unlink` inside it, so programs such as `cat` and `cp` work unchanged (`nofiles --dir-ro /notes cat todo.txt`).
- `dcp` names the kind `DIRECTORY`; the profiler tracks 57 syscall numbers.
- Tests: FILE TEST 8/8 – `/bin/dirtest`, 42 checks (seven ways out refused, read-only / write-only copies, a file
  handle is not a directory, a sandboxed child with only a read-only directory reads inside it – also through
  plain `open` / `readdir` / `stat` – and reaches nothing else); FILE TEST 3/8 – `nofiles --dir` / `--dir-ro` in the
  shell (`cat`, a refused `../`, `cp` refused read-only and allowed read-write). RIGHTS TEST: 56 rows, 28 refusals.
- Limit: the handle holds the directory's path, not the directory (a directory removed and created again under the
  same name is reached through the old handle; directories cannot be moved yet). Plan in ROADMAP: a busy directory
  before `mv` of folders, the directory itself (node number) with DeSoFS, before the GUI file manager.
- Docs: ARCHITECTURE (handle kinds, syscalls, rights table, "Directory handles"), README (`nofiles --dir`,
  features), ROADMAP (DCP 8 done, known gap reworded).

## v0.52.2 — 2026-10-29

### Release report (no code changes)
- New `RELEASE.md`: one section per release – what is new since the last report, the test runs (TCG, KVM, ten TCG
  runs in a row, the 400-round allocator hunt) with their configuration and times, real-hardware results with the
  version they were last measured on, known problems, and the `[RESULT-SVC]` / `[RESULT-USB]` numbers against the
  previous release with a verdict. First report: v0.52.1 (no regression; the test laptop not re-measured since
  v0.47.0).
- README lists it; ROADMAP "Next" item 3 done.

## v0.52.1 — 2026-10-28

### The rare TCG "hang" found and fixed: yield_now kept the BKL
- The stall in ALLOC TEST 4/5 (3 of 6 TCG runs on the build machine in v0.46.1) reproduced on the build server by
  running the allocator test 400 times in a row: 3 stalls of 30 s – 111 s (normally 70–370 ms). The stall
  watchdog and samples of every CPU's RIP during a stall (QEMU monitor) showed the picture: CPU 0 spinning for the
  Big Kernel Lock all the time, one CPU looping `yield_now` → `schedule` → back, the other CPUs idle.
- Cause: kernel tasks run under the BKL. `schedule()` releases it at a task switch – but when nothing else is
  ready on that CPU there is no switch, the yielding task keeps running and **keeps the BKL**. A frame worker
  waiting in a yield loop for the other workers therefore held the BKL; the others (and the test task) needed it
  to run. Only a timer tick landing in the loop's short IF = 1 window let them in (`yield_if_contended`), and
  under TCG that window is easy to miss for seconds or minutes. A livelock, not a deadlock – which is why it
  ended by itself and printed no lock report.
- Fix: `yield_now` lets a waiting CPU take the BKL (release + a new ticket) when it did not switch. After the fix:
  400 runs with 4 CPUs and 400 with 8, no stall, longest 372 ms (8 CPUs on a 2-core host); the full suite 30/30.
  Any other yield loop under the BKL benefits the same way.
- Docs: ARCHITECTURE (scheduler: why `yield_now` hands the BKL over), ROADMAP (known gap removed, "Next").

## v0.52.0 — 2026-10-28

### kill only for own descendants
- Until now any process could end any other but init (the rights table showed `kill` with nothing to check). Now
  the kernel lets a process end **only itself and its descendants** (it walks the parent links); anything else is
  `ERROR_ACCESS_DENIED` and appears in `dcp audit`. Init is everyone's ancestor.
- Services are init's children, so programs end them **through init**: the svc request `"kill <name>"` (library
  `svc_kill`), answered `killed <name> (pid N)` / `not allowed` / `no such service` / `not running`. Only the
  shell's own channel may ask – not the program channel or a narrowed one. Init restarts the service by its usual
  rules.
- The shell's `kill` is now a **built-in**: `kill <pid>` (a program started from this shell) or `kill <service>`
  (e.g. `kill net0`). `/bin/kill` is removed – as the shell's child it would be a sibling of the jobs and could not
  end them.
- Tests: nettest – a program killing netd it did not start is refused, the program channel cannot ask init, netd
  ended through init and restarted; svctest (edud) and usbtest (usb0) end services through init; INIT TEST –
  `kill net0` in a shell without init. The rights table notes the check (`kill`: the target must be the caller or
  its descendant).
- Docs: ARCHITECTURE (processes, service manager – also the program channel in slot 5), README (shell built-ins),
  ROADMAP (DCP 7 done).

## v0.51.1 — 2026-10-28

### Documentation brought up to date (no code changes)
- ARCHITECTURE: the network chapter no longer says "the protocol stack comes next"; the old binary message draft is
  replaced by the real text protocol (requests, replies, which right each needs); tools and testing describe what
  exists (NET TEST 6 parts with their check counts, `netarp`, `netweb`); TCP rings (1 MiB receive), download speed
  on the test laptop (7579 KiB/s), tcptest 77; self-tests: 30 suites, 234 tests, `[RESULT-RIGHTS]`.
- ROADMAP: status 2026-10-28 (v0.51.0); phase 5 (network + DCP) done; N marked done; DCP steps 4–6 done
  (network as a capability, the rights table, error names) and 7–9 open (`kill` rights, directory handles,
  a manifest for init); "Next" in a proposed order (stability first); known gaps: the TCG hang, `kill`, network.
- README: network and permissions in the feature list, test counts, the version in the title.

## v0.51.0 — 2026-10-27

### Program names: the network and USB families
- `lsusb` is now **`usblist`** (next to `usbd`, `usb0`), `arping` is now **`netarp`** and `httpd` is now
  **`netweb`** (next to `netd`, `netconfig`, `netget`). No old names kept.
- `ping` and `host` keep their names, and so do the file and process tools (`ls`, `cat`, `cp`, `mv`, `rm`,
  `mkdir`, `touch`, `stat`, `ps`, `kill`, `sleep`, `sh`) – known everywhere.
- 30/30 suites.

## v0.50.0 — 2026-10-27

### DeSoOS error names
- The Unix error names (`EACCES`, `EBADF`, `ENOENT`...) are replaced by **one readable set with the `ERROR_`
  prefix**, the same in the kernel and in programs: `ERROR_ACCESS_DENIED`, `ERROR_INVALID_HANDLE`,
  `ERROR_NOT_FOUND`, `ERROR_INVALID_ARGUMENT`, `ERROR_CLOSED`, `ERROR_WOULD_BLOCK`, `ERROR_NOT_IMPLEMENTED`... (29;
  table in ARCHITECTURE, "Errors"). The **numbers stay the Unix ones** (a future Linux compatibility layer needs
  no translation).
- `user/lib/desoos.rs` has all of them in one place (programs had their own copies of some), `strerror` gives
  new texts ("access denied", "invalid handle", "not found", "the other end is closed"...) and `error_name` the
  name. The tests compare with names instead of bare numbers (`== ERROR_INVALID_HANDLE`, not `== -9`).
- Visible change: `cat /nope.txt` says `not found` (was `no such file or directory`). 30/30 suites.

## v0.49.0 — 2026-10-27

### One rights table for every syscall
- Rights were checked inside each syscall function, in about fifteen places, each a little differently. Now
  `kernel/user/sysrights.rs` has **one row per syscall**: which arguments are handles, of which kinds, which rights
  each needs (a mapping needs `MAP_WRITE` only when it asks for writing), and whether the call takes a path (file
  sandbox). `syscall_dispatch` asks the table before the call is decoded – **one gate**; the functions only use
  the objects. A number without a row is `ENOSYS`. Handles in a list in memory (message handles, `wait_many`,
  `spawn` / `spawn_ex`, the `sysctl` output handle) are still checked by the call, and the row says so.
- **`read` / `write` without the right now give `EACCES`** like every other syscall (was `EBADF`, as in POSIX).
  `EBADF` means only "no such handle / wrong kind". `dcp audit` names the missing right for every refusal by the
  gate.
- The table is readable as text: `sysinfo rights`.
- New suite **RIGHTS TEST**: the gate alone against every row (every right of every handle argument taken away
  in turn), `/bin/rightstest` through real syscalls with a real object of every kind (it reads the table from the
  kernel, so new rows are tested automatically), and the gate's cost: ~20–40 ns per syscall in QEMU TCG;
  `[RESULT-SVC]` unchanged. 30/30 suites.

## v0.48.0 — 2026-10-27

### Network tools renamed; only netconfig may change network settings
- `ifconfig` is now **`netconfig`** and `fetch` is now **`netget`** (no old names kept): the network tools share
  one `net` prefix.
- Until now every program started from the shell reached netd as an administrator – any of them could change the
  address or the DNS server. init now gives the shell two service channels: its own (everything) and a **program
  channel** (every service, network connections and servers, no network administration; not a user account –
  DeSoOS has none). The shell hands the
  program channel to the programs it starts; only `netconfig` gets the shell's own channel. A shell started from the
  shell has only the program channel.
- netd: a connection whose text from init names no rights gets none (was: all).
- nettest: the program channel reaches netd and another service, may listen, is refused a DNS change; through
  `sh -c` a program is refused and `netconfig` is allowed. 29/29 suites in QEMU.

## v0.47.0 — 2026-10-26

### Found the download brake: ramfs copied the whole file on every write
- On the test laptop Debian downloads the same 10 MiB over the same cable at 9.78 MB/s, DeSoOS at 2.8 MiB/s.
  The new `ifconfig` lines showed why: window scaling agreed with the server (shift 12), but up to **970 KiB of
  received data waited for `fetch`** – the program did not keep up, the window closed, the server waited.
- `fetch` writes to ramfs in 4 KiB pieces, and a ramfs file was one `Vec` grown by exactly the new bytes: every
  write reallocated and copied the whole file (10 MiB of downloads = ~13 GB copied).
- ramfs file data now lives in **64 KiB chunks**; a chunk's capacity doubles up to 64 KiB (small files stay
  small). 10 MiB in 4 KiB appends: **19.5 s → 52 ms** in QEMU (TCG). FILE TEST 6/7 checks it: a 300 KiB pattern
  read across chunk edges at odd offsets, truncate + extend gives zeros, the 10 MiB timing, ramfs bytes back.
- **Confirmed on the test laptop:** the same 10 MiB in 1351 ms – **7579 KiB/s** (was 2809; Debian on the same
  laptop and cable: 9.78 MB/s, link 100 Mb/s); at most 1 KiB waited for `fetch` (was 970 KiB); 0 resent; no
  reset at boot.

## v0.46.2 — 2026-10-26

### Diagnostics: a rare test hang and the download speed
- On the build machine 3 of 6 TCG runs hung in ALLOC TEST 4/5 (frame caches) – nothing printed for minutes,
  the clock running, no lock report; KVM and other runs fine. Added: a **self-test stall watchdog** (automatic
  test mode: nothing printed for 30 s while the clock runs → one report with every CPU's RIP and current task,
  from the timer interrupt, so even a run killed by the timeout says where it stood), a start marker for ALLOC
  TEST 4/5 and a dump of the frame workers' phase and state if they do not finish in 60 s.
- Downloads stay at ~2.6 MiB/s whatever the window. QEMU (TCG, through netd and a channel) moves 1 MiB in
  ~124 ms – about 8 MiB/s – so netd → program is not the limit. `ifconfig` now says, for the last TCP
  connection, whether the server agreed to window scaling and the most received data that waited for the
  program at once.

## v0.46.1 — 2026-10-26

### No stray DMA from network cards at boot
- On the test laptop DeSoOS twice reset itself right after the shell prompt appeared (the third start was fine).
  Likely cause: the card's firmware driver left it receiving into buffers that were freed when the loader
  left UEFI – memory the kernel uses for page tables and its heap; a frame arriving there resets the machine.
  (The card was already seen with a stale receive ring from the firmware.)
- DSB now turns bus mastering off for every network card right after ExitBootServices; PCI init checks again and
  logs a card that still had DMA on; netd stops reception before DMA is turned back on, and the Realtek receiver
  is switched on only through the ring set-up that makes the card forget a stale ring.
- v0.46.0 measured on the test laptop: 2668 KiB/s (unchanged – something other than the TCP window limits it;
  the new 10 m cable linked at 100 Mb/s only).

## v0.46.0 — 2026-10-26

### Network: faster TCP downloads
- **Receive window 1 MiB** (was 256 KiB), window scale shift 5. At 45 ms to a server in the UK that allows about
  22 MiB/s instead of 5.5 MiB/s; closer servers more.
- **Data ahead of a gap is kept.** Before, a segment that arrived after a lost one was thrown away, so one lost
  frame made the server send the whole rest of the window again and slowed it down. Now up to 8 separate pieces
  wait in their place in the receive ring; the duplicate ACK tells the server which part is missing, and once it
  arrives the ACK jumps over everything kept.
- `ifconfig`: "N segments kept ahead of a gap, M dropped" after the last TCP connection.
- tcptest **77 checks** (+ gap kept and joined, three gaps in any order, a FIN behind a gap, more pieces than
  records).

## v0.45.1 — 2026-10-25

### Realtek driver: interrupts no longer go silent
- Test laptop with v0.45.0: the 10 MiB download stopped at 8.1 MiB ("cut short") – `ifconfig` showed only 298
  interrupts but 6010 frames found by polling, and causes still pending in the card (int 4085). Once a cause
  stayed set, the card raised no new message interrupt, so netd only looked at the ring once a second; the
  256-frame ring overflowed and the connection suffered.
- Now interrupts are masked while the causes are acknowledged and opened again after the rings are handled (a
  cause still pending then raises a new interrupt), and pending causes are also acknowledged on the polling path.
- `ifconfig` shows how the last TCP connection a program used ended (closed by the peer / reset / timed out) and
  how many segments connections dropped (out of order / outside the window).
- **Confirmed on the test laptop:** 10 MiB from the UK in 3874 ms – **2643 KiB/s** (15× v0.44.3), 7222 frames,
  7918 interrupts, 5 frames found by polling, 0 resent, 0 dropped, closed by the peer. Step N8 done.

## v0.45.0 — 2026-10-25

### Network, step N8: throughput
- Measured on the test laptop (v0.44.3): 10 MiB from a server in the UK in 57 s – **178 KiB/s**, no loss, no
  resends. The limit was our TCP window: an 8 KiB receive ring lets the server send only 8 KiB per round trip
  (8 KiB / 45 ms = 178 KiB/s – exactly what was measured).
- **TCP window scaling** (RFC 7323): our SYN offers a shift of 3; when the peer offers one too, window fields
  outside SYN segments are shifted both ways. **Receive ring 256 KiB** per connection – at 45 ms that allows
  about 5.5 MiB/s. Without scaling on the other side the window stays at 64 KiB.
- **Card rings 256 descriptors** (were 32) – a full window arrives as a burst of ~180 frames.
- Tcb is now set up in place (`init_connect` / `init_accept`) – with 264 KiB of buffers it no longer fits a
  16 KiB stack. tcptest **72 checks** (+ window scaling on both sides, full 256 KiB buffer).

## v0.44.3 — 2026-10-25

### Realtek driver: the receive fix
- Third run found it: the card's registers point at our ring, but in the first lap 30 of 32 frames arrived in
  empty buffers (a 369-byte DHCP offer as all zeros – the data written somewhere else) and a finished descriptor
  carried another buffer's address; then reception stopped after the lap. After `ifconfig rxrestart` (receive
  off, ring set up again, the card told where it is, receive on) frames came in correctly and DHCP gave the
  laptop an address (192.168.1.60 from the router) – **the first real network address for DeSoOS**.
- So the receive ring is now set up again: at the end of start, whenever the link comes up, when a frame
  arrives with an all-zero header, and when the card signals 8 frames without filling the ring. Each finished
  descriptor gets its buffer address written again. `ifconfig` counts "rx restarts".
- **Confirmed on the test laptop** (cable to the home router): address 192.168.1.60/24 by DHCP 7.7 s after
  start (2 rx restarts: start and link up), `ping 192.168.1.1` 4/4 under 1 ms, `fetch http://example.com/`
  from the internet three times (577 bytes, 35–45 ms, DNS through the router), 60 frames received, none empty.

## v0.44.2 — 2026-10-25

### Realtek driver: second run, deeper diagnostics
- Second run confirmed the receive side stops after one ring: all 32 descriptors back with the card, no frame
  for 85+ s, while the card keeps raising "received" interrupts. Most received frames had ethertype 0000 –
  possibly empty buffers (the data written somewhere else). The transmitter is fine (nothing left waiting).
- `ifconfig` on a Realtek card now also shows the DMA address, where the card thinks the rings are (registers
  read back), the raw descriptors around our position, how many frames came with an all-zero header, and the
  first bytes of the first "other" frame.
- `ifconfig rxrestart` (admin, diagnosis): sets the receive ring up again from descriptor 0 and tells the card
  where it is – if frames start coming again, the card lost its place in the ring.

## v0.44.1 — 2026-10-25

### Realtek driver: first run on the test laptop, more diagnostics
- First run: the card starts, link up at 1000 Mb/s, interrupts work, frames go out and come in, one DHCP offer
  arrives – but no ACK, and after 32 received frames (exactly one ring) nothing more. To tell a stalled receive
  ring from a silent transmitter, `ifconfig` on a Realtek card now also shows: descriptors still the card's in
  each ring and our next positions, how long ago the last frame came, interrupt causes counted (rx, rx-no-desc,
  rx-fifo, tx, link, ...), the ethertypes of "other" frames, and DHCP answers ignored / ACKs.

## v0.44.0 — 2026-10-25

### Network, step N8 (first part): Realtek RTL8111/8168 driver
- netd drives Realtek RTL8111/8168 cards (`10ec:8168`) next to the Intel ones: registers in memory BAR 2,
  16-byte descriptor rings, the chip taken over from the firmware (out-of-band mode off, reception gated during
  the reset), our address from the chip's factory copy, MSI interrupt, PHY auto-negotiation 10/100/1000.
  Written for the 8168g/8168h generation (the test laptop's chip, version 541); other versions start with a
  warning.
- `ifconfig` on a Realtek card adds a line with the chip version and key registers, and lists any start-up wait
  that ran out – for diagnosing on real hardware, where QEMU cannot help (it has no model of this chip).
- The Intel path is unchanged; QEMU tests as before (231).

## v0.43.0 — 2026-10-24

### Network: address checks, RELEASE, an address by hand (before the real network card)
- **Addresses are checked before use** (RFC 5227): after the DHCP server's ACK netd asks the network twice
  ("does anyone have 10.0.2.15?", 300 ms apart). If another machine answers, the address is declined (DHCPDECLINE)
  and DHCP starts over after 10 s; if not, the address is used and announced (gratuitous ARP). Another machine
  claiming our address later is reported on the console.
- **`ifconfig set a.b.c.d/nn [gw a.b.c.d] [dns a.b.c.d]`** – an address by hand, for a cable without a DHCP server
  (e.g. the test laptop connected straight to another computer). Checked the same way first: an address another
  machine uses is refused ("already used by 52:55:..."). The DHCP lease is given back. **`ifconfig dhcp`** – back
  to DHCP. Both need the admin right.
- **RELEASE:** the lease goes back to the DHCP server when switching to an address by hand and when netd ends.
- The DHCP client got the states `Checking` and `Off` (`conflict`, `release`, `start`) – still pure, tested with a
  simulated clock: **dhcptest 68 checks** (+ probe timing, DECLINE and the 10 s wait, RELEASE, stop/start).
  **nettest 96 checks** (+ the router's address refused, bad input, a free address with the lease released and a
  ping from it, refused for a sandboxed program, back to DHCP).
- The DHCP address now comes about 0.6 s later (the two probes).

## v0.42.0 — 2026-10-23

### Network, step N7: servers, loopback, network rights for sandboxed programs
- **Servers:** `listen port` on a netd connection; every accepted connection arrives at the server as a message
  `accepted a.b.c.d:port to port N` with a new channel – that connection's socket. TCP got its server side (SYN →
  SYN+ACK → open; repeated SYN, wrong ACK, resends 1/2/4 s, half-open connections dropped, data on the handshake
  ACK kept). Up to 4 connections per listener in the handshake.
- **New `httpd`:** a minimal web server whose page comes from stdin – `nofiles --listen httpd 8080 < /index.html`
  serves without any file access.
- **Loopback:** connections and pings to 127.0.0.1 or to DeSoOS's own address stay inside netd (a queue back into
  the receive path; 127.x never accepted from the cable). Client and server inside one machine work; ping to
  ourselves is answered.
- **From the host:** `run-qemu.sh` forwards the host's 127.0.0.1:18080 to port 8080 in DeSoOS (`HOSTFWD`), so
  `curl http://127.0.0.1:18080/` on the host reaches `httpd 8080`.
- **Network rights:** init can hand out a *narrowed* service channel (`svc_narrow("net")` / `"net listen"`) that
  only opens network connections – no other services, no administrator requests, never wider than its parent.
  The shell uses it for **`nofiles --net`** (connections) and **`nofiles --listen`** (plus servers). init tells
  netd each connection's rights (`net0 admin listen` / `net0 client [listen]`); netd refuses `listen` without the
  listen right and `dns` / `renew` without admin.
- Fixed while testing: a request arriving together with the handshake ACK (QEMU's port forwarding sends them
  back to back) was taken for data of a program that is gone and the connection was reset.
- **Tests:** tcptest 67 checks (+ the server side). nettest 85 checks: narrowed rights (no listen, no DNS change,
  no other service, no widening), listen + loopback to 127.0.0.1 and to our own address with 200 KiB and 100 KiB
  both ways, the close seen by the server, a refused port, ping to ourselves, and a sandboxed `httpd` reached over
  loopback and from the host (`tests/http-stub.py /connect?port=58082` – the host connects through QEMU's
  forwarding into DeSoOS; `tests/test.sh` forwards 127.0.0.1:58082 to port 8081).

## v0.41.1 — 2026-10-23

### Fix: a rare deadlock between the zombie-list lock and TLB shootdown
- Found on TCG (about 1 run in 3–4; the self-tests hung, the watchdog showed CPU 0 waiting for a TLB shootdown
  acknowledgement from CPUs 1 and 3, which spun with interrupts disabled in `on_exit`). A process handing its
  orphans to init freed heap memory while holding init's zombie-list lock; the heap shrank and sent a TLB
  shootdown; the orphans exiting at that moment waited for the same lock with IF = 0 – and the zombie-list lock
  (`ChildList`, a small lock of its own) was the only IF = 0 wait loop that did not acknowledge shootdowns. Both
  sides waited forever.
- `ChildList::lock` now calls `tlb::poll_from_wait()` in its spin loop, like every other lock; `on_exit` frees the
  handed-over vector after releasing the lock. All other spin loops in the kernel were checked: they either poll
  or are bounded.
- **TLB TEST 6/6** (new): 3 CPUs spin on a zombie-list lock with IF = 0 while its holder sends a shootdown – it must
  be acknowledged from their spin loop. Without the fix the test hangs exactly like the original
  ("waits for shootdown ack from CPU mask 0b1110").

## v0.41.0 — 2026-10-22

### Network, step N6: TCP and fetch
- **`fetch http://host[:port]/path`** (new): HTTP/1.0 download through netd's TCP – to the console or with `-o` to a
  file, `-v` shows the headers; a summary with the speed; exit codes for no connection, a cut page, an HTTP error.
  `https://` is refused (needs TLS).
- **TCP client** (`user/lib/tcp.rs`, a pure state machine like DHCP): handshake with MSS, 8 KiB send and receive
  rings, peer window + congestion window (slow start, congestion avoidance, fast retransmit), retransmission timer
  from the measured RTT (200 ms – 60 s, doubled per loss), zero-window probes, in-order receiving with trimming of
  overlaps, all closing paths with TIME-WAIT. Segments are checked: outside the window dropped with an ACK, RST only
  with the exact sequence number (else a challenge ACK, RFC 5961), SYN on an open connection likewise, ACKs for
  unsent data dropped. Random initial sequence numbers and ports; a RST for segments to no connection.
- **Sockets:** `tcp host port` on a netd connection turns it into the socket – messages are data both ways, closing
  it closes the connection, the end of the peer's data arrives as `EPIPE`. Flow control both ways (netd reads from
  the program only when a message fits; a slow reader closes the TCP window). A program that leaves mid-download
  gets its connection reset and freed. 8 connections at once; `ifconfig` lists them with their state and RTT.
- **Tests:** NET TEST now 6 parts – new 4/6 **`/bin/tcptest`** (57 checks against a simulated peer and clock,
  20 000 random segments). **`tests/http-stub.py`** – an HTTP server started by `tests/test.sh` (the guest
  connects to 10.0.2.2:58080). nettest 61 checks (+ TCP: a page, 1 MiB with a byte pattern, two slow downloads at
  once, a page cut short, a server reset, a closed port, an unreachable host, an unknown name, leaving
  mid-download, `fetch` to a file / 404 / cut page / https).
- NOBKL TEST 10/10 (`famtest`): the check that init reaped all 200 orphans waited a fixed 200 ms for them to finish;
  on a busy host one was still alive (KVM: "199 orphans reaped"). famtest now waits until no other famtest process
  is left (at most 10 s).
- The test HTTP server builds its 1 MiB page only when first asked (building it at start competed with the booting
  guest for the host CPU and made the TIME TEST fail on a 2-core machine).

## v0.40.0 — 2026-10-21

### Network, step N5: names (DNS) and many programs at once
- **`ping example.com`**, new **`host <name>`**: netd resolves names with the DNS server from DHCP (QEMU: 10.0.2.3)
  – `router.desoos is 10.0.2.2 (DNS 10.0.2.2:53530, 2 ms)`, then `(cached)`. CNAME chains, up to 4 addresses,
  "no such name", "has no IPv4 address", server errors.
- **Cache:** 16 names, the server's TTL (at most 1 h), "no such name" 30 s, TTL 0 not kept.
- **Answers are untrusted:** random query id and port, sender must be our server, our question must be in the
  answer, names decoded with only backward compression pointers (no loops), at most 253 characters, CNAME chain at
  most 8; a forged answer with a wrong id is ignored and counted, the real one still accepted.
- **netd no longer waits inside a request:** each connection has its own operation (ping, arp, resolve, renew)
  with timers, advanced by the event loop; answers to programs never block netd; a program that leaves mid-ping
  is forgotten. Two pings at once take 3 s instead of 6; `status` answers during a ping.
- `ifconfig dns <a.b.c.d[:port] | auto>`; `ifconfig` shows DNS counters, cached names and connected programs.
- **Tests:** NET TEST now 5 parts – new 3/5 **`/bin/dnstest`** (41 checks: names, query bytes, valid answers, 19
  malicious answers – pointer to itself, forward pointer, name over 253 through pointers, CNAME chain of 9,
  record past the end, wrong question, truncated... – cache, 20 000 mutations). **`tests/dns-stub.py`**: a small
  DNS server started by `tests/test.sh` on the host (reached by the guest as 10.0.2.2:53530) with 13 kinds of
  answers under `.desoos`, so the test needs no internet. nettest: 46 checks (+ DNS, ping by name, concurrency).

## v0.39.0 — 2026-10-20

### Network, step N4: UDP and DHCP
- netd gets its address from the network: **DHCP client** for the address, subnet, gateway and DNS servers, with
  lease renewal at half the lease (to the server), rebinding at 7/8 (to any server) and giving the address up when
  the lease ends or the server refuses. In QEMU: `net0: address 10.0.2.15/24 from DHCP server 10.0.2.2 in 5 ms,
  gateway 10.0.2.2, DNS 10.0.2.3`. The static 10.0.2.15 is gone; without a lease `ping` and `arp` say "no
  address yet".
- **UDP** parsing and sending (pseudo-header checksum). **DHCP parser** with every option length checked.
- The client is a pure state machine (`user/lib/dhcp.rs`): netd passes the time in and sends what comes out.
  Server answers are untrusted: our transaction id and MAC required, a server identifier in offers, no
  0.x / loopback / multicast / broadcast addresses, only the chosen server believed while requesting and
  renewing, a gateway off the subnet ignored, leases under 30 s stretched, resends at least 60 s apart while
  renewing (a dead server gets fewer than 30 messages per lease).
- `ifconfig`: `IPv4 10.0.2.15/24 from DHCP server 10.0.2.2, lease 24 h (renew in 11 h 59 min)`, gateway and DNS
  line; **`ifconfig renew`** renews the lease now.
- **NET TEST** now 4 parts: 1/4 netparse – 59 checks, + 4 UDP and 13 DHCP malicious cases, DHCP option
  mutations; **2/4 `/bin/dhcptest`** (new) – 54 checks, a simulated day of lease: unusable answers, resends
  1–16 s, renewal, rebinding with another server, lease end, NAK, changed address, odd leases; 3/4 nettest – 24
  checks, + DHCP lease from QEMU (address, /24, gateway, DNS, 24 h), renewal, address back after a netd restart;
  4/4 card and memory returned.

## v0.38.0 — 2026-10-20

### Network, step N3: ARP, IPv4 and ping
- **`ping <ip> [count]`** – ICMP echo through netd, one request per second, each answer printed as it comes
  (`64 bytes from 10.0.2.2: seq=1 ttl=255 time<1 ms`), then sent / received / loss and min/avg/max. Exit code 0 with
  at least one answer, 2 with none.
- netd has an IPv4 address (static 10.0.2.15/24, gateway 10.0.2.2 until DHCP), an ARP cache (16 entries, 60 s),
  answers ARP requests and pings for its address, and picks the next hop (destination on the subnet, else the
  gateway). An unknown host: "host unreachable (no ARP answer)". `arping` now asks from our address.
- **Packet parsers** in `user/lib/netproto.rs`: pure code without allocation or panics; checksums, lengths checked
  against the frame, Ethernet padding removed, fragments refused. Malformed frames are dropped and counted.
- `ifconfig`: IPv4 line, answered ARP requests and pings, malformed packets, ARP cache size.
- **NET TEST** now 3 parts: 1/3 `/bin/netparse` – 36 checks, 20 malicious frames refused with the right error,
  20 000 mutations (no panic, sizes consistent); 2/3 nettest – 17 checks, adds address 10.0.2.15, `ping 10.0.2.2`
  3 of 3 answered, unreachable host, bad address refused, 0 malformed packets; 3/3 card and memory returned.

## v0.37.0 — 2026-10-20

### Network, step N2: the card driver in user space
- **`/bin/netd`** – one service per network card (`net0`, `net1`), started by init, which now finds cards by PCI
  class (Ethernet controller, 020000) like USB controllers. netd supports the Intel 8254x / 82574 family with legacy
  descriptors (QEMU's e1000e and e1000); any other card (e.g. the test laptop's Realtek) prints "no driver yet" and
  exits with code 78 – init shows the service as **"no driver"** and does not restart it.
- Driver: reset, MAC (RA[0], EEPROM fallback), one 136 KiB DMA buffer with 32 receive and 32 transmit descriptors
  and 2 KiB buffers, MSI bound before the card may use DMA, receive / transmit enabled, link up. Received frames are
  counted by type (ARP, IPv4, IPv6, other) and dropped – no protocol stack yet. A 1 s timeout re-checks the ring in
  case an interrupt is lost (counted separately; 0 in practice).
- The first real frames: on request netd sends an **ARP probe** (from 0.0.0.0) and waits for the answer – in QEMU
  the virtual router 10.0.2.2 replies `is-at 52:55:0a:00:02:02` within a millisecond.
- New programs: **`ifconfig`** (card, MAC, link and speed, counters for every `netN`) and **`arping <ip>`**.
- QEMU: `run-qemu.sh` and `tests/test.sh` add the card explicitly (`-netdev user -device e1000e`, MAC
  52:54:00:12:34:56) at the same PCI slot QEMU's default card used (00:02.0), so other devices keep their addresses.
- **NET TEST** (new suite, 29 in total): `init test /bin/nettest` – init found the card and started net0, QEMU MAC,
  link up, ARP to 10.0.2.2 answered, an unused address gets no reply, counters and interrupts, no receive errors;
  netd killed → restarted by init → answers again from zero. Afterwards the kernel checks the card is free, bus
  mastering off, the MSI vector and all DMA frames returned.

## v0.36.2 — 2026-10-19

### Permissions (DCP), step 3: the `dcp` command, limited view, audit log – stage closed
- **DCP** (DeSoOS Capability Permissions) is now the name of the permission model and of its single command.
  `secinfo` and `caps` are removed (the shell suggests `dcp` when you type them):
  - `dcp` – every visible process: `DEVICES` (`DEVICE_CLAIM`, or the claimed device), `SYSTEM` (`SYS_POWER`,
    `INPUT_SEND`, `DISK_ATTACH`), `FILES` (`all` / `none`);
  - `dcp inspect <pid>` – every capability: slot, DCP name, rights, what it is for, and the parent's name;
  - `dcp audit` – the last 64 refusals with time, program, call and argument (the path for sandbox refusals) and the
    reason: `no files (sandbox)`, `capability has no WRITE right` (read / write on a handle without the right),
    `permission (EACCES)`.
- DCP names on screen: kinds `CONSOLE`, `FILE`, `PIPE`, `IPC`, `MEM_SHARE`, `DEVICE_CLAIM`, `DEVICE_CONTROL`,
  `DEVICE_IRQ`, `SYS_POWER`, `INPUT_SEND`, `DISK_ATTACH`; rights `READ`, `WRITE`, `SEND`, `RECEIVE`, `MAP_READ`,
  `MAP_WRITE`, `COPY`, `SHARE`. Nothing changes underneath.
- **Who sees what:** a process sees itself and its descendants (and audit entries of itself and its children);
  only a holder of `SYS_POWER` (the shell) – and the kernel's emergency shell – sees every process.
- Audit: a fixed ring of 64 entries under a leaf spinlock, written only on the error path of a syscall.
- Tests: handletest (IPC TEST 1/5, 34 checks) – missing pid, an exited process, a child without `SYS_POWER` cannot
  inspect its parent, the parent inspects a child that dup/closes handles on another CPU as fast as it can (every
  view well-formed). sandtest (FILE TEST 7/7, 13 checks) – the child's 11 sandbox refusals, the refused path and the
  write without `WRITE` appear in `dcp audit`.
- `kernel/user/caps.rs` became `kernel/user/dcp.rs`.
- `dcp inspect`: slots 0, 1, 2 are labelled as the program's input, output and error output (`input (keyboard)`,
  `output (screen)`, `errors (screen)`; with a redirection e.g. `output: an open file`) – only when they hold a console,
  file or pipe (a service may keep e.g. an interrupt in slot 0).
- `dcp inspect`: channels and pipes show **who holds the other end** – `channel to usbd (10)`, `channel to itself
  (slot 9), sh (11)`, `pipe (write end) to cat (12)`, or `other end held by no program (the kernel, closed, or in a
  message)`. Each published summary of a channel / pipe end carries the object's identity (from its address) and
  the side; `dcp` matches identities across processes – still without touching anyone's handles.
  handletest: 37 checks (pipe and channel peers, a closed peer).

## v0.36.1 — 2026-10-18

### Permissions (DCP), step 2: file sandbox
- `spawn` / `spawn_ex` flag **`SPAWN_NO_FILES`**: the process gets no file system access by path. `open` (every
  mode), `stat`, `readdir`, `mkdir`, `unlink`, `chdir`, `spawn` and `spawn_ex` give `EACCES`. The check is in one
  place, before the call is decoded (`is_path_call`), so no path parsing or VFS code runs for a sandboxed caller.
  File handles it was given keep working with exactly their rights. Inherited by every child, never cleared.
- Shell: `nofiles <program> [args]` – `nofiles cat < notes.txt` prints the file (the shell opens it and passes the
  handle), `nofiles cat notes.txt` gets "permission denied", `nofiles ls /` too. A sandboxed program gets only its
  stdio (no service channel).
- `secinfo` / `caps`: FILES `none` for sandboxed processes, and the number of refused path calls.
- `sysfuzz`: every other child runs in the sandbox with one file handle – random path calls must all be refused.
- FILE TEST 7/7: `/bin/sandtest` – the sandboxed child tries 11 path calls (every open mode, relative path, stat,
  readdir, mkdir, unlink, chdir, spawn, spawn_ex), uses the read-only handle it was given (read OK, write EBADF,
  no rights added), checks that pipes / channels / getcwd still work and that `caps` shows `files: none`; the parent
  checks nothing changed on disk, unknown spawn flags give EINVAL, and an unsandboxed child still reads files.

## v0.36.0 — 2026-10-18

### Permissions (DCP), step 1: seeing the capabilities
DeSoOS has no users, groups or `rwx` bits – a process may do exactly what its handles allow (rights per handle,
reduce-only, enforced in every syscall – in place since channels and devices). Until now nobody could see another
process's handles. Before networking the model gets a view, then a file sandbox (the only gap: files are still
opened by path, without a handle).
- `secinfo` – one line per process: handle count, hardware (`hw-root` / N devices), system powers
  (`sysctl`, `input`, `blk`), file access (`all` for now).
- `caps <pid>` – every handle: slot, kind, rights (`read write send recv map-r map-w dup transfer`) and a detail
  (PCI device and class, MSI vector, shared memory size / DMA).
- How: a process changes its handle table without locks, so other CPUs must never touch its handles. The table is
  now a type (`FdTable`) whose every change also publishes a 64-bit summary of the slot in an atomic (kind, rights,
  detail); `caps` reads only those, under the scheduler lock (a process is freed only after its task is removed
  under that lock). One atomic store per handle change; no lock on the hot path.
- handletest (IPC TEST 1/5): 6 new checks – the kernel's view of its own table (via `caps <pid>`) shows the same
  kinds and reduced rights, and a closed handle disappears from it (29 checks).

## v0.35.5 — 2026-10-18

### Clock gaps: is it the USB BIOS handoff?
- Test laptop, v0.35.4: again 4 gaps, all during boot – from 362 ms (17.2 ms, 1 other interrupt), **from 379 ms
  (40.2 ms, 0 other interrupts, not probed)**, 1241 ms (2.5 ms) and 1836 ms (2.1 ms); none during the stress.
  The probe NMI did not get in during the 40 ms gap – NMIs are held back only while CPU 0 is already in an NMI or in
  firmware System Management Mode, and an SMI stops all CPUs. Together with v0.35.3 (the NMI landed right at an MSI
  stub, i.e. right after both were held back) this points to the firmware stopping the machine (SMI) for ~40 ms.
- The prime suspect is the xHCI handoff from the BIOS (usbd starts ~330 ms after boot in QEMU): firmware commonly
  spends tens of ms in SMM tearing down legacy USB emulation. usbd now measures it: `lsusb -v` prints the
  controller line with `BIOS: handed over (from X ms, Y ms; reset Z ms)` – uptime when the handoff started, its
  length, and the halt + reset time.
- **Result on the test laptop:** it has three xHCI controllers, one `usbd` each, started together. Handoffs:
  usb0 not BIOS-owned (reset 33 ms from 353 ms), usb1 handed over from 354 ms (73 ms), usb2 from 387 ms (42 ms).
  Clock gaps: from **354 ms (33.3 ms)** and from **387 ms (40.1 ms)** – starting exactly with the handoffs. The
  second gap was probed: CPU 0 in `user_irq` ← `msi::dispatch` ← `exception_dispatch` ← `isr_common`, i.e. the NMI
  landed in the MSI handler that was running when the firmware froze the machine (v0.35.3: at the MSI stub
  entry). Conclusion: firmware SMI during the xHCI BIOS→OS handoff; nothing to fix in the kernel (the ticks are
  caught up from the HPET, and Linux pays the same at boot). Documented in README and ARCHITECTURE; the
  diagnostics stay (they cost one counter per interrupt on CPU 0).
- limtest: every spawn right after a limit check (process bomb, memory hog) is retried for up to 2 s on `EAGAIN` /
  `ENOMEM` – the killed process's slot and frames are released asynchronously by the idle reaper, so under KVM the
  helper spawn sometimes came too early (`spawn filler: -12`).

## v0.35.4 — 2026-10-18

### Clock-gap probe: crash fix and deeper stack
- **Bug in v0.35.3:** the probe NMI could catch CPU 0 at system call entry – kernel code still running on the
  user's stack pointer – and reading that stack faulted in the NMI handler (kernel panic; seen once in QEMU in the
  NOBKL test). The stack is now scanned only when RSP lies inside the current task's kernel stack (below TSS.RSP0).
- The scan covers up to 16 KiB from RSP towards the stack top, not just the page of RSP (v0.35.3 on the test laptop
  caught a 40.8 ms gap with `IF=0` but found no return addresses in that page).
- `cpus`: `clock gap N: from X ms, Y us, K other interrupts, CPU 0 at 0x… (user|kernel) IF=… stack: …`. The uptime
  is when the gap began (ticks for the gap are added after it is recorded). **K** = other interrupts CPU 0 took during
  the gap (counted at interrupt entry): K > 0 means CPU 0 was running with interrupts enabled and only the PIT
  interrupt was missing; K = 0 means it was stuck with interrupts disabled or stopped by firmware (SMI).
- v0.35.3 caught the 40.8 ms gap at the very first instruction of an MSI interrupt stub (`msi_1`) – CPU 0 was taking a
  device interrupt right then, so it was probably not stuck with interrupts disabled; K tells for sure.
- Test laptop, v0.35.3: all 4 long gaps are during boot (from 354, 378, 1240 and 1867 ms; 24.7 ms, 40.8 ms, 2.2 ms,
  2.1 ms), none during the 60 s stress – the 40.8 ms one with CPU 0 running with interrupts disabled.

## v0.35.3 — 2026-10-18

### Diagnostics: long gaps between clock interrupts
- On real hardware CPU 0 sometimes misses PIT interrupts for up to ~40 ms (time is caught up from the HPET, but
  the cause was unknown). Now another CPU watches the age of the last PIT interrupt from its own timer tick;
  after 6 ms it sends an NMI to CPU 0 (delivered even with interrupts disabled). The NMI handler records where
  CPU 0 was: RIP, IF and kernel-code addresses found on its stack.
- `cpus`: up to 8 lines `clock gap N: at X ms, Y us, CPU 0 at 0x… IF=… stack: 0x… …` (uptime at the end of the gap,
  length, location). Resolve the addresses with `addr2line -e build/kernel.elf <address>` – same build only.
- LOCK TEST 6/6 also checks that the 10 s stopped-clock test triggers the gap probe.
- limtest: after the process bomb, spawn is retried for up to 2 s – the last process slots are freed
  asynchronously (idle reaper), so an immediate `EAGAIN` was a rare false failure.

## v0.35.2 — 2026-10-17

### Security, step 3: limits – stage closed
- **Processes:** at most 1024 (live + not yet reaped). Above 960, `spawn` gets `EAGAIN`; the last 64 slots are reserved
  for init and its direct children (shell, services) – after a fork bomb the shell can still run `ps` / `kill`,
  and init can still restart a service.
- **Kernel-only memory reserve:** 1/16 of RAM (16–256 MiB; the test laptop with 16 GB → 256 MiB, QEMU 512 MiB → 32 MiB).
  Process pages, their page tables and shared memory – only above the reserve (`alloc_frame_user`, lock-free
  check). A memory hog dies (missing page), `shm_create` gets `ENOMEM`, the kernel still has memory to work with.
- **IPC buffers on the kernel heap:** channel queues and pipe data together at most 16 MiB (`kbuf`). Previously a few
  processes could fill the heap (64 MiB) with queues and the kernel crashed on the next allocation. Over budget:
  `chan_send` and pipe writes – `ENOMEM` (the message comes back, nothing is lost).
- **ramfs:** files (also on the heap) at most 24 MiB – beyond that `ENOSPC`. **Bug found along the way:** `seek` to
  a huge position + writing 1 byte made the kernel allocate a gigantic buffer – a kernel panic from any program. Now
  `ENOSPC`. File sizes are changed via `try_reserve` (out of memory = error, not panic).
- `cpus`: line `limits: N of 1024 processes, kernel memory reserve X MiB (… refused), IPC buffers … ramfs …`.
- **Test:** FILE TEST 6/6 – `/bin/limtest` (17 checks): fork bomb until `EAGAIN` (959 processes in QEMU), then
  things work again; `shm_create(16 MiB)` until `ENOMEM`; memory hog killed; ramfs until `ENOSPC` + write at 1 TiB →
  `ENOSPC`; channel queues (with a helper) until `ENOMEM`, a pipe meanwhile – `ENOMEM`, works after closing. The kernel
  checks that processes, the IPC budget, ramfs and frames came back, and that an ordinary program runs.
- **Test laptop (16 threads, v0.35.2):** compare mode **600 637** (v0.34.3: 599 726), max6 **593 350** (593 119) –
  the limits cost nothing; `limits: 6 of 1024 processes, kernel memory reserve 256 MiB (0 user frame(s) refused), IPC buffers 0 of
  16384 KiB (0 refused), ramfs 1287 of 24576 KiB` – normal operation doesn't touch any limit. pass=1.
- USB TEST: the final frame check of the whole suite accounts for heap growth (like stress and the new tests) – on the
  developer's machine (KVM) once "frames leaked (111927 -> 111913)", even though all 7 USB tests, each with its own check,
  passed; after the big tests (ramfs, queues) the heap can be fragmented and grows at the end. The line `[USB TEST] frames after the suite:
  … (heap +N pages)` shows by how much.
- QEMU 28/28.

## v0.35.1 — 2026-10-17

### Security, step 2: no handle cycles in channels
- **Bug (known gap, also pointed out by an external code review and ChatGPT):** a process could put the end of channel A
  into the queue of channel B, and the end of B into the queue of A, then close the remaining handles. The channels held
  each other – nobody would ever receive them, and the kernel memory never came back. A single program could eat memory
  this way in a loop.
- **Rule:** a channel end whose queue holds a message carrying another channel end cannot itself travel in a
  message – `chan_send` returns `EBUSY`, the handle stays with the sender. Once that message is received, the end may
  travel again. A cycle is impossible: the last insertion that would close it always hits this rule. The check and the
  insertion happen together under a single `chan-xfer` lock – only messages with channel ends take it, ordinary messages
  are unchanged (same IPC performance). Services (usbd, connect-by-name via init) work as before.
- **Test:** IPC TEST 3/5 – xfertest 43 checks (was 32): cycles with 2 and 3 channels rejected, ordinary messages
  go through, after receiving the end travels again, an acyclic chain is allowed; the kernel counts live channels – none
  remain after the test. Verified: without the rule the test fails (check 34).
- QEMU 28/28.

## v0.35.0 — 2026-10-17

### Security, step 1: syscall audit + fuzzer
- **Audit:** reviewed all system calls for arithmetic on process-supplied numbers (lengths, addresses,
  counters – like the `mmap` bug from v0.34.2): copying from / to a process (`user_range_ok` with `checked_add`, every length
  bounded: MAX_IO, 255 B paths, 4 KiB arguments, MSG_MAX, list limits), `sleep` (up to 1 h), `seek`, `wait_many`
  (long timeout = no timeout), `dup2`, shared memory, service calls (`dev_map`, `blk_attach`,
  `input_inject`), the ELF parser and loader. **No new bugs found** – the previous one was the only one of its kind.
- **Fuzzer `/bin/sysfuzz`** (FILE TEST 5/5):
  - 32 children without any handles, each making up to 3000 random calls with extreme arguments (0, −1, 2^64−1, kernel
    addresses, near-overflows, a real buffer with a wrong length, random handles; real objects at the start:
    a pipe, channels, shared memory, a file), 8 at a time on several CPUs; a child that gets stuck (sleep, wait_many, recv)
    is killed – this also tests cleaning up a process in the middle of a syscall;
  - 300 corrupted ELF files (copies of `/bin/hello` with randomly changed bytes, mostly in headers, sometimes truncated)
    – written to a file and `spawn`ed: a process can run any file, so the loader is also program input;
  - skipped: `exit`, `spawn` (fork bomb – step 3, limits), `kill` (could kill the parent or init);
  - test: the kernel neither crashes nor hangs, frames come back, junk from random paths is removed by the kernel.
- One-off long run (256 children × 4000 calls ≈ 1 M, 2000 ELF files): the kernel survived, 0 leaks.
- QEMU 28/28.

## v0.34.3 — 2026-10-16

### Stress measures itself less
- The `stress-spin` tasks (spinlock correctness test: 16 tasks increment a shared counter, at the end the sum must
  match) did 500 operations per round – on the test laptop (16 threads) 68,7 M waits, **7,9% CPU spent just spinning** on the
  `stress-counter` lock. Now 50 per round: still millions of contended operations, the lost-increment test stays, but CPU
  goes to the real work (scripts, processes, IPC).
- **Test laptop (v0.34.3):** compare mode **599 726 scripts** (v0.34.1: 535 827, +11,9%), full load (max6)
  **593 119** (533 725, +11,1%); idle 5%, ping-pong 4,5 µs, pass=1; `stress-counter` 7,9% → 0,0% CPU; background USB stick
  73,7 MB/s in compare mode (was 26 MB/s). Still max6 ≈ compare; most expensive now: `spawn` (ELF loading)
  ~9% CPU, heap 0,6–1,0%. Clock: still 45–51 lost PIT ticks and gaps of up to 40 ms – next step.
- **Logs in the `logs/` folder:** `logs/test.log` (tests/test.sh), `logs/stress-qemu.log` (tests/stress-qemu.sh),
  `logs/build-usb.log` (make-usb.sh). The old `test.log`, `stress-qemu.log`, `build-usb.log` in the root folder can be deleted.
- **Script counts from v0.34.3 on are higher due to the test change alone** – compare with v0.34.2 only with this caveat.
- QEMU 28/28.

## v0.34.2 — 2026-10-16

### Security fixes (from an external code review)
- **`mmap` / `munmap` with a length close to 2^64 crashed the kernel.** Rounding up to a page (`page_up`) overflowed
  before the limit check, and the kernel is built with overflow checks – so any program could PANIC the whole
  system with a single `mmap(u64::MAX)` (verified: the old version fails in MemTest). Now the limit first,
  then rounding; `munmap` rounds without overflow → `ENOMEM` / `EINVAL`. FILE TEST 4/4: memtest 25
  checks (was 23).
- **Race between `chan_send` and the receiver closing.** The sender checked "other side closed" before taking the queue lock;
  when the receiver closed at exactly that moment, the message (with handles inside) landed in a dead queue, and
  `send` returned success. Now there is a second check under the queue lock – the sender gets `EPIPE` and the handles come back.
- **`readkey` without permission checks.** It read the keyboard for any process. Now only when handle 0 is the
  console with the READ right (like `read(0)`); otherwise `EBADF`. As a side effect, a process with a file / pipe as input no
  longer steals keystrokes from the shell. IPC TEST 1/5: handletest checks this in a child with a file on handle 0.
- Known gap unchanged: a handle cycle through the queues of several channels stays in memory (described in the roadmap).
- QEMU 28/28.

## v0.34.1 — 2026-10-15

### Test-laptop results for v0.34.0 + small report fix
- **Test laptop A/B (16 CPUs, stress 60 s):**

  | Spin window | Scripts | Idle | Ping-pong | Wake-ups while spinning (without IPI) | Halts (`hlt`) |
  |---|---|---|---|---|---|
  | adaptive up to 200 µs (default) | 535 827 | 7% | 4,35 µs | 831 103 (632 102) | 42 817 |
  | fixed 200 µs | 535 300 | 3% | 4,45 µs | 819 500 (623 851) | 27 504 |
  | fixed 50 µs (like v0.33.0) | 534 027 | 3% | 4,4 µs | 862 796 (655 029) | 58 382 |
  | fixed 20 µs | 536 961 | 2% | 4,35 µs | 739 641 (546 652) | 83 748 |

  All within noise (~0,5%) – a window length between 20 and 200 µs makes no difference. **Adaptive stays**:
  just as fast, and an idle system doesn't spin (battery). Wake-up without IPI works: ~75% of wake-ups without an interrupt,
  ping-pong 5,0 µs (v0.33.0) → 4,35 µs. Average window under load 85 µs.
- **Test laptop, full load (`DESOOS_STRESS_POOL=6`, 96 processes): 533 725 scripts + 266 863 primes** – a record
  (v0.22.0: 528 869, +0,9%), idle 2%, ping-pong 4,45 µs, background USB stick 26 MB/s (764 identical passes), pass=1.
  Scheduler lock: 25,0 M acquisitions, 24% wait, 2,4 s of waiting, longest 121 µs. Full load now yields the same
  as compare mode (535 827) – the limit is now the stress itself: the `stress-counter` counter is 7,9% CPU waiting
  on the spinlock (68,7 M waits), and `spawn` (ELF loading) ~17% of the time.
- The `cpus` report with a fixed window showed "now avg 50 us" (the initial value) instead of the configured one – fixed.

## v0.34.0 — 2026-10-15

### Spinning before `hlt`: self-tuning window + wake-up without an interrupt
- **The spin window adapts per CPU** (like `haltpoll` in Linux): when work arrived within 200 µs of the core going
  to sleep, the window grows ×2 (spinning would have caught it); after longer idleness it shrinks /2, down to 0. Under load
  cores spin up to 200 µs, an idle system not at all – no power wasted on battery.
- **Wake-up without IPI:** a spinning core has a "spinning" flag; the waker just sets its "reschedule" flag, without an
  inter-processor interrupt. The flag ordering (like Dekker's algorithm) guarantees the wake-up isn't lost when the
  core is just finishing spinning and going to sleep.
- Build-time settings: `DESOOS_IDLE_POLL_US` – upper bound of the window (default 200, 0 = no spinning),
  `DESOOS_IDLE_POLL_ADAPT=0` – fixed window (like v0.32.2–v0.33.0 with 50 µs). In [RESULT] `idlepoll=a200` (adaptive) or
  `idlepoll=50` (fixed).
- Report: `idle: spins before hlt (adaptive up to 200 us, now avg N us): X wake-ups while spinning (Y without IPI),
  Z halts, window A x up / B x down`.
- QEMU 28/28 (1 and 4 CPUs).

## v0.33.0 — 2026-10-15

### ✅ P4 closed + test cleanup
- **P4 (scheduler lock) – summary on the test laptop (16 threads):** waiting on the scheduler lock 18,9 s → ~4,6 s per minute,
  longest wait < 100 µs; stress (compare mode) **432 210 → 534 072 (+23,6%)** – mainly thanks to spinning
  before `hlt` (v0.32.2), which came out of hunting for the regression after steps 0–c.
- **Tests in a separate `tests/` folder:** `tests/test.sh`, `tests/stress-qemu.sh`, `tests/mkfat32.py`,
  `tests/qemu-hotplug.py` (previously in the root directory). They work from any location (`tests/test.sh`,
  `ACCEL=kvm tests/test.sh`, `SMP=8 tests/stress-qemu.sh`); logs stay in the root directory as before. Kernel self-test
  code only in the `--selftest` build – the kernel on the USB stick doesn't contain it.
- `build.sh` no longer prints the spinning-before-`hlt` line when it's the default (50 µs).

## v0.32.2 — 2026-10-15

### Hypothesis: waking a sleeping core – spinning before `hlt`
- **A/B on the test laptop (16 threads; back to back, same USB stick):** v0.29.0 **434 178**, v0.32.1 **412 946 (−4,9%)** – the
  regression is real. NOT from the lock: longest wait on the scheduler lock 65 µs (0 waits > 100 µs, in an interrupt
  19 µs), lost ticks 70 (v0.29.0: 56), `spawn` / `exit` / `wait` / `reap` times the same or shorter.
  Only idleness grows: 26% → 28%.
- **KVM 16 CPUs (developer's machine):** v0.29.0 342 392, v0.32.1 **346 764 (+1,3%)**, waiting on the lock 18,9 → 4,4 s,
  IPC tasks +14% – no regression on the virtual machine.
- Hypothesis: on real hardware `hlt` puts the core into a deeper sleep (AMD: C1 → CC6) and wake-up takes tens of µs.
  After P4 the cores spin less on the lock and sleep more often, and every handoff of a task to a sleeping core
  lengthens the spawn → script → wait chain.
- **Test:** an idle CPU spins for `DESOOS_IDLE_POLL_US` µs (default 50) before `hlt` – the wake-up (IPI) hits a
  running core (like `haltpoll` in Linux). `DESOOS_IDLE_POLL_US=0` = as before. Report: `idle: spins N us
  before hlt: X wake-ups while spinning, Y halts`; in [RESULT] `idlepoll=N`.
- ✅ **Test laptop – hypothesis confirmed (A/B, same build, only the variable changed):**

  | | `idlepoll=0` | **`idlepoll=50`** |
  |---|---|---|
  | scripts (compare) | 412 315 | **534 072 (+29,5%)** |
  | idle | 32% | **7%** |
  | IPC tasks | 6 247 | **8 535 (+37%)** |
  | ping-pong / channel | 5,6 µs / 662 MB/s | **5,0 µs / 1001 MB/s** |
  | USB stick during stress | 48 MB/s | **68 MB/s** |

  Wake-ups while spinning: 742 747 (`hlt` entries: 53 441). **Test-laptop record in compare mode** – 23%
  more than v0.29.0 (434 178), more than the previous full-load record (max6 528 869). Longest
  wait on the scheduler lock 83 µs. Conclusion: before P4 the cores "accidentally" didn't sleep, because they spun on the
  lock; after P4 they fell asleep and every task handoff waited for a core to wake up.

## v0.32.1 — 2026-10-15

### Diagnostics: why stress drops even though the scheduler lock stopped being a bottleneck
- **Test laptop (16 threads), v0.32.0 (P4.c):** waiting on the scheduler lock **3,7 s** (v0.31.1: 11,1 s; v0.29.0: 18,9 s – **−80%**),
  32% of acquisitions wait (was 41%), lock held ~10,1 s (15,4 s); `on_cpu`: 430 waits per 9,1 M switches (0,5 ms).
  KVM 8 CPUs: waiting 1083 → 333 ms, holding 7,0 → 4,0 s.
- **But stress on the test laptop drops with every P4 version:** 432 210 → 423 575 → 416 610 → 409 018 (−5%), idle grows
  (26 → 32%) and so does the number of lost timer interrupts on CPU 0 (44 → 379).
- New `cpus` report lines to find the cause:
  - `scheduler lock: longest wait X us (location), N waits over 100 us, longest wait in an interrupt Y us`,
  - `clock: …, longest gap between timer interrupts X us, N gaps over 2 ms` (CPU 0).
- A/B comparison with v0.29.0 (code from `~/Pulpit/DeSoOS-github`) on the same USB stick, back to back.

## v0.32.0 — 2026-10-14

### P4.c: task switching outside the scheduler lock
- **The scheduler lock is released before the switch.** Only choosing the next task, states and queues remain
  under it; FPU save / restore, address-space change (CR3), the stack and the switch itself now happen without it
  (test laptop (16 threads), v0.31.1: switching is 36% of lock hold time – 5,6 s per minute, 624 ns per switch).
- **`on_cpu` flag** in the task (like in Linux): set when a CPU picks the task, cleared by the CPU leaving
  it – right after the switch, once registers and FPU are saved. A CPU that picked a task still
  leaving another CPU (woken just before that CPU's switch) waits for the flag to clear; reaping doesn't
  free a task with the flag set. Wake-up unchanged – state and queues stay under the lock, so sleep and wake-up can't
  miss each other.
- End of the "lock carried across the switch" (it was released by the next task, including a new one – in
  `sched_new_task_start`): guards taken before the switch release nothing after the task returns.
- `cpus` report: `scheduler: N task switches outside the lock, M waited for a task still leaving another CPU`.
- SMP test 7/7: 4 pairs of tasks on different CPUs wake each other in a loop (lost wake-up = waiting until the
  1 s deadline = FAIL), alongside hundreds of short tasks finish and get reaped. Without waiting on `on_cpu` the kernel crashes
  immediately (verified). QEMU 28/28 (1 and 4 CPUs).
- Test laptop, v0.31.1 (P4.b): scheduler lock acquisitions 39,6 → 27,2 M (−31%), waiting 14,3 → 11,1 s; stress
  416 610 – no gain (writing to the task table lengthened `spawn_in` and `reap` under the scheduler lock).

## v0.31.1 — 2026-10-14

### SMP test 6/6 fix
- Under KVM the test aborted with "too little churn: 16 processes": it considered a process alive as long as its task
  was on the list (`task_exists`), and finished tasks are only reaped by `spawn` or the idle loop – which didn't run
  while the CPUs were busy with readers. Now "alive" = has a process that hasn't exited (`with_process`). A test bug, not a kernel bug.
- KVM 8 CPUs (v0.31.0): scheduler lock acquisitions 16,2 → **11,5 M (−29%)**, `with_process` disappeared from the list
  of call sites; task table: 4,9 M reads + 2,0 M writes, 7 ms of waiting. Task switching is **43%** of
  scheduler lock hold time (3,0 s out of 7,0 s, 775 ns per switch) – that's how much step c can recover.

## v0.31.0 — 2026-10-14

### P4.b: task list under its own lock
- **"Which process has number X" queries no longer queue for the scheduler lock.** The task list (and the number
  buckets) has its own RW lock, "task table": `with_process`, `task_exists`, `children_of`, `for_each_process`
  read it in parallel (test laptop (16 threads), v0.30.0: `with_process` 10,8 M scheduler lock acquisitions per minute, 3,7 s
  of waiting). Writes: adding a task (spawn), removing one (reap) – under both the scheduler lock and this one; changing parents
  (`reparent_with`) – only this one, for writing (excludes `with_process` as before).
- Readers see "exited" through an atomic `dead` mirror; a task has a liveness tag (freed = a different tag).
- Waiting on RW locks now acknowledges TLB shootdowns (table readers wait with interrupts disabled).
- **Measurement for step c:** new line `scheduler lock: task switches under it X ms of Y ms held (Z%)` – how much of the
  scheduler lock hold time is the task switch itself. QEMU (TCG, 4 CPUs): 51%.
- Test: SMP TEST 6/6 – readers on several CPUs query processes while hundreds of processes are being started, exiting
  and freed; a freed task seen by a reader = FAIL. Without the write lock in reap the test detects
  the bug (2 out of 2 attempts). QEMU 28/28 (1 and 4 CPUs).

## v0.30.0 — 2026-10-14

### P4.0: the scheduler lock waits by reading
- **P4 plan (scheduler lock)** written down: `ROADMAP.md` and `ARCHITECTURE.md` ("Scheduler – P4"), with a comparison to
  Linux, Redox, FreeBSD ULE and BFS/MuQSS.
- **First step, the simplest:** a CPU waiting on the scheduler lock executed `compare_exchange` (an atomic
  instruction) on every loop iteration – 15 waiters kept stealing the cache line holding the lock from each other and from
  the holder, so the holder released it more slowly. Now it waits by reading only and tries to acquire only
  when the lock looks free (test-and-test-and-set) – ordinary spinlocks already wait this way. The same in the process
  zombie-list lock and in the TLB shootdown initiator lock.
- **Test laptop (16 threads):** waiting on the scheduler lock **18,9 → 14,3 s (−25%)**; still 41% of acquisitions wait (wait_event 5,4 → 4,0 s,
  with_process 4,9 → 3,7 s, wake_channel 4,2 → 3,4 s). Stress 423 575 (v0.29.0: 432 210 – variance, no gain).
  KVM 8 CPUs unchanged. Conclusion: the lock is HELD too long – next steps P4.b and P4.c.
- QEMU 28/28.

## v0.29.1 — 2026-10-14

### ✅ M20 closed – USB on the test laptop (v0.29.0)
- Boot USB stick (SuperSpeed) before stress: **121 640 KiB/s** (256 KiB buffer), **125 365 KiB/s** (4 KiB buffer,
  like `cat`); during stress **52 140 KiB/s** (v0.28.0: 4 586 KiB/s), 3056 MiB, 1519 identical passes, 0 errors.
- USB keyboard: 37 keypresses, interrupt → character in the kernel avg **275 µs** (min 28, max 695).
- Enumeration: camera 88 ms, USB stick 2 ms, USB 2 hub 201 ms, USB 3 hub 137 ms, keyboard 107 ms, mouse 95 ms.
- Stress compare **432 210** (v0.28.0: 436 488, −1% – 3 GiB read from the USB stick in the background), `pass=1`.
- `df`: `/usb0` 2,0 MiB used (= BOOTX64.EFI, 2,0 MiB), `/usb1` 25 651 MiB of 59 117 MiB.
- A 59 GB USB stick in the USB 3 hub enumerated as high speed (`port 1.1` – the USB 2 part of the hub), works.
- No code changes (documentation only).

## v0.29.0 — 2026-10-14

### M20.h: faster USB stick reads, `df`, measurements – closing M20
- **FAT32 much faster.** Previously every `read` re-read the directories along the path (on the test laptop: 3 × 64 KiB from
  the USB stick before every read of `/usb0/EFI/BOOT/BOOTX64.EFI`), each cluster as a separate request, and `cat` with a
  512 B buffer read the same cluster many times. Now: FAT read in 4 KiB blocks, a cluster cache (directories, file
  tails; write-through), contiguous file clusters in a single read (up to 1 MiB), 64 KiB read-ahead for
  small reads, remembered position in the cluster chain.
- **Pipelined ublk:** a long read sends up to 4 requests at once – usbd takes the next one right after the previous, without waiting
  for the kernel to wake up. Response validation unchanged (id, block count, timeout → quarantine).
- **QEMU (TCG):** reading 4 MiB from the USB stick in usbtest **716 → 70 620 KiB/s**; in the kernel with a 256 KiB buffer 74 369 KiB/s,
  with a 4 KiB buffer (like `cat`) 36 957 KiB/s (was 5 577 before read-ahead).
- **`df` on the USB stick:** free space computed from the FAT (once), not from FSInfo – which can be stale. The test image
  deliberately has a bad FSInfo; the test compares against the real number.
- **INQUIRY up to 4 attempts** (delays 200 / 400 / 600 ms) – on the test laptop once `INQUIRY failed` on port 5.1; the error
  message gives the cause ("no answer", "STALL"…), `stor_retries` counter in the usbd status.
- **Measurements:**
  - device enumeration time (port reset → ready): "ready in N ms" at the end of the device line, in the usbd status
    `enum_avg_ms` / `enum_max_ms`; QEMU: avg 23 ms, max 49 ms;
  - USB keyboard latency: from the xHCI interrupt (timestamp in the kernel handler) to the character in the kernel input queue
    (via usbd); QEMU (`sendkey` from the monitor): avg 535 µs, min 278, max 1337;
  - `[RESULT-USB]` in `test.sh`: `enum_avg_ms enum_max_ms kread_kbs kcat_kbs hid_n hid_avg_us hid_max_us`.
- **Autostress (test laptop):** before stress, the largest file on /usbN is read with a 256 KiB and a 4 KiB buffer (the data must be
  the same, otherwise `pass=0`) – line `usb: … read before the stress`; line `usb keyboard:` (keypresses since boot –
  worth pressing a few keys during the run); a separate `[RESULT-USB]` line.
- Tests: USB TEST 7/7 checks reading DATA.BIN with both buffers byte for byte against the pattern, `df` with a bad FSInfo, and
  the keyboard via `sendkey`. QEMU 28/28 (1 and 4 CPUs).

## v0.28.1 — 2026-10-14

### ✅ M20.g on the test laptop – USB robustness works on hardware
- Autostress: compare **436 488** (v0.27.1: 431 338), `pass=1` – no drop, even though the boot USB stick was read in the background.
- `usb:` line – `/usb0/EFI/BOOT/BOOTX64.EFI` read during stress: **268 MiB, 4586 KiB/s, 134 full
  passes, all identical, 0 errors**.
- USB stick pulled during `cat /usb1/liczby.txt` → `cat: … I/O error`, `usb2 port 1.1: device disconnected`,
  `[USB] sdb: removed, /usb1 unmounted (reads 6318, timeouts 0, protocol errors 0)` – no hang.
- Typing during stress works.
- Note for M20.h: once `usb2 port 5.1: 13fe:6700 SuperSpeed … storage setup failed: INQUIRY failed` (the same
  USB stick worked on `port 1.1` after re-plugging; in v0.27.1 it worked on 5.1) – add an INQUIRY retry.
- No code changes (documentation only).

## v0.28.0 — 2026-10-13

### M20.g: USB robustness
- **A hung USB stick doesn't stop the system.** FAT32 on a USB disk now runs under its own lock (`fs::Locked`,
  the VFS calls it as a `ConcurrentFs` under FS_LOCK held for reading only). Previously every read from `/usbN` held FS_LOCK for
  writing – a USB stick waiting up to 5 s for usbd stalled the whole VFS meanwhile (ramfs, `/bin`, launching
  programs). `mount`, `open`, `df` don't wait for the disk either (description and "read-only" remembered at mount time).
- **USB stick pulled from a hub during a read:** usbd aborts waiting for the bulk transfer when the hub reports a change on
  that port (before: 4 s transfer timeout + reset recovery on a nonexistent device → the kernel got a timeout
  after 5 s, unmount after ~7 s). Now the reader gets an error in ~12 ms, the disk is unmounted in ~140 ms. If the device
  is still there after all – reset recovery before the next command.
- **usbd restarts and failures:** init prints "init: usb0: USB keyboard and disks back in a moment" after a usbd restart, and after
  5 failures within 30 s: "init: USB controller usb0 disabled after 5 failures - its USB keyboard and disks are
  unavailable until reboot (PS/2 still works)".
- **usbd in autostress:** if a USB stick is mounted (/usbN – on the test laptop, the boot one), the `usb-stress` task
  reads its largest file in a loop during stress; every full pass computes a checksum – all must
  be equal. Line `usb: … MiB, … KiB/s, N full passes (all identical), 0 errors`, in [RESULT] `usb_mib`, `usb_kbs`,
  `usb_err`, `usb_bad` (an error or a mismatch = `pass=0`). `stress-qemu.sh` attaches the test USB stick.
- **Tests (28 suites, USB TEST 1–7/7):** new 6/7 – (a) FAT32 on a "hung" test disk: reading `/bin/sh` and
  `ls /bin` meanwhile without waiting (0 ms; with the old lock – until the disk is released), (b) `init test /bin/usbtest
  robust`: kill usbd while a file from `/usb0` is being read – the reader gets EIO after a few ms, init restarts usbd,
  the disk and keyboard return in ~0,5 s, files still identical to `/bin`, (c) 4 more kills → 5 failures in 30 s →
  `broken` + message, controller handed back (bus mastering off), nothing leaks; 7/7 – pulling a disk behind a hub during
  a read (a kernel task reads `DATA.BIN`): error in ~12 ms.
## v0.27.1 — 2026-10-13

### ✅ M20.d on the test laptop – hubs, TT and hot-plugging work
- Genesys hubs: `usb2 port 1` 05e3:0610 "USB2.1 Hub" → `hub ready (2 ports, USB 2)`, `usb2 port 5` 05e3:0620
  "USB3.2 Hub" → `hub ready (2 ports, USB 3)` (Set Hub Depth, SuperSpeed behind a hub).
- **Logitech G502 mouse (full speed) behind a high-speed hub** (`port 1.2`) – `mouse ready`: the transaction translator (TT)
  works on real hardware (this could not be checked in QEMU).
- **USB stick "Wilk USB DISK 3.0" 59 GB (SuperSpeed) behind a USB 3 hub** (`port 5.1`) → sdb → `/usb1` (FAT32 'USB DISK',
  64 KiB cluster); pulled out while running → `device disconnected`, `/usb1 unmounted`; plugged back in → sdc → `/usb1`.
- Stress with no regression: compare **431 338** (v0.26.2: 434 164), `pass=1`, ping-pong 6.9 µs.
- One error: `usb2 port 1.1` at boot – `Address Device failed` 3 times, port ignored (after the device was removed
  the port went back to normal). Explanation (from the developer): that socket had a phone charging cable plugged in with no phone – a cable
  with electronics (LED / chip) looks to the hub like a connected device that does not respond. The behaviour is
  correct (Linux: "unable to enumerate USB device"); after the cable was removed, the 59 GB USB stick went into the same socket
  (port 5.1 = USB 3 side of the same socket, 1.1 – USB 2 side).

### Diagnostics and a test fix
- usbd: "Address Device failed" now includes the xHCI completion code (e.g. `USB transaction error`, `split transaction error`,
  `parameter error`), and the message about a failed hub-port enumeration reports the device speed.
- ALLOC TEST 4/5: the same false alarm "more free frames at the end" (once in my runs: 110629 -> 110727) – baseline
  taken after the counter settles, end check uses `>=`.

## v0.27.0 — 2026-10-13

### M20.d: USB hubs (devices behind a hub, hot-plugging)
- **usbd – USB 2 and USB 3 hubs** (also hub behind hub, up to 5 levels): interrupt endpoint with a port-change bitmap,
  Set Configuration, Set Hub Depth (USB 3), hub descriptor (port count, TT think time, power-on time),
  a second Configure Endpoint with the hub fields in the slot context, port power.
- **Hub ports** use the same state machine as controller ports: 100 ms debounce, hub port reset (≤ 500 ms),
  3 attempts, then ignored until disconnect; status via GET_STATUS, changes cleared with CLEAR_FEATURE. Changes are reported by the hub
  (bitmap on the interrupt endpoint) – only reported ports are checked.
- **Device behind a hub:** route string (hub port at each level), controller port of the top-level hub, speed from
  the hub port, **TT** (slot and port of the nearest high-speed hub) for low- and full-speed keyboards / mice behind a USB 2 hub.
  Slot context built in one place (`slot_ctx`) – Address Device and every Configure Endpoint (HID, disk, hub).
- **Disconnecting a hub = disconnecting everything behind it** (disks disappear in the kernel, keys released).
- `lsusb`: `usb0 port 11.2: … mass storage …` (controller port . hub port), `hub ready (8 ports, USB 2)`;
  usbd status: hubs, hub_events, hub_errors.
- `init test /bin/x arg` – the test program receives one argument.
- **Tests (28 suites, USB TEST 1–6/6):** in QEMU a hub on port 3, behind it a mouse (3.1) and the test USB stick (3.2);
  2/6 and 5/6 – 5 devices, the hub and the devices behind it work (USB stick behind the hub mounted, files = /bin); **new 6/6 –
  hot-plugging**: `qemu-hotplug.py` reads "[HOTPLUG] …" lines printed by the self-test from the log and sends them to
  the QEMU monitor – disk behind the hub removed (unmounted in ~200 ms), reinserted (mounted in ~280 ms), the whole hub removed
  (hub, mouse and disk disappear), usbtest sees 5 → 4 → 5 → 2 devices without errors, nothing leaks.
- `HUB=1 ./run-qemu.sh` – hub on port 3; with `USB=1` keyboard and mouse behind the hub (typing through the hub works), `usb.img`
  on port 3.3. QEMU: `qemu-xhci,id=xhci` + fixed device ports; the test USB stick as `-blockdev`.
- Note: the QEMU hub is full speed – TT (high-speed hub + full-speed keyboard) can only be verified on the test laptop.

## v0.26.2 — 2026-10-13

### ✅ M20.f on the test laptop – boot USB stick read by DeSoOS
- `lsusb`: USB stick "Wilk" 13fe:5500 (SuperSpeed, usb1 port 6) → `disk sda ready (7560 MiB, 512-byte blocks,
  read-only)`; kernel: GPT → partition @2048 → FAT32 'NOSNIK USB' (4 KiB cluster) mounted at `/usb0`.
- `ls /usb0` → `EFI/`, `df` → `/usb0 7544 MiB`, `echo x > /usb0/a.txt` → "read-only file system".
- Stress with no regression: compare **434 164** (v0.25.1: 431 023), `pass=1`, ping-pong 6.6 µs. The ITE keyboard still works.

### Cleanup after M20.f
- Compiler warning in the regular build (`methods probed and mounts are never used`, `ublk.rs`) – both methods
  are used only by the self-test; marked `cfg_attr(not(selftest), allow(dead_code))`. Both builds warning-free.
- The `usb-disks` monitor no longer reads partitions of a disk that has already disappeared (usbd killed right after registration) – no misleading
  `[BLK] sdX: GPT: no such disk` in the log.
- v0.26.1 results (on the developer's machine): QEMU TCG 28/28 (USB stick read 1170 KiB/s), KVM 28/28 (828 KiB/s), stress KVM 8 CPUs
  **176 450** (v0.25.1: 179 713 – within noise), `pass=1`.

## v0.26.1 — 2026-10-13

### Test fix: false "frames leaked" in IPC TEST
- Symptom (on the developer's machine, v0.26.0): `[IPC TEST] FAIL: frames leaked (111523 -> 111933)` – at the end of the suite **more** free
  frames than at the start (in my runs once every few passes: 111559 -> 111725). Not a leak: the baseline was captured
  before cleanup after the previous suite had finished (FILE TEST – processes killed by #PF), and the leftovers were freed
  during IPC TEST. The same kind of false alarm had been fixed once before (M19.c).
- Fix: `settled_free_frames` waits for 10 matching samples (50 ms) instead of 3 (15 ms), and the leak checks in
  IPC, SVC and USB (end of suite and after each step) require "free frames no fewer than at the start" – a real
  leak (fewer free) is still detected. (After the first change the same symptom appeared once in USB TEST 5/5:
  110749 -> 110964.) QEMU: 28/28 in 4 consecutive runs.

## v0.26.0 — 2026-10-13

### M20.f: read-only USB stick (before step d – the test laptop's USB stick is not behind a hub either)
- **usbd – mass storage:** interface 08/06/50 (SCSI, Bulk-Only) with bulk IN / OUT endpoints: Configure Endpoint,
  Set Configuration, INQUIRY (disk only – not CD-ROM), TEST UNIT READY (up to 10 attempts, REQUEST SENSE clears UNIT
  ATTENTION), READ CAPACITY(10). Bulk transfers: TRBs split at 64 KiB boundaries (an xHCI requirement) and chained;
  STALL → Reset Endpoint + Set TR Dequeue + Clear Feature(HALT); timeout (4 s) / bad CSW → Bulk-Only
  Reset (reset recovery). Disconnect during a transfer is detected immediately (port), not after a timeout.
- **No writes:** the only SCSI commands are `SCSI_ALLOWED` (TEST UNIT READY, REQUEST SENSE, INQUIRY, READ
  CAPACITY(10), READ(10)) – checked before every command, and a compile-time assertion ensures the list contains
  no write command (WRITE 6/10/12/16, FORMAT, MODE SELECT, SYNCHRONIZE CACHE, UNMAP…).
- **Kernel – `BLK` handle and syscall 50 `blk_attach`** (M20.a design): handle kind 11, created only by the kernel
  for init (slot 6); init gives a copy to each usbd. usbd creates a channel and a DMA buffer (256 KiB = 4 slots of 64 KiB) and
  registers the USB stick; the kernel takes its own references. Errors: EBADF, EACCES (BLK without WRITE, channel without TRANSFER),
  EINVAL (block ≠ 512 / 4096, 0 blocks, slots outside 1..8, buffer too small), ENOSPC (8 disks).
- **`ublk` (`kernel/user/ublk.rs`) – disk "sda", "sdb"…, always read-only:** a read = a request over the channel
  (id, lba, blocks, slot), the USB stick DMAs straight into the slot, the kernel copies only after a valid reply.
  A reply with someone else's id / wrong block count is rejected (counter). 5 s timeout → EIO and the slot goes into **quarantine**
  (the device may still be writing) – it returns after the late reply. 3 timeouts in a row, usbd exiting or the USB stick
  being pulled = **the disk disappears**.
- **Kernel task `usb-disks`:** new disk → GPT partitions (or MBR / whole disk) → FAT32 mounted at `/usb0`,
  `/usb1`… (read-only); disk gone → unmount, partitions and disk removed, buffer and channel released.
- **Per-disk lock in the block layer** (previously: one global "block layer" lock) – waiting for the USB stick (up to 5 s) does not
  stall NVMe or virtio. The disk list is under a short lock; a removed disk frees its number.
- `ChanEnd::recv_timeout` (kernel waits for a reply with a deadline); FAT32 on a read-only disk rejects changes
  immediately (before anything reaches the buffers); `open` for writing on such a file system → EROFS.
- Read-only – **four independent locks**: no write commands in usbd, no write operation in the protocol, disk
  `read_only` (block layer and `ublk` reject writes), FAT32 / `open` → EROFS.
- `lsusb`: "disk sda ready (… MiB, 512-byte blocks, read-only, "vendor product")"; `usbd status`: storage,
  disks, stor_reads, stor_bytes, stor_errors. `disk`, `mount`, `df`, `ls`, `cat` work on `/usb0`.
- Tests (28 suites, USB TEST 1–5/5): 2/5 – two USB sticks in QEMU (boot vvfat + a new FAT32 image), the test one
  mounted by the kernel, kill usbd → disk disappears and comes back with the new instance, DMA buffers returned; 3/5 – new
  `/bin/blktest` impersonates usbd and breaks the protocol (blk_attach errors, reads with 1 and 2 requests, foreign id, wrong
  block count, timeout + quarantine, **virtio read during that time 8 ms – per-disk lock**, late reply, EIO,
  write rejected, 3 timeouts → disk removed, nothing leaks); 5/5 – through the real init: files from `/usb0`
  identical to `/bin`, 4 MiB pattern verified, write / `rm` / `mkdir` → EROFS. `[RESULT-USB]`: `mount_ms`,
  `read_kbs` (QEMU TCG: ~685 KiB/s – FAT32 reads cluster by cluster, the image has 512 B clusters).
- `mkfat32.py` – test USB stick image (MBR + FAT32) without mtools or sudo (`test.sh`); `run-qemu.sh`
  attaches `usb.img` (if present) as a second read-only USB stick. QEMU: `qemu-xhci,p2=8,p3=8` (more
  ports – no automatic hub).

## v0.25.1 — 2026-10-12

### ✅ M20.e on the test laptop – built-in keyboard works
- **First time in DeSoOS history typing on the test laptop (16 threads)**: `lsusb` shows "keyboard ready (input to kernel)" for
  the ITE 048d:c100 keyboard (usb2 port 4); in the shell `help`, `lsusb`, `echo`, Caps Lock and Polish characters
  work (AltGr: ąęśż…).
- Stress with no regression: compare **431 023** (v0.24.0: 434 021, v0.23.0: 436 765 – within noise), `pass=1`,
  ping-pong 6.7 µs.
- QEMU: self-tests 28/28 (TCG and KVM), stress KVM 8 CPUs 179 713, `USB=1` autostress with typing – PASS.

### Fix: lockdep PANIC when typing on a USB keyboard during stress
- Symptom (on the developer's machine, `USB=1 ./run-qemu.sh`, typing during autostress): `PANIC: spinlock order: 'waiters' (level 45)
  taken at kernel/user/waitset.rs:68 while holding 'stress-counter' (level 210)`.
- Cause: the USB controller's MSI interrupt (keyboard report) wakes usbd waiting in `wait_many` – the handler takes
  `waiters` (IrqSpinLock). The interrupted code on that CPU held `stress-counter` (plain SpinLock, interrupts enabled).
  Lockdep checked ordering against **all** locks held on the CPU, including those of the interrupted context – a false alarm: interrupted
  code cannot wait for the handler, and `waiters` is never held with interrupts enabled. The bug had been there since M19
  (service interrupts) and surfaced because this was the first time a service's device interrupts during stress.
- Fix (`sched/spin.rs`): a lock taken in an interrupt handler is tagged (bit 0 of the address in the held-locks table);
  **in an interrupt, ordering is checked only against locks taken in the interrupt**; recursion (same lock) is
  always checked. LOCK TEST 2/6 checks both cases (interrupt: the interrupted code's lock is not a violation; task:
  a violation is still detected).
- Along the way: USB autorepeat and releasing keys of a killed source moved from the timer tick (interrupt context)
  to the kernel task `input-repeat` (under the BKL; woken on key press, a generation counter prevents oversleeping the deadline) – less
  work in interrupt context. The timer tick is back to its pre-v0.25.0 state.
- Test: 20 s autostress on 4 CPUs (TCG, no 8042) with continuous typing via `sendkey` – PASS, no PANIC; self-tests 28/28
  with 1, 2 and 4 CPUs.
- The same situation could have occurred with PS/2 interrupts (IRQ1 / IRQ12) during stress – the lockdep fix covers
  all interrupts.

## v0.25.0 — 2026-10-12

### M20.e: USB keyboard and mouse (before step d – the test laptop's keyboard is not behind a hub)
- **Kernel – `INPUT` handle and syscall 49 `input_inject`** (M20.a design): handle kind 10, created only by the kernel
  for init (slot 5); init gives a copy to each `usbN` (not to the shell). Rights WRITE + DUP, no TRANSFER. **Each copy
  of the handle is a separate source** with a map of pressed keys – when it goes away (exit / kill of usbd), the kernel releases its keys
  (in the timer tick under the BKL; only atomics in Drop), so Shift or Ctrl never stay stuck after a crash.
- `input_inject(h, events, n ≤ 64)`: 8 B event – key (HID usage, pressed) or mouse (buttons,
  wheel); the whole batch is validated first (bad kind → EINVAL, nothing goes through), EBADF / EACCES as for other
  handles. Result: LED state (Num / Caps / Scroll) – usbd sets them on the keyboard.
- Kernel: HID usage → `KeyCode` table (letters, digits, F1–F12, navigation, numeric keypad, modifiers) – the rest
  unchanged: Polish programmer layout, AltGr, Caps Lock, Ctrl+C, console, `readkey`. **Autorepeat in the kernel** for USB
  sources (a USB keyboard does not repeat by itself): 500 ms, then every 33 ms (~30/s), one key at a time, modifiers and locks
  not repeated. USB mouse: the wheel scrolls the console (like PS/2).
- usbd: for the boot keyboard (03/01/01) and boot mouse (03/01/02) interfaces – Configure Endpoint (interrupt IN endpoint,
  interval by speed), Set Configuration, Set Protocol (boot), Set Idle, 8 TRBs waiting for reports. Keyboard report
  (modifiers + 6 keys) → diff against the previous one → events (ErrorRollOver skipped). HID endpoint events
  handled immediately, even during another transfer; endpoint error → endpoint reset and new TRBs. LEDs: Set Report.
  Keyboard disconnect → its keys released. `lsusb`: "keyboard ready (input to kernel)". New request
  `idle MS` (test). **Mass storage still gets no configuration at all** (step f).
- `USB=1 ./run-qemu.sh` – QEMU without the 8042 controller (like the test laptop), keyboard and mouse on USB only.
- Tests (28 suites): USB TEST 2/4 – QEMU keyboard and mouse configured, reports via interrupt endpoints (Set Idle
  16 ms: 50 reports in 400 ms); **3/4 – new `/bin/inputtest`** (16 checks): rights and errors, "hiA" in the kernel queue,
  autorepeat (8 × "b" after 700 ms), Caps Lock LED, a child with a copy of the handle killed with Shift and "q" held – Shift
  released, "q" does not repeat (mutation test: without releasing – "QQQQQQQQQQQ", detected); 4/4 – init gives usbd
  the INPUT handle.
- QEMU in my runs: 28/28 with 1, 2 and 4 CPUs. Manually via the QEMU monitor (`sendkey`, no 8042): `echo Usb`, AltGr+s → "ś",
  Caps Lock, holding "z" for 1.2 s → 23 characters (autorepeat).

## v0.24.0 — 2026-10-12

### ✅ M20.c on the test laptop – all devices recognized
- KVM 8 CPUs: 28/28, stress 170 404 (within noise: 174–178k), usbd start with enumeration ~150 ms.
- **Test laptop (16 threads): 7 devices, 0 enumeration errors** (usb0 NVIDIA – empty):
  - `usb2 port 4: 048d:c100 full speed, USB 2.01, keyboard, interfaces 03/01/01, "ITE Tech. Inc." "ITE Device(8910)"` –
    **built-in keyboard, directly on a controller port** (no hub), boot keyboard interface,
  - `usb2 port 3: 8087:0029` Intel Bluetooth (full speed), `usb1 port 3: 13d3:56ff` Azurewave camera "Integrated Camera"
    (high speed, IAD ef/02/01, interfaces 0e/01 + 0e/02 – alternate settings accepted without error),
  - `usb1 port 6: 13fe:5500` USB stick "Wilk" (SuperSpeed, mass storage 08/06/50),
  - `usb2 port 1: 05e3:0610` and `port 5: 05e3:0620` – Genesys Logic hub (USB 2.1 high-speed part + USB 3.2
    SuperSpeed part of the same hub); devices behind it – step d.
- Speeds after port reset are real (camera and hub high speed; before the reset they showed "full speed").
- Stress with no regression: compare **434 021** (v0.23.0: 436 765, v0.22.0: 436 134), `pass=1`, ping-pong 6.75 µs.
- Conclusion: the keyboard does not need hubs – **order changed: M20.e (HID keyboard and mouse) first, then d**.

### M20.c: USB device recognition (enumeration) + `lsusb`
- usbd: **port state machine** from the M20.a design – connect → 100 ms debounce → port reset (USB 2, ≤ 500 ms; a USB 3
  port with an already trained link needs no reset) → Enable Slot → Address Device → device descriptor (8 B: EP0
  packet size, Evaluate Context if needed; then 18 B) → configuration (9 B, then the whole thing ≤ 4 KiB) → strings
  (vendor, product) → "Running". Every command and transfer has a 1 s timeout. Error → Disable Slot, retry after 500 ms,
  after 3 attempts the port is ignored until disconnect. Disconnect in any state → Disable Slot, DMA pages return to the pool.
  STALL → Reset Endpoint + Set TR Dequeue (e.g. a device without a string).
- **Only descriptor read requests are sent to devices** – no Set Configuration or endpoints (step e/f); nothing
  is sent to the USB stick other than GET_DESCRIPTOR.
- New parser `user/lib/usb_desc.rs` (pure code: no MMIO, allocation or panics): device descriptor, configuration
  with interfaces, endpoints and HID, UTF-16 strings → ASCII. Limits: configuration ≤ 4 KiB, 8 remembered interfaces
  (setting 0; beyond that – skipped, not an error), ≤ 64 interface descriptors with alternate settings (cameras),
  16 endpoints per interface; bLength < 2 (infinite loop), running past wTotalLength, more endpoints than
  declared, bulk / interrupt with size 0, endpoint before interface → error.
- New `/bin/usbparse` (USB TEST 1/3): valid samples (HID keyboard, mass storage, camera with 20 alternate
  settings, 9 interfaces), 21 malicious cases with the expected error, **10 000 mutations** with a fixed seed
  (4 497 accepted within limits, 5 503 rejected, zero panics). Mutation test: removing the "past
  wTotalLength" check – detected.
- New command **`lsusb`**: queries every `usbN` service ("list"), one line per device – port, VID:PID, speed, USB version,
  address, kind (keyboard, mouse, mass storage, hub, Bluetooth, camera…), interface classes, vendor and product.
  Ports with errors are shown too (reason, which attempt).
- `test.sh`: QEMU gets `usb-kbd` and `usb-mouse` next to the USB stick. USB TEST 2/3 (29 checks): 3 devices (08/06/50,
  03/01/01, 03/01/02) named "QEMU USB …", kill during a command series and **during enumeration** → the new instance
  recognizes everything again; 3/3: `lsusb` via init. After each: ownership, bus mastering, vectors and frames – clean.
- QEMU TCG in my runs: 28/28 with 1, 2 and 4 CPUs; usbd start with enumeration ~155 ms. Normal boot with a hub: the QEMU hub
  (0409:55aa) recognized as "hub" – devices behind it are step d.

## v0.23.0 — 2026-10-12

### ✅ M20.b on real hardware (KVM + the test laptop)
- KVM 8 CPUs: 28/28, stress 177 971 (v0.22.0: 174 257 – noise), No-Op 58–70 µs (every command waits for an interrupt,
  and waking a sleeping virtual CPU through the host is costly – like the 32 µs for `edu` in M19), `polled=0`.
- **Test laptop (16 threads): 3 xHCI controllers found by class and started** – `usb0` = 01:00.2 NVIDIA 10de:1aec (the graphics card's
  USB-C; 6 ports, scratchpad 3, BIOS: not owned, No-Op 230 µs, nothing connected), `usb1` = 05:00.3
  and `usb2` = 05:00.4 AMD 1022:1639 (6 ports each: USB 2 1–4, USB 3 5–6; scratchpad 2; **BIOS: handed over**; No-Op
  5.0 µs). Connected: `usb1` port 3, `usb2` ports 1, 3, 4 – among them the built-in ITE keyboard (M20.c will recognize them).
  The "full speed" shown on USB 2 ports before port reset is not the final value – a high-speed device
  only reveals itself during reset (chirp), so the real speeds will come from enumeration.
- Stress on the test laptop with no regression: compare **436 765** (v0.22.0: 436 134), `pass=1`, ping-pong 6.75 µs; three usbd
  instances in the background cost nothing.
- To check at some point: No-Op 230 µs on the NVIDIA controller (interrupts do arrive – with polling it would be
  ~10 ms; suspicion: PCIe link waking from power saving).

### M20.b: USB controller (xHCI) startup in the `usbd` service
- First step of M20 (USB in user space, design: `ARCHITECTURE.md`, "USB (M20 – projekt 20.a)"). No
  USB devices yet – the controller starts, accepts commands and sees ports; enumeration is M20.c.
- Kernel: syscall **48 `dev_find(hw_root, class, nr)`** – address of the `nr`-th PCI device with the given class (24 bits), only
  with `HW_ROOT` (`EBADF`), `EINVAL` for a class > 24 bits, `ENOENT` past the last one. Claims nothing – access is
  decided by `dev_claim`. Profile: 51 numbers (49 `input_inject`, 50 `blk_attach` reserved per the design).
- Init: finds xHCI controllers by class 0C0330 and adds a service `usb0`, `usb1`, … for each (`/bin/usbd`,
  restart with backoff like every service since M19). Log: `init: usb0 = xHCI USB controller 00:03.0`.
- New `/bin/usbd` (one per controller): registers from BAR0; **handoff from the BIOS** (USB Legacy Support: OS Owned,
  ≤ 1 s, then forced as in Linux; SMI disabled); halt and reset (HCRST, each step with a 1 s timeout);
  DCBAA, scratchpad buffers, command ring (Link + Toggle Cycle), event ring (interrupter 0), MSI via
  `irq_bind`, Run; port power (PPC); **No-Op** commands waiting for an interrupt (with a `polled` counter
  in case interrupts don't arrive – diagnostics for the test laptop); port change events (clearing RW1C bits without
  touching PED). On the console: model, version, slots, USB 2 / USB 3 ports, BIOS state, connected devices
  with speed, No-Op time. Clients via `svc` ("usb0"): `status`, `noop N`. Controller error (HSE / HCE) →
  exit with code 3 → init restarts it, the new instance does a full reset.
- DMA without an IOMMU documented in a usbd comment and in `ARCHITECTURE.md` – process isolation protects against a crash, not
  against faulty DMA.
- New **USB TEST** suite (28 suites): 1/2 `/bin/usbtest` (19 checks: `dev_find`, startup, No-Op, ports – QEMU boot USB stick
  visible, `noop 2000`, bad request, **kill during a command series → full reset by the new instance**,
  voluntary exit, controller free); 2/2 `init test /bin/usbtest` – init finds the controller on its own and starts
  `usb0`, status via `svc`. After each: ownership released, bus mastering disabled, MSI vectors and DMA frames returned.
  `[RESULT-USB]` line in `test.sh` (startup, No-Op, restart after kill).
- QEMU TCG in my runs: 28/28 with 1 and 4 CPUs; usbd start ~115 ms (including 100 ms for port reports), No-Op 6–20 µs,
  `polled=0` (interrupts work), restart after kill ~110 ms. Normal boot: `usb0: port 1: device connected,
  SuperSpeed (5 Gb/s), enabled` (boot USB stick).

## v0.22.0 — 2026-10-12

### ✅ P3 closed (KVM + the test laptop)
- KVM 8 CPUs: 27/27, stress 174 257 (within noise; compare on KVM is limited by the pool), waits on "frames" 8.2M → 4 351,
  spawn 34.1 → 23.4 µs, reap 26.0 → 15.1 µs.
- Test laptop, 16 CPUs: compare **436 134** (v0.21.0: 412 608, +5.7%), max6 **528 869** (473 223, +11.8%), `pass=1`,
  ping-pong 6.75 / 6.5 µs. "frames": 48 / 60M waits → 17 / 26k, CPU 4 / 6% → 0%. spawn 48.3 → 24.5 µs
  (compare), 54.3 → 27.3 µs (max6).
- The whole P phase since M18 (v0.18.4: 392 943 / 448 079): **+11% compare, +18% max6**.
- Now the largest: the scheduler lock (37–41% of acquisitions wait, 15–19 s of waiting per 960 s of CPU ≈ 1.6–1.9%), heap
  in max6 again at 1.1M waits (1.0% CPU).

### P3: per-CPU physical frame caches
- Reason (test laptop, v0.21.0): the frame allocator lock "frames" – 48 / 60M waits per minute (compare / max6),
  4 / 6% CPU; every process takes dozens of frames (image, stack, page tables), all under a single lock.
- Each CPU keeps up to 64 free frames; `alloc_frame` / `free_frame` pop / push with interrupts
  disabled, without a lock. Empty – a batch of 32 frames is taken under the lock; full – 32 go back to the bitmap.
  `free_frame_count` counts cached frames as free (leak tests unchanged).
- A second "allocated" bitmap (atomic, same range as the free bitmap, 2× larger): every allocation path sets the
  bit, `free_frame` clears it first (`fetch_and`) – without a lock it rejects double-free (including a frame already
  in a CPU cache), reserved frames and addresses outside RAM.
- Contiguous ranges (`alloc_frames*`, `alloc_frame_below`, DMA) – under the lock as before.
- New test ALLOC TEST 4/5: rejections (0, unaligned, outside RAM, reserved, double-free from cache), k tasks
  of 400 tagged frames each (no frame with two owners), half freed on another CPU, the free-frame counter
  returns exactly. Mutation tests: accepting a double-free and handing out the same frame twice – detected.
- Stress TCG (8 CPUs): waits on "frames" ~2.8k (v0.20.0) → 13. Self-tests 27/27 with 1/2/4 CPUs (once TIME TEST
  790 ticks per RTC second – loaded host on my side, unrelated), stress PASS, no warnings.
## v0.21.0 — 2026-10-11

### ✅ P2 closed (KVM + test laptop)
- KVM 8 CPUs: stress **177 373** (record; v0.20.2: 166 373), heap waits 2 395 873 → 113 785 (−95%),
  spawn 41.8 → 34.1 µs.
- Test laptop (16 threads), 16 CPUs: compare **412 608** (v0.20.2: 394 272, +4.7%), max6 **473 223** (447 314, +5.8%), `pass=1`,
  ping-pong 6.6 / 6.85 µs. Heap: 7.23 / 7.66 M waits → 0.66 / 0.86 M (−90%), CPU 6.0 / 7.5% → 0.4 / 0.6%.
- Next bottleneck: the frame allocator ("frames": 48 / 60 M waits, 4.0 / 6.0% CPU) and the scheduler
  lock (27–35% of acquisitions wait, 5.7 / 12.1 s total on 16 CPUs ≈ 0.6–1.3% CPU).

### ✅ P1 closed (test laptop, 16 CPUs, v0.20.2)
- compare **394 272** scripts (v0.19.7: 388 883, +1.4%), max6 **447 314** (443 666, +0.8%), `pass=1`, ping-pong
  6.75 µs. The "process table (zombies)" lock is gone (it was 168 s of waiting in max6). Scheduler lock in max6:
  6.3 s of waiting (was 13.1 s). Bottlenecks now: heap (7.2–7.7 M waits, 6–7.5% CPU) and the scheduler.

### P2: large heap classes (4–32 KiB) on per-CPU lists
- Measurement of the heap slow path under stress (temporary counter, 8 CPUs): 164 k allocations outside the CPU lists –
  89% are 2–8 KiB blocks, 7% 16–32 KiB, the rest: 32–128 KiB (~1 per script) and 64 B alignment (~1.5 per script).
- Per-CPU list classes extended from 16 B..2 KiB to 16 B..32 KiB (12 classes). Large classes keep fewer blocks per
  CPU (4 KiB: 8, 8 KiB: 8, 16 KiB: 4, 32 KiB: 2 – at most 224 KiB per CPU). Local result: slow-path allocations
  164 k → 6.7 k (−96%), heap lock waits in TCG stress ~17 k → ~0.9 k; heap
  mapped 2.3 → 4.0 MiB (8 CPUs).
- Test: ALLOC TEST 3/4 (producers / consumers on different CPUs) also with 2049 B, 4, 6, 12 and 32 KiB blocks.
- Left for later: 32–128 KiB blocks (pipe buffers, ELF at spawn) and objects with 64 B alignment.
- Self-tests 27/27 at 1/2/4 CPUs, stress PASS, no warnings.

## v0.20.2 — 2026-10-11

### P1 cont.: the real cause of the increase in heap waits
- On the developer's machine (v0.20.1): 27/27 TCG and KVM, stress KVM 166 362, but the "heap" spin is still 3.61 M (v0.19.7: 2.39 M) –
  the hypothesis from v0.20.1 (zombie list allocation) was wrong: the number of allocations did not change.
- Cause: the `IrqSpinLock` in `Process`. `RawSpin` has `#[repr(align(64))]` (its own cache line), so the whole
  `Process` got 64 B alignment, while the heap only serves blocks up to 2 KiB with 16 B alignment on the fast path –
  every process (a million per minute) took the slow path: a global block list under a single lock. This is also visible
  in the profile: spawn 38 → 44 µs, reap 25 → 30 µs.
- The zombie list now has its own one-byte lock (`procs::ChildList`: interrupts disabled for the critical section,
  no lockdep, never two at once) – `level::CHILDREN` removed. Compile-time assertion: `Process` ≤ 2 KiB
  and alignment ≤ 16 (so this does not happen again).
- Takeaway for P2: frequently allocated objects with a `SpinLock` (alignment 64) (channels, pipes, files) also take the heap
  slow path – to be checked.
- Self-tests 27/27 at 1/2/4 CPUs, stress PASS, no warnings.

## v0.20.1 — 2026-10-11

### P1 cont.: zombie list without the heap
- Confirmed on the developer's machine (v0.20.0): 27/27 TCG and KVM, stress KVM 8 CPUs 168 711 scripts, `pass=1`; the
  "process table (zombies)" lock no longer appears in the report.
- But heap lock waits rose by 45% (2.39 → 3.47 M): every process with children allocated and freed
  its own `Vec` for zombies. Now `procs::Zombies` – 4 entries inline in the process (no allocation), only further ones go into
  a `Vec`. Reaping in any order (as in POSIX).
- famtest (200 children at once) also checks overflowing past 4 entries. Self-tests 27/27 at 1/2/4 CPUs, stress PASS.

## v0.20.0 — 2026-10-11

### P1: zombies in the parent process (end of the global ZOMBIES table)
- Reason (test laptop v0.19.7, max6): the "process table (zombies)" lock – a single sleeping lock for all
  processes: 12.3 M acquisitions per minute, 168 s of waiting in total (compare 46 s).
- Each process now has its own list of zombie children (`Process.zombies`, `IrqSpinLock` level 52 – new
  `level::CHILDREN`) and a `child_gen` counter:
  - child exit: under the scheduler lock (`with_process` on the parent) – checks that the parent is still its
    parent (otherwise tries the new one) and that it is not exiting; zombie entry and −1 live children in one section,
  - parent exit: `sched::reparent_with` – in one section under the scheduler lock: `exiting`, taking
    its own zombies, handing over live children (init also gets its live-children counter +n in the same section –
    previously done separately, with a small race); zombies passed to init,
  - `wait`: only the lock of its own list (no scheduler lock for ANY); ECHILD only after checking that
    `child_gen` has not changed (a child could have added itself and disappeared between checks).
- init in `init test` mode: at the end "init: test program ended, N orphans reaped".
- New test NOBKL TEST 10/10 – `/bin/famtest` under a real init (registered as init): 200 children
  at once (each status once, correct code), wait(pid) in reverse order, WNOHANG, 8 × 25 orphaned grandchildren →
  init reaps exactly 200, 4 parents with 50 children each in parallel. Mutation test: lost handover of orphans
  to init – detected.
- Self-tests 27/27 at 1/2/4 CPUs, stress PASS, no warnings; under stress the zombie lock is no longer on the list
  of waited-on locks.

## v0.19.7 — 2026-10-11

### ✅ M19 closed (test laptop, 16 CPUs)
- Confirmed on the developer's machine (v0.19.7): 27/27 TCG and KVM, stress KVM 8 CPUs 172 059 scripts; KVM measurement: interrupt
  34.6 µs kernel / 31.4 µs service, service restart 1.2 ms.
- Test laptop (16 threads): compare **388 883** scripts (M18: 392 943), max6 **443 666** (M18: 448 079) – −1%, within noise;
  ping-pong 6.55 / 6.75 µs, channel 930 MB/s (compare), `pass=1` in both modes. In QEMU (`run-qemu.sh`): `services`
  shows edu and echo, `mem` via sysinfo, `sync` works, `mkfs 0` rejected.
- To improve (next step): under full load the process table lock ("process table (zombies)")
  waits 168 s in total on 16 CPUs (13% of acquisitions had to wait); in compare 46 s.

### M19.i: end of the `kcmd` bridge – `sysinfo` and `sysctl` behind a handle
- Confirmed on the developer's machine (v0.19.6): 27/27 TCG and KVM, stress KVM 8 CPUs 174 243 scripts, `pass=1`.
  KVM measurement: interrupt → driver 32.6 µs kernel / 31.9 µs service, factorial 53.1 / 55.5 µs, via `edud`
  84.4 µs, PING 22.6 µs, restart 1.2 ms (described in ARCHITECTURE.md, "Measurement").
- Syscall 21 `kcmd` removed (ENOSYS). New:
  - 46 `sysinfo(topic, buffer)` – read-only: ver, uptime, date, mem, irq, cpus, lspci (-v), acpi, disk (list),
    mount, df; ERANGE when the buffer is too small.
  - 47 `sysctl(handle, action, arg, fd)` – reboot, halt, sync, stress [s]; only with a `SYSCTL` handle (kind 9,
    DUP right only). The kernel creates it for init (slot 4), init gives it to the shell, the shell does not pass it to programs.
- `/bin/sh`: `mem`, `lspci`… via sysinfo (with redirection); built-in `sync`, `reboot`, `halt`, `stress`;
  `mkfs`, `disk read/write`, `run`, `k` → "only in the kernel emergency shell". Without the SYSCTL handle reboot
  refuses (shell not started by init).
- Tests: INIT TEST 4/9 (sysinfo with redirection, mkfs / k / disk read / reboot rejected), svctest 42
  checks (sysinfo, SYSCTL rights, EBADF / EINVAL, it cannot be sent, a shell without it refuses, kcmd = ENOSYS).
- Self-tests 27/27 at 1/2/4 CPUs, stress PASS, no warnings.

## v0.19.6 — 2026-10-11

### M19.h: measurement – in-kernel driver vs user-space service
- Confirmed on the developer's machine (v0.19.5): 27/27 TCG and KVM, stress KVM 8 CPUs 172 953 scripts, `pass=1`.
- SVC TEST 7/7 measures the same work on `edu` (each measurement ≥ 200 ms):
  - interrupt → woken driver (kernel: `WaitQueue` + MSI handler; user space: `wait_many`),
  - factorial completed by interrupt: kernel / driver in a process / client via the `edud` service,
  - `PING` via the service (pure IPC cost) and service restart (kill → new instance responds).
- Line `[RESULT-SVC] ver=… irq_kernel_ns irq_user_ns fact_kernel_ns fact_user_ns fact_svc_ns ping_svc_ns
  restart_us` – `test.sh` prints it under "Log:". It is absent in autostress (edu is held by `edud` from init).
- `/bin/svcbench`: with HW_ROOT – full measurement; from the shell – PING and factorial via the `edu` service from init.
  svctest: +1 check (svcbench from the shell via the service manager).
- Self-tests 27/27 at 1/2/4 CPUs, stress PASS, no warnings.

## v0.19.5 — 2026-10-11

### M19.g: service manager in init (variant A)
- Confirmed on the developer's machine (v0.19.4): 27/27 TCG and KVM, stress KVM 8 CPUs 168 140 scripts, `pass=1`.
- `/bin/init` starts services from a table: `edu` (`/bin/edud`, device 00:06.0) and `echo` (`/bin/echod`, no
  device). Restart after exit with a 100 ms delay, doubled up to 5 s (after 10 s of running back to 100 ms); 5 failures
  within 30 s → "broken". Missing device → "no device" (test laptop: no edu, echo works).
- Connecting by name: the shell and programs have, in slot 3, a channel to init (send only). `svc_connect("edu")`
  – init hands the client's channel end to the service; unknown / down service → `EPIPE`. `svc_list` and a new
  `services` command (state, pid, restarts, program).
- `/bin/echod` – the simplest service (echoes messages, `pid`, `crash` → code 7), a template and a test on hardware without edu.
- The shell passes slot 3 to the programs it starts (`spawn_ex`) if it received it itself.
- `init test <program>` – self-test mode; SVC TEST 6/6: real init + `/bin/svctest` (28 checks: svc
  channel rights, list, echo by name, restart after a crash with a new pid, edu via the manager, edud restart after kill,
  unknown service and bad requests, `sh -c services`, broken after 5 failures). After the test: edu free, bus mastering
  off, vectors and frames returned.
- Self-tests 27/27 at 1/2/4 CPUs, stress PASS, no warnings.

## v0.19.4 — 2026-10-11

### M19.f: edud – the first user-space service (`edu` driver)
- Confirmed on the developer's machine (v0.19.3): 27/27 TCG and KVM, stress KVM 8 CPUs 166 889 scripts, `pass=1`.
- `/bin/edud`: the edu device driver as an ordinary process. Handles at startup: 1 console, 3 device,
  4 connection channel (in 19.g the service manager in init will provide them). Registers via `dev_map`, factorial and DMA complete
  with an interrupt (`irq_bind` + `wait_many`; completion is decided by the device status), 8 KiB DMA buffer.
  A single `wait_many` loop: connection channel + interrupt + up to 14 clients. Requests are handled one at a time
  (there is one device); the reply is sent without waiting (a client that does not receive will not stall the service).
  Exit: connection channel closed and no clients – code 0.
- Protocol (`user/lib/edu_proto.rs`, shared by the service and clients): 16 B header + data; `PING`
  (identification 0x010000ed), `FACT n` (factorial on the device, 13! = EINVAL – does not fit in the register),
  `COPY` (up to 4000 B: service buffer → device → buffer via DMA), `STATS`. Bad request – EINVAL reply,
  the service keeps running. Connection: the client creates a channel and sends one end to the service's connection channel.
- `/bin/edutest` (16 checks) – starts the service like the future manager (claim from HW_ROOT, `spawn_ex`),
  client: PING, factorials 0..12, copying 4000 B via DMA, bad / short request; 4 client processes with 50 requests each
  at once; **killing the service → client gets EPIPE, the device returns, a new instance works** (manual restart – in
  19.g init will do it); close – the service exits on its own. Kernel after the test: device free, bus mastering
  disabled, vectors and frames returned. SVC TEST 5/5 (219 requests served by the service).
- Self-tests 27/27 at 1/2/4 CPUs, stress PASS, no warnings.

## v0.19.3 — 2026-10-11

### M19.e: DMA – the device reads and writes the service buffer by itself
- Confirmed on the developer's machine (v0.19.2): 27/27 TCG and KVM, stress KVM 8 CPUs 168 412 scripts, `pass=1`.
- Syscalls: 44 `dma_alloc(dev, size, address_bits)` → shared memory handle (mapped via
  `shm_map`) of **contiguous** frames lying entirely below `2^bits` (24..=64; `edu` only sees 28 bits and
  truncates the higher ones – a buffer above that would hit someone else's memory); ≤ 2 MiB per buffer, ≤ 16 MiB per device (`ENOMEM`);
  requires `MAP_WRITE`; enables bus mastering. 45 `dma_phys(buffer)` – physical address (`EINVAL` for ordinary shared
  memory; no BKL).
- **A DMA buffer lives as long as the device claim** (`DevClaim` holds a list) – closing the handle and
  munmap do not free it; frames return only after bus mastering and MSI are disabled when the device is released.
- Frame allocator: `alloc_frames_below(n, align, limit)` – contiguous frames below an address.
- `/bin/dmatest` (23 checks): rights, sizes, bus bits, `dma_phys`; edu reads the buffer (RAM → edu) and
  writes it into the second half (edu → RAM), twice with different patterns, each transfer completing with an interrupt;
  a closed buffer is not handed to someone else (verified by mutation: without the list in the claim a new buffer gets the same
  frames – FAIL); 16 MiB limit; kill of a process with a DMA buffer and an interrupt. Kernel after the test: frames returned
  (15 MiB of buffers), bus mastering disabled, device free. SVC TEST 4/4.
- **irqtest – corrected assumption:** 10 fast interrupts can yield a counter < 10 – interrupts on the same vector
  that arrive before the CPU has handled the previous one are coalesced into one by the APIC (once locally: 9 of 10). The counter means
  "at least one interrupt since the last read", not an exact count; the service checks the device status.
  The test now checks 1..=10 and all bits in the edu status register. Described in ARCHITECTURE.md.
- Self-tests 27/27 at 1/2/4 CPUs (4 CPUs – 3 times in a row), stress PASS, no warnings.

## v0.19.2 — 2026-10-11

### Test fix: false "frames leaked"
- On the developer's machine (v0.19.1, once in two runs): `[IPC TEST] FAIL: frames leaked (115418 -> 115478)` – at the end
  of the suite MORE free frames than at the start. Cause: the starting measurement was taken before reap (idle loop) cleaned up
  the processes of the previous suite (FILE TEST terminates processes via #PF and checks frames with a tolerance). New
  `selftest::settled_free_frames()` – reap until the free frame count stays unchanged for 3 samples 5 ms apart –
  as the baseline in ELF, SYSCALL, INIT, IPC and SVC TEST. It was not a kernel leak.

### M19.d: device interrupts in user space
- Syscalls: 42 `irq_bind(dev)` → **IRQ** handle (kind 8, `RECV` right; requires `MAP_WRITE` on the device) –
  MSI vector (or MSI-X entry 0), bus mastering (MSI is a device write to memory); `EBUSY` – already bound
  or no vectors left, `ENODEV` – device without MSI. 43 `irq_read(irq)` – interrupts since the last read
  (resets; no BKL). `wait_many` with the **`W_IRQ`** signal.
- `device.rs`: static vector ↔ counter + observers slots (the handler does not touch memory that could be
  freed); handler: counter + wakeup – nothing more. MSI is edge-triggered – no masking; several interrupts before
  handling = one wakeup with a counter.
- **Freeing vectors** (`msi::free`, `free_count`) – previously a vector once taken stayed taken forever; a service
  restarted 16 times would have used them all up. Dropping an IRQ handle: MSI off in the device, register read (write
  has landed), vector free. Dropping a device claim: MSI off and **bus mastering off** before the device is returned.
  `pci.rs`: `disable_msi`, `set_bus_master`.
- `/bin/irqtest` (25 checks on `edu`): rights and EBUSY, an on-demand interrupt wakes `wait_many`, counter and
  status in the device, 10 interrupts → 1 wakeup with counter 10, factorial 12! completed by interrupt instead of
  polling, interrupt and channel on one list (correct bits), 20 × bind / close (there are 16
  vectors), killing a process with a bound interrupt. The kernel checks after the test: vectors returned, edu bus mastering
  disabled, device free. Verified that without `msi::free` the test fails ("13 succeeded"). SVC TEST 3/3.
- Self-tests 27/27 at 1/2/4 CPUs, stress PASS, no warnings.

## v0.19.1 — 2026-10-11

### M19.c: device as a handle – HW_ROOT, dev_claim, dev_map
- Confirmed on the developer's machine (v0.19.0): 27/27 TCG and KVM, stress KVM 8 CPUs 166 070 scripts, `pass=1`.
- **HW_ROOT** (handle kind 6): created only in the kernel (`SpawnOptions::hw_root`) – `/bin/init` gets it
  in slot 3 (as do kernel tests). Rights 0: without `DUP` and `TRANSFER` it cannot be copied, given to a child or sent.
- **Device owner** (`drivers/pci.rs`): `OWNERS` table (free / kernel driver / service), virtio-blk
  and NVMe register as kernel drivers. `claim_user` refuses: in-kernel driver, class 0x01 (disks –
  always, even without a driver), 0x03 (graphics), 0x06 (bridges), 0x08 (system devices), functions
  that are not an ordinary device. `lspci` shows the owner.
- Syscalls: 39 `dev_claim(hw_root, bdf)` → **DEVICE** handle (kind 7; `MAP_READ|MAP_WRITE|DUP|TRANSFER`),
  errors `EACCES` / `EBUSY` (-16) / `ENODEV` (-19); 40 `dev_info` (vendor, device, class, BAR sizes, I/O
  BARs, MSI / MSI-X); 41 `dev_map(dev, bar, prot)` – BAR registers in the process, **uncached (UC), never
  executable**, MSI-X table / PBA pages skipped; the BAR must be ≥ 4 KiB and page-aligned (a
  shared page could contain another device's registers), ≤ 256 MiB. Under the BKL (PCI config access
  via ports is not safe on multiple CPUs at once; the syscalls are rare).
- `kernel/user/device.rs`: `DevClaim` (Arc – handles and mappings); Drop releases the device. `vm.rs`: a shared
  region has an owner `SharedRef` (shared memory or a device claim) – a mapping holds the
  claim, `munmap` only as a whole.
- **Process exit removes shared mappings immediately** (`exit_current`, not only at reap) – a claimed
  device is returned before the parent gets the status from `wait` (the test caught this: after kill the device was still
  busy).
- Profile: 48 syscall numbers (was 40). QEMU in `test.sh`, `stress-qemu.sh`, `run-qemu.sh`: `-device edu,addr=06`.
- `/bin/devtest` (37 checks): HW_ROOT cannot be copied / sent / passed on, refusals for a bridge, VGA,
  virtio-blk, NVMe, ISA bridge, SATA; edu: claim, EBUSY, `dev_info`, registers (identification 0x010000ed,
  liveness register, factorial 10! via MMIO), mapping rights, munmap as a whole, claim held by the
  mapping, write through a read-only mapping = #PF, kill of a process with a mapped device → free.
  SVC TEST 2/2. Self-tests 27/27 at 1/2/4 CPUs, stress PASS, no warnings.

## v0.19.0 — 2026-10-11

### M19.a: design of user-space services
- `ARCHITECTURE.md`, "User-space services": `wait_many`, `HW_ROOT` / `dev_claim` / `dev_map`, interrupts as
  counter + wakeup, DMA (buffers live with the device claim, cleanup: bus mastering off → vector → frames),
  service manager in init (variant A; variant B – a separate `/bin/svcmgr` – described for later), first service
  `edu` from QEMU, end of `kcmd`, syscall numbers 38–46. Accepted by the developer.

### M19.b: wait_many – waiting on multiple handles at once
- Syscall 38 `wait_many(list, n, timeout_ms)`: a list of up to 16 [handle, signals] pairs, result = mask of ready
  entries (0 = timed out; `u64::MAX` = no limit, 0 = just check). Signals: `READABLE` (channel: a message
  or the other side closed; pipe: data or no writers), `WRITABLE` (space or the other
  side closed); `IRQ` reserved for 19.d. Rights as for the operation: `RECV` / `SEND`, `READ` / `WRITE`. The whole list
  is checked before waiting (EINVAL / EBADF / EACCES / EFAULT). Kill interrupts (EINTR). No BKL.
- `kernel/user/waitset.rs`: `Observers` – a list of waiting tasks' channels in each object (channel end
  queue, pipe), `IrqSpinLock` at a new `WAITERS` level (45 – above channels / pipes, below the scheduler).
  `wait_many` registers with the objects, sleeps on its own WaitQueue, unregisters after wakeup. Objects wake
  observers on every change (message, space, close). Observer counter – `notify` without
  waiters does not take the lock (every send / recv calls it; without this ping-pong in TCG is ~30% slower).
- `/bin/waittest` (34 checks): list errors, timeout, channels and pipes, the same handle twice,
  closed other side, wakeup by a message from a child, **a server handling 4 clients at once** (2000 requests,
  sender from the kernel), full queue, kill of a process waiting in `wait_many`. Verified that without waking
  observers the test hangs (FAIL).
- New self-test suite **SVC TEST** (27 suites). Profile: name `wait_many`. Library: `wait_many`,
  `W_READABLE` / `W_WRITABLE` / `W_IRQ`, `FOREVER`.
- Self-tests 27/27 at 1, 2 and 4 CPUs, stress 8 CPUs PASS, no warnings.

## v0.18.4 — 2026-10-11

### M18.f: IPC under load, measurement, [RESULT] line
- **M18 closed (2026-10-11, test laptop 16 CPUs, 60 s):** compare mode **392 943 scripts** (v0.17.35: 360 713,
  +9%) + 5056 ipcload tasks (1 011 200 exchanges, 5056 children killed while waiting); full load (pool 6)
  **448 079** (v0.17.35: 447 028). `ipcbench`: ping-pong **6.6 µs**, channel 165–190 k msg/s × 4 KiB
  (645–744 MB/s), 16 MiB via channel 21–25 ms / via shared memory 5 ms. 0 deadlock reports, 0 measurements
  with negative time, `pass=1` in both modes. KVM 8 CPUs: 171 891 scripts, ping-pong 5.6 µs (self-test).
- Developer's measurement (v0.18.3, KVM, 4 CPUs): ping-pong **6 µs** per exchange; 26/26 (TCG and KVM), stress KVM 8 CPUs
  154 988 scripts.
- `/bin/ipcload`: the parent writes 4 KiB of a pattern into shared memory and rings via a channel, the child (spawn_ex:
  channel + read-only memory) computes the sum and replies – 200 exchanges; at the end the parent kills the child
  waiting in `chan_recv` (with mapped memory) and checks that its channel end disappears (EPIPE).
- Stress: a third task kind – one `ipcload` per control loop, **outside the script pool** (compare mode
  stays comparable; the IPC task takes a bit of CPU). New report row `ipc:` (tasks, exchanges, killed
  children).
- `/bin/ipcbench`: 8 B ping-pong (20 000), channel throughput (20 000 × 4 KiB one way: msg/s, MB/s),
  16 MiB via channel (4 KiB messages) versus shared memory (1 MiB chunks + doorbell), with checksums.
  Autostress runs it after the stress and prints the result.
- **`[RESULT]`** – the last line of autostress: `ver mode cpus ms scripts primes ipc idle pingpong_ns chan_msgs
  chan_mbs chan16_ms shm16_ms pass` (error: `pass=0 error="…"`). `stress-qemu.sh` waits for it and prints it;
  timeout + 180 s (measurement after the stress).
- `/bin/ipcdemo` – a demo to run in the shell: channel, `spawn_ex` with three handles (channel, console,
  memory), text back and forth, the child writes to shared memory, the parent reads after the doorbell.
- IPC TEST 5/5: ipcload, ipcdemo (output checked), ipcbench (result in the log). QEMU TCG: ping-pong ~240 µs,
  channel ~25 000 msg/s (~100 MB/s), 16 MiB: channel ~130 ms / memory ~75 ms.
- Self-tests 26/26 at 1, 2 and 4 CPUs, stress 8 CPUs PASS with `ipc:` and `[RESULT]`, no warnings.

## v0.18.3 — 2026-10-11

### M18.e: shared memory
- `kernel/user/shm.rs`: shared memory object – frames taken immediately and zeroed, size rounded up to
  4 KiB, at most 16 MiB. Reference-counted via `Arc` (handles + mappings); frames return in `Drop` when the last
  handle and the last mapping go away.
- `vm.rs`: a new region kind `Shared` – the whole object mapped at once in the mmap area, always NX, write only with
  the `MAP_WRITE` right. `munmap` of a shared region only as a whole (partial – EINVAL) and without freeing frames;
  `fault_in` does not substitute a private page in a shared region.
- **Process exit:** dropping the address space frees every mapped frame – a new `Drop for Process`
  first removes shared mappings (`release_shared`). Verified that without this the test detects corrupted data
  (the object's frames returned to the pool after one of the processes exited).
- Syscalls: 34 `shm_create(size)`, 35 `shm_map(h, prot)`, 37 `shm_size(h)` (no BKL, like brk / mmap).
  Handle: `MAP_READ|MAP_WRITE|DUP|TRANSFER`; `read`/`write` on it – EBADF.
- IPC TEST 4/4: `/bin/shmtest` – 29 checks: sizes and errors, zeroed memory, two mappings of the same
  pages in one process, read-only handle (writable mapping – EACCES), partial / full munmap,
  a writer child gets the handle via a channel, writes 64 KiB and rings via the channel, a reader child with
  a read-only handle computes the sum, write to a read-only mapping / jump into shared memory /
  access after munmap – child killed by #PF, the object lives after its handles are closed as long as it is mapped;
  zero frame leaks (checked by the suite).
- Self-tests 26/26 at 1, 2 and 4 CPUs (QEMU TCG, 4 CPUs twice), stress 8 CPUs PASS, no warnings.

## v0.18.2 — 2026-10-11

### M18.d: handles in messages, spawn_ex
- Developer's measurement (v0.18.1, KVM, 4 CPUs): ping-pong via a channel **8 µs per exchange** (message there and back,
  two process switches); stress KVM 8 CPUs 153 500 scripts – unchanged.
- `chan_send` with a list of handles (up to 8): handles are **moved** – they disappear from the sender's table, require
  `TRANSFER`, rights unchanged. The list is checked in full before anything is removed (exists, `TRANSFER`,
  no duplicates – EBADF / EACCES / EINVAL). No channel end may travel through that same channel
  (EINVAL; earlier in the design – only the sending end; the other end would also create a cycle). Send error
  (full queue, EPIPE, kill) – handles return to their original numbers.
- `chan_recv`: handles at the receiver get the lowest free numbers, numbers written to an array supplied by the process;
  not enough room for the numbers – EMSGSIZE (`info.handles` = how many), full handle table – EMFILE; in both
  cases the message stays in the queue. Handles in messages to a closed end – freed.
- 36 `spawn_ex(path, argv, map, n | flags)` – the child gets **only** the handles from the map [(parent handle,
  number in child)], n ≤ 16, number < 64 without duplicates, each requires `DUP`. Without a map the child does not even have
  a console. `spawn` (3 × stdio) and `spawn_ex` share common code (`spawn_common`); `spawn_child` takes
  the whole handle table.
- IPC TEST 3/3: `/bin/xfertest` – 32 checks: transfer and rights, EACCES without TRANSFER (handle
  stays), duplicate / bad number, both ends of its own channel (EINVAL), an end of another channel via a channel,
  EMSGSIZE and EMFILE without losing the message, freeing a channel end from an abandoned queue (EPIPE), `spawn_ex`
  errors, a child with a single handle (checks it has no other) gets a read-only file
  via a channel, reads, cannot write, replies; sender = parent's pid.
- Self-tests 26/26 at 1, 2 and 4 CPUs (QEMU TCG, 4 CPUs twice), stress 8 CPUs PASS, no warnings.
## v0.18.1 — 2026-10-11

### M18.c: channels
- `kernel/user/channel.rs`: a channel = a pair of endpoints, each with its own incoming queue (bidirectional).
  Messages up to 4 KiB, up to 64 in a queue, sender (pid) filled in by the kernel. Per-queue lock (PROCESS
  level, like a pipe), with only queue operations under it; data copied from the process before the lock and
  to the process after it. Waiting via a `WaitQueue` on atomics (`len`, `closed`) – no lost wakeups,
  interruptible by kill (EINTR). Closing the last handle to an endpoint: the queue is drained, the other side
  gets EPIPE (after receiving whatever had already arrived).
- Syscalls: 31 `channel_create`, 32 `chan_send`, 33 `chan_recv` (no BKL). Rights: sending requires `SEND`,
  receiving `RECV` (EACCES); `read`/`write` on a channel – EBADF. New errors: `EAGAIN` (-11, `CHAN_NONBLOCK`),
  `EMSGSIZE` (-90, message > 4 KiB or buffer too small – then the required size is in `info` and the message
  stays queued). The ABI already has room for handles in a message (M18.d; for now the handle count must be 0).
- IPC TEST 2/2: `/bin/chantest` – 28 checks: both sides, sender, empty message, EAGAIN on an empty and a
  full (64) queue, FIFO, EMSGSIZE, 4096 B, rights, EPIPE after close, ping-pong of 10,000 exchanges with a
  child (QEMU TCG: 122–250 µs per exchange), kill of a child waiting in `chan_recv` (its endpoint disappears).
- Profile fix (v0.18.0): when the syscall number range was extended, one name was missing – the `prof` table
  labels were shifted by one ("ctx switch" showed spawn:load, "TSC skew" – drv exec). The numbers were correct.
  Now there is a compile-time check: names must match the category numbers.
- Self-tests 26/26 on 1, 2 and 4 CPUs (QEMU TCG, 4 CPUs – 4 runs in a row), stress 8 CPUs PASS, no warnings.

## v0.18.0 — 2026-10-11

### M18.a–b: IPC design, handles with rights
- **M18.a** – IPC design in `ARCHITECTURE.md` ("IPC – channels, handles, shared memory"): handles with
  rights, channels (pair of endpoints, 4 KiB + 8 handles per message, 64 in a queue, sender filled in by the
  kernel), shared memory (max 16 MiB, always NX), `spawn_ex`, per-channel lock, syscall numbers 29–36,
  `[RESULT]` line. M18 roadmap: steps a–f.
- **M18.b** – descriptors became **handles**: a table entry = object + rights (`READ`, `WRITE`, `SEND`,
  `RECV`, `MAP_READ`, `MAP_WRITE`, `DUP`, `TRANSFER`). Initial rights match the previous behaviour (read-only
  file = `READ|DUP|TRANSFER`, pipe write end = `WRITE|DUP|TRANSFER`, console
  `READ|WRITE|DUP|TRANSFER`). Limit raised from 16 to 64 handles per process.
- New syscalls: 29 `handle_dup(h, mask)` – a copy with rights `old & mask` (rights never grow),
  30 `handle_info(h)` – object kind and rights. `read`/`write` without the right → `EBADF` (POSIX), copying
  (`dup`, `dup2`, `handle_dup`, child handles in `spawn`) without `DUP` → `EACCES`.
- Profile: room for syscalls 0–39 (new numbers do not collide with the #PF / interrupt categories).
- IPC TEST (new suite, 26 instead of 25): `/bin/handletest` – 23 checks: rights from the object, reducing,
  no escalation via `handle_dup(ALL)` / `dup` / `dup2`, EBADF / EACCES, a child after `spawn` gets a handle
  with the same rights and cannot increase them, limit 64; no frame leak.
- Self-tests 26/26 on 1, 2 and 4 CPUs (QEMU TCG), stress 8 CPUs PASS, no warnings.

## v0.17.35 — 2026-10-10

### Fixes before M18 – heap safety, cross-CPU test, two stress modes
- **Heap: a single block-size rule.** Small blocks (<= 2 KiB, alignment <= 16) are always rounded up to their
  class (power of 2), even when the per-CPU lists are disabled. Previously a block taken before
  `enable_cpu_caches` (e.g. 80 B as 80) and freed after (onto the 128 class list) would have handed 48 B of its
  neighbour to the heap. Today the lists are enabled right after heap init, so it never happened – but a change
  in startup order would have been enough. Now it is impossible.
- MM TEST 10/10: blocks with non-power-of-2 sizes taken before the lists are enabled, freed after, taken again
  and written in full (class size) – guard blocks intact. Verified against the old rule: the test catches the
  bug ("guard block 4 (1100 B) overwritten").
- ALLOC TEST 3/4: producers take blocks (12 sizes, all classes), fill them with a pattern, keep every fourth
  until the end, and pass the rest through a channel (SpinLock, at most 256) to consumers, which check the
  pattern, write over the block and free it – usually on a different CPU (4 CPUs: 14,860 of 18,000; 2 CPUs:
  6,103 of 9,000). No lost blocks and no leaks.
- **Stress: two modes, stated in the report** (`mode:` line). Default – comparative, unchanged (3 processes per
  CPU, at most 48). Full load: `DESOOS_STRESS_POOL=P` at build time (P processes per CPU, at most
  128) – e.g. `DESOOS_AUTOSTRESS=60 DESOOS_STRESS_POOL=6 ./make-usb.sh ...`. Results from different modes are
  not compared.
- Self-tests: 25/25 on 1, 2 and 4 CPUs (QEMU TCG).

## v0.17.34 — 2026-10-09

### Performance – M17b.h: per-CPU heap free lists (end of spinning on the `heap` lock)
- **The test laptop (16 threads)**, `spin wait` table: v0.17.32 – 49,797 scripts, v0.17.33 (stack cache) –
  51,068. In both, **the `heap` lock: ~70 million waits, 11 µs on average = 83% of all CPU time** spent
  spinning. The stack cache works (TLB shootdown: 373,494 → 476 requests, `sp:task` 235 → 126 µs), but next to
  the heap it is noise. This explains the slow file syscalls (270–420 µs with ~2.5 µs in the ramfs tree) – the
  kernel allocates paths and buffers in every syscall.
- Cause: the heap is a single address-sorted free list under an IrqSpinLock – walked on alloc (first-fit), and
  twice on dealloc (insertion + `shrink()` looking for the last node by walking the ENTIRE list on every free).
- `memory/heap.rs`: blocks up to 2 KiB (alignment <= 16) in classes 16..2048; each CPU has a free list per
  class – alloc / dealloc without a lock (interrupts disabled briefly). Empty list = a batch of blocks fetched
  in one visit under the lock; too long (~16 KiB per class) = half returned at once. Enabled after the heap
  self-test. `shrink()` gets the heap-end node from `insert_free` (no list walk). `used_bytes` excludes blocks
  on the lists.
- TLB 5 and ALLOC 1 tests: large blocks may land in heap holes – TLB 5 allocates 1 MiB at a time until the heap
  grows; ALLOC 1 requires a shootdown only if the heap grew.
- QEMU TCG 8 CPUs, 15 s: 650 scripts (v0.17.33: 559, v0.17.32: ~220).
- A/B: `ab/v0.17.33` (no heap lists), `ab/v0.17.32` (no heap lists and no stack cache).
- **Test laptop v0.17.34: 360,986 scripts + 180,491 primes in 60 s** (v0.17.33: 51,068, v0.17.28: 55,834) – 7x.
  `spin wait`: heap 3.0% CPU (was 83%), 37 million waits of 0.7 µs; 32% idle – the stress (pool of 48
  processes, 4 driver loops 18% busy) limits itself. Scheduler lock: 23% of acquisitions waited
  (28.7 million acquisitions, 4.1 s), process table 23 s of sleep. **M17b closed.**

## v0.17.33 — 2026-10-09

### Performance – M17b.g: task stack cache (no `stack-pages` lock on spawn / reap)
- **The test laptop (16 threads)** v0.17.32 (CPU time profile, 16 CPUs, 60 s): 53,234 scripts; per script
  `spawn` 5.2 ms CPU (of which loading the child 4.1 ms), `write` 1.9 ms, `stat` 1.1 ms; file operations at
  270–420 µs each, although the ramfs tree is held ~2.5 µs per operation. 45% of spinlock acquisitions waited
  (93 million of 205 million).
- Profile extended: `spawn` split into `sp:readfile` (program file into memory), `sp:elf+pt` (address space,
  segments, stack), `sp:task` (kernel stack + scheduler); new **spin wait** table – spinning time on spinlocks
  per lock name (TSC on a single CPU – preemption disabled).
- QEMU 8 CPUs: 38% of CPU time is spinning on `stack-pages` (20 ms on average!) in `sp:task` and `reap`. This
  global IrqSpinLock was held while creating a task's kernel stack across allocating and zeroing 16 frames,
  and while freeing it – across unmapping and a TLB shootdown to all CPUs, waiting for acknowledgements.
- **Stack cache** (`sched/stack.rs`): the stack of a finished task stays mapped (`MAPPED` bit, slot free)
  – spawn takes the lowest free slot as before and, if it has a stack, uses it without allocation, zeroing or
  locking; reap without unmapping and shootdown. At most 256 stacks (16 MiB), excess freed the old way.
  Frame-leak tests and stress count free frames after `flush_cache()` (unmaps the stack cache).
- QEMU TCG 8 CPUs: 559 scripts / 15 s (without the stack cache 145 / 10 s); `stack-pages` – 1 wait.
- A/B: `./ab-usb.sh v0.17.32 "/media/<user>/<usb-stick>"` – the same profile without the stack cache.

## v0.17.32 — 2026-10-09

### Measurement – M17b.f: kernel entry profile (time per syscall / exception / interrupt)
- **The test laptop (16 threads)** with v0.17.31: 50,987 scripts – +11% over v0.17.30 (45,773), but still ~9%
  below v0.17.28 (55,834). Per-script lock statistics unchanged, so the missing time is in the execution path
  itself.
- New module `user/prof.rs`: call count and TSC cycles (`rdtscp` – time and CPU number in one instruction),
  per CPU on separate cache lines. Measured: every syscall (from entry, including waiting for the BKL, to
  SYSRET), process #PF (lazy pages), PIT IRQ, LAPIC timer, switch IPI, task switch (excluding `sched_switch`
  itself), reap, process exit, child creation in `spawn` (`spawn:load`) and the stress loop's `exec`.
- Autostress / `stress`: the 12 most expensive entries – count, average µs, % of all CPU time, µs per script.
  Syscalls that may sleep (`(sleeps)`) report wall time, not CPU time.
- Autostress lines carry the version: `[AUTOSTRESS v0.17.32]` – a photo from the test laptop immediately shows
  which build was running (`stress-qemu.sh` recognises both formats).
- Fix after the first boot on the test laptop (panic in `prof.rs`: attempt to add with overflow): the TSCs of
  the Ryzen cores are not perfectly synchronised – a measurement started on one CPU and finished on another gave
  `t1 < t0`, and the subtraction wrapped around ~2^64 cycles. Such measurements are now counted separately
  (`TSC skew`, time 0), and the sums saturate.
- Second boot on the test laptop: a nonsensical table (`stat` 64 ms on average, `spawn` 6248% CPU) – the TSC
  offsets between cores are large, so every measurement with a migration was garbage in both directions
  (40,745 negative). The profile now measures **task CPU time**: the scheduler credits a task with the cycles
  from getting on a CPU to leaving it, both reads on the same CPU (`sched::task_cpu_cycles`). Sleep and other
  tasks' time are not counted; the `check:` line = number of negative measurements (must be 0).

## v0.17.31 — 2026-10-09

### Performance – M17b.e: per-CPU data and counters on separate cache lines (false sharing)
- Bisection on the test laptop (`./ab-usb.sh`, 60 s, 16 CPUs): v0.17.27 – 54,382, v0.17.28 (file objects,
  pipes) – 55,834, v0.17.29c (v0.17.28 + only #PF without IST) – 51,564, v0.17.30 with the old program heap –
  47,556, v0.17.29 / v0.17.30 – 47,880 / 45,773. The v0.17.29c change (#PF gate, per-CPU array) is not executed
  during stress, yet it cost ~7% – a symptom of dependence on the memory layout of variables.
- Cause: dense per-CPU arrays (`[AtomicU32; 16]` – 16 CPUs in 1–2 cache lines) written on hot paths – the
  preemption counter and held-spinlock counter (every acquire / release), the scheduler lock state, quantum,
  NEED_RESCHED, ticks – plus global statistics counters (`fetch_add` from every CPU: spinlock acquisitions
  ~200 million / 60 s, scheduler lock, syscalls). Every write invalidates the line on the other CPUs.
- New module `arch/x86_64/percpu.rs`: `PerCpu<T>` (each element on its own 64 B line, indexed like an array,
  `per_cpu!`), `PerCpuCounter` (each CPU adds to its own, reading sums them), `CacheLine<T>`.
  Migrated: all of the kernel's per-CPU arrays (cpu, spin, scheduler, smp, tlb, vm, stress), the spinlock,
  scheduler lock, BKL and syscall counters; `RawSpin`, site statistics entries and `SCHED_OWNER` – each on its
  own line.
- QEMU TCG: 1 CPU, 20 s – 693 scripts (v0.17.30: ~550, +25%); 4 CPUs, 15 s – 524 (~400–450).

## v0.17.30 — 2026-10-08

### Measurement – M17b.d2: process memory counters, fault-around as a knob
- **The test laptop (16 threads)** (16 CPUs, 60 s) with v0.17.29: 47,880 scripts (v0.17.27: 53,809, −11%);
  `SMP=8 ./stress-qemu.sh`: 38,363 (41,328). Locks unchanged (BKL 0.26 s, scheduler 2%, ramfs 2.2 s); process
  table 101 s (74 s).
- `cpus` / autostress: "process memory: N page faults -> M pages, K pages via kernel copy, brk/mmap".
  Under stress ~0.5 #PF per process – lazy pages are not the cause.
- Fault-around (`vm::FAULT_AROUND`, pulling in neighbouring pages on #PF) – measured and disabled (1):
  QEMU TCG 1 CPU, 3 × 20 s: 1 page – 553 scripts, 16 pages – 515, old 256 KiB heap in `.bss` – 541.
  Per-script cost on 1 CPU did not increase compared to the old allocator; the drop on the test laptop needs to
  be confirmed by another measurement (variation between runs / temperature).

## v0.17.29 — 2026-10-08

### Added – M17b steps c and d: #PF without IST, process memory (brk, mmap, lazy pages)
- #PF without IST: from ring 3 handled on the task's kernel stack (may take locks / wait); a kernel stack
  overflow ends in #DF (IST) with guard-page detection (ARCH TEST 8/8). The "#PF during #PF" flag is now
  per CPU (it was shared by all CPUs).
- Process memory (`kernel/user/vm.rs`): heap, mmap and stack regions; pages on first access
  (#PF from ring 3 or a copy by the kernel). Syscalls `brk` (26), `mmap` (27), `munmap` (28; also
  partial regions). The stack grows lazily up to 8 MiB. Process #PF without BKL.
- Program library: an allocator on brk / mmap instead of a 256 KiB array in `.bss` – processes no longer map
  64 frames for the heap up front; large blocks (> 64 KiB) – their own mmap region, freed with munmap.
- FILE TEST 4/4: `/bin/memtest` (23 checks: brk, 64 MiB mmap with a few pages used, partial munmap, read into
  untouched pages, 4 MiB Vec, 20,000 small allocations, growing stack, #PF after munmap and overflowing the
  8 MiB stack kill only the child; frames are returned). USER TEST 4/9: #PF from ring 3 on the task stack.

## v0.17.28 — 2026-10-08

### Added – M17b steps a and b: file objects, dup / dup2 / seek, pipes
- A descriptor points to an object: `Fd::File(Arc<OpenFile>)` – copies (dup, dup2, child descriptors at spawn)
  share the position, as in Unix. New syscalls: `dup` (22), `dup2` (23), `seek` (24; console / pipe – ESPIPE).
- Pipes: `pipe` (25) – 64 KiB kernel buffer, read waits for data (0 = no writers), write waits for space
  (EPIPE when there are no readers), kill / Ctrl+C interrupts the wait. A process closes its descriptors at
  exit (`exit_current`), not at reap.
- Shell: pipelines `a | b | c` (programs from /bin plus echo, pwd, help, history), with redirections
  (`primes 30 | cat | cat > plik`), in the background (`&` at the end).
- Program library: `dup`, `dup2`, `seek`, `pipe`. New test programs `/bin/fdtest`, `/bin/pipetest`.
- New self-test suite FILE TEST (25 suites): file objects (24 checks), pipes (18 – including
  200 KiB through `cat`, a reader waiting for a writer), pipes in the shell.

## v0.17.27 — 2026-10-08

### M17a closed
- **The test laptop (16 threads)** (16 CPUs, autostress 60 s) with v0.17.27: **record 53,809 scripts**
  (v0.17.26: 50,524, +6.5%; record before g10–g16: 45,802, +17.5%); ramfs tree 2.2 s of waiting (505 s); BKL
  0.23 s; scheduler lock 2% waits. `SMP=8 ./stress-qemu.sh` (KVM): 41,328 scripts.
- "Done when" conditions met: 99% of syscalls without BKL and in parallel (NOBKL TEST 1/9), BKL off the hot
  paths, stress and self-tests without errors. Summary and open threads – `ROADMAP.md` (M17a). Next:
  M17b – file objects + process memory.

### Changed – M17a step g16: ramfs tree under a spinning reader–writer lock
- **The test laptop** (16 CPUs, 60 s) with v0.17.26: **record 50,524 scripts** (v0.17.25: 45,606, +10.8%),
  scheduler lock 2.3 s (6.5 s). What remained was the ramfs tree: 438 thousand read waits (30%), 505 s –
  spinning before sleeping resolved only 31 thousand.
- New `spin::RwSpinLock`: many readers or one writer, spinning instead of sleeping (tree sections take µs,
  while sleep and wakeup cost two passes through the scheduler), writer preference, preemption disabled,
  counts as a held spinlock (sleeping under it = panic), deadlock detection (HPET, 2 s report / 10 s panic).
  Statistics in `cpus`: "spin rwlock …" (acquisitions, waits, wait and hold time).
- ramfs: tree under `RwSpinLock`; `read_dir` and `stats` no longer take (sleeping) file locks under the tree –
  they collect file Arcs and read sizes after releasing it; a removed node is freed outside the lock.
- QEMU TCG 4 CPUs 20 s: waiting on the tree ~4.2 s → 42 ms.

## v0.17.26 — 2026-10-08

### Changed – M17a step g15: wait without scanning tasks, brief spinning before sleeping
- `SMP=8 ./stress-qemu.sh` (KVM) with v0.17.25: **38,352 scripts** (v0.17.23: 16,560); locks negligible.
- **The test laptop (16 threads)** (16 CPUs, 60 s) with v0.17.25: **45,606 scripts** (v0.17.19: 37,578, +21%;
  record v0.17.16: 45,802), 2% idle, BKL 0.24 s, scheduler lock 12% waits, 6.5 s (children_of holds it 4 s –
  946 thousand task list scans), ramfs tree: 30% of reads wait, 536 s; process table 33 s.
- `wait` without `children_of`: a process counts its live children (`Process::live_children`: spawn +1, child
  exit −1 in the same section as the zombie entry, adopted in reparent +n); a specific child – O(1) lookup.
- KMutex / KRwLock: 200 × `pause` before sleeping (a few µs; `SPIN_ITERS`, disabled in g9). After g13/g14
  sections take µs, while sleep + wakeup cost two passes through the scheduler. "spun" in the report shows how
  many waits were resolved by spinning. (QEMU TCG 4 vCPUs on 2 cores – fewer scripts, as expected on an
  overloaded host; representative: KVM and the test laptop.)

## v0.17.25 — 2026-10-08

### Fixed – false spinlock deadlock (regression from v0.17.23)
- `./test.sh` (TCG, 4 CPUs): PANIC "spinlock 'heap': deadlock (CPU 0 waited > 10000 ms)" in ALLOC TEST –
  the report said "waiting 17,364 ms", although the whole run took ~19 s. In g13 deadlock detection (spinlock,
  scheduler lock, BKL) moved from HPET to TSC, and TSC can be unreliable (TCG, differing per-core TSCs) –
  which is why it was on HPET from the start. This also explains the occasional self-test FAILs right after a
  build.
- Deadlock / long-wait detection is back on HPET – read only at the first check (every 1024 / 4096 spins),
  never under the lock. TSC only in wait statistics (`clock::tsc_wait_us`: same CPU, results > 10 s
  discarded).

## v0.17.24 — 2026-10-08

### Fixed – M17a step g14: wall clock without CMOS ports
- `SMP=8 ./stress-qemu.sh` (KVM) with v0.17.23: **16,560 scripts** (v0.17.22: 6279 – 2.6×), scheduler lock
  4% waits (192 ms), process table with no waiting. What remained was the ramfs tree: 441 thousand of 480
  thousand reads wait (92%), 815 s; 44% idle.
- Cause: `rtc::now()` (directory timestamp on create / mkdir / remove) called UNDER the tree write lock –
  ~45 CMOS port operations (under KVM each one is an exit to QEMU), sometimes spinning while the RTC updates.
  On top of that, `cmos()` had no cross-CPU lock (shared index register 0x70).
- RTC read once at boot (`rtc::init`); `rtc::now()` = boot reading + uptime (conversions
  `DateTime::to_unix` / `from_unix`). `rtc::read_hw()` – hardware read.
- TIME TEST 7/8 checks date conversions (1970, 29.02.2000, 2100) and clock agreement with the RTC (±2 s).
- QEMU TCG 4 CPUs 15 s: ramfs tree waits 833 → 252, 6.9 s → 2.5 s.

## v0.17.23 — 2026-10-08

### Fixed – M17a step g13: time measurement no longer extends lock hold times
- `SMP=8 ./stress-qemu.sh` (KVM) with v0.17.22: 6279 scripts; scheduler lock 87% waits, 299 s, although held
  ~1.3 s in total (wait_event ~1 µs per acquisition). Cause: after waiting for a lock (scheduler, spinlock,
  BKL) the wait time was computed by reading the HPET – AFTER the lock had been taken. HPET is MMIO: under KVM
  an exit to QEMU (serialised across vCPUs, tens of µs), on hardware ~1 µs – longer than the whole section.
  Every wait extended the hold time, so the next waiters waited longer (self-reinforcing). Same in KMutex /
  KRwLock (process table, ramfs tree): wait end and hold sample read under the lock.
- Spinlocks, scheduler lock, BKL: waiting measured with TSC (`clock::tsc` / `tsc_us`, same CPU).
  KMutex: hold time – TSC + CPU number (`rdtscp`; CPU change = sample skipped). KMutex / KRwLock:
  wait end (HPET) read after wakeup, BEFORE taking the lock.
- QEMU TCG 4 CPUs 15 s: process table held 36 ms (previously ~1.7 s per 20 s).

## v0.17.22 — 2026-10-08

### Changed – M17a step g12: tick without the scheduler lock + who takes it
- `SMP=8 ./stress-qemu.sh` (KVM) with v0.17.21: **6031 scripts** (v0.17.20: 5075, +19%), process table
  536 s of waiting (1239 s), but scheduler lock 85% waits, 314 s.
- Timer tick without the scheduler lock: every CPU took it every 1 ms just to account the task's CPU time and
  quantum (test laptop: ~16 thousand acquisitions/s). Now CPU time (`cpu_ticks` – atomic), quantum (per CPU)
  and "tasks are ready" (`READY_N` counter) without the lock; the BSP takes it only when the nearest wakeup
  deadline has arrived (`NEXT_WAKE`). QEMU TCG 4 CPUs 15 s: `ap_tick` 4535 acquisitions → 0, `on_tick`
  10,668 → 2667.
- `cpus` / autostress: "scheduler lock by site" – acquisitions, waiting and holding per function (schedule,
  wait_event, sleep_until, spawn_in, exit, children_of, with_process, on_tick, reap …). Site table shared
  with the BKL (`bkl::SiteTable`).

## v0.17.21 — 2026-10-07

### Changed – M17a step g11: process exit wakes only the parent
- `SMP=8 ./stress-qemu.sh` (KVM) with v0.17.20: PASS, 5075 scripts, but process table: 48% of acquisitions
  sleep, **1239 s of waiting**, held 43 s out of 60 s; scheduler lock 75% waits. Causes: every process exit
  woke ALL parents waiting in `wait` (a single queue) – each scanned the task list under the scheduler lock
  and took the process table; `on_exit` held the process table while taking the scheduler lock 3× (including
  a scan of all tasks in `reparent`).
- A parent waits in one of 64 queues chosen by its own number – a process exit wakes its parent
  (and init, when it adopts zombies), not everyone.
- `Process::has_children` – a process that never had children exits without `reparent` and without looking
  up init (a single parent check remains under the process table).
- QEMU (TCG, 4 CPUs, 20 s): waiting on the process table 6.8 s → 3.1 s, scheduler lock 1.5 s → 1.1 s.

## v0.17.20 — 2026-10-07

### Changed – M17a step g10: sleeping locks wake a single waiter
- The test laptop (16 threads) with v0.17.19: 37,578 scripts, scheduler lock 62% waits (235 s), process table
  357 s, ramfs tree 1108 s. Cause: every KMutex / KRwLock release woke ALL waiters – a thundering herd of
  wakeups through the scheduler lock, while only one gets the lock anyway.
- KMutex: sleeper counter; release wakes one (`WaitQueue::wake_one`, `sched::wake_one_channel`),
  and only if someone is sleeping.
- KRwLock: separate reader and writer queues. A writer release admits the group of waiting readers (or wakes
  one writer); the last reader wakes one writer.
- QEMU: self-tests 24/24 (1, 2, 4 CPUs), autostress 20 s on 4 CPUs – PASS.

## v0.17.19 — 2026-10-07

### Changed – M17a step f3b: allocation-free scheduler queues
- The test laptop (16 threads) with v0.17.18 came out worse: 36,689 scripts (41,667), scheduler lock 79%
  waits, 335 s (232 s), process table 768 s. Suspicion: f3a kept the queues in BTreeMap / Vec – every sleep
  and wakeup allocated memory under the (heavily contended) heap lock, with interrupts disabled, while holding
  the scheduler lock.
- Allocation-free queues: intrusive doubly linked lists embedded in the task (ready queue, WaitQueue channel
  buckets – 256, list of tasks with a deadline), number → task in 1024 buckets (chain in the task). The tick
  scans only tasks with a deadline. `reap` reserves space for dead tasks before taking the lock.
- New `./stress-qemu.sh`: the same autostress as on the test laptop, but in QEMU on the host (KVM if
  available; as many CPUs as cores, at most 16; `SECS=60` by default) – result on screen, exit code 0/1/2, log
  `stress-qemu.log`. First here, then the USB stick.

## v0.17.18 — 2026-10-07

### Changed – M17a g9 + f3a: no spinning, scheduler without scanning the task list
- The test laptop (16 threads) with v0.17.17: spinning before sleeping hurt – 6% idle (CPUs busy spinning),
  41,667 scripts (−9%); ramfs tree 910 s, process table 216 s, **scheduler lock 65% waits, 232 s**.
- g9: spinning disabled (`SPIN_ITERS = 0` in sched/sync.rs; the "spun" counters remain).
- f3a: the scheduler no longer scans all tasks under its lock. New structures: ready queue
  (FIFO – round-robin as before), number → task map, per-WaitQueue-channel sleeper lists, sorted
  deadline list. `schedule` – O(1), `wake_channel` – only the channel's tasks, tick – only expired ones,
  `ap_tick` / `on_tick` ("anything ready?") – O(1), task lookup – O(log n). `reap` on spawn only when there
  are dead tasks (previously on every spawn). Task list: `swap_remove` on cleanup.
- QEMU (4 CPUs, stress 3 s): ~113 scripts (v0.17.17: ~100–108).
## v0.17.17 — 2026-10-07

### Changed – M17a step g8: spinning before sleeping, several stress loops
- Test laptop (16 threads) on v0.17.16: VFS 2 writes, 0 waiting (was 668 s). Contention moved to the ramfs tree (409 s, ~1 ms per
  wait for sections lasting microseconds – the cost is sleeping and waking via the scheduler) and
  the process table (114 s). 44% idle, 45 802 scripts, stress loop 90% busy.
- KMutex and KRwLock: on a contended lock, first up to 2000 `pause` spins (a few dozen µs, SMP
  only), only then sleep. `cpus`: "% slept, % spun" (KMutex), "(N by spinning)" (KRwLock).
- Stress: driver loops as separate kernel tasks without the BKL – 1 per 4 CPUs, at most 4 (test laptop: 4), pool of 48
  shared between them, each with its own job numbers. Result: "N stress driver(s) X% busy" (average).

## v0.17.16 — 2026-10-07

### Changed – M17a step g7: ramfs with its own locks
- Test laptop (16 threads) on v0.17.15: 44 946 scripts (+14%), but VFS still 668 s of waiting (710 s) – 405k writes
  (mkdir/echo/rm in /stN) blocked readers (exec from /bin), and a reader held the lock for the whole
  file.
- `ConcurrentFs` (fs/mod.rs): `&self` operations for file systems with their own locks, including atomic
  `read_all` / `write_whole` / `append`. `FileSystem::concurrent()` – Some for ramfs, None for FAT32.
- ramfs: directory tree under a `KRwLock` ("ramfs tree" in `cpus`) – lookup for reading, create / mkdir /
  remove for writing; each file's contents under its own Mutex (Arc) – copying data (e.g. a program on
  exec) without holding the tree and without blocking other files.
- VFS: ramfs operations under FS_LOCK for reading (all of them, including file writes); for writing only mounting
  and FAT32. `remove` checks the mount point and removes under the same read lock.
- A named `KRwLock` registers itself on first use and unregisters when dropped (ramfs
  mounted in tests); ramfs "/" goes to the heap first, then the first operation.

## v0.17.15 — 2026-10-07

### Changed – M17a step g6: VFS readers–writer
- Test laptop (16 threads) on v0.17.14: VFS (a single KMutex) – 2.05M acquisitions, 31% wait, **710 s of waiting** in a 60 s test (on average
  ~12 tasks constantly asleep in the queue); stress loop 92% busy; 64% idle.
- New `KRwLock` (sched/sync.rs): sleeping readers–writer lock, reentrant, a queued writer blocks
  new readers, reader → writer = panic (instead of deadlock); state under an IrqSpinLock.
- FS_LOCK is a `KRwLock`. `FileSystem` got shared reads (`stat_shared`, `read_shared`,
  `read_dir_shared`, `shared_reads`) – ramfs has them (they only read the tree), FAT32 doesn't. stat / read /
  read_dir / read_file (including loading the ELF when starting a program) on ramfs take the lock for reading,
  many at once; modifications and FAT32 – for writing. `cpus`: "sleeping lock vfs: N reads + M writes, waited ...".
- KMutex hold time measured with the HPET every 16th acquisition (×16) instead of the TSC – v0.17.14 showed 33 815 s
  of holding in a 60 s test (the holder sleeps and changes CPU; the test laptop's per-core TSCs differ).
- Stress: `sched::task_exists` (without copying the task list) instead of `task_info` in the driver loop.

## v0.17.14 — 2026-10-07

### Added – M17a step g5: sleeping-lock measurement
- Test laptop (16 threads) on v0.17.13: BKL 5.0 s of waiting (before g: 173 s), 0 lost PIT interrupts, scheduler lock
  55.7 s (was 124 s). Still 63% idle and 38 548 scripts – tasks are waiting asleep.
- Named KMutex (`KMutex::new_named`, `Mutex::new_named`): acquisitions, acquisitions with waiting (once per `lock`),
  wait time (HPET) and hold time (TSC). Named: VFS (FS_LOCK), block layer, process table (zombies),
  captured output. `cpus` and the autostress screen: "sleeping lock ..." lines.
- Stress: "driver N% busy" in the PASS line – how much time the driver loop works outside its 2 ms sleep (close to 100% =
  stress limits itself). In QEMU (4 CPUs): 83%.
- `[NOBKL TEST]` 9/9 also prints the sleeping-lock lines.
- Stress result (autostress, `stress` command) in several short lines (load / jobs / spin / alloc / BKL)
  instead of one line wider than the screen (developer's request).

## v0.17.13 — 2026-10-07

### Changed – M17a step g4: timer interrupts without the Big Kernel Lock
- Test laptop (16 threads) on v0.17.12 (full 60 s, PASS): 58% idle, 39 428 scripts (new pool), BKL 46 s of waiting – of which
  ~38 s is interrupts interrupting the kernel (LAPIC timer 26.2 s, PIT 9.7 s, resched IPI 2.6 s). Scheduler
  lock: 46% of acquisitions wait, 124 s (that's the next step – f3).
- The PIT tick, LAPIC timer and switch IPI don't take the BKL on entry (exceptions.rs). Their work: tick
  counter (atomic), waking sleepers and the quantum (scheduler lock), watchdog, tick hook.
- PS/2 keyboard polling in the tick (decoder and shell input still under the BKL): only when the interrupted context
  holds the BKL or the BKL is immediately free – new `bkl::try_acquire_tagged` (without queueing); otherwise on
  the next polling tick (every 5 ms). IRQ1 takes the BKL as before.
- QEMU (4 CPUs, 3 s stress): BKL ~330 acquisitions (v0.17.12: ~1.9k), ~100 scripts (~88).

## v0.17.12 — 2026-10-07

### Changed – M17a step g3: process start and exit without the BKL, heavier stress
- Test laptop (16 threads) on v0.17.11: BKL waiting 36.7 s (v0.17.10: 57.5 s, before g: 173 s), but stress 76% idle.
  Top of the table: syscalls under the BKL 308k (that's `exit` – one per process) and task start 308k (process
  start – the BKL taken only to release it before jumping to ring 3).
- `exit` without the BKL: SYS_EXIT takes the BKL-free path, `exit_current` doesn't take the BKL (everything it touches
  has its own locks). The address space is still freed in `reap` under the BKL.
- A process starts without the BKL (`sched_new_task_start` takes it only for kernel tasks, `enter_user` releases it
  only if held).
- Stress: kernel tasks (spinlocks, allocations) run without the BKL the whole time, including in `sleep_ms` (previously the BKL came back
  every round just for the sleep – 187k "end of bkl::unlocked" acquisitions). Process pool 3 per CPU, at most 48
  (was 2 per CPU, at most 12), captured-output buffer 128 entries. **Script counts from this version on are not
  comparable with older ones.** In QEMU (4 CPUs): ~88 scripts in 3 s instead of ~55, BKL ~1.9k acquisitions
  instead of ~4.2k.

### Fixed (test)
- `[SMP TEST]` 5/5 on KVM once reported "no xmm process ever moved to another CPU": sampling `cpu_mask` every
  5 ms missed migrations of processes that had already finished (processes now start without the BKL and on KVM finish
  within a few dozen ms). The scheduler counts process migrations (`user_migrations`), the test checks the counter.
- Test laptop, first run of the heavier stress: after ~7 s "job 38190 ended with None" – at ~20k
  processes/s the exit log (256 entries) pushed out an entry before the stress loop checked it. Now
  EXIT_LOG = 2048 (128 KiB), CAPTURED_LOG = 256; stress says so explicitly when an entry has already dropped out.
- `[INIT TEST]` 7/9 (once locally): the inner `sh -c` finished before the test set init – the orphan went
  to the kernel. The init-shell script starts with `sleep 200`.
- Note from this run: the scheduler lock waited on 52% of acquisitions, 17.5 s in a ~7 s test (~15% of 16 CPUs' time) –
  at this load per-CPU queues (f3) start to matter.

## v0.17.11 — 2026-10-07

### Changed – M17a step g2
- Test laptop (16 threads) on v0.17.10: BKL waiting 173 s → 57.5 s (−67%), acquisitions 3.85 → 1.57M. Script count
  unchanged (39 482) – stress has a fixed pool of 12 jobs and a 2 ms loop, so it measures job latency, not
  throughput; mostly idle CPUs were waiting on the BKL.
- One idle CPU reaps at a time (`REAPER`) – previously all of them woke up and queued for the BKL
  for the same finished task (143k acquisitions, 78% with waiting).
- Preemption from an interrupt (`preempt_irq`): if the interrupted context didn't hold the BKL, after returning
  from the switch the BKL is not re-taken – previously it was taken only to be released on exit.
- Statistics: return after switch split into wait_event / sleep / yield / preempt; "% idle" in the stress
  result and an "idle" line in `cpus` (time in the idle task, measured in `schedule()` on switch).

### Fixed
- The process exit log (`exit_info`) was protected only by the BKL + IF = 0, but also written from BKL-free
  syscalls (kill during a syscall) – two concurrent writes could lose an entry. Now its own `IrqSpinLock`
  (level 225, `EXIT_LOG`).

## v0.17.10 — 2026-10-07

### Changed – M17a step g1: idle loop without the Big Kernel Lock
- g0 measurement on the test laptop (16 CPUs, 60 s): of 173 s of BKL waiting, 129 s (74%) is "wake from hlt" – the idle loop
  held the BKL, released it for `hlt` and re-took it after EVERY wakeup (2.37M times, 89% with waiting),
  just to call `reap` and go back to sleep. It was woken mainly by TLB shootdown IPIs (4.8M), which themselves don't
  take the BKL.
- Now idle runs without the BKL; it takes it only for `reap` and only when there are finished tasks (counter
  `DEAD_TASKS`, incremented in `sched::exit`, decremented in `reap`). New site in the statistics: "idle: reap
  dead tasks"; kernel start: "boot (kernel_main)".
- BKL statistics: without LAPIC calibration (1 CPU) hold time = 0 instead of a TSC cycle count.

## v0.17.9 — 2026-10-07

### Added – M17a step g0: who takes the Big Kernel Lock
- BKL statistics per acquisition site (`bkl.rs`): number of acquisitions, how many waited, wait time and hold time
  (TSC of the same CPU). Key: file:line (`#[track_caller]`) or a name (`bkl::tag`). Lock-free table.
- Named sites: interrupt entry split into PIT / LAPIC timer / resched IPI / devices (MSI) /
  exceptions × interrupted process or kernel; return after switch, task start, syscall under the BKL, process
  exit, wakeup from `hlt`, end of `bkl::unlocked`, `yield_if_contended`, AP start.
- `cpus` (and the autostress screen): "BKL by site" – the 8 sites with the largest wait + hold time.
- `[NOBKL TEST]` 9/9: all acquisitions attributed to sites, syscall under the BKL counted, hold time
  measured; the test log shows the table.

### Notes
- In QEMU (4 CPUs, self-tests) at the top: return after switch, PIT tick and LAPIC timer interrupting the kernel,
  wakeup from `hlt`. Test laptop: see v0.17.10.

## v0.17.8 — 2026-10-06

### Changed – M17a step f2: scheduler without the Big Kernel Lock
- The task list and scheduler state are now protected only by the scheduler lock (f1). Without the BKL: waiting
  (`WaitQueue::wait_until` → new `sched::wait_event` – condition and sleep under the scheduler lock, a wakeup
  from another CPU isn't lost), waking, `sleep`, `yield`, `spawn`, `reap`, `tasks`, `kill`. All
  `bkl::with` from e2 removed.
- BKL across task switches (like `release/reacquire_kernel_lock` in Linux 2.x): `schedule()` releases it
  just before the switch (`Task::bkl_dropped`), `after_switch()` re-takes it, after releasing the scheduler
  lock; a new task – in `sched_new_task_start`. While holding the scheduler lock the BKL may be released, but
  must not be waited for.
- `sleep` and `yield` syscalls without the BKL (`cpus`: new "sleep/yield" counter).
- Task stack pages (`stack-pages`), captured stdout and the shell line on an `IrqSpinLock`.
- `[NOBKL TEST]` 7/8: wakeup storm without the BKL (k tasks × 3000 generations) and concurrently `sleep(100)` in processes;
  8/8: killing processes sleeping without the BKL – they exit shortly, not at the end of the sleep.
- `build.sh`: `rustup target add` only when the target is missing (offline build).

### Fixed (during the step)
- A task returned from sleep without the BKL: an interrupt between going to sleep and `after_switch` took the
  `bkl_dropped` flag and released the BKL. `preempt` now preserves the interrupted context's flag; `sleep_until`
  and `wait_event` assert that whoever waited with the BKL returns with the BKL.
- Deadlock "CPU 2 waits for 'stack-pages', held by CPU 1": an interrupt in a section under a `SpinLock` (IF = 1)
  waited for the BKL, and the BKL owner waited for that SpinLock. Rule (ARCHITECTURE.md): a lock taken both with
  and without the BKL must be an `IrqSpinLock`.

- `bkl::held()` read the CPU number and the owner with IF = 1 – a task migrated to another CPU between
  the reads got a wrong result (since f2 the BKL follows the task across switches): spurious panic "wait_event
  returned without the BKL" (~1 in 15 test runs), and `enable_and_hlt` could go to sleep holding the BKL. Now read
  with IF = 0.

### Notes
- Interrupt entry (timer tick) still takes the BKL – that's step g.
- QEMU TCG with 8 CPUs on a 2-core host: `[TIME TEST]` 7/8 (ticks vs. RTC, before SMP start)
  can show ~400–500 ticks/s – the host can't keep up with emulation; 1, 2 and 4 CPUs – 24/24.
- Test laptop (16 CPUs, 60 s autostress): PASS – BKL taken 3.65M times (v0.17.7: ~12M), 171 s of waiting;
  scheduler lock: 19% of acquisitions wait, 9.8 s total (~1% of CPU time); 41 140 scripts (unchanged – the bottleneck
  is still the BKL). Per-CPU queues (f3) postponed until after M17b, next step g.

## v0.17.7 — 2026-10-05

### Added – M17a step f1: scheduler lock (alongside the Big Kernel Lock)
- The task list and scheduler state under their own lock (`lock_sched`, `sched/mod.rs`). For now taken under the BKL –
  it protects the same thing, so behaviour doesn't change; in f2 the BKL will disappear from the scheduler path.
- Recursive lock on the same CPU (wake → kick, sleep → block → schedule), always with IF = 0 (the timer
  interrupt takes it too), outside lockdep.
- Held ACROSS task switches: the old task takes it in `schedule()`, the new one releases it – after returning from
  its own `schedule()` or in `sched_new_task_start` (task_trampoline, before `sti`). The per-CPU depth is
  saved in the task (`Task::sched_depth`) and restored on return, also on another CPU.
- `sched()` asserts the BKL and the scheduler lock; `schedule()` – that the next task isn't
  current on another CPU.
- `[NOBKL TEST]` 6/6: ping-pong of two tasks via a WaitQueue (2 × 1000 wakeups; a lost one = hang) while
  tasks endlessly `yield` on many CPUs; afterwards the lock is free, depth 0.
- `cpus`: scheduler lock acquisitions, waiting (today 0% – under the BKL nobody waits; after f2 this is data for the decision
  on per-CPU queues).

### Notes
- The first version of test 6 hung with 8 CPUs: the `yield` tasks held the BKL in a tight loop (a kernel task
  holds the BKL by default) and starved the rest. Now they run without the BKL, with a bit of work between switches.

## v0.17.6 — 2026-10-05

### Added – M17a step e2: processes without the Big Kernel Lock
- `spawn`, `wait`, `kill`, `getppid` without the BKL. The zombie table (`procs.rs`) already had its own lock (KMutex –
  SMP-safe since e1); the task list takes the BKL only briefly: public scheduler functions
  (`spawn`, `reap`, `tasks`, `task_info`, `with_process`, `children_of`, `reparent`, `request_exit`,
  `current_on`...) via `bkl::with`.
- `sched()` asserts that the BKL is held – accessing the task list without the BKL is a readable panic
  (error reports: `sched_raw`).
- Spawn: loading the ELF and building the address space without the BKL; creating the task and registering it as foreground –
  together under the BKL, so the child won't run before Ctrl+C sees it (gap from `[INIT TEST]` 8/9 closed).
- `[NOBKL TEST]` 5/5: 4 shells at once each run 15 programs (spawn + wait), each one prints, zero
  zombies. `cpus`: counter of process syscalls without the BKL. In stress ~97% of syscalls without the BKL (v0.17.5: ~89%).
- Remaining under the BKL: exit (task end = scheduler), keyboard, sleep, yield, tasks, kcmd.

## v0.17.5 — 2026-10-05

### Added – M17a step e1: VFS, block layer and file syscalls without the Big Kernel Lock
- `KMutex` (the sleeping lock of the VFS and block layer) takes ownership via `compare_exchange` – previously
  `without_interrupts` was enough, because only one CPU at a time was in the kernel.
- `bkl::with(f)` – BKL-free code enters the scheduler only briefly: `WaitQueue::wait_until` (condition check
  and sleep under the BKL – a wakeup from another CPU isn't lost), `wake_channel`, `sleep_until`, `yield_now`;
  `sched::exit` and `exit_current` take the BKL themselves. `schedule()` asserts that the BKL is held.
- `current_id`, `current_process`, `should_exit`, `can_block` – via a per-CPU pointer, without the task list.
- Also without the BKL: `open`, `close`, `read` from a file or from the stdin buffer, `readkey` from the buffer, `write` to a file,
  `stat`, `readdir`, `mkdir`, `unlink`, `chdir`, `getcwd`. Remaining under the BKL: exit, spawn, wait, kill, getppid,
  keyboard, sleep, yield, tasks, kcmd.
- `[NOBKL TEST]` 4/4: 4 shells at once each append 41 lines to their own files (`echo >>`), exact content.
- `cpus`: counter of file syscalls without the BKL. In stress ~89% of syscalls without the BKL (v0.17.4: ~45%).

### Fixed
- Captured-output log (tests): only the process that created the buffer (or its last
  owner) writes – children inheriting the buffer pushed the parent's entry out of the 32-entry log (SMP TEST 4 with 8 CPUs:
  "sh 4 output lacks hello4"). Log: 64 entries.
- `[INIT TEST]` 8/9 (once on the developer's machine: "foreground 0 is not primes"): the shell registers the child as foreground
  right after creating the task, and the test on another CPU saw the "primes" task a moment earlier – the test now waits
  for both conditions. (In this window Ctrl+C wouldn't yet hit the new program – to be fixed in e2.)
- `[ALLOC TEST]` 2/3: reserve for kernel-region page tables 32 → 64 frames (once locally 34 were missing – stack
  slots for up to 2000 tasks; a leak would cost frames every round, not a constant few dozen).

## v0.17.4 — 2026-10-05

### Added – M17a step d: first syscalls without the Big Kernel Lock
- `getpid`, `uptime` and `write` to the console (screen or captured stdout) don't take the BKL – the
  `try_fast` path in `syscall_dispatch`, before `bkl::acquire`. Everything else (files, spawn, wait, read, sleep)
  as well as kill / bad return address – the regular path under the BKL.
- `sched::current_unlocked`: per-CPU pointer to the current task's structure (set on
  switch) – the task and its process without searching the task list (which changes under the BKL);
  `should_exit_unlocked` – kill / Ctrl+C without the BKL.
- Captured process stdout and the line being edited by the shell on a `SpinLock` (level 100, `OUTPUT`) instead of
  a sleeping Mutex (that one requires the scheduler, i.e. the BKL).
- Framebuffer: an owner (CPU number) instead of just a flag – another CPU waits for drawing to finish (up to 50 ms)
  instead of losing text on screen; the same CPU in the middle of drawing (exception) still writes only to serial.
- Test programs `lines` (2000 × write) and `pidloop` (getpid forever).
- `[NOBKL TEST]` 1–3: 4 × 100 000 getpid with ~150 BKL acquisitions in that time (registers survive the
  syscall), 4 processes × 2000 lines at once to captured stdout – every line intact, kill of a process that
  makes only BKL-free syscalls.
- `cpus`: how many syscalls went without the BKL (getpid / uptime / write) and how many under the BKL. In stress ~45% without the BKL.

## v0.17.3 — 2026-10-05

### Added – M17a step c: heap and frame allocator without the Big Kernel Lock
- Kernel heap and frame allocator on their own `IrqSpinLock`s (instead of just `without_interrupts` + BKL):
  allocations and frees work on many CPUs at once, also from BKL-free code and from interrupt handlers.
- Lock levels rearranged: heap 230, frames 240, TLB 250, console 255 – allocation is allowed from anywhere
  (including from an interrupt that landed in a section under any SpinLock), so the allocators must
  be nearly innermost. Table in ARCHITECTURE.md.
- The heap grows (`map_page` in its own region PML4[384]) and shrinks (unmap + TLB shootdown) without the BKL –
  that region's tables are changed only by the heap, under its lock; those waiting for the heap lock acknowledge
  shootdowns in the wait loop.
- `[ALLOC TEST]` 1–3: 4 tasks without the BKL × 12 × 640 KiB (heap grows and shrinks in parallel, data intact),
  small blocks + frames on several CPUs, allocations in the timer interrupt, meanwhile creating and ending tasks
  (stacks in another kernel region); nothing is lost, 0 deadlock reports.
- Stress test: spinlock tasks also do rounds of heap and frame allocations without the BKL (task-dependent
  pattern – overwrite by another CPU = FAIL), the timer interrupt allocates. Report: "heap + frame allocs
  without BKL". Note: due to the extra work the stress script count isn't directly comparable
  with v0.17.2.

### Fixed
- TIME TEST 8 (heap under interrupt load) hung on the developer's machine (QEMU TCG, 180 s timeout): in a tight
  allocation loop under the new `IrqSpinLock` interrupts were enabled only for a few instructions between
  `sti` and the next `cli`, and TCG checks for interrupts at code block boundaries – the timer interrupt never
  hit the window, so the interrupt counter and ticks stood still. The test loop now has a short window
  with IF = 1 every round and an HPET time limit (instead of a hang – a readable FAIL).

## v0.17.2 — 2026-10-04

### Added – M17a step b: TLB shootdown
- `kernel/arch/x86_64/tlb.rs`: IPI vector 0x43, one request at a time (range or full flush, mask of CPUs
  that haven't acknowledged yet). Handler without the BKL and without locks (the initiator usually holds the BKL). CPUs waiting
  with IF = 0 – for the BKL, a spinlock, the console, the request lock itself, in the watchdog report – handle
  the request themselves (`tlb::poll`), so there's no "waiting for the BKL / waiting for acknowledgement" deadlock.
  Report after 1 s of waiting (who isn't responding). Above 32 pages – full flush (CR3).
- `paging::unmap_range_free`: PTE → shootdown → only then `free_frame`, in batches of 32 pages (one shootdown
  per batch); `unmap_page` in the upper half also does a shootdown. Freed page tables = full flush.
- M17 workarounds removed: the heap returns pages under SMP again, kernel page tables are freed again,
  CR3 is reloaded only on an address-space change (previously on every switch).
  Lower half (processes) without shootdown – a process is single-threaded, and the CPU leaving it loads another
  CR3; threads (M17b) will require an `active_cpus` mask.
- `map_mmio` / splitting a 2 MiB page / write-combining – shootdown to all CPUs.
- AP start: full TLB flush after taking the BKL (while it waited, the BSP may have removed mappings).
- `[TLB TEST]` 1–5: acknowledgements from all CPUs; check that WITHOUT a shootdown a reader on another CPU
  really sees the stale page (QEMU TCG: yes – the test actually checks something); remapping visible right after
  the shootdown; 4 initiators at once without the BKL; the heap grows and returns pages under SMP.
- `cpus`: shootdown statistics (requests, full flushes, IPIs, acknowledgements, how many in wait loops, time)
  and the number of ticks added from the HPET.
- Automatic stress test after boot: `DESOOS_AUTOSTRESS=60 ./make-usb.sh /media/...` or
  `./build.sh --autostress=60` – stress test 5 s after boot, then the result, `cpus` and `mem` on screen
  (laptop without a working USB keyboard).

### Fixed
- System time under SMP: ticks catch up with the HPET. CPU 0 waiting for the BKL with IF = 0 lost PIT interrupts –
  locally (4 CPUs on 2 cores) ~60% of interrupts were lost, `stress 30` took ~115 s. The PIT interrupt is now
  an "alarm clock" (at least 1 tick), the HPET adds the missing ms; CPU time and quantum follow the clock. On a single CPU
  (self-tests before SMP) unchanged.
- TLB: found by test 4/5 – shootdown targets computed with IF = 1 (the task migrated to another CPU and waited
  for an acknowledgement from itself); `poll` with IF = 1 could clear the next request's bit without a flush.
- Process exit log 64 → 256 entries (SMP TEST 4 with 8 CPUs: "exit info missing").
- TIME TEST 8 counts interrupts instead of ticks.

## v0.17.1 — 2026-10-04

### Added – M17a step a: tools for removing the Big Kernel Lock
- `kernel/sched/spin.rs`: `SpinLock<T>` (disables CPU preemption) and `IrqSpinLock<T>` (disables
  interrupts, restores IF). Lockdep-mini: lock levels and ordering, recursion on the same CPU,
  task switch while holding a spinlock (panic in `schedule()`), deadlock report after ~6 billion TSC cycles
  (who waits and where, who holds it, since when and from where), panic after 5x that.
- Per-CPU preemption counter and "in interrupt" flag (`cpu.rs`); `preempt()` waits while the CPU holds a
  spinlock.
- `bkl::unlocked(f)` – kernel code without the BKL. An interrupt in such code takes the BKL for the duration of the handler and releases
  it on return (the BKL state belongs to the interrupted context).
- **Hang watchdog** (`smp.rs`): PIT clock stalled for 10 s → NMI to all CPUs, report: RIP, IF, BKL
  ticket of each CPU. Checked in wait loops (BKL, spinlocks) and in the timer tick (before the BKL).
- BKL and spinlock statistics in `cpus` (number of acquisitions, how many with waiting, how many cycles of waiting).
- TSC calibrated together with the LAPIC timer (`[APIC]` log).
- SMP stress test (`kernel/user/stress.rs`): process pool (shell: directories, files, spawn/wait;
  `primes`), `xmm` processes, kernel tasks on spinlocks without the BKL, tick hook on an `IrqSpinLock`;
  checks results, exact counters, deadlock reports, task reaping and frame leaks.
  Command `stress [s]` (default 10 s).
- Self-tests `[LOCK TEST]` 6/6 and `[STRESS TEST]` 1/1 (21 suites).
- `test.sh`: `SMP` variable (default 4).

### Fixed
- `preempt_disable`: reading the CPU number and incrementing the counter weren't atomic – a timer tick
  in between migrated the task to another CPU, and the counter grew on the old one (found by the stress test:
  "task switch while holding a spinlock").
- Lock ordering in the stress test: a lock taken from an interrupt handler must be higher than locks held
  with interrupts enabled (caught by lockdep) – rule written down in ARCHITECTURE.md.
- TIME TEST 5/8: race in the test itself (counter read before `cli`).
- SMP TEST 3/5 with 2 CPUs (process parallelism requires >= 3 CPUs, one is occupied by the test).
- Watchdog (after a test on the developer's machine): spurious "PIT clock stuck" with a working clock –
  a shared (last tick, TSC) pair written by several CPUs drifted apart; now each CPU tracks the clock
  itself. The report also gives the TSC difference between cores; at most 3 full reports per boot.
- Watchdog: a late NMI went down the regular path and took the BKL, which this CPU was already waiting for (panic "nested
  acquire"). An NMI never takes the BKL; each CPU knows whether the NMI was meant for it.
- **Interval clock on the HPET** (`arch/x86_64/clock.rs`, ACPI HPET table; 32- and 64-bit counter):
  watchdog, spinlock deadlock detector, BKL hold and wait times. Previously the TSC – on the developer's
  machine (QEMU/TCG) the virtual CPUs' TSC counters differed by jumps of ~2.5 s (NMI response times of exactly
  1x, 2x, 3x, 5x 2535 ms), which produced spurious "clock stalled" and a spurious "deadlock" panic in the stress test.
  Without an HPET – TSC as before. `cpus` reports BKL waiting in ms.
- **Dead tasks reaped on every `spawn`** (previously only in the idle loop). With many CPUs under
  load idle hardly ran and finished tasks (64 KiB stack + process memory) piled up:
  `stress 30` on the developer's machine ended with "out of memory" (2308 dead tasks at once), and the test shell executed
  its script on the console. After the fix: `stress 150` = 7948 scripts + 3973 `primes`, memory returns to its
  pre-test state. `mem` shows occupied stack slots; `stress` reports the real reason a process failed to start.
- **SYSRET on AMD** (KVM on Ryzen, and therefore the test laptop): STAR[63:48] = 0x13 (RPL 3 in the selector, like Linux)
  instead of 0x10. Intel forces RPL 3 by itself, AMD doesn't – SS after SYSRET was 0x18 and the next return from an interrupt to a
  process (`iretq`) gave #GP(0x18) in the kernel (self-test 3 x 100 000 syscalls under `ACCEL=kvm`).
- With many CPUs, upper-half page tables aren't freed on `unmap_page` (another CPU might have a TLB
  entry for the freed table – until TLB shootdown in step M17a.b).
- FPU TEST 2/5: switch threshold 6 instead of 20 (under KVM processes finish within a few quanta).
- **BKL: an interrupt releases the BKL only if the interrupted code held it.** Previously an interrupt that woke
  an idle CPU from `hlt` took the BKL, then in `after_interrupt` immediately released it and queued again
  – on every tick of every CPU. The BKL circulated thousands of times per second, and idle CPUs picked up ready tasks
  after seconds instead of milliseconds (found thanks to test 2/5 on the developer's machine: 11 204 BKL
  handoffs in 2.8 s; after the fix the second CPU takes over work after 1–8 ms).
- SMP TEST 2/5: spinners finish on their own – once they've been on >= 2 CPUs together or after 10 s (previously they waited for STOP
  from the test task, which was starved by slow BKL handoff – on the developer's machine the test hung
  for minutes); the cores they ran on are recorded by the spinners themselves (the developer's idea); the test reports after how many ms the second CPU
  took over work.
- Watchdog: second sensor – a CPU waits for the BKL longer than 10 s (HPET) → full report (the clock may be running meanwhile).
- Timer tick counted before the BKL (`time::pit_tick_early`): system time stays accurate even with a queue
  for the BKL, and the watchdog reports only a genuine absence of timer interrupts. Test 6/6 masks IRQ0.
- `test.sh` / `run-qemu.sh`: `ACCEL=kvm` (hardware virtualisation – truly parallel CPUs) and the default
  `-accel tcg,thread=multi`. On the developer's machine QEMU responded to NMIs after 2.5–5 s – the virtual CPUs ran
  one after another, and the BKL handed over "one after another" caused second-long stalls and exceeded test limits.
- Watchdog report: where and since when the owner has held the BKL; preemption counter, spinlocks, interrupt
  and current task of each CPU.
- The BSP in idle also picks up ready tasks in its own tick (PIT) – previously only the APs did that (`ap_tick`),
  and the BSP waited for an IPI, which might not arrive when wakeups were busy.
- SMP TEST 2/5: state dump when no second CPU has taken over work after 3 s (BKL: tickets and owner,
  each CPU: current task, NEED_RESCHED, LAPIC ticks, IPIs, BKL waiting; each spinner) –
  diagnostics for a rare FAIL "CPU mask 0b10" under TCG with 4 CPUs.
- Console: a whole log line printed at once (its own output lock, preemption disabled for the duration of the
  line). In `stress` messages from two CPUs got mixed mid-line. The lock can't hang the
  system: the same CPU re-enters (panic/NMI in progress), another CPU waits at most ~20 ms.
- HPET: 64-bit counter read as upper/lower/upper half (QEMU splits a 64-bit read into two
  32-bit ones – on a carry the result jumped by 2^32 cycles). Effect on the developer's machine: "368934882128455 ms"
  of BKL waiting in `cpus` after `stress 300`. A negative interval counts as 0, not 2^64.
- `cpus`: BKL wait time labelled as the sum over all CPUs.
- SMP TEST 2/5 (cause of the rare FAIL "CPU mask 0b10/0b1000" under TCG, found thanks to the state dump
  from the developer's log): a spinner held the BKL the whole time (releasing it only in the tick every 10 ms), so the test task
  created further spinners piecemeal, and the BSP waited for the BKL with interrupts disabled and lost PIT ticks –
  the test's "10 s" took 99 s, spinners 1–3 started after the deadline. Now spinners spin without the BKL, start
  together (after all have been created), and the deadline and "second CPU after" are measured by the HPET clock.

### Notes
- Known issue (until M17a): CPU 0 waiting for the BKL with interrupts disabled loses PIT interrupts, so under
  heavy contention system time (`uptime`, `sleep`) lags. Fix: ticks catching up with the HPET clock or
  shorter BKL hold times (further M17a steps).
- `[NVME TEST] FAIL: partition not found after writing GPT` in `run-qemu.sh` with a `--selftest` build is not
  a bug: `run-qemu` uses a persistent `nvme.img` (the GPT from the previous run is already there), while the test assumes
  an empty disk, as provided by `test.sh`. For manual testing: a plain `./build.sh`.
- The earlier explanation of watchdog reports as "emulator stalls" turned out to be largely
  wrong – most were false alarms (see above). With 4 virtual CPUs on 2 host cores
  BKL handoff can still be slow (e.g. 3 x 100 000 syscalls), so on a weak host: `SMP=2 ./test.sh`.
## v0.17 — 2026-10-04

### Added
- **M17: ACPI MADT, I/O APIC, LAPIC timer, SMP – all cores running.**
  - `acpi.rs`: MADT – cores (LAPIC and x2APIC), I/O APIC, ISA interrupt overrides; visible in `acpi`.
  - `ioapic.rs`: ISA lines (timer, keyboard, serial, mouse) via the I/O APIC (vector 0x20 + IRQ, to the BSP),
    8259 PIC fully masked, EOI to the LAPIC. virtio-blk moved from INTx to MSI-X.
  - `smp.rs`: AP startup via INIT-SIPI-SIPI – trampoline below 1 MiB (frame reserved when the
    allocator starts), from real mode straight to 64-bit, temporary PML4 below 4 GiB.
    Each AP: its own GDT/TSS with guarded IST stacks, IDT, FPU, SMEP/SMAP, PAT (WC), SYSCALL,
    LAPIC and a 100 Hz LAPIC timer (calibrated against the PIT).
  - `cpu.rs`: CPU number from RDTSCP (MSR TSC_AUX), up to 16 CPUs.
  - `sched/bkl.rs`: **Big Kernel Lock** (ticket lock) – one CPU executes the kernel at a time, ring 3
    processes run in parallel. Taken on kernel entry (syscall, interrupt, exception), released on return to
    ring 3, during `hlt`, and in the timer tick when another CPU is waiting.
  - Per-CPU scheduler: `current`, time slice, idle task (pinned), NEED_RESCHED; a ready task wakes
    an idle core via IPI. Per-CPU TSS.RSP0 and SYSCALL block (KERNEL_GS_BASE).
  - TLB without shootdown: with multiple CPUs, a full flush on every switch; the heap does not give pages back.
  - Panic halts the remaining cores (IPI).
  - `cpus` command; `CPU` column in `ps` (kernel shell and `/bin/ps`; the `tasks` syscall has a new field).
  - `test.sh` and `run-qemu.sh`: `-smp 4` (`run-qemu.sh` also `-cpu max`).
  - `[SMP TEST]` self-tests 5/5 (19 suites): 4 CPUs online with LAPIC timers, kernel tasks on all
    cores, 4 x `primes` at once, 8 shells at once (spawn/wait/VFS), 8 xmm processes migrating between
    cores without register leakage. The IDT gate test covers vectors 0x40-0x42.

### Real hardware
- The test laptop (16 threads, Ryzen 7 4800H): **16 CPUs online** – MADT with APIC ids 0-15 (xAPIC), all APs came up
  on the first try, LAPIC timer 6237 ticks/ms (~100 MHz bus).

### Notes
- The entire earlier test suite also passes with SMP enabled from boot (except tests counting
  switches on a single core). In QEMU (4 virtual CPUs on 2 host cores) BKL handoff is
  slow: 3 x 100,000 syscalls take ~48 s instead of ~1 s – on real hardware that's ~100 ns per handoff.
- Fine-grained locks instead of the BKL, and TLB shootdown – before M18 (roadmap).

## v0.16.1 — 2026-10-04

### Real hardware test (the test laptop (16 threads), Ryzen 7 4800H)
- DeSoOS boots from a USB stick: ACPI, ECAM, 36 PCI devices, SK hynix NVMe (read-only),
  GPT partitions, `/esp` read-only, init + shell. The laptop keyboard is on USB (ITE 8910) - coming after M20.

### Fixed
- DSB: "more than 512 GiB of RAM is not supported" on a laptop with 16 GB - the Ryzen graphics framebuffer sits
  ~2 TiB up. DSB now maps only regions from the UEFI map (RAM, ACPI, firmware) and the framebuffer, up to 64 TiB.
- PS/2: initialization as in Linux on x86 - no controller test (0xAA/0xAB) and no keyboard reset (0xFF),
  which break the 8042 emulation in the EC of some laptops; port polling every 5 ms when IRQ1 does not arrive.

### Added
- Status bar in the top-right corner (only without a serial port): uptime, keyboard bytes
  (IRQ / polling), 8042 status register - shows whether the system is alive.
- `irq` also shows keyboard bytes (IRQ1 / polling) and MSI counters.

## v0.16 — 2026-10-03

### Added
- **M16b: NVMe, PCIe ECAM, MSI-X, GPT – preparation for booting on a real computer.**
  - DSB passes the RSDP address (UEFI configuration table) – `BootInfo.acpi_rsdp`, magic `DSBOOT11`.
  - `kernel/acpi.rs`: RSDP -> XSDT/RSDT, checksums, table list, MCFG; `acpi` command.
    Tables mapped read-only (`memory::map_firmware`).
  - PCI: PCIe ECAM from MCFG – enabled after verifying that reads match ports 0xCF8/0xCFC;
    extended configuration `read32_ext`; without MCFG - ports as before.
  - `arch/x86_64/lapic.rs`: Local APIC (xAPIC and x2APIC), minimal scope - EOI for MSI; the PIC keeps working
    via "virtual wire". `arch/x86_64/msi.rs`: vectors 0x30-0x3F (no IST), spurious 0xFF.
  - PCI `enable_msix` / `enable_msi`.
  - `drivers/nvme.rs`: controller reset and enable, admin + I/O queues (64 entries), Identify, first
    active namespace, 512 B and 4 KiB blocks (with read-modify-write), PRP and PRP lists, 128 KiB DMA buffer,
    commands of max 32 KiB (or MDTS) - several queued at once, MSI-X / MSI / polling.
  - **Data protection:** writes only to the QEMU controller (1b36:0010); a real SSD = read-only
    in the driver, and the block layer independently rejects writes to a read-only disk (including `mkfs`,
    `disk write`, files). The file system then reports EROFS ("read-only file system").
  - `kernel/gpt.rs`: GPT (protective MBR, header and table with CRC32, 512/4096 blocks); partitions as separate
    disks (`nvme0n1p1`...) with type and name; the first EFI System partition with FAT32 is mounted at `/esp`.
  - `make-usb.sh`: `--list`, installs DeSoOS onto a mounted FAT32 USB stick (checks: USB, not the system
    disk, vfat, does not overwrite a foreign bootloader), optionally `--format /dev/sdX` with confirmation.
  - README: booting on a real computer, BIOS (Secure Boot, BitLocker), why data is safe.
  - `[NVME TEST]` self-tests 9/9: ACPI + MCFG, ECAM == ports + extended configuration, LAPIC + MSI-X,
    NVMe registration, write/read with restore and interrupts, queue (4 commands at once), write
    protection (block + driver + mkfs), GPT -> partition -> FAT32 -> /esp, read-only partition.
    18 suites in total.

### Fixed
- **Missing serial port (laptops) hung boot**: `enable_rx_interrupts` waited forever
  for an empty receiver (a port without a UART reads 0xFF). The UART is now detected (scratch register) – without it
  serial is disabled and the loopback test is skipped.
- QEMU: `build/` was a `fat:rw:` disk – OVMF wrote NvVars there, and vvfat could corrupt
  `BOOTX64.EFI` in the process (boot ended in the UEFI shell). `build/` is now a read-only USB stick.

### Changed
- Common interrupt exit path (`irq::after_interrupt`) for IRQ and MSI.
- `test.sh` / `run-qemu.sh`: NVMe disk (`build-test-nvme.img` / `nvme.img`), boot from USB.
- Version 0.16.0.

## v0.15 — 2026-10-03

### Added
- **M16: init + shell in user space.**
  - After boot, the kernel starts only `/bin/init` (`user::run_init`) and supervises it: when init
    exits - restart; missing file or 3 exits within 10 s - emergency kernel shell.
  - `/bin/init`: starts `/bin/sh`, reaps finished processes (including orphans), starts a new shell when
    the shell exits or is killed. Init is protected (`kill` -> EPERM).
  - `/bin/sh` (ring 3): line editing as in the kernel shell (arrows, history, Tab over /bin and kernel
    commands, Ctrl+C/U/L, Ctrl+D = exit), quoted words, `> file`, `>> file`, `< file`, `&`
    (background program exit reported before the prompt), builtins `cd pwd echo exit help history clear
    wait k`, programs by name (`/bin/<name>`) or path (`./a`), `sh -c "..."`. Prompt
    `desoos:/$` (the kernel shell uses `>`).
  - New programs: `ls ps kill mkdir rm touch cp mv stat sleep` (`user/lib/copy.rs` for cp/mv).
  - Kernel diagnostic commands (mem, lspci, disk, mkfs, df, date, run...) work in the process shell
    directly or as `k <command>` - the `kcmd` syscall (temporary bridge, output honors `>`).
  - Process family (`kernel/user/procs.rs`): parent (`Process.ppid`), zombies with exit code until
    `wait`, orphans go to init (without init - to the kernel), all under a single lock, so a child
    exiting together with its parent is not lost. Status: code 0..255 or 0x100 | reason (9 = kill).
  - Syscalls 9-21: spawn (argv, FOREGROUND flag, descriptors for the child's 0/1/2), wait (any
    child, WNOHANG), getppid, kill, chdir, getcwd, readdir, stat, mkdir, unlink, readkey (raw
    keys for the line editor, with line redraw on background messages), tasks, kcmd.
  - Ctrl+C: foreground process stack - terminates the topmost program, not the shell (also a shell
    inside a shell). The shell prints `^C`.
  - `user/lib/desoos.rs` library: spawn/wait/kill/..., `Key` + `readkey`, heap (size-class
    allocator on 256 KiB in .bss) - a program with `extern crate alloc;` gets `Vec`/`String`.
  - `[INIT TEST]` self-tests 9/9: guarded IST stacks, 2 MiB page split, foreground
    stack, shell script (builtins, programs, redirections, quotes, editing and history, `k`,
    exit code), no zombies, orphan without init and with init, kill(init) = EPERM, Ctrl+C terminates the program
    and not the shell, no frame leaks. 17 suites in total.
- **Cleanup before M16:**
  - Invariant `irq::dispatch -> preempt() -> kill_from_interrupt` documented in code (IRQs without IST,
    frame on the task stack) + self-test: vectors 0x20-0x2F have IST 0.
  - Assertion in `schedule()`: a task switch on an IST stack = kernel bug.
  - IST stacks moved from .bss to guard-paged stacks (5 x 64 KiB) right after heap init.
  - `map_mmio`: registers inside a 2 MiB direct-map page split it into 4 KiB pages - only the
    register pages are uncached (`split_direct_map_huge`); MMIO with NX.

### Changed
- Process with a process parent: the kernel prints the exit only on a crash (CPU exception); normal exit
  and kill are reported by the shell. Processes started by the kernel (kernel shell, tests) - as before.
- A process's test output/input (buffers) is inherited by children - tests cover the whole process tree.
- `FsError::NotEmpty` -> ENOTEMPTY (-39).
- Kernel shell: emergency shell + command source for `kcmd`.
- Version 0.15.0.

## v0.14 — 2026-10-02

### Added
- **M15: ELF program loading.**
  - `common/elf.rs`: a single ELF64 parser for DSB (kernel) and the kernel (programs) - allocation-free;
    checks magic, class, byte order, machine, ET_EXEC type, header table, filesz <= memsz,
    data within the file, and address overflows. DSB uses it instead of its own code.
  - `kernel/user/elf_loader.rs`: PT_LOAD segments only in the lower half (from 1 MiB - NULL gives #PF),
    W^X (data NX, code read-only, also for a page shared by two segments), `.bss`
    zeroed, entry point inside code, limits (64 MiB image, 8 MiB file, 32 arguments / 4 KiB).
    16 KiB stack with a guard page, holding argc, argv[], NULL, envp NULL, auxv AT_NULL (System V),
    RSP % 16 == 0.
  - Rust programs: `user/lib/desoos.rs` (syscalls, buffered `print!`/`println!`/`eprintln!` - a whole
    line goes out in one write, arguments, `_start`, panic -> exit 101), `user/user.ld` (from 0x400000,
    sections start on new pages), `user/bin/`: hello, args, cat (files or stdin), save, primes.
  - `build.sh` compiles `user/bin/*.rs` (target x86_64-unknown-none, static) into `build/user/` and generates
    `build/user/initrd.rs`; at boot the kernel writes the programs to `/bin` (`kernel/initrd.rs`).
  - `run <name|path> [arguments...] [&]`: first `/bin/<name>` (or a path containing `/`, relative to
    `cd`), then the asm test programs; `run` without arguments shows both lists; the typo
    suggestion includes /bin.
  - A process has a current directory (the shell's cwd) - `open` with a relative path resolves from it.
  - Normal exit of a foreground program (exit 0) without a `[USER] ...` message; code != 0,
    errors and background processes - with a message.
  - `[ELF TEST]` self-tests 9/9: /bin parses and loads, 14 corrupted files rejected (magic,
    class, endian, machine, ET_DYN, truncation, segment in the kernel and on page 0, W+X, filesz > memsz,
    entry in data, offset beyond the file, too many arguments), page permissions (text RX, rodata R+NX,
    data/stack RW+NX, .bss zeroed), stack layout, exec hello/args/save/cat/primes, exec errors,
    no frame leaks. 16 suites in total.

### Changed
- `run hello` and `run cat` run the ELF programs from /bin (the asm versions from M14 remain in tests).
- Roadmap: M15 done, next M16 (init + shell in user space); ARCHITECTURE.md: ELF programs,
  W^X, process and stack layout.
- Version 0.14.0.

## v0.13 — 2026-10-02

### Added
- **M14: syscalls.**
  - `arch/x86_64/syscall.rs`: SYSCALL/SYSRET (EFER.SCE, STAR, LSTAR, SFMASK clears IF/DF/TF/AC/NT).
    Entry: `swapgs` only while fetching the kernel stack from the per-CPU block (MSR KERNEL_GS_BASE),
    frame with user registers, `cli` before restoring registers, `sysretq`. The scheduler sets
    the SYSCALL stack together with TSS.RSP0.
  - Protection against the SYSRET trap: when the return RIP is non-canonical (syscall at the very end of the lower
    half), the process is terminated instead of a #GP in ring 0 on the user stack.
  - `user/syscalls.rs`: exit, write, read, open, close, getpid, sleep, yield, uptime (Linux-like ABI:
    RAX = number, RDI/RSI/RDX/R10/R8/R9, result in RAX, errors as -errno).
  - `user/process.rs`: process = address space + descriptors (0/1/2 console, 3+ VFS files:
    path, position, permissions, append).
  - copy_from_user / copy_to_user: range check (lower half, USER pages, WRITABLE for
    writes), copying between `stac` and `clac`; SMAP (CR4) enabled if the CPU supports it.
  - Process console: read(0) reads a line with echo and Backspace; background process output does not break
    the shell line. Ctrl+C terminates the foreground process right in the keyboard/serial interrupt
    (the shell does not read the keyboard then, so the process can read it) and discards typed, unread
    characters. The process exit message starts on a new line if needed.
  - `kill` wakes a task waiting in any queue (a process waiting in read exits immediately).
  - Programs: hello, cat, files, ticker, pid, sleeper, regs, badptr, badsys (old hello -> `sum`).
  - Self-tests 10/10: MSRs and per-CPU stack, write+exit, VFS files, read from stdin, EFAULT/ENOSYS/
    getpid, 3 x 100,000 syscalls without register changes, sleep in 4 processes at once, kill during
    read, non-canonical RIP on SYSRET, SMAP. 15 suites in total.

### Changed
- Roadmap: M14 done, next M15 (ELF loader); ARCHITECTURE.md: syscall table.
- Version 0.13.0.

## v0.12.1 — 2026-10-02

### Added
- `run <program> [n] [&]`: n copies of a program at once (1..16), each with a different seed value; in the
  foreground the shell waits for all of them (Ctrl+C terminates all) and summarizes the result.
  E.g. `run xmm 3` checks SSE register switching with a single command.
- A background message (process exit) does not break the shell line: the line is cleared, the message
  printed, and the prompt with typed text and cursor position is redrawn (like readline on Linux).
  `console::print_async` + the edited line saved by the shell before waiting for a key.
- Console self-test 9/10 checks the composition of such a message.

### Changed
- Version 0.12.1.

## v0.12 — 2026-10-02

### Added
- **M13b: process FPU/SSE state.**
  - `arch/x86_64/fpu.rs`: FXSAVE/FXRSTOR (512 B per task), CR4.OSFXSR + OSXMMEXCPT, CR0.MP/NE.
  - On every switch, the scheduler saves the x87/SSE registers of the process giving up the CPU and restores
    the next one's (eager - no lazy switching via #NM, so no LazyFP-style
    vulnerability and simpler with SMP). Kernel tasks run with CR0.TS = 1 - an FPU/SSE instruction in the kernel
    ends in an error report.
  - A new process starts with a clean state (registers 0, FCW 0x037F, MXCSR 0x1F80) - it cannot see
    previous processes' registers.
  - #XM (unmasked SSE exception) terminates only the process.
  - Test programs: `sse` (21 + 21 in xmm0 = 42), `x87` (1 + 1 + 1 = 3), `xmm` (xmm0-15 + st0
    checked 2 million times), `fpuclean` (clean state of a new process), `simdexc` (#XM).
  - FPU self-tests 5/5: CR0/CR4, 3 processes with different values in all XMM registers and st0
    switched round and round (approx. 40 switches, no values get mixed; test also verified
    negatively - without the save in the scheduler it detects the bug), clean state of a new process, #XM (QEMU TCG
    does not raise it - then skipped), CR0.TS restored in a kernel task. 14 suites in total.
- `run`: typo suggestion (`run see` -> `did you mean 'sse'?`); each run gets
  a different seed value in the data page.

### Changed
- USER test 7/9: SSE and x87 in ring 3 work (in M13a they terminated the process via #NM).
- Roadmap: M13b done, next M14 (syscalls).
- Version 0.12.0.

## v0.11 — 2026-10-02

### Added
- **M13a: user mode and process isolation.**
  - Process = scheduler task + its own address space (`kernel/user/space.rs`): separate PML4,
    lower half belongs only to the process (USER bit along the whole table path), upper half shared with the kernel,
    PML4[510] points to the process's own PML4.
  - Entry to ring 3 via `iretq` (CS 0x23, SS 0x1b, IF = 1, zeroed registers).
  - On every switch, the scheduler sets TSS.RSP0 (the task's kernel stack) and the process CR3.
  - NX: EFER.NXE, process data/stack/heap/task stacks/direct map non-executable.
  - SMEP (CR4, if the CPU supports it): the kernel will not execute code from a user page.
  - Exceptions from ring 3 (#BP, #PF, #GP, #UD, #NM and others except NMI/#DF/#MC) terminate only the process. The handler
    runs on an IST stack, so it does not switch tasks there: it records the cause and replaces the return
    frame - `iretq` returns to ring 0 onto the task's kernel stack (RSP0), and only there does the process exit.
    Message e.g. `[USER] process 3 'pf' killed: #PF reading 0x0 (not mapped) at 0x400002`.
  - Preemption of ring 3 processes (PIT tick) and `kill` of a process from an interrupt (the process does not have to
    check anything).
  - FPU/SSE disabled until M13b: CR0.TS = 1, a process FPU/SSE instruction -> #NM -> process exit
    with a message; #NM in the kernel = kernel error report.
  - #BP has DPL 3 in the IDT (`int3` from ring 3). Upper-half PML4 entries allocated at boot (processes
    copy them on creation).
  - Shell: `run <program> [&]` (ring 3 test programs: hello, counter, loop, pf, pfkernel,
    writecode, nx, gp, ud, sse, x87), Ctrl+C terminates the foreground process; `ps` shows
    a MODE column (kernel/user).
  - Self-tests 9/9: segments/IDT/TSS/CR0.TS, address space (shared upper half,
    USER/NX flags), first ring 3 (sum 5050, CS = 0x23), 6 kinds of faults x 3 rounds at once (IST stacks
    reused repeatedly), isolation of two processes at the same address, preemption of a loop
    in ring 3 + kill from an interrupt, SSE/x87 -> #NM, SMEP, RSP0/CR3 return without memory leaks.
    13 suites in total.
- `test.sh` runs QEMU with `-cpu max` (NX, SMEP).

### Changed
- Roadmap: M13 split into M13a (done) and M13b (FPU/SSE - next); M14 detailed
  (SYSCALL/SYSRET, swapgs, per-CPU stack, SMAP).
- Version 0.11.0.

## v0.10 — 2026-10-01

### Added
- **M12: scheduler - preemptive kernel tasks.**
  - `kernel/sched/`: tasks (`spawn`, `exit`, `yield_now`, `sleep`), round-robin with a 10 ms time slice
    counted in the PIT tick; context switch in assembly (callee-saved registers + RSP).
    Preemption happens in `irq::dispatch` after sending EOI, so a task woken by an interrupt
    (keyboard, disk) gets the CPU immediately.
  - Task 1 "kernel" is the boot code (later the shell), task 0 "idle" executes `hlt` when nothing is
    ready, and cleans up finished tasks (stack and struct are returned to memory).
  - 64 KiB task stacks in a separate region `0xffff_e000_0000_0000` (1 MiB slot per task) - nothing is
    mapped below the stack, an overflow ends in a
    `KERNEL STACK OVERFLOW` report with the task name (`[EXC] task: 2 'boom'`).
  - Space for FPU/SSE state (FXSAVE, 512 B) in the task struct - M13 will use it.
  - `sched::sync`: `WaitQueue` (waiting for a condition with wakeup from an interrupt and a timeout) and
    `KMutex`/`Mutex<T>` (sleeping, reentrant).
  - Waiting without wasting CPU: the shell waits for a key on the input queue (woken by keyboard,
    serial and mouse IRQs), virtio-blk puts the task to sleep until the disk interrupt, `sleep` puts the task to sleep.
  - Locks: the whole VFS (one lock, order: VFS -> disks) and the block layer.
  - `map_page`/`unmap_page` with interrupts disabled (tasks can be preempted at any
    point).
  - Shell: `ps` (tasks, state, CPU time, switches), `spawn spin|tick` (demo tasks),
    `kill <id>` (termination request).
  - Scheduler self-tests 8/8: spawn + stack cleanup, yield, preemption of a task that never
    gives up the CPU, 30 ms sleep, wait queue (wakeup + timeout), mutex (600/600
    updates with preemption inside the critical section), stack guard page. 12 suites in total.

### Changed
- Roadmap: M12 done, next M13 (user mode).
- Version 0.10.0.

## v0.9.3 — 2026-10-01

### Changed
- Console scrolling also works from the numeric keypad: Shift + 8/2 (by a line), Shift + 9/3
  (by a screen) - on some keyboards and laptops PgUp/PgDn exist only there. Verified in QEMU: left
  and right Shift with PgUp/PgDn, and Shift with the numeric keypad.
- Version 0.9.3.

## v0.9.2 — 2026-10-01

### Changed
- Keyboard console scrolling: Shift+Up / Shift+Down arrow scrolls by 1 line,
  Shift+PgUp / Shift+PgDn by a full screen (as many lines as the console has - depends on resolution;
  previously by half a screen). Mouse wheel unchanged (3 lines). Described in `help` and README.
- Shift+arrows no longer reach the shell (previously Shift+Up/Down browsed command history
  just like plain arrows - that function stays on the arrows without Shift).
- Version 0.9.2.

## v0.9.1 — 2026-10-01

### Added
- **PS/2 mouse: the wheel scrolls the console** (3 lines per notch, like Shift+PgUp/PgDn).
  - `ps2.rs`: port 2 initialization - port test, mouse reset, wheel mode (IntelliMouse /
    Explorer via sample-rate sequences 200/100/80 and 200/200/80), enable reporting, IRQ12.
    A missing mouse is not a problem - port 2 stays disabled.
  - `drivers/mouse.rs`: 3/4-byte packet decoder with resynchronization (bit 3 of byte 0),
    wheel counter consumed by the console outside the interrupt (redrawing the screen is too long for an IRQ).
  - Mouse self-tests 3/3 (packets injected through the controller with command 0xD3 -> IRQ12): ID 3/4,
    wheel up and down, button, resynchronization. 11 test suites in total.
- `help` and README: scrolling works in the QEMU window (in a terminal, the terminal itself scrolls); the mouse must
  be captured by clicking in the window (release: Ctrl+Alt+G).

### Changed
- Version 0.9.1.

## v0.9 — 2026-10-01

### Added
- **M11: tooling and cleanup for the scheduler.**
  - `test.sh`: self-tests in headless QEMU, result as exit code (0 PASS, 1 FAIL, 2 timeout,
    3 QEMU error), log in `test.log`, separate empty test disk. The kernel detects automatic mode
    via the fw_cfg file `opt/desoos/autotest` and shuts QEMU down via `isa-debug-exit` - also on panic
    and on a critical exception. At the end of the self-tests, a summary `Self-tests: 10/10 suites passed`.
  - Bitmap frame allocator (1 bit per frame, 16 KiB for 512 MiB RAM, placed above 1 MiB):
    `free_frame` detects double-free with a single bit (O(1)) instead of walking a list; free frames
    are no longer written to.
  - `alloc_frames(n, align)` / `free_frames(first, n)`: contiguous frames (e.g. DMA buffers), all or nothing.
  - virtio-blk: 64 KiB DMA buffer (16 contiguous frames) instead of 4 KiB - 16 times fewer requests on
    large reads.
  - The heap shrinks: when more than 512 KiB of free space accumulates at its end, pages return to
    the frame allocator (keeping 128 KiB spare, never less than 128 KiB of heap). After self-tests `mem`
    again shows approx. 128 KiB instead of 10 MiB.
  - Console scrollback: 1000 lines, Shift+PgUp / Shift+PgDn scrolls by half a screen, an indicator in the top-right
    corner (e.g. `-50/64`); new output (typing) returns to the bottom. Described in `help`.
  - New self-tests: frame allocator 8/8 (contiguous frames, errors, double-free), heap 9/9 (shrinking),
    console 10/10 (scrollback), disk 4/8 (160 sectors = 2 requests through the 64 KiB buffer).

### Changed
- Roadmap: M11 done, next M12 (scheduler).
- Version 0.9.0.

## v0.8 — 2026-10-01

### Added
- **M10: higher-half kernel + ELF in DSB.**
  - Kernel linked at `0xffffffff80000000` (PML4[511], `kernel/linker.ld`); sections aligned
    to 4 KiB.
  - DSB (`boot/dsb.rs`) loads `kernel.elf`: checks the header (x86_64, ET_EXEC), copies PT_LOAD
    segments into a contiguous physical block at any address, allocates a 256 KiB stack, builds its own
    page tables (identity for the jump, direct map, kernel in 4 KiB pages), after ExitBootServices
    loads CR3, sets RSP and jumps to `e_entry`. Errors (bad ELF, out of memory) are printed on
    screen instead of just a status code.
  - Direct map: physical address X is visible at `0xffff800000000000 + X` (`memory::phys_to_virt`).
    The kernel rebuilds it with 2 MiB pages only for RAM and reservations - holes (the PCI window below
    4 GiB) stay empty, so device registers get uncached mappings there.
  - The lower half of the address space is empty (PML4[0..256)) - room for processes (M13);
    a null pointer dereference is now always a #PF.
  - Kernel stack with a guard page: an overflow ends in a
    `KERNEL STACK OVERFLOW (hit the guard page below the stack)` report instead of silently overwriting memory.
  - Kernel code and rodata read-only, CR0.WP enabled (write to code = #PF).
  - `BootInfo` extended with magic `DSBOOT10` (kernel and DSB from different builds detect each other),
    kernel and stack location; `memory/layout.rs` describes the whole address layout.
  - The `mem` command shows the address and size of the kernel and the stack.
  - Self-tests: paging 7/7 (direct map + empty lower half, kernel RO, CR0.WP, stack and guard page),
    exceptions 8/8 (#PF on the guard page handled via IST), the frame allocator does not accept
    kernel or stack memory.

### Changed
- The kernel reads and writes physical frames (free frame list, page tables, virtio DMA buffers, framebuffer, UEFI
  memory map) through the direct map instead of the identity map.
- `map_mmio` returns an address in the direct map; virtio-blk keeps physical addresses (for the device)
  and virtual addresses (for the CPU) separately.
- TSS.RSP0 = stack top from BootInfo instead of a fixed `0x300000`.
- `build.sh`: instead of `kernel.bin` it produces `kernel.boot.elf` (kernel without symbols, embedded in DSB);
  checks the ELF type and entry point. The 512 KiB limit and the stack space check are gone - a kernel
  built without optimizations (approx. 880 KiB) also boots.
- Roadmap: M10 done, numbering of later milestones shifted (M11 tooling, M12 scheduler,
  M13 user mode, M14 syscalls, M15 ELF loader, M16 init + shell, M16b NVMe, M17 APIC + SMP,
  M18 user-space drivers, M19 USB).
- Version 0.8.0.

### Note
- DSB and the kernel must be built together (`./build.sh`) - an old DSB will not boot a new kernel and vice versa.
## v0.7.2 — 2026-09-30

### Fixed
- **PS/2 keyboard did not work in the optimized (-O) build** – the terminal (serial) worked.
  The `cli` / `sti` / `sti; hlt` inline asm blocks were marked `nomem`, so the compiler assumed memory
  does not change during `hlt` and did not re-read the event queue filled by the keyboard
  interrupt. These instructions are now a compiler barrier.
- **`/disk` existed even without a formatted disk** – it was then an ordinary in-RAM directory (ramfs),
  so files saved "to disk" silently vanished after a restart (e.g. after a typo in `mkfs 0 yes`).
  Now `/disk` is created only when FAT32 is mounted; without it `cd /disk` reports an error.

### Added
- Hint on a mistyped command: `mfks` -> `unknown command: mfks - did you mean 'mkfs'?`

## v0.7.1 — 2026-09-30

### Fixed
- **Boot ended with `Buffer Too Small`** (and fell through to PXE). The kernel built without optimization
  grew after M9 to approx. 627 KB (785 KB with self-tests), while DSB accepts an image of at most 512 KiB
  (`KERNEL_MAX_IMAGE`). `build.sh` now compiles the kernel with `-C opt-level=2` (approx. 280 KB,
  approx. 390 KB with self-tests) and keeps overflow checks (`-C overflow-checks=on`).
- After compiling, `build.sh` checks the size of `kernel.bin` and the room for the stack below 0x300000 and exits
  with a readable error instead of building an image that will not boot.
- Heap test 4/8 under optimization: the compiler could remove an alloc+dealloc pair of unused memory,
  so the test did not see the expected hole. Heap tests now call the allocator directly.

## v0.7 — 2026-09-30

### Added
- **M9: file system.**
  - `kernel/fs/mod.rs` (VFS): tree with mount points, path normalization (`.`, `..`),
    `FileSystem` trait, stat/read_dir/read/write/truncate/create/mkdir/remove/sync operations,
    read_file/write_file/append_file helpers; a mount point cannot be removed.
  - `kernel/fs/ramfs.rs`: in-memory file system, mounted at `/` (with directories `/tmp` and `/disk`).
  - `kernel/fs/fat32.rs`: FAT32 - reading and writing files and directories, long names (LFN/VFAT,
    UTF-16, Polish characters), 8.3 names with lowercase flags, unique `~N` names, case-insensitive
    lookup, appending, writes in the middle of a file, holes filled with zeros,
    truncate, directories grow by clusters, FSInfo, FAT sector cache, `mkfs` (Microsoft cluster size
    table), disk without a partition table or first FAT32 partition from MBR.
  - `kernel/drivers/rtc.rs`: date and time from the CMOS RTC (file timestamps, `date` command).
  - Shell: current directory in the prompt (`desoos:/disk>`), commands ls, cd, pwd, cat, hexdump, touch,
    write, mkdir, rm, cp, mv, stat, mount, df, mkfs, sync, date; `>` and `>>` redirection;
    quoted arguments; `reboot` and `halt` flush buffers first.
  - At boot: `/` = ramfs, `/disk` = FAT32 from the first disk (if formatted).
  - 10 self-tests on a RAM disk (8 MiB, does not touch `disk.img`): paths, ramfs, mkfs, names,
    multi-cluster files, holes and truncate, 40 long names in a directory, no cluster leaks,
    persistence after remount, copying ramfs -> FAT32, redirection and quotes.
- Verified compatibility with Linux (dosfstools/mtools): a disk formatted and written by DeSoOS
  passes `fsck.fat` without errors and is readable in Linux; a disk formatted by `mkfs.fat`
  (also with an MBR partition table) is read and written by DeSoOS, files identical after copying.

### Changed
- Version 0.7.0; roadmap: M9 done, next M9b (NVMe).

## v0.6 — 2026-09-30

### Added
- **M8: PCI + virtio-blk.**
  - `kernel/drivers/pci.rs`: scan of all buses/devices/functions (ports 0xCF8/0xCFC), BAR sizes
    and types (32/64-bit, IO), capability list, enabling DMA/INTx; devices without a
    driver get INTx interrupts disabled (in QEMU the network card shares IRQ 11 with the disk).
    Level-triggered mode for PCI interrupts in the PIC (ELCR).
  - `memory::map_mmio`: device registers identity-mapped, uncached (UC) – also above
    512 GiB (in QEMU/OVMF the virtio configuration lies at 0xC0_0000_0000).
  - `kernel/drivers/virtio_blk.rs`: virtio 1.0 (modern) – initialization per the specification, feature
    negotiation (VERSION_1, RO, FLUSH), virtqueue (split ring) with DMA, read/write/flush requests,
    INTx interrupt (reading ISR clears the line), waiting via hlt with a timeout.
  - `kernel/block.rs`: common disk interface (`BlockDevice`) and disk list – the file system (M9)
    and future NVMe (M9b) use only this.
  - Shell: `lspci [-v]`, `disk`, `disk read`, `disk write` (sector hexdump).
  - `run-qemu.sh`: creates `disk.img` (64 MiB) and attaches it as a virtio disk.
  - 8 self-tests (PCI, INTx, disk registration, multi-request read, write + flush + verification
    read with data restore, range errors, interrupt, read speed).

### Changed
- Version 0.6.0; roadmap: M8 done, M9 next, new milestone M9b (NVMe); tests on real
  hardware once the system is more complete.

## v0.5 — 2026-09-30

### Added
- **M7: console + shell.**
  - `kernel/drivers/fbcon.rs`: text console on the UEFI framebuffer – 8x16 character grid
    (1280x800 -> 160x50), 16 colors, cursor, wrapping and scrolling (only changed cells are drawn,
    the framebuffer is write-only), UTF-8, ANSI subset (ESC[K, ESC[2J, ESC[H, ESC[nC/D, colors).
  - `kernel/drivers/font.rs`: 8x16 font – 234 glyphs (ASCII, Latin-1, Polish letters, €, box drawing,
    arrows) generated from Terminus Font; license in `FONT-LICENSE.txt` (SIL OFL 1.1).
  - Framebuffer as write-combining memory: PAT (PA1 = WC) + PWT bit on the framebuffer's 2 MiB pages
    (`memory::map_write_combining`); pages overlapping RAM are skipped.
  - `kernel/console.rs`: common serial + screen output (all `serial_println!` logs now also go
    to the screen), input from the PS/2 keyboard and from the terminal (UTF-8 and ESC sequence decoder).
  - Serial: interrupt-driven receive (COM1, IRQ4, 256 B buffer), FIFO with a 1-byte threshold.
  - `kernel/shell.rs`: in-kernel shell – line editing (arrows, Home/End, Delete), history (32),
    Tab (command completion), Ctrl+C/U/L; commands: help, clear, echo, ver, uptime, mem, irq, sleep,
    keys, colors, history, reboot (8042 + triple fault), halt.
  - 9 console and shell self-tests (glyph pixels, ANSI, scrolling, Polish characters, COM1 RX via
    UART loopback + IRQ4, terminal decoder, line editor, commands).
  - `build.sh` passes the version from `Cargo.toml` to the kernel (`DESOOS_VERSION`, `ver` command).

### Changed
- `serial_println!` writes through the console (serial + screen).
- Serial transmit has a timeout: when nobody is receiving, bytes are dropped instead of
  stalling the kernel (the screen keeps working, serial recovers on its own once the UART is free).
- The temporary echo from M6 replaced by the shell.
- Version 0.5.0; roadmap: M7 done, M8 next.

## v0.4 — 2026-09-30

### Added
- **M6: PS/2 keyboard.**
  - `kernel/drivers/ps2.rs`: 8042 controller – disabling ports, flush, configuration (translation to
    set 1, port 2 disabled), controller and port 1 self-test, keyboard reset, enabling
    scanning, IRQ1. A missing controller does not halt the system (message + running without a keyboard).
    Waiting for the controller via `hlt` (no tight polling loop on the ports).
  - `kernel/drivers/keyboard.rs`: IRQ1 handler, set 1 decoder (E0 prefix, E1 Pause sequence,
    ignoring fake Shifts), Caps/Num/Scroll Lock LEDs (0xED + ACK/RESEND state machine).
  - `kernel/input.rs`: common input subsystem (interface for PS/2 now and USB in M17): hardware-independent
    `KeyCode`, modifiers and locks (autorepeat does not toggle Caps Lock), Polish programmer's
    layout (AltGr: ąćęłńóśźż, AltGr+u = €), Ctrl+letter = control character, 256-event queue
    (`read_event`, `read_char`, `wait_event`).
  - 9 keyboard self-tests: bytes injected through the controller (command 0xD2) go through the real
    IRQ1 path.
  - Temporary keyboard echo to serial in `kernel_main` (to be replaced by the M7 console).

### Changed
- Version 0.4.0; roadmap: M6 done, M7 next; new items in "Known gaps".

## v0.3 — 2026-09-30

### Added
- **M5: Timer + IRQ (PIC 8259 + PIT).**
  - `kernel/arch/x86_64/pic.rs`: remap IRQ0-15 -> vectors 0x20-0x2F, mask/unmask, EOI,
    spurious IRQ7/IRQ15 detection, ISR/IRR readout, `disable()` for the future APIC.
  - `kernel/arch/x86_64/pit.rs`: channel 0 in mode 2 @ 1000 Hz (divisor 1193), counter readout.
  - `kernel/arch/x86_64/irq.rs`: IRQ handler registration, dispatch, counters,
    automatic masking of lines without a handler.
  - `kernel/arch/x86_64/interrupts.rs`: `enable`/`disable`/`are_enabled`, `enable_and_hlt`,
    `without_interrupts` (nestable).
  - `kernel/arch/x86_64/port.rs`: shared `inb`/`outb`/`io_wait`.
  - `kernel/time.rs`: ticks, `uptime_ms`, `sleep_ms`/`sleep_ticks` (via `hlt`), tick hook
    (for the M10 scheduler); 8 self-tests (incl. comparison with the CMOS RTC clock).
  - IDT: IRQ0-15 stubs (`idt.rs`), vectors 0x20-0x2F routed to `irq::dispatch`.
- **`--selftest` flag** in `build.sh` (`--cfg selftest`): self-tests of all milestones only in the test
  build; test code marked `#[cfg(selftest)]`. The normal build ends with the message
  `[DeSoOS] Kernel ready (idle)`.
- `CHANGELOG.md`.
- `ARCHITECTURE.md`: architecture decision (modular monolith now, hybrid after M12) and driver split.
- `ARCHITECTURE.md`: principle "monolith first, hybrid where it gives stability without losing speed", section on IPC performance (measure before moving, ring buffers, batching).

### Changed
- Heap (`GlobalAlloc`) and frame allocator run with interrupts disabled — allocation is possible in an IRQ handler.
- The #GP test in M4 uses vector 0x7F instead of 0x21 (0x21 is now IRQ1).
- Roadmap: added M16 User-space drivers (optional).
- Roadmap: added M17 USB (xHCI + USB keyboard/mouse) after M16; until then input via PS/2 (M6).
- Roadmap: M5 = PIC + PIT; APIC moved to the end as **M15 APIC + SMP** (only when SMP is needed).
- Version: README v0.3, `Cargo.toml` 0.3.0.

### Fixed
- M5 test 3/8 (`only 1 ticks in 20 PIT periods`) and 7/8 under QEMU/OVMF in the unoptimized build:
  the test waited in a tight loop reading PIT/CMOS ports, which in QEMU (TCG) starved the thread
  raising the PIT IRQ. The test now waits via `hlt` (the CPU sleeps until an interrupt), and the
  port read loops have a pause. The PIC/PIT/IRQ code itself was correct.

## v0.2 — 2026-09-29
- M1 Frame allocator, M2 Paging, M3 Kernel heap, M4 GDT + IDT + exceptions + on-demand mapping.
- DSB: SysV ABI on the jump to the kernel, `BootInfo` in allocated memory, `uefi 0.41`
  `exit_boot_services()` with the memory map preserved; kernel zeroes `.bss`; QEMU with a FAT disk from `build/`.

## v0.1 — 2026-09
- First version: the Rust project and DSB, the DeSoOS boot loader – a UEFI application (`uefi` crate) that loads the
  kernel, leaves the firmware's boot services and jumps to it; the kernel starts on x86_64 and prints its first
  messages. Built with `build.sh`, run in QEMU with OVMF.
