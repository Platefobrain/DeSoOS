# Building, running and using DeSo OS

The detailed guide moved out of the main `README.md`: every build option, QEMU, the test scripts, real hardware step
by step, the shell's commands and the project layout. The short version is in [`../README.md`](../README.md).

## Building

```bash
./build.sh                  # regular kernel (no self-tests)
./build.sh --selftest       # kernel with self-tests (results on the serial console)
./build.sh --autostress=60  # runs a 60 s stress test by itself 5 s after boot
./build.sh --autosoak=3600  # runs a 1-hour soak test on a RAM disk before init (real hardware)
```

Do not run `build.sh` with sudo.

Build-time environment variables:

| Variable | Default | Meaning |
|---|---|---|
| `DESO_AUTOSTRESS=S` | `0` (off) | Same as `--autostress=S`: stress test for S seconds 5 s after boot. |
| `DESO_AUTOSOAK=S` | `0` (off) | Same as `--autosoak=S`: the soak test for S seconds (at least 60) on a RAM disk before init. Not together with `DESO_AUTOSTRESS`. |
| `DESO_TRUST_CPU=0/1` | `1` | Whether RDSEED counts entropy in the kernel's random number generator (0: still mixed in, counts nothing). |
| `DESO_TRUST_BOOTLOADER=0/1` | `1` | Whether the firmware's RNG (RAW algorithm) counts entropy (0: still mixed in, counts nothing). |
| `DESO_IOMMU=auto/require/off` | `auto` | The AMD-Vi IOMMU – DMA isolation of service devices (each in its own domain; `iommu` and `services` show it): `off` – the kernel does not touch it (diagnostics); `require` – no DMA buffers for services without a working IOMMU. |
| `DESO_STRESS_POOL=P` | `0` | Stress with P processes per CPU (full load). `0` = comparison mode (3 per CPU, at most 48). |
| `DESO_IDLE_POLL_US=N` | `200` | Upper bound (us) for spinning an idle CPU before `hlt`; `0` = `hlt` immediately. |
| `DESO_IDLE_POLL_ADAPT=0/1` | `1` | `1` = the polling window adapts per CPU; `0` = fixed N. |
| `SOURCE_DATE_EPOCH=S` | the build time | The build date (Unix seconds): a clock earlier than it minus 24 h is not plausible (certificates). `build.sh` prints the date and where it came from. |

Outputs:

- `build/kernel.elf` - optimized kernel with symbols (for gdb).
- `build/kernel.boot.elf` - stripped copy embedded in the boot loader.
- `build/EFI/BOOT/BOOTX64.EFI` - the whole system as a single UEFI executable.

DSB loads the kernel's ELF segments at `0xffffffff80000000`, sets up its own page tables,
allocates a stack with a guard page, calls ExitBootServices and jumps to the kernel.

Virtual memory layout: the lower half is reserved for processes; physical memory is mapped at
`0xffff800000000000 + address` (direct map); kernel heap at `0xffffc00000000000`; kernel at
`0xffffffff80000000`; kernel stack below `0xffffffffc0041000`. The `mem` command shows where the
kernel is located physically.

The programs' sources live in four folders – `user/bin/` (programs), `user/drivers/`, `user/services/` (init and the
services without a device), `user/tests/` (test programs) – and are all embedded in the kernel image as `/bin/<name>`:
a name may be in one folder only, and it is small letters, digits and `_` only.
To add one, create `user/bin/<name>.rs` (see `user/bin/hello.rs`) and run `./build.sh`. The
program library `desolib` (`sdk/desolib`) provides `println!`, files, directories, `spawn`/`wait`/`kill`,
`sleep_ms`, `readkey`, arguments, and `Vec`/`String` via `extern crate alloc;`. A program outside the repository:
`sdk/deso-build.sh new DIR` and `sdk/deso-build.sh build DIR/main.rs`, then copy it to `/disk/bin` (`docs/abi/SDK.md`).
A program with a window: `sdk/deso-build.sh new DIR --window` – the window library `desogui` (`sdk/desogui`: connect to
the window service, make a window, draw rectangles, circles, lines and text, read clicks and keys; `docs/gui/README.md`);
the programs in the repository (`clock`, `guitest`, `windowd`) use the same library.

## Running in QEMU

```bash
./run-qemu.sh
```

The kernel starts `/bin/init`, which starts the user-space shell (`deso:/$`). Output appears
both in the QEMU window and in the terminal; you can type in either (the QEMU window uses a PS/2
keyboard). Type `help` for the command list. If `/bin/init` is missing or keeps crashing, the
kernel emergency shell (`deso>`) starts instead.

Note: in the terminal (`-serial stdio`) Ctrl+C quits QEMU; in the QEMU window it goes to the shell.

Options (environment variables):

- `ACCEL=kvm` - hardware virtualization (Linux with `/dev/kvm`; faster and truly parallel).
  Needs access to `/dev/kvm`: `sudo usermod -aG kvm $USER`, then log out and back in.
  Default: `ACCEL=tcg` (multi-threaded emulation).
- `SMP=N` - number of CPUs (default 4).
- `USB=1` - no PS/2 controller (like many laptops): keyboard and mouse only via USB, handled by
  the user-space `usbd` service.
