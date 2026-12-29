# user – user-space programs

Everything that runs in ring 3: the first process, the shell, drivers and services, tools and test programs. They
are built by `build.sh` into ELF files and put into the kernel image; no libc – the library is `desolib`
(`sdk/desolib`, one crate every program links to).

| Folder | What | In the system |
|---|---|---|
| `bin/` | programs for the user: the shell, files, network, sound, packages, the GUI's `clock` | `/bin/<name>` |
| `drivers/` | device drivers in user space – each claims its device (`dev_claim`): `netd`, `usbd`, `audiod`, `edud` | `/bin/<name>` |
| `services/` | `init` and the services it starts that own no device: `windowd`, `timekeeper` | `/bin/<name>` |
| `tests/` | test programs and benchmarks the kernel self-tests run, and the echo test service `echod` | `/bin/<name>` |
| `lib/` | shared code the programs include (`#[path = "../lib/…"]`) | – |
| `etc/` | service manifests, desopkg's keys, the CA store | `/etc/…` |

The folder is for people only: every program becomes `/bin/<name>`, so a name may be in one folder only
(`tools/check-names.sh` – `build.sh` stops on a broken rule; NAMES HOST TEST in `tests/test.sh`).

Start reading at `services/init.rs` (the first process: starts the services and the shell) and
`../sdk/desolib/src/lib.rs` (syscalls, handles, errors).