- `HUB=1` - adds a USB hub on port 3; with `USB=1` the keyboard and mouse are behind it
  (ports 3.1, 3.2) and `usb.img` on port 3.3.

Disks attached by `run-qemu.sh`:

- `disk.img` - virtio-blk data disk (64 MiB, created on first run), DeSoFS or FAT32 at `/disk`.
- `nvme.img` - disk on QEMU's emulated NVMe controller (created on first run). This is the only
  NVMe disk DeSo OS writes to freely ("Is my data safe?" below).
- `build/` - presented as a read-only USB stick, like a real boot from a USB stick.
- `usb.img` (optional, in the repository root) - a second, read-only USB stick, mounted at
  `/usb0`. Create one with your own files: `python3 tests/mkfat32.py usb.img file1 file2`.

## Self-tests and stress tests

```bash
tests/test.sh                # build --selftest + run tests in headless QEMU
tests/test.sh --no-build     # run only (after your own ./build.sh --selftest)
tests/test.sh --verbose      # show the whole log live
TIMEOUT=1200 tests/test.sh   # change the timeout (default 1020 s)
ACCEL=kvm tests/test.sh      # with KVM; SMP=N also works (default 4)
LOOP=nobkl:400 tests/test.sh # loop mode: one suite 400 times, stops at the first failure
```

**Loop mode** is for rare failures that show up once in hundreds of runs. The boot suites run once, then only the
named suite runs round after round (USB, network, stress and the other suites are skipped); the default timeout
becomes 3600 s. Suites: `smp`, `lock`, `tlb`, `alloc`, `nobkl`, `files`, `ipc`, `rights`, `abi`, `crypto`, `rng`, `certs`, `desofs`. The summary shows
`[RESULT-LOOP] suite=… rounds=… passed=… min_ms=… avg_ms=… max_ms=…` and the failed round, if any.

Before anything is built, the ABI host test (`python3 tools/abigen.py --test`, `logs/test-abi.log`) checks the ABI
description `abi/abi.toml` against its locks, the generated files and the code (`docs/abi/README.md`); a failure stops
the run there.

After the tests QEMU starts a second time on the same test disk (the restart phase – DeSoFS written by the first
start must be there), then a short soak runs for 2 minutes (see below).

Result and exit code: `PASS` (0), `FAIL` (1, with a list of failures), `TIMEOUT` (2, hang) or a
QEMU/build error (3). Full logs: `logs/test.log`, `logs/test-restart.log`, `logs/test-soak.log`. Tests use separate, temporary disk images, so
`disk.img` is left untouched. Do not run `test.sh` at the same time as `run-qemu.sh` or another `test.sh` (they
share `build/` and a host port) – `test.sh` checks this and stops with "another test or QEMU is already running".

How it works: QEMU receives the fw_cfg file `opt/deso/autotest` and an `isa-debug-exit`
device; after the tests (or on a panic / critical exception) the kernel powers QEMU off with the
result code. A `--selftest` build started with plain `./run-qemu.sh` runs the tests and then
starts the shell as usual. Test code is marked `#[cfg(selftest)]` and is not compiled into a
regular build at all. When adding new test-only functions, mark them `#[cfg(selftest)]` as well.

Soak test – everything at once for a long time (files on DeSoFS with snapshots, services killed and checked to come
back, network downloads, processes and IPC), with a checkpoint every 30 minutes (leaks against a baseline,
`desofs check`):

```bash
tests/soak.sh                     # 1 hour with KVM
DURATION=8h tests/soak.sh         # for the night (90s, 30m, 8h ...)
SEED=1234 tests/soak.sh           # the same run again (the seed is printed at the start)
ACCEL=tcg tests/soak.sh           # without KVM
```

Exit codes: 0 PASS, 1 FAIL (the first error with the last 64 operations of that worker), 2 HANG (no line for 5
minutes), 3 QEMU ended by itself, 4 took too long. Log: `logs/soak.log`; the summary is the `[RESULT-SOAK]` line.
It uses its own disk images and needs the same host ports as `test.sh`, so not both at once.

The A/B start (a new kernel tried once, the old one back by itself if the new one does not confirm – docs/ARCHITECTURE.md
"A/B start"), in QEMU from a disk image made by `tools/mkab.py`:

```bash
ACCEL=kvm tests/update-test.sh            # UPDATE TEST: 36 starts of QEMU, logs/test-update.log
ACCEL=kvm tests/update-test.sh --mutants  # four broken rules must be caught
```

On such a system a new kernel goes in with `desoupdate <kernel.EFI> <kernel.SIG>` from the shell (the file signed with
`tools/desopkg.py sign-efi` – the private key stays with its owner); the selector checks the same signature before every
start. The next start tries the new kernel and init confirms it once its services run and answer (about 10–20 s; switched
off before that, the start after it goes back to the old kernel).

Installing on a disk, in QEMU from a stick image next to a disk with other systems' partitions:

```bash
ACCEL=kvm tests/install-test.sh            # INSTALL TEST: about 110 starts of QEMU, logs/test-install.log
ACCEL=kvm tests/install-test.sh --mutants  # fourteen broken rules must be caught, logs/test-install-mutants.log
ACCEL=kvm tests/recovery-test.sh           # RECOVERY TEST: a harmed disk repaired from the stick, logs/test-recovery.log
ACCEL=kvm tests/recovery-test.sh --mutants # six broken rules must be caught, logs/test-recovery-mutants.log
```

## Installing on a disk

**Tested in QEMU, and on one laptop** beside Linux Mint (2027-01-01; an update and a repair on a real disk are still to come). On your own computer a full backup of everything that matters
comes first – of every system on that disk, not only of the two partitions.

1. **The signing key** – once: `tools/deso-repo.sh key` (docs/pkg/README.md). `make-usb.sh` signs the installer's files with it; the key
   stays in `~/.deso-keys/`. Without it the stick works, only without the installer.
2. **Two partitions** on the target disk (GPT, 512-byte sectors), made in Linux with any partition tool, in free space – `desoinstall`
   makes none:

   | Name (exactly) | Type | Size |
   |---|---|---|
   | `DeSo boot` | EFI System (`C12A7328-F81F-11D2-BA4B-00A0C93EC93B`) | 512 MiB – 8 GiB |
   | `DeSo system` | `1A0E2E7D-DE32-4C13-9442-9FCB2649CA02` | at least 64 MiB, for your files (64 GiB are used at most) |

   With `sgdisk` that is a new partition with `-n`, its type with `-t` (`EF00`, or the GUID above) and its name with `-c`. Back up what
   matters first – a mistake in a partition tool is not something DeSo OS can stop. No other internal disk may have partitions
   with these names.
3. **Start from the stick** and look: `desoinstall` lists the internal disks and says whether each can be used and why not. It
   changes nothing.
4. `desoinstall nvme0n1` checks everything, shows the disk (model, serial number), both partitions and what is on them, and asks twice: the
   disk's name, then `ERASE`. Everything on these two partitions is erased; nothing else on the disk is written.
5. Restart without the stick, or pick the disk in the firmware's boot menu. `/disk` is now on that disk; a new kernel goes in with
   `desoupdate`.

A power loss during step 4 leaves either the old installation (nothing was erased yet) or a disk that does not start DeSo OS: start from the
stick and run `desoinstall` again.

## When DeSo OS does not start

The order matters: first look, then copy, then repair.

1. **Start from a DeSo OS stick**, best one no older than the system on the disk, made with `--with-disk` (it has room for your files:
   `/disk` is then the stick's own, never the computer's; the FAT32 part of a stick is read-only in DeSo OS).
2. **Look.** `desoinstall` lists the internal disks and says what is wrong with each. `disk` lists the partitions with their numbers –
   `N` below is the number of "DeSo system" on the internal disk.
3. **Copy what matters first**, if the volume still mounts – before any repair and before going back to a snapshot:

   ```
   desofs mount N
   ls /desofs
   cp /desofs/letters.txt /disk/letters.txt
   sha256sum /desofs/letters.txt /disk/letters.txt
   desofs unmount
   ```

   The two sums must be the same. If it does not mount, there is nothing to copy from: the steps below are then done without a copy.
4. **The disk does not start** (the message "DSSEL: recovery", or the firmware finds nothing): `desoinstall --repair nvme0n1`. It makes
   "DeSo boot" anew with the stick's kernel and does not touch your files. It shows the version on the stick and on the disk,
   warns when the stick is older, and asks for the disk's name and `REPAIR`. Cut short? Do it again.
   - "this stick is too old for this disk": the files are in a newer format. Use a newer stick.
   - "holds a file that is not DeSo OS's": something else lives on "DeSo boot"; move it away with the system it belongs to.
5. **It starts, but files are missing or damaged**: `desofs check N` says what is wrong and changes nothing. Then one of:
   - `desofs repair N yes` – one of the two states of the volume is damaged: back to the other one. The last changes may be lost;
     without `yes` it says what it would do;
   - `desofs snapshot list N`, then `desofs snapshot restore N <name> yes` – **every** file goes back to that moment.
6. **"NO ANSWER FROM THE DISK"**: the disk took too long and is off until the computer is started again. Nothing was tried again, and whether
   the last change is on it is not known. Restart; if it works again, start from the stick once and run `desofs check N`. If it
   happens again, the disk itself is the likely reason: copy what matters first (step 3).
7. **"The timer does not tick"**, or the start stands still: switch the computer off (hold the power button), wait a few seconds and switch it
   on again – a restart is not enough, parts of the hardware may keep their state over it. No disk was touched yet. The line above
   that message (HPET, PIT, IRQ0, local APIC) says what stood still: a photo of it is what a report needs.
8. **Nothing helps** ("no superblock with a sound tree"): the files cannot be brought back with these tools. Install again
   (`desoinstall nvme0n1`) – that erases everything.

Switch the computer off with `halt` and wait for "You can switch the computer off", or restart with `reboot`: both write everything and tell
the disk first. A line "NOT EVERYTHING WAS WRITTEN" names a file system where that failed.

Stress test in QEMU (the same autostress as on real hardware, before writing a USB stick):

```bash
tests/stress-qemu.sh              # build with autostress + QEMU, result on screen
tests/stress-qemu.sh --no-build   # run only (after ./build.sh --autostress=S)
SECS=120 SMP=8 tests/stress-qemu.sh
```