| Path | What |
|---|---|
| `services/init.rs` | the first process and the service manager (services from `etc/services/`; restart, heartbeat, `services start` / `stop`, order by role – the rules in `lib/supervise.rs`) |
| `bin/sh.rs` | the user shell (programs by name from `/bin`, then – never instead of a system name – from `/disk/bin`) |
| `drivers/netd.rs`, `drivers/usbd.rs`, `drivers/edud.rs` | drivers: network card + TCP/IP, xHCI USB, the QEMU `edu` device |
| `tests/echod.rs` | an echo test service (SVC TEST: crash, hang, pause, late and wrong heartbeat answers) |
| tools (`bin/`) | `ls`, `cat`, `cp`, `mv` (one rename on the same file system, a copy elsewhere), `rm`, `mkdir`, `touch`, `stat`, `ps`, `sleep`, `sha256sum`, `random`, `certcheck`, `services`, `usblist`, `netconfig`, `netget` (http / https), `udpsend`, `nettime` (NTP, read only), `netweb`, `ping`, `host`, `netarp`, ... |
| `drivers/audiod.rs` | the sound service (init's `audio0`, `audio1`, v0.88): HD Audio controller driver – reset, CORB/RIRB, the codecs' analog outputs, one output stream with a checked BDL, MSI or polling; headphone jack (codec announcements, the speakers off while headphones are in); programs over "audio 1.0", the volume (`docs/audio/`) |
| `bin/tone.rs`, `bin/play.rs`, `bin/volume.rs` | sound programs: a sine tone, a WAV file (PCM 48000 Hz stereo 16-bit), the volume (show / set 0–100, the output that plays, `-v` the service's status) – through `lib/sound.rs` |
| `services/windowd.rs` | the window service (init's `gui`, v0.86): the desktop, windows, focus, the cursor, "gui 1.0" (`docs/gui/`) |
| `bin/clock.rs` | a clock in a window – the first GUI program (`clock &`, then Ctrl+Alt+F2) |
| (the GUI programs) | `clock`, `guitest`, `windowd` use **desogui** – the SDK's window library (`sdk/desogui`: `Gui`, `Window`, `Event`, `proto`, `font`), as a program built outside the repository does |
| `services/timekeeper.rs` | the time service (init's `time`): NTS from three operators of a built-in list, the quorum, `SYS_TIME_SET` – the only program that sets the clock (`docs/time/TIMEKEEPER.md`) |
| `tests/*test.rs`, `ipcbench`, `ipcload`, `svcbench`, `sysfuzz`, `netparse`, `usbparse` | test and benchmark programs run by the kernel self-tests (`blktest` / `blkwtest` / `blkdtest` – fake USB sticks for the ublk protocol: reading, writing, /disk with a write cache and power loss; `timetest protect` – a program trying every way to change `/.deso`, LKG TEST; `timetest set / bound / clock` and `synctest` – the time service's syscalls and arithmetic, NTS TEST; `privtest` – the handles a program got, SYSCTL and SYS_TIME_SET refused; `privtest send` – a message on slot 3, which channel the shell gave it; USB DISK TEST; `abiprobe` – the ABI description against the running kernel through raw syscalls with the generated constants, including the argument order of 32 calls, ABI TEST; `starttest` – the start contract seen from a desolib program (stack, slots, 7 MiB of stack, exit codes, a panic), STARTUP TEST; `prototest` – the service protocols' versions against init, netd and fake services (itself in `fake` mode), SERVICES TEST; `screentest` – the SCREEN handle, SCREEN TEST; `guitest` – windowd through "gui 1.0", GUI TEST; `audiotest` – "audio 1.0" through init: refusals, volume, `volume`, `tone`, `play`, a program gone while playing, `kill audio0` while playing, AUDIO TEST) |
| `bin/desoupdate.rs` | a new kernel into the other A/B slot (docs/ARCHITECTURE.md "A/B start"): the signature (the package key store, the slot file's own domain line), `SYSCTL_BOOT_UPDATE_BEGIN`, the file written, flushed and read back in pieces (length, SHA-256), its signature, `SYSCTL_BOOT_UPDATE_END` – tried at the next start; only the shell gives it the SYSCTL handle, and the kernel lets only this program write to `/esp`, from BEGIN to END |
| `bin/desoinstall.rs` | DeSo OS from the stick onto an internal NVMe disk (docs/ARCHITECTURE.md "Installing"): the list of disks without an argument; with one the kernel's check, both signatures, two typed answers, `SYSCTL_INSTALL_BEGIN`, the files written to `/target`, flushed, read back, `SYSCTL_INSTALL_END`; the kernel hears it only as the sealed `/bin/desoinstall`; `--repair <disk>` makes "DeSo boot" alone anew ("Recovery"), after it showed the versions on the stick and on the disk (`common/efiver.rs`) |
| `bin/desopkg.rs` | the package manager (`docs/pkg/README.md`): programs from DecodeSoft's signed repository onto `/disk/pkg`, run by name through the shell |
| `tests/pkgtest.rs` | PKG FORMAT TEST: `vectors` (pkgfmt.rs against the Python tool's vectors), `etc` (`/etc/desopkg` of the image), `elf` (every `/bin` program through `common/elf.rs` `check_program`); `b1-notime`, `b1` – PKG TEST part 1 (desopkg, the shell and netget against tests/repo-stub.py) |
| `tests/soak.rs` | the soak test (`tests/soak.sh`): a controller and its workers – files and snapshots, services, network, processes – with checkpoints |
| `tests/memcal.rs` | the kernel heap calibration (`tests/memcal.sh`): the heavy syscalls one after another on a quiet system, each case 5 times, so the kernel measures how much heap one call holds at once |
| `tests/renametest.rs` | FILE TEST 10 (ABI 1.2): `rename` / `renameat` with every refusal and its code, a sandboxed child, `write_atomic` (also refused on the RAM file system and with the first error on a full volume), `mv` of 8 MiB without a copy (its own copy ends with exactly `ERROR_NO_SPACE`, twice after the same bytes) – on the DeSoFS RAM disks the kernel mounts for it, in `rt/`, removed at the end (the kernel then compares the free blocks) |
| `tests/dsfstest.rs` | `desofs` from programs with the SYSCTL handle: `refuse` / `work` – INIT TEST 9 (refusals, format, mount, busy mounts, snapshots, check, repair through `sh`); `checkkill` – FILE TEST 11: a child (`checkchild`) runs `desofs check` into a pipe, the first `... N %` line read while it runs, `kill` ends it in < 1 s before the check's result, then a whole check passes |
| `tests/memtest2.rs` | the program side of MEM TEST (`kernel/tests/mem.rs`): every gated call refused and every bounded one working at a full kernel heap, writers at the gate, a writer killed mid-call, the 1000 waiters, `wait_many` (exception W1) |
| `lib/*.rs` | shared pure code: TCP, DHCP, DNS, packet parsing (`netproto.rs`), HTTP/1.1 answers (`http.rs` – netget's parser, chunked, trailers), NTP (`ntp.rs` – nettime's query, checks and arithmetic), NTS (`nts.rs` – NTS-KE records, the NTS fields, cookies; `ntske.rs` – NTS-KE over a netd connection, shared by nettime and the time service), the time service's arithmetic (`timesync.rs` – intervals, quorum, envelope, backoff), USB descriptors, file copying, the `edu` protocol, the sound protocol (`audio_proto.rs` – "audio 1.0"'s numbers, shared by audiod and the programs; `sound.rs` – the programs' side: connect, flow control, DRAIN, VOLUME, a sine generator); the service manager's rules (`supervise.rs` – restart delays, "broken", the heartbeat, states, stop / start order; init includes it, `tests/svchost.rs` tests it on the host); desopkg (v0.82): `cmdnames.rs` – the names the system keeps (the shell's lists, shared with desopkg), `pkgfmt.rs` – every desopkg file format (`docs/pkg/FORMAT.md`), `pkgvec.rs` – the test vectors, `pkgstate.rs` – the state on the disk (current generation, indexes, `gc`; shared by desopkg and sh), `pkgsolve.rs` – dependencies; `fetch.rs` – the HTTP(S) client of netget and desopkg |
| `etc/services/*.svc` | service manifests: what each service is given (devices, grants, file access) |
| `etc/desopkg/keys`, `keys.test`, `repo`, `repo.test` | desopkg's trusted keys (a normal image; empty until DecodeSoft's key, V082 stage C), the self-test image's key store (the test key only) and the repository (`/etc/desopkg/`, sealed at boot) |
| `etc/certs/roots`, `etc/certs/gen-roots.py` | the trusted CA store (`/etc/certs/roots`, sealed at boot) and the script that makes it from Mozilla's root store (NSS `certdata.txt`, pinned tag and SHA-256) |

A new program: add `bin/<name>.rs` (a driver: `drivers/`, a service without a device: `services/`, a test program:
`tests/` – a name not used in any of them) (`#![no_std]`, `#![no_main]`, `#[macro_use] extern crate desolib;`,
`use desolib as deso;`, `entry!(main)`); `build.sh` builds it against `desolib` with `sdk/desolib/link.ld` (the ABI
note in its own PT_NOTE) and it appears as `/bin/<name>`. A program that is not part of the system: the SDK (`sdk/deso-build.sh`,
`docs/abi/SDK.md`) builds it outside the repository, and it goes to `/disk/bin`.