`SECS` = stress duration (default 60), `SMP` = CPUs (default: host cores, at most 16),
`ACCEL` = `kvm` (default if `/dev/kvm` is available) or `tcg`. Exit codes: 0 PASS, 1 FAIL,
2 timeout/hang, 3 error. Log: `logs/stress-qemu.log`. Afterwards `build/` contains an
autostress kernel; `make-usb.sh` and `test.sh` rebuild their own anyway.

Logs of `make-usb.sh` builds go to `logs/build-usb.log`.

## Real hardware

DeSo OS boots on a PC or laptop from a USB stick in UEFI mode.

### Is my data safe?

Started from a USB stick, DeSo OS **writes nothing to the computer's disks** unless you tell it to, twice. What can write, and where:

| You do | It may write |
|---|---|
| start from the stick, look around, `desoinstall` without a disk | nothing on the computer's disks |
| `desoinstall <disk>`, the disk's name, then `ERASE` | the partitions named "DeSo boot" and "DeSo system" – everything on them is erased |
| `desoinstall --repair <disk>`, the disk's name, then `REPAIR` | "DeSo boot" |
| `desofs repair N yes`, `desofs snapshot restore N <name> yes` | "DeSo system", for that one command |
| start from a disk DeSo OS is installed on | "DeSo boot" and "DeSo system" of that disk |

Never another partition, never the partition table. Four things see to that:

1. **NVMe driver**: a real SSD is read-only as a whole; a write outside the partitions above fails before anything reaches the
   device. Only read, write, flush and queue setup commands exist in the driver (no TRIM, Format, Sanitize or firmware update).
2. **Block layer** (`kernel/block/mod.rs`): the same check again, on its own, and before any of it the whole partition table must be
   sound – both copies, no overlaps. One fault and nothing is written.
3. **USB sticks are read-only**: the USB disk is read-only in the block layer and FAT32 / `open`
   refuse writes (`ERROR_READ_ONLY`). The only exception (v0.80) is a GPT partition of
   the type "DeSo system" that only DeSo OS's own `make-usb.sh --with-disk` creates: the kernel may
   write inside it, and only inside it – three independent checks (the partition, the kernel's USB
   disk, `usbd`), never on a write-protected stick. A stick prepared by `make-usb.sh` (FAT32 only)
   has no such partition and is never written.
4. **Tested with a witness**: in INSTALL TEST and RECOVERY TEST QEMU itself writes down every command a disk gets. A start from the stick next to
   a disk with other systems: **0 write commands**. After every other start: each write inside the partitions of the table above.

It has not been run on a real SSD yet, and no test replaces a backup. Some disks also lose their last writes in a power cut although
they said they had them.

The only change outside the USB stick is the Secure Boot setting in the firmware (see below).

### 1. Prepare the USB stick

Any FAT32 USB stick works (for example a new, empty one). The whole system is a single file:
`EFI/BOOT/BOOTX64.EFI`; with your signing key the installer's three small files come next to it (`EFI/DESO/`).

```bash
./make-usb.sh --list                 # list USB disks (system disks are marked and never touched)
./make-usb.sh /media/$USER/<LABEL>   # build and copy DeSo OS to the mounted stick
```

Newer desktops (Linux Mint 27) mount a stick in `/run/media/$USER/` instead of `/media/$USER/`: `lsblk` shows where.

The script **does not format anything**. It checks that the target is FAT32 on a USB disk (not
a system disk) and refuses to overwrite another boot loader (e.g. an OS installer) unless you
add `--overwrite`. Sticks formatted as exFAT/NTFS (common for large, new ones) must be
reformatted to FAT32 once, which **erases** the stick: `./make-usb.sh --format /dev/sdX` (checks
that it is USB and asks you to retype the device name), or use your desktop's disk utility.

**A stick with a disk** (v0.80): `./make-usb.sh --with-disk /dev/sdX` **erases** the stick and makes
two partitions – the ESP (FAT32 `DESO` with `BOOTX64.EFI`, read-only in DeSo OS, `/usb0`) and a
"DeSo system" partition with an empty DeSoFS (the rest of the stick, at most 64 GiB) that DeSo OS
mounts read-write at `/disk`: your files and the last known good time survive a restart. The
script refuses anything but a whole, removable USB disk of at most 256 GiB with nothing mounted, no
swap and no LVM / RAID / dm-crypt on it, never a system disk; it shows model, size, serial and the
partitions, asks you to retype the device name, checks everything again right before writing and
reads the result back. `--dry-run` only checks. Update DeSo OS on such a stick as before:
`./make-usb.sh /media/$USER/DESO` replaces `BOOTX64.EFI` (and the installer's files) only – `/disk` is not touched.

**Programs from the disk**: copy a program to `/disk/bin` (e.g. `cp /usb1/prog /disk/bin/prog` from another FAT32
stick) and type its name in the shell. It is looked up after everything of the system – it can never replace a
built-in, a `/bin` program or an information command – and it gets what any program typed by hand gets: no system
actions (`sysctl`), no clock setting, no network administration. Signed programs come as packages: `desopkg`
(a new version that does not work: `desopkg install <name>=<the version before>` goes back from the disk, without the network).

To run a stress test without a keyboard: `DESO_AUTOSTRESS=60 ./make-usb.sh /media/$USER/<LABEL>`
(see [Stress test on real hardware](#stress-test-on-real-hardware)). A plain `./make-usb.sh`
builds a regular kernel.

### 2. Firmware settings

Open the firmware setup (usually F2 or Del at the vendor logo):

- **Secure Boot -> Disabled** (DSB is not signed). You can re-enable it after testing.
- **If the machine also runs Windows with BitLocker**: changing Secure Boot may trigger a
  BitLocker recovery key prompt. Save the recovery key first (Microsoft account or BitLocker
  settings).

### 3. Boot

Insert the stick, power on, open your firmware boot menu (usually F12, F11, F9 or Esc at the
vendor logo) and choose the USB stick (`EFI USB Device`). You will see boot logs, then
`deso:/$`. Useful checks:

- `disk` - NVMe disks and GPT partitions (all `read-only` when started from a stick)
- `ls /esp` - the disk's EFI partition (read-only), e.g. `ls /esp/EFI`
- `ls /usb0` - the boot USB stick (read-only)
- `cpus` - CPUs online (a 16-thread CPU should show 16)
- `lspci`, `acpi`, `iommu`, `mem`, `ps`, `usblist`, `services`
- Shift+PgUp - scroll back through the boot log

Most laptops have no serial port, so everything is visible only on screen (take a photo if
something goes wrong). To shut down: `k halt` and then hold the power button, or just hold the
power button. Remove the stick and the computer boots normally from its disk.

Internal laptop keyboards are often USB devices rather than PS/2 (no 8042 controller); they
work through `usbd`. If no keyboard works, DeSo OS still boots and shows its logs.

### Stress test on real hardware

Build with `DESO_AUTOSTRESS=S` (or `./build.sh --autostress=S`). 5 s after boot the kernel
measures USB reads of the largest file on `/usb0` (256 KiB and 4 KiB buffers, KiB/s) and USB
keyboard latency (interrupt to character, in us; press a few keys meanwhile), printing a
`[RESULT-USB]` line. It then runs the stress test for S seconds, continuously reading that file
from `/usb0` (a `usb:` line with MiB, KiB/s, per-pass checksums and errors), and finally prints
`[AUTOSTRESS] PASS/FAIL`, `cpus` and `mem`. Use `DESO_STRESS_POOL=P` for full load.

### Soak test on real hardware

Build with `DESO_AUTOSOAK=S` (`DESO_AUTOSOAK=3600 ./make-usb.sh /media/$USER/<LABEL>`). Before `init` the
kernel runs the same soak test as `tests/soak.sh`, but on a RAM disk it makes itself (`desofs ramdisk`, 256 MiB
when there is enough memory) – nothing is written to the computer's own disks. The services it kills are whatever
runs (network cards, USB controllers, `echo`); the network check is a ping of the router (and 60 s for a service to
come back – a real DHCP server takes ~16 s); the USB check reads `EFI/BOOT/BOOTX64.EFI` of the boot stick and
compares it with its first reading. Heartbeat lines every minute, a checkpoint every 30 minutes; at the end
`[RESULT-SOAK] …` and a green `[AUTOSOAK] PASS` or red `FAIL`, then the system starts as usual (Shift+PgUp scrolls
back to the result). The USB keyboard and stick drop out for a moment whenever their controller is killed.

`cpus` also lists long gaps between clock (PIT) interrupts as `clock gap N: from X ms, Y us, ...`.
A few during boot are expected on laptops: when `usbd` takes each xHCI controller over from the
firmware (`usblist -v` shows `BIOS: handed over (from X ms, Y ms; ...)`), the firmware stops the
machine for tens of milliseconds (SMI). Lost ticks are caught up from the HPET, so time stays
correct; an occasional ~2 ms gap later on is also firmware.

## Using the shell

The user-space shell (`user/bin/sh.rs`, ring 3):

- Run programs by name (`ls /bin`, `primes 50000`, `args "one two" three`) or by path
  (`cd /bin`, `./hello`).
- Redirection `> file`, `>> file`, `< file`; a trailing `&` runs in the background (`ps`,
  `kill <pid>`, `wait`). Quote names containing spaces: `cat "my file.txt"`.
- Built-ins: `cd`, `pwd`, `echo`, `exit`, `help`, `history`, `clear`, `wait`, `kill`, `sync`, `reboot`,
  `halt`, `stress`.
- `kill <pid>` ends a program started from this shell (the kernel lets a process end only its own
  descendants); `kill <service>` (e.g. `kill net0`) asks init to end a service, which init then restarts.
  A service that hangs (alive, but no longer answering) is restarted by init by itself after its heartbeat limit
  (30 s by default) – `kill` is no longer needed for that.
- Kernel information (read-only): `mem`, `cpus`, `irq`, `lspci`, `acpi`, `iommu`, `disk`, `mount`, `df`,
  `date`, `ver`, `uptime`.
- The desktop: `clock &`, then Ctrl+Alt+F2 (drag a window by its title bar, close it with the cross); Ctrl+Alt+F1
  back to the console; `screen` - the screen's size, what is shown and the input queue's counters; `kill gui`
  restarts the window service.
- `services stop <name>` - stop a service (not restarted until started; a USB controller's disks are synced first);
  `services start <name>` - start a stopped one, or one that init marked `broken` after 5 failures in less than 10
  minutes. States: `running`, `restarting`, `stopping`, `stopped`, `broken`, `no device`, `no driver`; a service
  marked `(heartbeat off)` is checked only for ending – `running` then means only that its process lives.
- `services` - state of services started by `init`, including USB controllers (`usb0`,
  `usb1`, ...) and sound controllers (`audio0`, `audio1`: `running` – audiod drives it; `no driver` – a controller
  with only digital outputs, e.g. a graphics card's HDMI audio). What audiod found (codec, outputs, MSI or polling,
  the stream check) is in its lines on the console at start (`docs/audio/README.md`).
- Sound: `tone 440` (a 440 Hz tone for 1 s; `tone 1000 250` – 250 ms), `play /usb0/a.wav` (a WAV file: PCM, 48000 Hz,
  2 channels, 16 bits – anything else is refused, saying what it is; a cut or damaged file is refused before it plays),
  `volume` (shows the volume, 0–100) and `volume 30` (sets it; 100 = full, 0 = muted – kept until the sound service
  restarts; while another program plays, the service is busy). Headphones plugged into a jack that detects them
  switch the speakers off, pulled out – back on; `volume` then shows the output too (`volume: audio1 70 (headphones)`),
  `volume -v` the sound service's whole status line. In QEMU the sound goes nowhere unless
  `run-qemu.sh` is started with `SOUND=pa` (or `pipewire`, `alsa` – heard on the host) or `SOUND=wav` (recorded to
  `logs/sound.wav`). `kill audio0` restarts the sound service.
- `usblist` - USB devices: port (`3.2` = controller port 3, hub port 2), VID:PID, speed, type
  (keyboard, mouse, mass storage, hub, ...), interface classes, manufacturer and product.
  `usblist -v` also prints each controller (version, ports, BIOS handoff and its timing).
- `dcp` - permissions (DCP, DeSo OS Capability Permissions): what every process may do (devices,
  system powers, files). `dcp inspect <pid>` - every capability of one process with its rights;
  `dcp audit` - the last refused attempts. DeSo OS has no users or `rwx` bits: a program may do
  exactly what its capabilities allow (see docs/ARCHITECTURE.md, "Syscalls and handles").
- `netconfig` - network cards: driver, MAC address, link, IPv4 address, gateway and DNS servers (from
  DHCP), lease time, frame counters. `netconfig renew` - renew the DHCP lease now. `netconfig set
  192.168.1.50/24 gw 192.168.1.1 dns 192.168.1.1` - an address by hand (for a cable without a DHCP server;
  checked first - an address another machine uses is refused); `netconfig dhcp` - back to DHCP. The address comes from the
  network's DHCP server a few milliseconds after the card starts (in QEMU: 10.0.2.15/24, gateway 10.0.2.2,
  DNS 10.0.2.3). Only `netconfig` may change network settings; other programs started from the shell can use
  the network but not reconfigure it. `netarp <a.b.c.d>` - send one ARP request and show who answered.
- `ping <address or name> [count]` - ICMP echo, one per second (default 4), each answer with its time, then a
  summary (in QEMU: `ping 10.0.2.2`, or `ping example.com` when the host is online). DeSo OS also answers pings
  to its own address. Several programs can use the network at the same time.
- `netget [-o file] [-v] [--cipher aes|chacha] [--anchor ca.pem] [--key-update] http[s]://host[:port]/path` -
  download a page over HTTP/1.1 or HTTPS (TLS 1.3 with DeSoTLS, TCP through netd; chunked answers, one request
  per connection, no content coding); the body to the console or to a file,
  a summary (speed; for https the cipher suite, signature and CA) to stderr. https checks the server's certificate
  against `/etc/certs/roots` (or only `--anchor`) and needs a plausible clock. Exit 0 whole 2xx answer, 1 usage,
  2 no connection, 3 cut short, 4 HTTP error or malformed answer, 5 TLS refused (`docs/desotls/HANDSHAKE.md`).
- `udpsend [-t ms] host port text` - one UDP datagram, then every answer until the time runs out (default 2 s);
  exit 0 answer, 2 refused / usage, 3 no answer. Programs get UDP sockets from netd (`udp host port`: one message
  = one datagram, ≤ 1472 bytes, only from that peer, a random local port) with the `udp` right. When the address
  or mask changes (`netconfig set`, back to DHCP, a new DHCP lease), netd closes UDP sockets and aborts TCP
  connections of the old address – programs open them again.
- `nettime --nts [--anchor ca.pem] [server[:port] ...]` - the same with NTS (RFC 8915): NTS-KE over TLS 1.3 to port
  4460, then authenticated NTP; the result says "authenticated (NTS)" and still changes nothing (`docs/time/NTS.md`).
- `nettime [-t ms] [server[:port] ...]` - asks 1-4 NTP servers (default `time.cloudflare.com`) at once and tells
  how far the clock is from their time ("about N s ahead / behind", the median with several servers). Read only:
  plain NTP is not authenticated, so nothing is set. Exit 0 answer, 2 usage / refused, 3 no usable answer, 4 the
  servers do not agree.
- `netweb [-n count] <port> < page` - a minimal web server; the page comes from stdin, so it runs without any
  file access: `nofiles --listen netweb 8080 < /index.html`. `run-qemu.sh` forwards the host's 127.0.0.1:18080 to
  port 8080 of DeSo OS: `curl http://127.0.0.1:18080/` on the host (`HOSTFWD=port` changes it, `HOSTFWD=0` turns it
  off). Connections to 127.0.0.1 or to DeSo OS's own address stay inside (loopback).
- `host <name>` - the IPv4 addresses of a name (DNS; answers are cached). `netconfig dns <a.b.c.d[:port]>` uses
  another DNS server, `netconfig dns auto` the one from DHCP.
- `nofiles <program> [args]` - run a program in the file sandbox: it cannot open any path, only
  use what the shell hands it (`nofiles cat < notes.txt` works, `nofiles cat notes.txt` is refused).
  `nofiles --net <program>` - plus network connections; `nofiles --listen <program>` - plus servers;
  `nofiles --udp <program>` - plus UDP sockets (the flags combine). Such a
  program reaches no other service and cannot change network settings (DNS server, DHCP).
  `nofiles --dir <dir> <program>` - plus one directory (read and write), `--dir-ro <dir>` - read only: the
  program's relative paths work inside it and nowhere else (`nofiles --dir-ro /notes cat todo.txt` works,
  `nofiles --dir-ro /notes cat ../secret.txt` is refused).
- Ctrl+C ends the foreground program, not the shell. `exit` or killing the shell makes `init`
  start a new one.
- `sync`, `reboot`, `halt`, `stress` and `desofs` work only in the shell started by `init` (it holds the system
  control handle; programs it starts do not get it). Disk writes (`disk write`) and `run` are available only in the
  kernel emergency shell.

Line editing and console:

- Arrows, Home/End, Backspace/Delete edit the line; Up/Down browse history; Tab completes.
- Ctrl+C abandons the line, Ctrl+U clears it, Ctrl+L clears the screen.
- Scrollback (1000 lines, in the QEMU window / on screen): Shift+Up/Down by a line,
  Shift+PgUp/PgDn by a screen, mouse wheel by 3 lines; also Shift + keypad 8/2 and 9/3. Typing
  returns to the bottom. In QEMU click the window to capture the mouse; Ctrl+Alt+G releases it.
- Polish characters on PS/2 keyboards: right Alt (AltGr) + a/c/e/l/n/o/s/x/z, AltGr+u = euro sign.

### Files

- `/` is a ramfs (in memory, lost on reboot); `/disk` is the disk `disk.img` (persistent). At start the kernel
  looks at it: the DeSoFS marker → DeSoFS (read-write, or read-only with a message if a tree is damaged, or not
  mounted – never FAT32 instead); otherwise FAT32.
- A new `disk.img` is empty: format it once in DeSo OS with `desofs format 0 yes` (DeSoFS; DeSo OS no longer creates FAT32);
  it is mounted at `/disk` immediately and at every start. Until then `/disk` does not exist. `df` then shows two
  lines (`/` and `/disk`).
- Commands: `ls`, `cd`, `pwd`, `cat`, `touch`, `mkdir`, `rm`, `cp`, `mv`, `stat`, `sha256sum`, `mount`, `df`,
  `sync`, `date` (also whether the clock is plausible), `certcheck <chain.pem> [host]` (a certificate chain against
  Mozilla's store), `desofs info <disk>` (read-only check of a
  DeSoFS volume: which superblock, generation, nodes, snapshots, whether it could be mounted read-write),
  `desofs format <disk> [yes]` (erases the disk; refused on a read-only disk or a whole disk with a partition table),
  `desofs mount <disk>` (disk 0 at `/disk`, others at `/desofs` until reboot), `desofs unmount`, `desofs check <disk>` (unmounted
  volume: every block's checksum, directories, relations; errors with file names) and `desofs repair <disk> [yes]`
  (a volume left read-only by a damaged tree goes back to the other superblock's whole state). In QEMU: `desofs format 0 yes`
  turns `disk.img` into DeSoFS (your FAT32 files on it are gone – copy them first). `mv` inside DeSoFS is one atomic
  step (also directories). A mount that a program still uses (an open file or directory, its current directory)
  is not unmounted or formatted: "in use (N open files / directories) - nothing changed".
- Snapshots (DeSoFS): `desofs snapshot create <disk> <name>` freezes the whole volume in a moment without copying
  anything (up to 31; a name has 1-24 bytes, no `/`, spaces or control characters); `desofs snapshot list <disk>`
  shows each with the blocks only it holds (what deleting it gives back); `desofs snapshot mount <disk> <name>` shows
  it read-only at `/snap/<name>`; `desofs snapshot restore <disk> <name> [yes]` brings every file back to it (disk
  unmounted first; all snapshots stay); `desofs snapshot delete <disk> <name> [yes]` frees its space.
- A RAM disk: `desofs ramdisk <MiB>` (1-1024; at least a quarter of the free memory stays free) adds a writable disk
  in memory – on a computer whose own disks are read-only this is where DeSoFS can be tried: `desofs format N yes`,
  `desofs mount N` (at `/desofs`). It stays until power-off (up to 4 of them, not removable).
- The disk is Linux-compatible; with QEMU stopped you can use mtools on the host:
  `mdir -i disk.img ::`, `mcopy -i disk.img file.txt ::/`.
- Low level: `lspci`, `disk`, `disk read 0 <sector>`, `disk write 0 <sector> <text>`.

### Processes, SMP and stress

- `ps` lists tasks (state, CPU time, CPU; `~2` = not running now, last ran on CPU 2).
- `cpus` shows processors, per-CPU tasks, timer ticks, IPIs, Big Kernel Lock contention and
  TLB shootdown statistics.
- Example: run `primes 3000000 &` twice, then `ps` - both compute in parallel on different CPUs.
- `stress` (10 s) or `stress 300` - many processes, files and spinlocks on all CPUs at once;
  ends with `stress PASS: ...`.

### Kernel emergency shell test programs

In the kernel shell (`deso>`), `run` lists programs from `/bin` plus built-in assembly test
programs; `run <program> <n>` starts n copies (1..16), e.g. `run xmm 16 &`.

- `run sum` (prints 5050); `run pf` / `gp` / `ud` / `nx` / `sse` - faults that end only the
  process; `run loop` - endless loop (Ctrl+C or `&` + `kill`).
- Syscalls: `run hello`, `run cat`, `run files` (then `cat /tmp/ring3.txt`), `run ticker &`,
  `run regs` (100k syscalls), `run badptr` (bad pointer -> -14). Syscall list:
  `docs/abi/SYSCALLS.md` (generated from `abi/abi.toml`, the ABI description) and `docs/ARCHITECTURE.md`.
- FPU/SSE: `run sse` (42), `run x87` (3), `run xmm 3` (3 processes checking xmm0-15 2 million
  times; 1 = no corruption), `run fpuclean` (new processes start with clean registers).
- Kernel tasks: `spawn spin`, `spawn tick`, `kill <id>`.

## Project layout

- `boot/` - DSB, the UEFI boot loader (`dsb.rs`).
- `kernel/` - the kernel: `arch/`, `memory/`, `sched/`, `drivers/`, `fs/`, `user/` (processes,
  syscalls), ACPI, GPT, block layer, console, kernel shell, self-tests.
- `user/` - user-space programs (`bin/` programs, `drivers/`, `services/`, `tests/` – all of them `/bin/<name>`)
  and the code they share (`lib/`).
- `sdk/` - the SDK (copy it anywhere, `docs/abi/SDK.md`): the program library `desolib` (ABI 1.4: system calls,
  handles, files, channels, services, time, the screen, output) and the linker script with the ABI note – every program links to
  it –, the window library `desogui` (`sdk/desogui`: the "gui 1.0" client, drawing, the DeSo Console font – the kernel
  console takes the font from there too), two templates (a plain program, a program with a window) and `deso-build.sh`
  (a program built outside the repository, offline); `sdk/compat/abi-1.0` – the
  SDK of ABI 1.0 frozen, built and run by `tests/sdk-test.sh` on every later system.
- `common/` - code shared by different parts of DeSo OS: ELF parsing (boot loader, kernel), DeSoCrypto
  (`common/desocrypto/`, kernel and programs) and DeSoTLS (`common/desotls/`, programs; the kernel only in its tests).
- `tests/` - `test.sh`, `sdk-test.sh` (the SDK outside the repository), `repo-build-test.sh` (the package repository build), `reliability-mutants.sh` (the service-reliability rules switched off must be caught), `iommu-modes.sh` and `iommu-mutants.sh` (the IOMMU modes; its rules switched off), `gui-mutants.sh` (the GUI's rules switched off), `mem-mutants.sh` (the kernel heap gate's rules switched off), `memhost.sh` and `ramfshost.sh` (the heap measurement's arithmetic and ramfs file data on the host), `soak.sh`, `stress-qemu.sh`, `mkfat32.py`, `mkdesofs.py` (DeSoFS reference image), `qemu-hotplug.py`.
- `docs/` - documentation of the whole system: architecture, release reports, DeSoFS (`docs/desofs/FORMAT.md` – the
  on-disk format).
- `abi/` - the ABI description `abi.toml` (system calls, handles and rights, constants, the loader's limits) and the
  locks (`abi-1.0.lock`, `abi-1.1.lock`, `abi-1.2.lock`) that freeze it; `docs/abi/README.md`, the start contract `docs/abi/STARTUP.md`, the
  service protocols `docs/abi/SERVICES.md`.
- `build.sh`, `run-qemu.sh`, `make-usb.sh` - build, run in QEMU, write a USB stick.
- `tools/` - host tools: `mkusb.py` (GPT + ESP + DeSoFS), `mkdesofs.py` (an empty DeSoFS), `abigen.py` (the ABI:
  checks, generated files, locks).
- `ab-usb.sh`, `ab/` - write an older kernel version to a USB stick for A/B comparisons.
- `build/` - build output; `logs/` - test and build logs.
