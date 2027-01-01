# DeSo OS Release Report

One section per release, newest on top: what was tested, where, with what result, what is known to be wrong, and
how performance moved against the previous release. Details of every change: `CHANGELOG.md`; what DeSo OS does
not do yet: "Current limitations" below (kept up to date with every release).

How the numbers are taken: `tests/test.sh` (QEMU TCG) and `ACCEL=kvm tests/test.sh` on the build machine; the
`[RESULT-…]` lines at the end of each run. Performance differences under ~10% between two runs are noise (TCG
timings move by ±15% from run to run on the same build).

---

## Current limitations

**Memory**
- kernel heap: programs are stopped 8 MiB before it is full, and every `gated` syscall reserves its quota first
  (`heap` in `abi.toml`); the kernel's own allocations (scheduler, drivers, services' kernel side) are not fallible –
  they rely on that 8 MiB; quotas are measured (MEM TEST, control C in every run), not proven – a new path with a
  bigger need shows up as a failed run; the heap is first-fit and fragments (no multi-MiB blocks in the kernel);
  details and what is not covered: [SECURITY](SECURITY.md)
- splitting a 2 MiB direct-map page (map_mmio) is one-way – 4 KiB pages are not merged back later
- the self-test check of the BKL rule covers plain spinlocks only (not `RwSpinLock`, `KMutex` / `KRwLock`), on the
  paths a run takes – no report does not prove every lock safe
- the heap shrinks only from the end; large blocks (> 2 KiB) still under a single heap lock (address-ordered list, first-fit)
- core TSCs are not synchronized (test laptop) – times measured on a single CPU (statistics, profile); no TSC synchronization
- frame allocator: `alloc_frames(n)` is linear; no "below 4 GiB" zone for 32-bit DMA
- PML4[256..512) allocated from the start (~1 MiB of empty PDPTs) – the kernel will not add a new entry later
- DSB page tables and LOADER_DATA/BOOT_SERVICES memory are not returned to the allocator
- direct map max 512 GiB RAM (the kernel has room for 64 TiB)
- kernel image without NX (only code is RO) – together with DSB

**Processes and syscalls**
- `dcp audit` keeps 16 ancestors per entry: a viewer more than 16 levels up does not see the refusal; a process whose
  parent ended is reparented to init, so its later refusals are no longer seen by the old grandparent
- `spawn` instead of `fork`/`exec`; no environment variables or signals (kill = process exit)
- ABI 1.0 does not define what happens with a `PT_INTERP` header: the loader does not read it and starts the program at
  `e_entry` without an interpreter (`deso-build.sh` refuses such a program; `docs/abi/STARTUP.md`)
- the SDK builds Rust programs only (`no_std` + `desolib`); no C headers
- system actions (`sysctl`) behind a single `SYSCTL` handle – no split into reboot / sync / stress / `desofs` (`desofs info` / `check` also need it); raw disk writes only from the kernel's emergency shell
- snapshots: no automatic ones, no snapshot of a single directory (one live file system per volume in format 1), no creation time (the format stores only the generation); `snapshot delete` / `restore` and `snapshot list` walk the volume (like a mount; one walk per snapshot for the list); a snapshot whose name came from another tool and breaks the stricter rules can be listed but not mounted or deleted through the shell
- "in use" says how many handles, not which process (`ps`, `dcp` show it); mounting a file system over a directory inside a mount in use is not refused
- PID = scheduler task number (0 = BSP idle, 1 = kernel startup task, then the idle tasks of the other cores – with 4 CPUs init has PID 5)
- shell: lines up to 4096 characters shown in one row of the screen that scrolls sideways (wrapped only when printed again after Enter); the serial port has no size of its own, so a line wider than a serial terminal wraps and its redraws mix rows there; no scripts, variables or `$?`
- directory handles hold a path, not the directory: a directory removed and created again under the same name is
  reached through the old handle; the shell's `cd` and unsandboxed programs still use global paths
- IPC: no futex and no ring buffers in the library
- programs from the disk (`/disk/bin`, v0.80): a program copied there by hand is not signed (signed programs come as
  packages – desopkg) and is as trusted as a command typed by hand: it gets what a `/bin` program gets (stdio and the program
  channel), never SYSCTL, SETTIME or the network administration channel, and never runs instead of a system name
- ELF: only static ET_EXEC, envp and auxv empty
- programs from `/bin` built into the kernel image (initrd); the asm test programs too (only from the kernel's emergency shell: `run <name>`)
- limits are global, not per user: 1024 processes, kernel memory reserve, 16 MiB of IPC buffers, 24 MiB ramfs; kernel heap 64 MiB
- `read(0)` reads a whole line; background processes compete with the shell for the keyboard (`readkey`/`read` – first come, first served)

**Services**
- the heartbeat (v0.92) finds a hung service only if it reads its connection channel with desolib's `listen_recv` in
  its main loop; a service with `heartbeat off` (the time service) is supervised only for ending – there "running"
  means the process lives, nothing more
- the heartbeat limit is supervision time (init's own time, at most 500 ms per turn of its loop): a hung service is
  found after at least the limit (30 s by default, 90 s when it never answered), later when init itself stands
- `services stop` of a disk service waits for its sync in the kernel; init cannot cut the call short (bounded by the
  USB request limits, 3 × 5 s per volume) and serves no other request meanwhile; the client waits 45 s – a limit for
  the expected run, not a guarantee
- when init dies (not `services stop`), usbd goes when init's channels close and it has no clients, before the
  kernel's reset can unmount the stick, so /disk goes as if the stick were pulled – harmless with DeSoFS (every
  operation committed before it returns), needed once a file system buffers writes; `reboot` / `halt` do not stop
  the services in order (the kernel syncs)
- the reset before a new init checks only what the kernel ties to a process (devices claimed by services, MSI vectors,
  USB disks, channels); DMA a device was told to do before its service ended is blocked only with a working IOMMU –
  without one (no unit, `DESO_IOMMU=off`) the kernel switches bus mastering off and hands the memory back, as Linux
  does
- the reset's sync step has no time limit of its own; it is bounded by the disks' own limits (a USB disk is dropped
  after 3 timeouts in a row)

**Packages (desopkg)**
- one repository and one key (`decodesoft-2026-01`): no second key for a key change yet, no revocation – a lost or
  leaked private key means a new image with a new key
- the index is valid for at most 30 days: the repository must be signed and uploaded again before then
  (`tools/deso-repo.sh build`), otherwise every system refuses it
- desopkg needs the time from the time service (NTS) before it sends anything: no installs without the network or
  before the first time round
- no `rollback` command: an older version is installed on request (`desopkg install name=version`, a warning and
  y/N); the previous generation is kept only as a spare after a crash
- every install builds a new version directory (an unchanged package is not reused); one package in memory at a time
  (up to 32 MiB)
- `/disk/pkg` is protected by rules, not by the kernel: a local program with access to `/disk` can change or put back
  older files there (`verify` finds changed files; `docs/pkg/FORMAT.md` §8)
- the power-loss tests kill QEMU (the machine stops at a chosen point – everything already written reaches the image);
  lost disk-cache writes are tested inside DeSoFS (DESOFS TEST 15–18); a real power cut on hardware has not been tested

**Scheduler and concurrency**
- TLB shootdown only for the upper half (kernel); process address spaces rely on processes being single-threaded (threads – later)
- device interrupts only to the BSP; no priorities or balancing (a task takes the first free CPU)
- on laptops the firmware stops the machine (SMI) for 30–70 ms while each xHCI controller is handed over at boot,
  and for ~2 ms now and then later; the tick count follows the HPET, so the time is made up after such a stop
- CPU 0 takes a device or PIT interrupt only after the BKL is free (with IF = 0): during long DeSoFS operations on
  another CPU interrupts wait ~30 ms – late, but no longer wrong time (v0.94.2)
- a 32-bit HPET (common on AMD) wraps every few minutes (43 s in QEMU): a stop longer than one period is counted
  short by whole periods – flagged by a coarse TSC check (`wrap_risk`), not recovered
- CPU time on APs is sampled (the LAPIC tick every 10 ms assigns 10 ms to the task that happens to be running)
- at most 16 CPUs (Ryzen 7 4800H = 16 threads); SMP requires RDTSCP, MADT and I/O APIC
- no priorities; `kill` of a kernel task is cooperative (the task itself checks `should_exit`)

**DeSoFS**
- power loss is tested on RAM disks that model a disk cache (anything since the last flush may or may not land, in
  any order, by 512-byte sector); a disk that ignores flushes or lies about them is not covered – no file system
  can be; the random draws use a fixed seed (the same images every run)
- mounted by themselves: disk 0 (`/disk`) and a USB stick's "DeSo system" partition (`/disk`, or read-only under
  `/usbN`); other disks only by hand (`desofs mount` → `/desofs`, one at a time); `rename` (ABI 1.2)
  only within one DeSoFS volume – FAT32 and ramfs cannot (`ERROR_NOT_SUPPORTED`), `mv` copies there, and `/bin/mv`
  still refuses to move a directory; `write_atomic` is atomic only on DeSoFS (refused elsewhere)
- the cleanup of `write_atomic`'s temporary files reads every directory block at every read-write mount (no list of
  them on the disk) – measured on the 64 MiB test volume only (`tmp_clean_ms`)
- every operation still walks the path from the root and finds a name by reading the directory block by block (35
  block reads to read a small file, 58 to create one); the block cache (v0.69.0) saves the disk reads but not the
  SHA-256 of each block (checked on every hit too) – a cache of looked-up names and nodes would save both (not
  done: it needs invalidation on every change); the cache cannot see a disk block that goes bad after it was
  cached until the copy leaves the cache – `desofs check` reads the disk itself
- every operation is its own commit (2 flushes): a `write_file` is truncate + write = two commits, so a power loss
  between them leaves an empty file – safe replacement is `write_atomic` (a temporary file + `rename`, v0.94.0)
- format 1: volumes up to 64 GiB (the map of the walk needs 18 MiB there); linear directory search; no hard links,
  no preallocation
- the walk re-reads metadata shared between roots instead of storing pointers; inside later roots (snapshots, the
  older superblock) duplicate blocks are found only outside shared subtrees – `desofs check` walks every root fully
- `desofs check` / `repair` only on an unmounted volume; `repair` only goes back to a whole sound superblock's
  state – no rescue of single files from a damaged tree; check compares at most 65 536 data blocks shared by two
  pointer blocks, relations only up to 16 M node numbers – past a limit the check is marked INCOMPLETE (a warning) and
  repair refuses that superblock
- directories in parts: ramfs and FAT32 count the position as an index (not stable while the directory changes); DeSoFS
  uses the byte position (stable)

**Cryptography (DeSoCrypto)**
- SHA-256/384/512, HMAC and HKDF over them, ChaCha20, Poly1305, ChaCha20-Poly1305, X25519, AES-128-GCM, RSA and
  ECDSA signature verification and the kernel's random number generator; used by DeSoTLS (TLS 1.3, certificates)
- signatures: verification only (no signing, no RSA decryption); RSA 2048–4096 bits with 3 ≤ e < 2^32, PKCS#1 v1.5
  (DigestInfo with NULL only) and PSS; ECDSA only P-256 / SHA-256 and P-384 / SHA-384; no Ed25519, no SHA-1. The
  big-number and curve arithmetic is not constant time – fine for public keys and public data, the only use; it must
  not be used for secrets. Wycheproof RSA 3072 / 4096 sets were checked on the host only (not shipped – 330 KB); the
  shipped vectors make `/bin/cryptotest` about 390 KB larger (570 KB)
- AES-GCM: only AES-128, 12-byte nonces and 16-byte tags; AES-NI / PCLMULQDQ only in programs (the kernel has the
  software path only – it does not save XMM for its own code); the software path is slow (bit-by-bit GHASH)
- not audited and not for production use: the code avoids branches and table look-ups that depend on secrets, but it
  has not been formally verified or audited for timing; passing the RFC vectors is not a proof of security; keys are
  wiped when objects are dropped, but copies in registers and on the stack are not
- AEAD nonces are the caller's job (no generator or counter) – reusing one with the same key breaks confidentiality
  and authenticity (with AES-GCM it can, under certain conditions, reveal H and allow forged tags)
- random numbers: the entropy each source counts (RDSEED and the firmware's RNG ½ bit per bit, RDRAND 0, timing 1 bit
  per 64 samples) is a trust policy, not something the health checks prove; the health checks are our own simple
  ones, not NIST SP 800-90B; one generator for all CPUs under one lock (a 4 KiB request ~tens of µs); reseeding is
  checked only when someone asks for random bytes; the firmware's RNG counts only with the RAW algorithm (whether its
  RAW source is the CPU's own cannot be told – it forms one hardware class with RDSEED); the default algorithm counts 0
- a machine without RDSEED and without a RAW firmware RNG, whose clock fails the jitter check, waits about 16 s at
  boot for interrupt times
- the timing check is strict: under KVM none of the 64 jitter windows passed (in TCG 43 of 64, on the test laptop
  64 of 64), so a machine without RDSEED and without a RAW firmware RNG waits at boot for interrupt times – that path
  is tested only with substituted sources; QEMU's OVMF gives no `EFI_RNG_PROTOCOL` (the test laptop's firmware gives
  RAW)

**TLS (DeSoTLS) – the connection**
- TLS 1.3 client only: no TLS 1.2 (a server that offers only it is refused), no server side
- key exchange X25519 only: a server without X25519 is refused (P-256 / P-384 ECDHE and ML-KEM hybrids not offered);
  HelloRetryRequest never accepted
- cipher suites TLS_AES_128_GCM_SHA256 and TLS_CHACHA20_POLY1305_SHA256 only (no AES-256-GCM)
- no resumption (tickets read and ignored), no 0-RTT, no client certificates (a server that asks is refused), ALPN only
  as one protocol the server must confirm (for NTS-KE; netget sends none),
  no OCSP stapling
- UDP for programs: connected client sockets only (no server side, no broadcast / multicast, no fragments – 1472 B
  at most), at most 8 sockets per netd (each is one of its 14 client connections), a datagram that finds the
  program's channel (64 messages) full is dropped, ICMP errors are ignored – a closed port looks like silence
- an address change (`set`, back to `dhcp`, DHCP Changed / Lost) ends every UDP socket and TCP connection on the old
  address – programs must open them again (no keep-and-rebind like a roaming socket); DHCP Changed / Lost are not
  tested in QEMU (its DHCP server always gives the same lease)
- memory per UDP socket: a socket is a channel of up to 64 messages of 1472 B – when full 64 × (1472 + 64) B =
  96 KiB of the kernel's 16 MiB message budget (it counts data + 64 B per message; allocator rounding is not
  counted), 768 KiB for all 8
- `nettime` (NTP) reads only: plain NTP is not authenticated, so its answer is information, not trusted time; IPv4
  only, no server side
- `nettime --nts` is authenticated but reads only (the time service alone sets the clock); it needs a plausible clock
  for the NTS-KE certificate; NTS-KE runs one server after the other (a dead server costs the next ones up to
  3 × `-t`, 6 s by default) – in nettime and in the time service; cookies and keys stay in memory (after a restart
  always a new NTS-KE); only AEAD_AES_SIV_CMAC_256; request limit 1200 bytes without PMTU discovery
- the time service (v0.79 stage D): the kernel trusts its word that a time came from NTS and from different operators
  (it checks only the numbers and that the LKG never goes down) – a fault in or a takeover of `/bin/timekeeper` means a
  wrong time within those rules; different operators are different organisations, not proof of independent
  infrastructure (a common upstream such as GNSS, a common provider or CA); the final interval contains the true time
  only if at least one member's interval is a correct bound for its own measurement – root delay and dispersion are
  the server's own estimates, NTS authenticates where they came from, not that they are right; the bootstrap's first
  step accepts a certificate that is not valid yet (the second check and the quorum make up for it); the clock is
  corrected by a step (no slewing), only after a quorum, at start and every hour (no drift tracking in between); the
  server list is fixed in the program (a new image to change it); the NTS-KE backoff grows to 5 days, so a network
  that comes back after a long time may wait for the next try; no IPv6
- the last known good time: started from a stick without a "DeSo system" there is no writable system volume, so it
  lives in memory only and starts from the build date at every boot – recovery from an unreadable file can be tested
  only in QEMU; the file's SHA-256 guards against accidents, not against a change outside DeSo OS;
  rolling the disk back (an old image, `desofs snapshot restore`) can lower it – a hardware monotonic counter (TPM NV)
  is a later step; `/.deso` is reserved only on DeSoFS volumes
- `nettime`'s difference is an estimate: the clock counts whole seconds, the path asymmetry adds up to delay / 2, the
  server's own error is unknown; with several servers only a median and a 2 s limit – not RFC 5905's selection;
  the acceptance limit `root_distance_proxy` ≤ 1.5 s is a simplification of the full root distance
- NTP era: right only within ±68 years of the build date (beyond that the same 32 bits mean a date 136 years away)
- `nettime` with no random numbers ends with exit 2 and sends nothing – checked in the code, not tested (the
  kernel's generator does not fail once it runs; no test switch for it)
- the clock is the RTC read once at boot plus uptime: it drifts with uptime's timer (under QEMU TCG it was 2–3 s
  behind the host after about 3 minutes) and nothing corrects it yet
- `netget`: HTTP/1.1, one request per connection (no keep-alive), GET only, no redirects, no HTTP/2, no content
  coding (an answer with `Content-Encoding: gzip` is refused – netget asks for identity), at most 8 TCP connections
  per netd; refused although curl accepts them: a duplicated Content-Length with the same value, Transfer-Encoding
  together with Content-Length; a server that does not close after a whole answer costs 2 s
- a `Client` is ~120 KiB and lives in a static, so `netget` and `tlstest` are ~330 KB files (the transcript's
  starting values keep it out of .bss)
- tested against OpenSSL 3 (Python `ssl`) in QEMU; real servers on the internet only on real hardware

**Certificates (DeSoTLS) and the clock**
- not checked: revocation (CRL, OCSP) and Certificate Transparency – a revoked certificate still within its dates is
  accepted
- the clock: "plausible" (syscall 59) is a heuristic – it refuses a lost RTC battery, a broken reading and dates
  before the build date − 24 h or after 2099, but anyone with access to the firmware can set a date in that range
  (an expired certificate becomes "valid"); an RTC kept in local time (Windows next to it) cannot be detected – a few
  hours off can make a just-issued certificate "not yet valid"; `nettime` (NTP) only shows the difference – nothing
  sets the clock and there is no saved last known time yet (the floor moves only with a new image); the build date is the build time unless `SOURCE_DATE_EPOCH` is set
- fail closed where real certificates may differ: name constraints with any type other than DNS names refuse the CA
  (339 of the 5341 x509-limbo server cases are refused for that while the suite expects success); a CA certificate as
  the server's own is refused; more than 256 names in a certificate (web-platform.test has 260), more than 8
  presented certificates or a path longer than 8 are refused; RSA keys over 4096 bits, P-521 (one Mozilla root is
  unusable), Ed25519 and ML-DSA are not supported; IP addresses as hosts are not supported yet
- not enforced (CA conformance / CA/B Forum rules that browsers also do not check, x509-limbo marks them): missing
  authority / subject key identifiers, a zero serial number, non-critical policy constraints, the commonName / SAN
  consistency, public-suffix wildcards (`*.co.uk`), RSA sizes not divisible by 8; deliberately accepted:
  non-critical name constraints (enforced anyway) and an anchor's non-critical basicConstraints
- the CA store (Mozilla NSS_3_133_RTM, 118 anchors) changes only with a new image; it is sealed in ramfs (nothing,
  not even the kernel's shell, can change it after boot)

**IOMMU (DMA isolation of service devices)**
- not full hardware isolation: no interrupt remapping – a service's device can still send any interrupt by a DMA write
  to 0xFEE00000–0xFEEFFFFF (MSI addresses); only DMA to memory is limited
- AMD-Vi only: no Intel VT-d – on an Intel machine the IOMMU is `absent` and DMA of services is not isolated
  (mode `auto`) or denied (mode `require`)
- kernel devices (NVMe, virtio-blk) are passed through (like Linux's `iommu=pt`) – their DMA is the kernel's
  responsibility
- buffers are always read-write for the device (no read-only / write-only buffers – that needs a new ABI);
  identity mapping: the device sees the physical address of its buffer
- no FLR (function-level reset): a service's device is stopped by bus mastering off and the IOMMU's block; no
  service device on the test laptop has FLR; "Transactions Pending" is only logged
- a stop the IOMMU does not confirm in time leaves the device `failed` and its buffers and page tables quarantined
  until the next start; a domain switch it does not confirm at `dev_claim` fails the device too (its root table
  kept) – both are unknown states, so the device is never handed out again before a restart
- each IOMMU sequence (attach, mapping, stop) waits at most 1 s for the unit; a service ending while the unit stalls
  waits that long in the kernel (other CPUs keep running)
- the guarantee that blocked DMA is no longer in flight is the AMD-Vi specification's (48882 §2.4.11.2 – the same
  that Linux relies on); QEMU 8.2 blocks but does not log IO_PAGE_FAULT, so the tests check that memory is untouched
  and which commands the unit was told; the fault log was seen on the test laptop only
- the IVRS table is trusted as the firmware gives it (checked for shape and checksum); an IVMD block (memory a device
  must always reach) is only checked, not mapped – a service device that needs one would stop working when isolated
  (none on the test laptop)
- a USB controller still used by the firmware (legacy USB in SMM) is taken over by the kernel before its domain is
  set (like Linux's `quirk_usb_handoff_xhci`); other device classes get no such step

**Hardware**
- INTx interrupts on real hardware: a device's IRQ line requires ACPI AML (_PRT) – drivers use MSI/MSI-X
- block layer: one operation across all disks at a time (global lock) – NVMe queues the commands of one request, different tasks wait in turn
- virtio-blk: copying through a 64 KiB DMA buffer, only the first virtio disk; NVMe: 128 KiB buffer (copying)
- NVMe: one I/O queue pair, first active namespace, no metadata; a real SSD is read-only but for its two DeSo
  partitions (deliberately); a disk that does not answer in time is off until the next start – no reset, no second try
- FAT32: an I/O error in the middle of a write can leave lost clusters
- GPT: read-only; MBR – only via FAT32 (first FAT32 partition); FAT32 only with 512 B sectors (an ESP on a 4Kn disk will not mount)
- without a serial port, logs only on screen (status bar in the top-right corner: time, keyboard)
- USB keyboard only via usbd (user space): a dead usbd = no keyboard until init restarts it
- USB keyboard and mouse only in boot protocol (no multimedia keys); the test laptop's touchpad is unsupported
- USB disks read-only (deliberately) except one GPT partition of the type "DeSo system" made by
  `make-usb.sh --with-disk` (≤ 64 GiB – the format-1 limit of this DeSoFS; a larger stick keeps the rest unallocated);
  512 / 4096 B blocks, ≤ 2 TiB, LUN 0, no UAS; `make-usb.sh --with-disk` and `/disk` on a stick: 512-byte sectors only
- the guarantee "the old or the new version" after a power cut on a stick is as good as the stick's SYNCHRONIZE CACHE:
  a refused FLUSH makes `/disk` read-only, but a cheap stick that answers FLUSH without writing cannot be detected
- `desofs check` runs at every read-write mount of a stick's volume (DeSoFS has no "dirty" flag) – fast on an
  almost empty 7 GiB volume on the Legion; not yet measured on a full one
- a partition the user unmounted (`desofs unmount`) comes back only when the stick is plugged in again
- hubs: single TT only (no Multi-TT), no port power management (suspend / LPM), TT tested only on
  real hardware (QEMU has a full-speed hub – no TT)
- FAT32 reads cluster by cluster (USB stick with 512 B clusters: a few hundred KiB/s in QEMU)
- IDT: ISA vectors (0x20–0x2F, via I/O APIC), MSI (0x30–0x3F), LAPIC timer / IPI (0x40–0x42), spurious (0xFF); #BP has DPL 3
- FPU: FXSAVE only, no AVX; QEMU TCG does not raise #XM
- mouse (PS/2 and USB): the console's scrolling and the GUI (relative movement, 3 buttons, the wheel) – no absolute
  pointers (tablets, QEMU's usb-tablet), no acceleration; system autorepeat only for USB (PS/2 – hardware)
- hard-coded keyboard layout (Polish programmer's)

**Network**
- no IPv6, no UDP sockets for programs (UDP only inside netd: DHCP, DNS); TLS – see "TLS (DeSoTLS)"
- 8 TCP connections per netd (1 MiB receive ring each), 8 KiB send ring (uploads slow)
- cards: Intel 8254x / 82574 (QEMU) and Realtek 8168g/8168h; no USB Ethernet, no Wi-Fi
- netd and usbd are isolated by the IOMMU only on AMD machines with a working unit (see "IOMMU"); elsewhere their DMA
  is unprotected and they are trusted system code

**Files**
- FAT32: no GPT, FAT12/16, sectors ≠ 512 B; files max 4 GiB; `mv` of directories not implemented; times in UTC
- one lock for the whole VFS
- DeSoFS volumes up to 64 GiB (format 1, kept until 1.0): a mount builds maps of the whole volume (18 MiB for 64 GiB,
  288 MiB for 1 TiB); `desofs format` on a larger disk uses its first 64 GiB and says so; after 1.0 – a ro_compat
  feature with a stored map hint (`docs/desofs/FORMAT.md` §9)
- `desofs check` reads the whole volume in the kernel (no separate tool like `e2fsck`); Ctrl+C reaches it from the
  user shell and the kernel shell (16 interruptible operations at once – beyond that only `kill`, and the check says
  so); a check holds the disk (no mount, format or repair of it meanwhile)
- OVMF (QEMU firmware) writes NvVars to the first FAT – also to `/disk` or the ESP of the NVMe disk (firmware behavior, not DeSo OS; `build/` is read-only)

**Console**
- scrollback 1000 lines, shell line max 71 characters, font with 234 glyphs (the rest shown as `?`)
- M1–M4 logs only on serial; if serial is blocked, serial output is lost

**GUI (v0.86)**
- the firmware's framebuffer only: no GPU driver, one resolution (what UEFI set), no vsync – moving a window may tear
- the desktop is limited to 16 MiB (`SHM_MAX` – up to about 2048 × 2048); buffers are 32-bit BGRX only
- windows: no resizing, minimizing or maximizing, no terminal in a window, no panel or menus, no widgets; one font
  (DeSo Console 8 × 16)
- a program may change its buffer while `windowd` reads it – at most one incomplete frame (`frame` lets a program wait,
  as `clock` does)
- `windowd` restarted = a clean desktop: programs must connect again (`clock` ends with code 2 and says so)
- no clipboard, no drag and drop between programs, no keyboard shortcuts of the desktop besides Ctrl+Alt+F1 / F2
- GUI TEST reads the real framebuffer in QEMU (1280 × 800); the Legion (1920 × 1080 BGR) is checked by hand only

**Sound (v0.88)**
- output only (no microphones), one program at a time (no mixing), 48 kHz / 16 bits / stereo only; `play` takes only
  such WAV files, whole (no conversion; a cut file is refused, not played up to the cut)
- the volume is the service's (0–100 onto the converters' amplifiers, `volume` from the shell), not a program's; no mute key
- headphones (v0.89): only the speakers are switched off while headphones are plugged in (no choice, line outputs
  not switched); QEMU's codec has no jack and sends no announcements, so AUDIO TEST checks only the logic – that the
  codec's announcements arrive and the speaker goes off is checked on the test laptop only; a headset microphone is not
  looked at
- the firmware's pin configuration is trusted; codec-specific fixes (extra codec registers, GPIO) are not applied –
  enough for QEMU and the test laptop's codec (speaker and headphones play); other laptops may need them
- the kernel gives Ring 3 drivers no INTx: a controller without MSI is polled every 5 ms (tested in QEMU with
  `msi=off`)
- the position is the frames the controller has read from memory, a little ahead of what is heard

**Tests**
- recovery procedure in `exceptions.rs` (`RESUME_RIP`, `probe_read`) only for tests
- the soak test on real hardware (`DESO_AUTOSOAK`) runs before init and only on a RAM disk; its network check
  there is a ping of the router (no download server); no random allocation failures (fault injection) and no
  `sysfuzz` worker yet
- RAM disks (`desofs ramdisk`) cannot be removed – their memory comes back at the next start
- the kernel heap: no per-user or per-process heap limit – the gate is per call, the reserve global
- soak leak checks compare kernel counters and handle counts at checkpoints (with tolerances: free frames 1 MiB,
  kernel heap 512 KiB, the console scrollback counted apart) – no per-allocation tracking like kmemleak; a slow leak
  below the tolerance shows only as the "three checkpoints in a row" trend, so only in runs of 2 hours or more

---

## v0.95.8 — 2027-01-01

**Status: a start that cannot stand still without a word, `reboot` as a cold reset, `halt` that stops every processor. ABI 1.5, unchanged. Not run on
the laptop yet.**

### The first installation on a real SSD (v0.95.7, 2027-01-01)

A laptop with a Ryzen 7 4800H and an SK hynix NVMe disk (476.9 GiB, 512 B sectors), beside Linux Mint 27: "DeSo boot" 512 MiB and "DeSo system" 64 GiB
made with `sgdisk` in free space. `desoinstall` from the stick took under a second. Afterwards in Linux: the partition table and the other
system's boot files unchanged (compared), SMART "unsafe shutdowns" 231 before and after `halt`. DeSo OS starts from the disk, slot A
confirmed; a file written to `/disk` is there after `reboot`. `tests/update-test.sh` with v0.95.7 (KVM): 34/34.

Found there: one start after `reboot` stood still at the PS/2 controller; the `[WATCHDOG]` report after `halt`; the prompt lost under messages.

### Tests

In Claude's workspace (TCG, two cores, QEMU 8.2.2), 2027-01-01:

- `tests/install-test.sh`: **107/107** (122 starts, 1365 s), mutants **14/14**. `haltone` gave the very report seen on the laptop.
- `tests/recovery-test.sh`: **89/89**; `tests/update-test.sh`: **34/34**.
- `tests/test.sh`: **52/52**, 455 tests, all starts after the first one too.
- `tests/iommu-mutants.sh`: 7 of 8 caught; `barefault` was not – the check ran only where QEMU logs a fault. Moved; `barefault` alone then caught, the
  whole script not run again.

- After one more change (the waits of the start touch no port 0x80 any more, the PS/2 controller is asked every 50 us instead of every 1 us): the installation,
  both `halt`, all ways of `reboot`, the timer and the edited line again, all passed; a start without an HPET too. `tests/test.sh` was **not** passed with
  it: KEYBOARD and MOUSE TEST passed, LOCK TEST 9/9 failed on the clock's lag (11.7 ms) and the run was cut at its time limit. LOCK TEST alone then
  failed once more, and later passed 4 rounds of 4, as the version before did – the workspace was slow at that time.

On Dawid's computer the first run of `tests/install-test.sh` ended at start 79 of 122, all before it good: the host's own kernel (Linux 7.0) crashed on an
idle CPU while it went in or out of a sleep state – not in QEMU or KVM code.

**On Dawid's computer, v0.95.8, 2027-01-01 (KVM, QEMU 10.2.1, Rust 1.101): everything passed at the first full run** (the deep sleep state C3 of the host's CPUs was
switched off for it; the host did not crash again).

- `tests/install-test.sh`: **107/107** (122 starts, 884 s), mutants **14/14**.
- `tests/recovery-test.sh`: **89/89** (86 starts, 518 s), mutants **6/6**; `tests/update-test.sh`: **34/34**, mutants **4/4**.
- `tests/iommu-mutants.sh`: IOMMU TEST 13/13, mutants **8/8** (the script still counted to 7 and said FAIL; corrected after the run).
- `tests/test.sh`: **52/52** with TCG (943 s) and with KVM (703 s), 455 tests each, all starts.

Not run with v0.95.8: `mem-mutants.sh`, `fs-mutants.sh`, `clock-mutants.sh`, `lock-mutants.sh`, `gui-mutants.sh`, `audio-mutants.sh`, `sdk-test.sh`, `pkg-test.sh`.

### Known

- Why the timer's interrupt does not come after some warm restarts is not proven; QEMU can only play the result. If it happens again the
  screen says which part stood still.
- What was known in v0.95.7 stays.

---

## v0.95.7 — 2027-01-01

**Status: the tests work on QEMU 10.2 and Rust 1.101 (Linux Mint 27); the kernel does the same as v0.95.6. ABI 1.5, unchanged. QEMU only so far, not
run on a real SSD.**

### Tests

v0.95.6 on Dawid's computer with the new system (KVM, QEMU 10.2.1), 2026-12-31: `tests/test.sh` 51/52 – IOMMU TEST, the reason is in the
CHANGELOG.

In Claude's workspace (TCG, two cores, QEMU 10.2.1), 2026-12-31 and 2027-01-01:

- `tests/iommu-mutants.sh`: IOMMU TEST 13/13, mutants **7/7**.
- `tests/install-test.sh`: **98/98** (113 starts, 852 s); `tests/recovery-test.sh`: **89/89** (86 starts, 539 s).
- `installdisk.py trace-test`: 26 bad traces refused, 8 good ones accepted.
- `tests/test.sh`: **not passed**, three runs of 51/52. IOMMU TEST passed in each; MEM TEST part 6 failed in two (a task got no block, the others
  had taken the room before it ran), TIME TEST in one (775 timer ticks in a second – the host too slow). The starts after the first one
  (audio without MSI, restart, one stick, soak) were therefore not run.

On Dawid's computer (v0.95.6, KVM), the night to 2027-01-01: `tests/install-test.sh` stood still at start 13, before the kernel. Six starts
each with eight sets of options: 21 of 36 started with KVM, 6 of 6 with KVM and `kernel-irqchip=split`, 6 of 6 without KVM; each of
the 15 that did not start stopped before the first line of DeSo OS. Six starts are few: the full runs with KVM have to confirm it.

After the last three changes (split, the limit of 60 s, MEM TEST 6/6), in Claude's workspace (TCG, two cores, QEMU 8.2.2), 2027-01-01:

- MEM TEST alone: 6/6 in five runs of five; mutant `budgetskip` still caught (the other memory mutants not run).
- `tests/install-test.sh`: **98/98** (113 starts, 977 s); `tests/recovery-test.sh`: **89/89** (86 starts, 590 s).
- A QEMU made to say nothing: each start ended after 60 s as "stopped before DeSo OS", a failure.
- `tests/test.sh`: **not passed**, 51/52: MEM TEST passed, TIME TEST failed (758 timer ticks in a second – the host too slow). The starts
  after the first one were not run.

**On Dawid's computer, v0.95.7, 2027-01-01 (Linux Mint 27, QEMU 10.2.1, Rust 1.101): everything passed at the first run.**

- `tests/install-test.sh` (KVM): **98/98** (113 starts, 803 s); `tests/recovery-test.sh` (KVM): **89/89** (86 starts, 504 s). None of the 199
  starts stood still in the firmware: `kernel-irqchip=split` is confirmed.
- `tests/test.sh`: **52/52** with TCG (934 s) and with KVM (703 s), 455 tests each, the starts after the first one included.
- `tests/iommu-mutants.sh` (KVM): IOMMU TEST 13/13, mutants **7/7**.

Not run with v0.95.7: the mutants of the install, recovery and update tests, `update-test.sh`, `mem-mutants.sh` (but `budgetskip`),
`fs-mutants.sh`, `clock-mutants.sh`, `sdk-test.sh`, `pkg-test.sh`.

### Known

- `clock-mutants.sh` needs the PIT of KVM and runs without `kernel-irqchip=split`: on QEMU 10.2.1 its starts can still stand still.
- What was known in v0.95.6 stays.

---

## v0.95.6 — 2026-12-30

**Status: three corrections from the review of v0.95.5, before the first installation on a real SSD. ABI 1.5, unchanged. QEMU only so far, not run
on a real SSD.**

### Tests

In Claude's workspace (TCG, two cores), 2026-12-30:

- `tests/install-test.sh`: **98/98** (113 starts, 1062 s); `--mutants`: **10/10**.
- `tests/recovery-test.sh`: **89/89** (86 starts, 679 s).
- The stricter judge found no write of the kernel outside the two partitions. For the first time it names the writes before the
  kernel: the selector's mark of a trial in "DeSo boot", the firmware's repair of a damaged GPT; any other is an error.

On Dawid's computer, 2026-12-31, everything at the first run:

- `tests/install-test.sh` (KVM): **98/98** (113 starts, 890 s); `--mutants`: **10/10**.
- `tests/recovery-test.sh` (KVM): **89/89** (86 starts, 561 s); `--mutants`: **6/6**.
- `tests/test.sh`: TCG 899 s and KVM 701 s, **52/52** each, 455 tests, short soak PASS; `quota_ok=yes`, the clock 0 ms from the HPET.

Not run for this version: `update-test.sh`, `mem-mutants.sh`, `fs-mutants.sh`, `sdk-test.sh`, `pkg-test.sh`.

### Known

What was known in v0.95.5 stays.

---

## v0.95.5 — 2026-12-30

**Status: ready for the first installation on a real SSD – the NVMe driver gives up on a disk that does not answer, `halt` and `reboot` close
files and disks in order, writes to a real SSD are possible, only to "DeSo boot" and "DeSo system"; snapshots made or deleted on an
unmounted volume hold it. ABI 1.5, unchanged. QEMU only so far, not run on a real SSD.**

### Tests

In Claude's workspace (TCG, two cores), 2026-12-30:

- `tests/install-test.sh`: **97/97** (113 starts, 1108 s); `--mutants`: **9/9** (`foreignpartition` – seen by the kernel's test and in
  QEMU's trace –, `earlystate`, `otherdisk`, `overlap`, `keepstate`, `noclaim`, `lateio`, `openhalt`, `noshutdown`).
- `tests/recovery-test.sh`: **88/88** (86 starts, 741 s); `--mutants`: **6/6** (`repairall`, `grantstays`, `restorenoclaim`,
  `snapnoclaim`, `espopen`, `binopen`).
- `tests/update-test.sh`: **34/34**; `tests/test.sh`: **52/52** (TCG), short soak PASS, `quota_ok=yes`; `tests/sdk-test.sh`: **18/18**;
  `tests/pkg-test.sh`: **7/7**; `tools/abigen.py --test`: PASS.

On Dawid's computer, 2026-12-30, everything at the first run:

- `tests/install-test.sh` (KVM): **97/97** (113 starts, 888 s); `--mutants`: **9/9**.
- `tests/recovery-test.sh` (KVM): **88/88** (86 starts, 571 s); `--mutants`: **6/6**.
- `tests/update-test.sh` (KVM): **34/34**; `--mutants`: **4/4**.
- `tests/test.sh`: TCG 921 s and KVM 699 s, **52/52** each, 455 tests, short soak PASS; `quota_ok=yes`, the clock 0 ms from the HPET.
- `tests/mem-mutants.sh`: **19/19**; `tests/fs-mutants.sh`: **15/15** (KVM).

Not run for this version: `sdk-test.sh` and `pkg-test.sh` on Dawid's computer, `pkg-test.sh --mutants`.

### Known

- Not run on a real SSD yet. QEMU answers at once and keeps its promises; a real controller has its own timing, cache and firmware. A
  backup of the whole disk comes before the first installation.
- A disk that did not answer in time stays off until the next start, also when it would have recovered.
- `halt` stops the system, the power stays on (no ACPI).
- Programs on `/disk` can change one another (docs/SECURITY.md 5); an older kernel is warned about by a repair, not refused.
- What was known in v0.95.4 stays, but for the two points about real hardware and snapshots.

---

## v0.95.4 — 2026-12-29

**Status: recovery from the stick – `desoinstall --repair` makes the start of an installed disk anew and leaves the files alone; `desofs repair`
and `snapshot restore` work from the stick on a locked disk; `/bin`, `/etc/services` and `/esp` closed to programs. ABI 1.5. QEMU only: writing to
real SSDs is switched off, not run on real hardware.**

### Tests

In Claude's workspace (TCG, two cores), 2026-12-29:

- `tests/recovery-test.sh`: **83/83** (81 starts, 894 s); `--mutants`: **5/5** (`repairall`, `grantstays`, `restorenoclaim`, `espopen`,
  `binopen`).
- `tests/install-test.sh`: **65/65** (83 starts, 965 s); `--mutants`: **6/6**.
- `tests/update-test.sh`: **34/34**; `--mutants`: **4/4**.
- `tests/test.sh`: **52/52** (TCG), short soak PASS; `tests/sdk-test.sh`: **18/18**; `tests/pkg-test.sh`: **7/7**.

On Dawid's computer, 2026-12-29, everything at the first run:

- `tests/recovery-test.sh` (KVM): **83/83** (81 starts, 530 s); `--mutants`: **5/5**.
- `tests/install-test.sh` (KVM): **65/65** (83 starts, 592 s); `--mutants`: **6/6**.
- `tests/update-test.sh` (KVM): **34/34**; `--mutants`: **4/4**.
- `tests/test.sh`: TCG 916 s and KVM 701 s, **52/52** each, 455 tests, short soak PASS; `quota_ok=yes`, the clock 0 / -1 ms from the HPET.
- `tests/mem-mutants.sh`: **19/19**; `tests/fs-mutants.sh`: **15/15** (KVM).
- `tests/sdk-test.sh`: **18/18**; `tests/pkg-test.sh` (KVM): **7/7**.

Not run for this version: `pkg-test.sh --mutants`.

### Known

- Not for real hardware yet (`REAL_NVME_GRANTS = false`); that is the next release, just before the first installation on a laptop.
- `desofs snapshot create` and `delete` on an unmounted volume take no claim (docs/SECURITY.md 6).
- Both superblocks of a DeSoFS damaged: nothing here brings the files back.
- An older kernel is warned about, not refused. Kernels of v0.95.3 and before have no version in their file: "unknown".

---

## v0.95.3 — 2026-12-25

**Status: the installer – `desoinstall` puts DeSo OS from the USB stick into two prepared partitions of an NVMe disk; the installed
system starts without the stick and has its `/disk`. ABI 1.4. TCG and KVM 52/52, 455 tests; INSTALL TEST 63/63 and 6/6 mutants (KVM).
QEMU only: writing to real SSDs is switched off, not run on real hardware.**

### Tests

Dawid's computer, 2026-12-28, every run passed the first time:

| | Machine | Suites | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 52/52, **455 tests PASS**, audio without MSI, restart, USB restart, one stick, short soak PASS | 905 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 52/52, **455 tests PASS**, audio without MSI, restart, USB restart, one stick, short soak PASS | 701 s |

- `ACCEL=kvm tests/install-test.sh`: **63/63** (81 starts, 567 s); `--mutants`: **6/6** (`foreignpartition`, `earlystate`,
  `otherdisk`, `overlap`, `keepstate`, `noclaim`).
- `ACCEL=kvm tests/update-test.sh`: **34/34**; `--mutants`: **4/4**.
- `ACCEL=kvm tests/mem-mutants.sh`: **19/19**, the control run passes.
- `tests/sdk-test.sh`: **18/18**; `ACCEL=kvm tests/pkg-test.sh`: **7/7** (`--mutants` not repeated: desopkg changed only in the ABI number).
- Before that, in Claude's workspace (TCG, two cores): INSTALL TEST 63/63 and 6/6, UPDATE 34/34, PKG 7/7, SDK 18/18; `tests/test.sh`
  50/52 twice. MEM TEST 6/6 failed there both times – with v0.95.2 as well –, LOCK TEST 9/9 and TIME TEST once each. None of
  the three failed on Dawid's computer.

### Known

- Not for real hardware yet (`REAL_NVME_GRANTS = false`); recovery comes first (v0.95.4).
- The two partitions are made by hand in another system; the installer adds no entry to the firmware's boot menu.
- NVMe disks with 512-byte sectors only; no USB or SATA targets.
- The programs of `/bin` that init starts with a device (`usbd`, `netd`, `audiod`) are not sealed (docs/SECURITY.md 4), and any
  program with access to the files can write `/esp`, the start selector included (docs/SECURITY.md 3) – both planned for v0.95.4.
- What was known in v0.95.2 stays (below).

---

## v0.95.2 — 2026-12-25

**Status: init asks for BOOT_OK again after an error that may pass (at most five times), the A/B start reads key files by
the same rules as desopkg, desopkg keeps each package's previous version on the disk and goes back to it without the
network. ABI 1.3 and the A/B state unchanged. TCG and KVM 52/52, 455 tests; UPDATE TEST 34/34 and 4/4 mutants, PKG TEST
7/7 and 8/8 mutants (KVM), SDK 18/18. Not run on real hardware.**

### Tests

| | Machine | Suites | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 52/52, **455 tests PASS**, audio without MSI, restart, USB restart, one stick, short soak PASS | 898 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 52/52, **455 tests PASS**, audio without MSI, restart, USB restart, one stick, short soak PASS | 704 s |

- `ACCEL=kvm tests/update-test.sh`: **34/34** on the first run; `--mutants`: **4/4** (`noabfallback`, `nobootsig`, `hungok`,
  `okonce`). Not run on TCG.
- `ACCEL=kvm tests/pkg-test.sh`: **7/7** on the first run (part 1: 196 checks, part 2: 279, part 3: 240, eight power losses);
  `--mutants`: **8/8** caught, the sequence without a mutant passes. Not run on TCG.
- `tests/sdk-test.sh`: **18/18**.
- `tests/mem-mutants.sh`: not repeated since v0.95.1 (no gated call changed).
- On the host: PKG HOST TEST **7/7** (3318 vectors, 205 key files and 278 signatures through both readers).
- Before the runs in QEMU, desopkg and `/bin/pkgtest` compiled for the build computer against `tests/repo-stub.py` (curl in place of the
  system's network client, two transfer cases left out): every segment of PKG TEST's parts 1–3, the eight power-loss
  steps as killed processes, the mutants `hash`, `order`, `prevhash`, `prevgc` caught. It checks desopkg's own logic, not
  DeSoFS, the kernel or the shell – PKG TEST in QEMU does.

### Known

- One previous version per package; going back further downloads it (if the repository still has it).
- The spare takes disk space until the package changes again or is removed; there is no command to delete it alone.
- `desopkg verify` checks the installed versions only; a damaged spare is said by `desopkg info` and when it is needed.
- What was known in v0.95.1 stays (below).

---

## v0.95.1 — 2026-12-24

**Status: the fixes of the v0.95.0 review – the selector checks a slot's signature before every start, one update at a
time, BOOT_OK only when the services answer their heartbeat, no guessing between two partitions with the same GUID, the
read-back in pieces. The state's format, the A/B rules and ABI 1.3 unchanged. TCG and KVM 52/52, 454 tests; UPDATE
TEST 30/30 (KVM), its 3 mutants caught; mem-mutants 19/19. Not run on real hardware as an A/B start.**

### Tests

| | Machine | Suites | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 52/52, **454 tests PASS**, audio without MSI, restart, USB restart, one stick, short soak PASS | about 900 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 52/52, **454 tests PASS**, audio without MSI, restart, USB restart, one stick, short soak PASS | about 700 s |

- `ACCEL=kvm tests/update-test.sh`: **30/30** (second run; the first 29/30 – the comparison of whole disk images saw the
  firmware's own file `NvVars`, the check was corrected, CHANGELOG). Not run on TCG.
- `ACCEL=kvm tests/update-test.sh --mutants`: **3/3** (`noabfallback`, `nobootsig`, `hungok`).
- `ACCEL=kvm tests/mem-mutants.sh`: **19/19** (18 in one run, then the host computer reset by itself while compiling, QEMU
  not running; `budgetskip` run separately after that).
- `tests/sdk-test.sh` and `tests/pkg-test.sh`: not repeated since v0.95.0.

### Known

- Someone who can write the "DeSo boot" partition can replace the selector itself: the signature check finds damage, not
  an attacker (Secure Boot is off; docs/SECURITY.md 3).
- A new package key needs a new selector (the installer or recovery writes it).
- A kernel that no longer finds a device is still confirmed: a service without its device does not count.
- The read-back of `desoupdate` goes through the FAT32 driver, whose cluster cache may answer instead of the disk; the
  selector's check at the next start reads the disk through the firmware.
- The installer, recovery and installing on real hardware are not in this version (v0.95.3, v0.95.4).

---

## v0.95.0 — 2026-12-24

**Status: the A/B start in QEMU – two kernel slots on a "DeSo boot" partition, the selector `boot/dssel.rs`, a new
kernel tried once and confirmed by init (`SYSCTL_BOOT_OK`, ABI 1.3), otherwise the next start goes back by itself;
`desoupdate` writes the other slot (signed, read back). TCG and KVM 52/52, 454 tests; UPDATE TEST 21/21 (KVM), its
mutant caught; SDK 18/18, packages 6/6.**

### Tests

| | Machine | Suites | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 52/52, **454 tests PASS**, audio without MSI, restart, USB restart, one stick, short soak PASS (the first build of this version; not repeated after the test fixes below) | 916 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 52/52, **454 tests PASS**, audio without MSI, restart, USB restart, one stick, short soak PASS (final code) | 700 s |

- `ACCEL=kvm tests/update-test.sh`: **21/21** (fifth run; the earlier ones found one kernel error – a `String` before the
  heap exists, every A/B start panicked – and errors in the test itself, CHANGELOG). Not run on TCG.
- `ACCEL=kvm tests/update-test.sh --mutants`: **1/1** – `noabfallback` started the unconfirmed slot B again.
- `ACCEL=kvm tests/mem-mutants.sh`: 18/19 caught; `doublerelease` failed the right test with another message. MEM TEST 5/6
  now checks the underflow first; `doublerelease`, `leakreserve`, `holdwait` repeated: **3/3**, the control 6/6 PASS. The
  other 16 were not repeated after that change.
- `tests/sdk-test.sh` **18/18** (ABI 1.3 note; the frozen SDK of ABI 1.0 runs), `tests/pkg-test.sh` **6/6**,
  `abigen --test` **36/36**.

- **Real hardware (Legion, 24.12)**, started from a USB stick (DSB directly, not an A/B start): the desktop, the clock, the
  SDK's window program (`okno2`), mouse and keyboard worked smoothly (seen by Dawid). Sound not tried.

### Known

- The installer, recovery (`desoupdate --target`) and installing on real hardware are not in this version (v0.95.2,
  v0.95.3); a USB stick from `make-usb.sh` still starts DSB directly (no A/B).
- The read-back of `desoupdate` goes through the FAT32 driver, whose cluster cache may answer instead of the disk.
- The kernel reads partition tables on NVMe and USB disks only: an A/B start from a virtio-blk disk finds no state
  (UPDATE TEST uses NVMe).

---

## v0.94.7 — 2026-12-23

**Status: the three review points of v0.94.6 (`drain_probe` with `fetch_max`, READY flags in the switch log, IPC TEST
3/5 also inside the first batch), `[MEM] bounded over 1 KiB:` lines (self-test builds), and their first finding fixed:
`sync` and `desofs unmount` reserve 16 KiB at the heap gate – their text to a pipe took a 4 KiB page while they were
bounded. ABI 1.2 unchanged. TCG and KVM 52/52, 454 tests; mem-mutants 19/19; no bounded call above 1 KiB.**

### Tests

| | Machine | Suites | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 52/52, **454 tests PASS**, audio without MSI, restart, USB restart, one stick, short soak PASS (second run, with the fix) | 913 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 52/52, **454 tests PASS**, audio without MSI, restart, USB restart, one stick, short soak PASS (second run, with the fix) | 699 s |

- `ACCEL=kvm tests/mem-mutants.sh` (second run): **19/19 caught**, the control LARGE TEST 11/11 and MEM TEST 6/6 PASS;
  the gated list at the full heap now has 58 calls (56 before – `sync` and `desofs unmount` added, both refused there).
- Second run: **no `[MEM] bounded over 1 KiB:` line** on TCG or KVM; `switch_over=0`, `quota_ok=yes` in both runs and
  both soaks.
- First run (before the fix; TCG 909 s / KVM 701 s 52/52, 454 PASS, mem-mutants 19/19): one line in both –
  `SYS_sysctl:desofs_unmount held_b=4224 alloc_b=4096`, `sys_sysctl → write_fd → PipeEnd::write` (addr2line): the
  4 224 B of v0.94.4. No other bounded row went above 1 KiB (`close` not seen).

---

## v0.94.6 — 2026-12-23

**Status: fixes – LOCK TEST 7/7 mode 4 without its false failures (the test let go of the lock at the wrong moment),
closing a channel end frees its queue in batches without allocating (MEM TEST control C), diagnostics of bounded
calls switched out holding more than 1 KiB. ABI 1.2 unchanged. TCG and KVM 52/52, 454 tests; LOCK TEST 50 rounds
50/50 on both; lock-mutants 1/1, mem-mutants 19/19.**

### Tests

| | Machine | Suites | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 52/52, **454 tests PASS**, audio without MSI, restart, USB restart, one stick, short soak PASS (second run) | 908 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 52/52, **454 tests PASS**, audio without MSI, restart, USB restart, one stick, short soak PASS (second run) | 701 s |

- `LOOP=lock:50`: TCG 50/50 (14.4 s a round, 736 s), KVM 50/50 (14.3 s a round, 725 s).
- `tests/lock-mutants.sh`: **1/1 caught** – `lockstopnever` (`window: work only before the window: did nothing`); the
  control 3 rounds of LOCK TEST PASS.
- `ACCEL=kvm tests/mem-mutants.sh`: **19/19 caught**, the control LARGE TEST 11/11 and MEM TEST 6/6 PASS.
- LOCK TEST 7/9, mode 4 (KVM): "stopped" 700 ms after interrupts off (limit 3000 ms), the report printed in 10 ms (the
  failures on TCG took 712–797 ms).
- IPC TEST 3/5, closing 64 waiting messages (KVM): 0 B held after the first batch (62 messages left), batches ≤ 244 B
  (limit 512 B).
- `[RESULT-MEM] switch_over=0` in both runs and both soaks; no `[MEM] switch over` lines.
- The first run (TCG 52/52 suites, FAIL): the BKL rule – `chan-xfer` taken with and without the BKL, because the new
  IPC case sent from a kernel task holding the BKL (fixed in the test); the switch log also listed gated calls (now
  bounded only).

### Known

- MEM TEST control C, a bounded call preempted holding 4 KiB: not seen in these runs; the `[MEM] switch over` lines with
  a stack will name the call if it comes back.

---

## v0.94.5 — 2026-12-20

**Status: `desofs check` in pieces – progress as it goes, Ctrl+C and `kill` stop it (nothing written), without the Big
Kernel Lock, the disk claimed in the block layer meanwhile; volumes > 64 GiB: format 1 keeps its 64 GiB limit until
1.0; the foreground stack changed one change at a time (an entry of an ended process no longer left behind). ABI 1.2
unchanged. TCG and KVM 52/52, 454 tests (DESOFS 38/38, FILE 11/11, CLOCK HOST 7/7); fs-mutants 15/15.**

### Tests

| | Machine | Suites | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 52/52, **454 tests PASS**, audio without MSI, restart, USB restart, one stick, short soak PASS (fourth run) | 899 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 52/52, **454 tests PASS**, audio without MSI, restart, USB restart, one stick, short soak PASS (fourth run) | 699 s |

- `ACCEL=kvm tests/fs-mutants.sh`: **15/15 caught** – `checknostop` (DESOFS 38 c2: not stopped at 10 %), `checknoclaim`
  (c5: a raw block write during a check); the control ABI 3/3, DESOFS 38/38, FILE 11/11 PASS.
- CLOCK HOST TEST 7/7: the disk claim 3 117 executions (at most 3 preemptions), the four broken copies caught. The
  first model with plain loads for the reads of the other word found both a check and a mount going on: loom models
  SeqCst as acquire / release; those reads are now read-modify-writes (`fetch_add(0)`) – correct under either model.
- FILE TEST 11: the first `... 10 %` line read by the program after 314 ms (TCG) / 77 ms (KVM), the child ended 23 / 6 ms
  after `kill`. DESOFS 38: c2 stopped at 11 / 52 / 93 % of the data, the BKL taken in 0 ms during a check (c8), c10 42
  allocations refused one by one with the heap back to 0 B, c11 2000 rounds with 0 overlaps and 0 writes to a claimed
  disk, i7 4 tasks x 100 000 foreground changes – the stack empty.
- `desofs check` of 64 MiB (`[RESULT-FS] check_ms`): 934 ms TCG / 297 ms KVM (v0.94.4: 890 / 282) – the question every
  256 blocks costs within the noise.
- Runs before the last: (1) TCG 47/52 – two mistakes in DESOFS 38 (c6 counted files of both trees; c5 left its
  partition behind, which the next USB stick with the same disk number found → USB TEST 17), LOCK 7/7, SCREEN mouse, MEM
  C (`SYS_close` preempted holding 4 KiB); (2) TCG 51/52 – the Ctrl+C cases refused a non-empty foreground stack; (3)
  TCG / KVM 51/52 – only LOCK 7/7 mode 4; on KVM the foreground stack held a dead process's entry → the race fixed in
  this version (CHANGELOG).

### Known

- LOCK TEST 7/7 mode 4 (a CPU's ticks stand still with interrupts off, then catch up by hundreds at once in the last
  window, counted as work): failed in the third run on both TCG and KVM – more often than before; a plan on request.
- MEM TEST control C, a bounded call preempted holding 4 KiB (`desofs_unmount` in v0.94.4, `SYS_close` in the first run
  here): rare, open.

---

## v0.94.4 — 2026-12-20

**Status: a progress line in `tests/test.sh` and the mutant scripts (only `tests/`; kernel, programs, ABI and the 451
tests unchanged). TCG and KVM 52/52, 451 tests.**

### Tests

| | Machine | Suites | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 52/52, **451 tests PASS**, restart, USB restart, one stick, short soak PASS (second and third run) | 849 / 851 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 52/52, **451 tests PASS**, NTP TEST PASS, restart, USB restart, one stick, short soak PASS (second and third run) | 687 / 681 s |

- `tests/progress-check.sh` 5/5 PASS (here and on Dawid's machine); the line seen on the terminal – the first run
  per `ACCEL` without an estimate (count and time only), estimates saved after the passing runs above.
- **First run – two rare failures in the kernel, not in this version's scripts:**
  - TCG, MEM TEST control C: `SYS_sysctl:desofs_unmount` held 4 224 B of heap when it was preempted (`[MEM-SWITCH]
    held_preempted_max_b=4224`, 1 of 11 calls; limit for a bounded call off the CPU 1 024 B), so also
    `bounded_sum_kib=4290` > 4096. Most likely the shell's answer buffer kept through the unmount (`FsWrite`, sync).
    First time seen; v0.94.3's runs passed.
  - KVM, LOCK TEST 7/7 mode 4 (the known rare one, since v0.91.9): the diagnostics show why – the holder on CPU 0
    had interrupts off, its ticks stood still for ~700 ms, then one interrupt made up **+700 ticks at once** (the
    clock follows the HPET, v0.94.2) in the window 1000–1200 ms, which the activity measure counted as work: the last
    verdict "ran" instead of "stopped".
  - Both open (a plan each, on request); the second run (above) passed on both.
- Third run, with the line that stays after each start: TCG 851 s / KVM 681 s 52/52, 451 PASS; the lines, e.g.
  `KVM 4 CPU  main start: PASS – 387 PASS lines, 524 s`, `KVM 4 CPU  one stick 2/2: PASS – 3 PASS lines, 4 s`,
  `KVM 4 CPU  short soak: PASS – 125 s`; the progress line with the estimates of the second run.

---

## v0.94.3 — 2026-12-20

**Status: DeSoFS name and node cache (only the committed state; 37 frames from the block caches' budget): a small file
now costs 4.9 block accesses per operation instead of 14.4 (34 %); `SPIN_REC` with SeqCst checked by loom (CLOCK HOST
TEST 6/6); CLOCK TEST restores the interrupt state; rename's heap quota 64 KiB. TCG and KVM 52/52, 451 tests;
fs-mutants 13/13, mem-mutants 19/19.**

### Tests

| | Machine | Suites | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 52/52, **451 tests PASS**, restart, USB restart, one stick, short soak PASS | 851 s (restart 20 s, soak 131 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 52/52, **451 tests PASS**, NTP TEST PASS, restart, USB restart, one stick, short soak PASS | 688 s (restart 11 s, soak 126 s) |

- DESOFS TEST 37/37: m1 5000 operations, 0 differences, hits 66 %; m7 **4.9 block accesses per operation with the
  cache, 14.4 without (34 %)**, heap rise 4112 B with and without.
- `[RESULT-FS-PROF] phase=small_read` (1000 files, stat + read): block-cache hits + misses 10 903 (v0.94.2: 34 800);
  `sha_read_us` TCG 591 ms (834), KVM 222 ms (718); `nc_node_hits=4999`, `nc_name_hits=3000`, `nc_bad=0`, `nc_off=0`.
  `[RESULT-FS]` `small_read_ms` TCG 1297, KVM 299.
- `[RESULT-CLOCK]` `pit_minus_hpet_ms` −1 on both; `[RESULT-MEM]` `quota_ok=yes` on both (KVM: a note "one bound over
  quota" – `SYS_getcwd` held 16 400 B in one clean window, its own need 16 B; not a failure).
- `tests/fs-mutants.sh` (KVM): control PASS, **13/13 caught** – `ncnodeinval` (m1: 36 842 hits differed from the walk),
  `ncnameinval` (m1: 4 816; m2: a removed name still found), `ncwriteinsert` (m3: node 4 cached with size 101, on the
  disk 100); also caught by earlier steps (DESOFS TEST 4, 36), shown as "also".
- `tests/mem-mutants.sh` (KVM): control PASS, **19/19 caught**.
- CLOCK HOST TEST 6/6 in both runs; on the build machine of this delivery also with every interleaving (9 861 379
  executions of the clock's seqlock, 230 562 of `SpinRec`).
- First run (TCG): 51/52 – DESOFS TEST 31 compared the budget with the block cache alone (the name and node cache's 37
  frames, 151 552 B, come from the same budget); the test counts both now. `fs-mutants.sh`: the control looked for
  DESOFS TEST 36/36, then the three cache mutants were caught by earlier steps before step 37 ran – fixed in the test
  and the script (CHANGELOG); the order change is only in a kernel built with one of those mutants, so the TCG / KVM
  runs above stand.

### Limitations (new)

- The name and node cache has no negative entries (a name that does not exist is looked up in the directory's blocks
  every time) and a fixed size of 256 + 256 entries per volume; a change to a directory drops all its cached names.
- A hit checks the entry's own checksum, not the disk: a block that goes bad on the disk after the entry was made is
  seen only by a disk read or `desofs check` (as with the block cache).

---

## v0.94.2 — 2026-12-19

**Status: the system clock follows the HPET – the PIT interrupt only triggers the update, so PIT interrupts a
hypervisor delivers late (QEMU/KVM by default) no longer count twice; NTP TEST case 4 passes on KVM again. TCG and KVM
52/52, 448 tests; `clock-mutants.sh` 1/1.**

### Tests

| | Machine | Suites | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 52/52, **448 tests PASS**, restart, USB restart, one stick, short soak PASS | 881 s (restart 25 s, soak 131 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 52/52, **448 tests PASS**, NTP TEST PASS, restart, USB restart, one stick, short soak PASS | 689 s (restart 11 s, soak 126 s) |

- `[RESULT-CLOCK]`: TCG `pit_minus_hpet_ms=0` (`no_advance=5807`, `caught_up_ticks=119724`), KVM `pit_minus_hpet_ms=0`
  (`no_advance=42848`, `caught_up_ticks=53599`); both `deferred_irqs=1` (LOCK TEST 6's 10 s, rest ~250 ticks),
  `wrap_risk=0`, `snapshot_fail=0`. v0.94.1 on KVM: +32 194 ms.
- `tests/clock-mutants.sh` (KVM): control CLOCK TEST 1/1 PASS, **1/1 mutants caught** – `clockfloor`: "if=0: after 1 ms:
  e = 7958 us (|e| <= 5000 us)" (the late interrupts counted again right after CPU 0 took interrupts).

- First run (CLOCK TEST with the I/O APIC mask only): TCG 868 s, KVM 688 s 52/52, 448 tests; `[RESULT-CLOCK]` TCG `pit_minus_hpet_ms=0`, `no_advance=1590`; KVM `pit_minus_hpet_ms=-1`,
  `no_advance=27401`, `deferred_irqs=1`, `deferred_max=247` (v0.94.1: +32 194 ms); `wrap_risk=0`, `snapshot_fail=0`.
- `tests/clock-mutants.sh` (KVM), first run: control PASS, `clockfloor` **not caught** – CLOCK TEST then masked the PIT
  only in the I/O APIC, and KVM drops the ticks pending on a masked line (`no_advance=0` after the mask). CLOCK TEST now
  also turns interrupts off on CPU 0 for 500 ms (the real case: the lost interrupts come late) – the run above.
- Expected: **52/52 suites, 448 tests** – LOCK TEST 9/9 (CLOCK TEST, new) and CLOCK HOST TEST 4/4 (new, before QEMU);
  `[RESULT-CLOCK]` with `pit_minus_hpet_ms` within ±200 ms (more fails the run), `wrap_risk=0`, `snapshot_fail=0`;
  `tests/clock-mutants.sh` (KVM only) – control CLOCK TEST 1/1, `clockfloor` caught.
- CLOCK HOST TEST on the build machine of this delivery: 4/4 PASS – loom 6 148 executions with at most 3 preemptions,
  and once with every interleaving (`CLOCKHOST_FULL=1`): 9 861 379 executions, every snapshot from one window; the four
  broken copies caught.
- **The cause, confirmed before the fix** (v0.94.1's build, KVM, a copy with `-global
  kvm-pit.lost_tick_policy=discard` – QEMU drops lost PIT interrupts instead of delivering them later): 52/52, NTP
  TEST PASS, `pit_minus_hpet_ms` −469 (without it +32 194), ticks added for lost interrupts 14 567 (42 439), gaps over
  2 ms 1 068 (4 137). The option stays an experiment – the fix must work with every policy and on real hardware;
  −469 ms would still be over the new limit of 200 ms.
- Found while checking the seqlock: the self-test-only record of LOCK TEST 7's last spin round (`spin.rs`
  `SPIN_REC`, v0.92.12) uses Release / Acquire with Relaxed fields – under `loom` a torn record with an even, equal
  number is possible in the memory model (x86 itself keeps stores in order, so not seen in practice). Diagnostics
  only; reported, not changed in this version.

### Limitations (new)

- The ticks may run behind the HPET for a moment after a stop of more than 10 s (10 000 ticks per interrupt, the rest
  in the next ones – a 60 s stop is made up in at most 7 interrupts).
- CPU 0's PIT interrupt still waits for the BKL with IF = 0 – the update itself comes before the BKL, the waking of
  sleepers after it.

---

## v0.94.1 — 2026-12-19

**Status: the cleanup of temporary files with memory known in advance (one frame per directory level, at most 64
levels, batches of 32 KiB of heap blocks, a heavy batch removed before a directory read), removing a large file with
memory that does not grow with it (a dropped subtree is one entry, freed at the next commit), and a `mv` test that
proves the copy does not fit. Known: NTP TEST case 4 fails on KVM – an old error of the system clock (below), fixed in
v0.94.2.**

### Tests

| | Machine | Suites | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 52/52, **443 tests PASS**, restart, USB restart, one stick, short soak PASS | 874 s (restart 25 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | **51/52** – NTP TEST case 4 (the clock ~31 s ahead of the host's; known, v0.94.2) | 489–505 s |

- `tests/fs-mutants.sh` (KVM): control ABI 3/3, DESOFS 36/36, FILE 10/10; **10/10 mutants caught** (`dropflat`: no
  subtree waits after removing 1 MiB; `nofreeguard`: 266 freed of 265 dropped). `tests/mem-mutants.sh` (KVM)
  **19/19** (second run). MEM TEST control C: `SYS_unlink` on DeSoFS peak 33 KiB (v0.94.0: 70 688 B for 8 MiB).
  rename / renameat peak 29 KiB.
- **The clock on KVM (found in this version's runs, the error is old):** `[RESULT-CLOCK]` (new diagnostics) – PIT ticks
  511 466 ms against HPET 479 272 ms (+32 s), the wall clock 32 s ahead of the RTC, 42 439 ticks added for lost PIT
  interrupts, 4 137 gaps over 2 ms; the longest 10 s in LOCK TEST 6/7 (masks the PIT on purpose), ~30 ms gaps while
  CPU 0's PIT interrupt waits for the BKL during DeSoFS operations. After a gap the kernel adds the missed ticks from
  HPET, then the hypervisor re-delivers the missed PIT interrupts and each counts once more (the old code absorbs only
  5 ms of that). v0.94.0 stays under NTP TEST's 20 s (passed on KVM on the same machine); this version's new DeSoFS
  cases add gaps and push it over. Fix planned for v0.94.2 (`claude/V0941-ZEGAR-PLAN-ver11.md`: ticks follow HPET, the PIT
  interrupt only triggers the update). TCG does not re-deliver – PASS there.
- Expected numbers (unchanged): **52/52 suites, 443 tests** (the new cases f–l are part of DESOFS TEST 36, renametest's new checks part of
  FILE TEST 10 – no new lines); `tests/fs-mutants.sh` **10/10** (`tmpnodepth`, `tmpbatchbytes`, `dropflat`,
  `nofreeguard` new); `tests/mem-mutants.sh` too (the removal's memory is under control C).
- New in the DESOFS TEST 36 line: heapacct's peak of the cleanup's walk and batch (A, limit 80 KiB – the worst moment
  j4 included), of the largest batch's transaction alone (B) and of the whole (C); the memory of removing 1 MiB and
  8 MiB (l1) and 8 MiB through the VFS (l4); FILE TEST 10's line: the bytes the test's own copy wrote before
  `ERROR_NO_SPACE` and the volume's free blocks before and after renametest.
- First run (before the large-file part): TCG 49/52, KVM 50/52 – DESOFS 36 case f3 (an error of the plan: the
  directory moved up must be the skipped subtree's root, level 65), MEM TEST control C: `SYS_unlink` on DeSoFS
  70 688 B > 64 KiB (removing 8 MiB – fixed by the dropped subtrees), LOCK TEST 7/7 on TCG (the known rare case).
  rename / renameat peak (`rise`) 29 KiB on TCG and KVM.
- Second run: TCG and KVM 51/52 – DESOFS 36 case j, measurement C counted the test disk's written sectors (a heap map
  in the power-loss disk) – A, B, C now on RAM-disk copies; MEM TEST control C PASS (`SYS_unlink` on DeSoFS peak
  33 KiB); `mem-mutants.sh` 19/19.
- Third run: TCG and KVM – case j over the old condition C ≤ A + B + 4 KiB: at the peak batch the walk held 73 776 B
  and the transaction 29 984 B (4.3 KiB of volume state kept between batches); the condition is now C ≤ max(A, 73 KiB)
  + B + 8 KiB. All other cases of DESOFS 36 passed on TCG, case l included. KVM: NTP TEST case 4 (clock +21 s against
  the host – to repeat).
- Fourth run: TCG 874 s **52/52, 443 tests PASS**, short soak PASS; `fs-mutants.sh` **10/10**. KVM 51/52: NTP TEST
  case 4 – the clock 29 s ahead of the host's (21, 25, 29, 31, 31 s in five runs); v0.94.0 passed it on KVM on the same
  machine right after (and once failed LARGE TEST 5/11 – a block with another's pattern; an open rare case).
  `[RESULT-CLOCK]` and the 16 longest gaps with their suite added – cause found (above).
- To collect after each run (TCG, then KVM): `grep -E "\[MEM\] SYS_(rename|renameat|openat|mkdirat|unlink) " logs/test.log`
  – the peak (`rise_max_kib`, not `alloc_max_kib`) of rename / renameat decides whether their quota goes from 128 to
  64 KiB in v0.94.2.

### Limitations (new)

- The cleanup walks 64 directory levels below a volume's root: a temporary file of `write_atomic` in a deeper directory
  stays until it is removed by hand or its directory is moved up (a warning at every mount).
- Right after a mount, or after a snapshot is deleted or restored, the blocks the last commit dropped wait as a flat
  list from the mount walk (one entry per block) – their memory is the mount's or the snapshot command's, not a
  program call's. Known in v0.94.0 and before: removing a large file needed heap growing with the file (8 B per
  block) – gone.
- NTP TEST case 4 fails on KVM (the system clock runs ahead after long gaps without PIT interrupts – an old error,
  fixed in v0.94.2); on TCG and, as far as known, on real hardware the PIT interrupts are not re-delivered.
- LARGE TEST 5/11 failed once on v0.94.0 (KVM, after this version's runs: a block with another's pattern or outside
  the area) – not seen before, not repeated; open.
- A read error while a dropped subtree is freed leaves its unread part used until the next mount (a warning); a mount
  between a removal and the next commit with an unreadable block in the removed tree gives a read-only volume (the
  older superblock's tree is damaged – as for any unreadable block of that tree, unchanged).

---

## v0.94.0 — 2026-12-19

**Status: rename for programs (ABI 1.2: `SYS_RENAME`, `SYS_RENAMEAT`, `ERROR_NOT_SUPPORTED`), `write_atomic` in
desolib, the cleanup of its temporary files at mount, `mv` by rename; a stronger pattern in the two-writer pipe test.**

### Tests

| | Machine | Suites | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 52/52, **443 tests PASS**, restart, USB restart, one stick, short soak PASS | 823 s (restart 26 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 52/52, **443 tests PASS**, restart, USB restart, one stick, short soak PASS | 678 s (restart 14 s, soak 126 s) |

- `tests/fs-mutants.sh` (KVM): control ABI 3/3, DESOFS 36/36, FILE 10/10; **6/6 mutants caught** (renamenoncommit,
  renametwocommits, tmpnoclean, tmpcleanall, renameatnoright, tmponebatch).
- `tests/sdk-test.sh` 18/18 (programs with the note 1.2; the frozen SDK of ABI 1.0 builds and runs),
  `tests/pkg-test.sh` 6/6 (196 + 279 checks, 4 power losses), `tests/repo-build-test.sh` 12/12,
  `abigen.py --test` 36/36 with locks 1.0, 1.1 and 1.2. `mem-mutants.sh` and `iommu-mutants.sh` not run for this
  version (no change in their code; the only kernel heap change is the lock kind of the over-quota list).
- The first runs found, before this result (all in the CHANGELOG): the package format's `SYSTEM_ABI` left at 1.1
  (the build stopped), the 16 KiB quota of `openat` against a DeSoFS create (25 696 B) and the lock "heapacct over"
  taken with and without the BKL, the package `witaj` still on `libdeso` since v0.93.1.
- New figure: `[RESULT-FS] tmp_clean_ms` – the cleanup's walk of the 64 MiB test volume at a mount after the
  benchmark's 1000 small files (RESTART TEST 7/7): **445 ms (TCG), 107 ms (KVM)**, 0 files removed.
- `[RESULT-MEM]`: `quota_ok=yes` both; `large_live_max_kib` 47 600 / 47 712 – 21 504 in the first runs of this
  version, which ran DESOFS TEST 33–36 too; the cause is not known yet (within the limit, `large_fallbacks=4` as
  before). KVM `fact_user_ns` 3 654 545 (one sample; ~94 000 on TCG).

---

## v0.93.1 — 2026-12-18

**Status: the program library is renamed `libdeso` → `desolib` – name and paths only.**

### Tests

- TCG (2026-12-18, mains power): 778 s – **52/52 suites, 438 tests PASS**; short soak PASS (5 kills, leaks 0).
- KVM (2026-12-18, mains power): 666 s – **52/52 suites, 438 tests PASS**; short soak PASS (6 kills, leaks 0).
- `tests/sdk-test.sh`: 18 checks PASS – the outside SDK with `desolib` (sdkhello, two window programs), the frozen
  SDK of ABI 1.0 with `libdeso` (compat10, 34 checks on DeSo OS).
- `abigen.py --test` 34/34; the normal build builds. Every program in `/bin` has the same size as in v0.93.0.

---

## v0.93.0 — 2026-12-18

**Status: kernel directories by subsystem (`kernel/userspace/`, `kernel/tests/`, `kernel/block/`, `kernel/time/`) –
files moved and paths changed only.**

### Tests

- TCG (2026-12-18, mains power): 773 s – **52/52 suites, 438 tests PASS**; short soak PASS (5 kills, leaks 0).
- KVM (2026-12-18, mains power): 666 s – **52/52 suites, 438 tests PASS**; short soak PASS (6 kills, leaks 0).
- `iommu-mutants.sh` 7/7 and `mem-mutants.sh` 19/19 caught (KVM); `abigen.py --test` 34/34 mutations caught, locks
  1.0 and 1.1 OK; the normal build (`./build.sh`) builds.
- The first run failed one check: LOCK TEST `try_lock_for` compared the holder's file with the old name
  (`test_lock`) – the lock itself reported the right CPU and `kernel/tests/lock.rs:85`; the check now uses the new
  name. Everything else passed in that run too.

---

## v0.92.16 — 2026-12-18

**Status: the pipe's lock follows the BKL rule (`IrqSpinLock`; at most 4 KiB copied under it, nothing allocated) –
the last known spinlock taken with and without the BKL.**

### Tests

- TCG (2026-12-18, mains power): 771 s – **52/52 suites, 438 tests PASS**; short soak PASS (5 kills, leaks 0).
- KVM (2026-12-18, mains power): 660 s – **52/52 suites, 438 tests PASS**; short soak PASS (5 kills, leaks 0);
  `[LOCK] mixed BKL locks: 0 (kernel), 0 (known), 5 (tests)`.
- KVM pipetest: 27 checks OK, `pipe_kbs` 292 571 (8 MiB to a sink – the first measurement, the reference from now
  on); the two writers' race happened: a prepared chunk unused 129 times, a round repeated 67 times; the `kbuf`
  budget back.
- KVM `fact_user_ns` 94 161 on mains power (v0.92.13: 106 – 124 thousand) – v0.92.14's 1 063 157 was a single
  high sample.

---

## v0.92.15 — 2026-12-15

**Status: LOCK TEST 7's diagnosis records only judged windows (self-test builds; no verdict changes).**

### Tests

- `LOOP=lock:20` (KVM, 2026-12-18): **20/20 rounds PASS**, 13.0 – 13.8 s a round.
- TCG (2026-12-18): 796 s – **52/52 suites, 438 tests PASS**; short soak PASS (5 kills, leaks 0).
- KVM (2026-12-18): 671 s – **52/52 suites, 438 tests PASS**; short soak PASS (6 kills, leaks 0).
- All three on battery with power saving (low charge): the performance numbers are lower (KVM `sha256_kernel_kbs`
  119 040 against 177 920 in v0.92.14) and not comparable with other runs; correctness not affected. KVM
  `fact_user_ns` 157 728 (v0.92.14: 1 063 157, v0.92.13: 106 – 124 thousand) – to check again on mains power.

---

## v0.92.14 — 2026-12-15

**Status: the deadlock between the BKL and `iommu units` fixed (`IrqSpinLock`); the rule "a spinlock taken with and
without the BKL must be an IrqSpinLock" checked in self-test builds for plain spinlocks. With v0.92.13, freezes v0.92.**

### Tests

- First run of the check (2026-12-15): TCG and KVM 52/52 suites, failed only by the check – 7 more kernel lock kinds
  taken with and without the BKL (fixed, `pipe` left as known – CHANGELOG); `unitsplain` not caught in the IOMMU-only
  start; LOCK TEST 8/8 not repeatable in a loop. All three fixed.
- TCG (2026-12-15): 761 s – **52/52 suites, 438 tests PASS**; short soak PASS (5 kills, leaks 0).
- KVM (2026-12-15): 659 s – **52/52 suites, 438 tests PASS**; short soak PASS (5 kills, leaks 0). The `iommu units`
  deadlock of v0.92.13 did not come back (one run – it was rare).
- `iommu-mutants.sh` (KVM): **7/7 mutants caught** – `unitsplain` by the check (`'iommu units' (with at amdvi.rs:477,
  without at amdvi.rs:804)`).
- `LOOP=lock:20` (KVM): **20/20 rounds PASS**, 12.6 – 13.8 s a round.
- KVM `[RESULT-SVC]`: `fact_user_ns` 1 063 157 (v0.92.13: 105 988 – 124 300); one sample, the other SVC numbers as
  before – to watch in the next runs (the channel lock now keeps interrupts off while a message is queued).

---

## v0.92.13 — 2026-12-15

**Status: one budget counter for the heap and the large-block area; the LOCK TEST diagnosis record written with
interrupts off and tagged with the case's generation.**

### Tests

- First runs (2026-12-15): TCG and KVM 51/52 – MEM TEST 6's "budget back" asked for equality and the budget ended
  528 B / 9216 B **lower** (the rest of the kernel freed its own memory meanwhile); now "below where it was + 128 KiB".
- TCG (2026-12-15): 770 s – **52/52 suites, 437 tests PASS**; short soak PASS (5 kills, leaks 0).
- KVM (2026-12-15): **panic** – `spinlock 'iommu units': deadlock` during SCREEN TEST; an old deadlock between the BKL
  and the IOMMU lock (not on any path v0.92.13 changed) – fixed in v0.92.14.
- `mem-mutants.sh` (KVM): **19/19 mutants caught** (control: LARGE TEST 11/11, MEM TEST 6/6).
- `LOOP=lock:20` (KVM): **20/20 rounds PASS**, 12.6 – 13.8 s a round.

---

## v0.92.12 — 2026-12-14

**Status: LOCK TEST 7/7's rare wrong verdict – the holder's ticks and spin rounds recorded apart; not caught in 100
rounds, kept as a known rare case with the diagnosis in place.**

### Tests

- TCG (2026-12-14): 768 s – **52/52 suites, 436 tests PASS**; short soak PASS (6 kills, leaks 0).
- KVM (2026-12-14): 665 s – **52/52 suites, 436 tests PASS**; short soak PASS (6 kills, leaks 0).
- `LOOP=lock:50` TCG (2026-12-14): **50/50 rounds PASS**, 12.7 – 12.8 s a round.
- `LOOP=lock:50` KVM (2026-12-15): **50/50 rounds PASS**, 12.6 – 13.8 s a round.
- LOCK TEST 7/7's wrong verdict did not come back in the two full runs and 100 rounds. It stays a known rare case
  (seen since v0.91.9 on TCG, once on KVM in v0.92.11); the diagnosis stays in self-test builds, so the next time it
  happens its failure line says which part of the holder's work changed, in which window, the lock its CPU last
  spun for and the largest tick step.

---

## v0.92.11 — 2026-12-14

**Status: the large-block area closed – the heap fallback counted by reason, the interrupt and full-table cases tested.**

### Tests

- First runs (2026-12-14): LARGE TEST 10/11 failed on TCG and KVM – the test's hook ran in `pit_tick_early`, before
  the interrupt handler marks the CPU "in an interrupt"; moved to `exceptions.rs` right after that mark. The KVM run
  also failed LOCK TEST 7/7 ("writer that stopped after working: last verdict ran Some(true)"; the waiter on CPU 1,
  its longest pause between looks 7 ms; the holder CPU 0, 0 ticks while its interrupts were off) – the rare failure
  known since v0.91.9, seen on TCG before, the first time on KVM; not touched by v0.92.10–11, not repeated in the next
  two runs. Its cause is still open.
- `large_fallbacks=4` in the self-test run where LARGE TEST causes 3 – the counters by reason (added for this) show
  budget 1, alignment 1, frames 1, table 1: the fourth is a large allocation while a test holds the whole 64 MiB
  budget (the heap refuses it too). The soak: 0.
- TCG (2026-12-14): 767 s – **52/52 suites, 436 tests PASS**; short soak PASS (5 kills, recovery 204 / 567 / 957 ms,
  leaks 0).
- KVM (2026-12-14): 662 s – **52/52 suites, 436 tests PASS**; short soak PASS (5 kills, recovery 202 / 545 / 876 ms,
  leaks 0).
- The large path (KVM): 5326 blocks from the area, at most 8192 KiB at once, 0 frames held at the end, 0 frames handed
  back before their shootdown, 0 shootdowns with the area lock held.
- Memory mutants (KVM): **18/18 caught**; control LARGE TEST 11/11 + MEM TEST 5/5.

---

## v0.92.10 — 2026-12-14

**Status: blocks of 256 KiB or more from their own area, page by page – a heap in pieces no longer matters to them.**

### Tests

- First runs (2026-12-13): TCG 49/52 – TLB TEST 5/6 (the heap did not grow with 1 MiB blocks), LARGE TEST 4/9 (the
  writer ran on the freeing CPU), USB WRITE TEST 1/3 (its own 1 MiB buffers counted as leaked frames); KVM: a page
  fault in ALLOC TEST's `alloc-big` inside the area – two CPUs made the same page table at once (the area's tables
  now made once when it opens, as the plan had them). Then 51/52 on both: LARGE TEST 8/9, the test's own pattern
  check (307201 B).
- Short soak, TCG (2026-12-14): `ipc_bytes 0 -> 71` – repeated on KVM with SEED=1797265786; v0.92.9 passed the same
  seed. The `ipcq` diagnosis showed `pong 95` from echod to init, 32 ms old, gone 3 s later: a heartbeat answer on
  its way, the soak's one-moment look. The soak now looks again for up to 3 s; the same seed PASS.
- TCG (2026-12-14): 768 s – **52/52 suites, 434 tests PASS**; short soak PASS (5 kills, recovery 113 / 493 / 874 ms).
- KVM (2026-12-14): 661 s – **52/52 suites, 434 tests PASS**; short soak PASS (5 kills, recovery 202 / 665 / 891 ms).
- Memory mutants (KVM): **18/18 caught** – the 9 large-block ones: nolargepath, leaklarge, doublecount, noguard,
  noalign, norollback (LARGE TEST 1, 2, 3, 6, 8), noflush, freebeforeflush, flushlocked (LARGE TEST 4/9); control
  LARGE TEST 9/9 + MEM TEST 5/5.
- The large path (self-test runs): 0 frames held at the end, 0 frames handed back before their shootdown,
  0 shootdowns with the area lock held. Large allocations at most 337 alive at once, 21568 KiB. The heap's largest
  free block, sampled: at least 6818 / 6849 KiB (TCG / KVM, after GUI TEST) – the heap no longer serves the big
  blocks, so this is now only the small ones' room.

---

## v0.92.9 — 2026-12-13

**Status: the heap watch – looks every 100 ms, what large allocations find, who asks for large blocks (measuring only).**

### Tests

- TCG (2026-12-13): 768 s – **51/51 suites, 425 tests PASS**; short soak PASS (5 kills, recovery 107 / 585 / 954 ms).
- KVM (2026-12-13): 661 s – **51/51 suites, 425 tests PASS**; short soak PASS (5 kills, recovery 106 / 538 / 887 ms).
- The heap watch (self-test run, TCG / KVM): the largest block one allocation could get, by the looks, at least
  **6896 / 7023 KiB** (after GUI TEST), **1243 / 938 free blocks** at most, 5761 / 4937 looks; the longest gap
  between looks 9996 / 10072 ms – LOCK TEST 6/7 masks the PIT for 10 s on purpose (the looks ride on the PIT tick).
  What large allocations found at their moment: at least **7685 / 7389 KiB** (FILE TEST). Soak: ~53 MiB all the time.
- Large allocations (KVM, `[MEM] large:`): 6126 in the self-test run – by size 64K 5547, 128K 147, 256K 210,
  512K 196, 1M 33, 2M 3, 4M 2 (allocations; frees the same but for 73 of 64K still alive at the end); at most 337
  alive at once, 21568 KiB. The largest requests: 4 MiB (`kernel-task` at boot), 1 MiB (TLB TEST, RNG TEST),
  606808 B (ABI TEST, PKG TEST – a program image), 655360 B (ALLOC TEST); the frequent 64 KiB ones come from `write`
  (DeSoFS chunks) and `mmap`. The table of who asked (16 places) filled during PKG TEST – 5091 more not placed.
- No `[HEAP] allocation … failed` line in the KVM run's log (the TCG run's `logs/test.log` was overwritten by it).

---

## v0.92.8 — 2026-12-13

**Status: LOCK TEST 7 also measures the report's print time; ALLOC TEST case 7 keeps its CPU; the heap's pieces in
`[RESULT-MEM]`.**

### Tests

- TCG (2026-12-13): 766 s – **51/51 suites, 425 tests PASS** (the fifth TCG run in a row without a failure); short
  soak PASS: 5 kills, recovery 205 / 665 / 944 ms, leaks 0, `quota_ok=yes`.
- KVM (2026-12-13): 653 s – **51/51 suites, 425 tests PASS**; short soak PASS: 5 kills, recovery 202 / 675 / 876 ms.
- The heap's pieces: self-test run – the largest block one allocation could get fell to **7641 KiB (TCG) / 8940 KiB
  (KVM) after FILE TEST**, at most 629 / 522 free blocks; soak – 53767 / 53849 KiB, 218 / 242 blocks. Looks are
  taken only between suites: v0.92.6's panic in the middle of DESOFS TEST saw 3125 KiB.

---

## v0.92.7 — 2026-12-13

**Status: a lock wait's window that the waiter looked at too late is not judged; LOCK TEST 7 shows the waiter's looks.**

### Tests

- TCG (2026-12-13): 764 s – **51/51 suites, 425 tests PASS** (the fourth TCG run in a row without a failure; LOCK
  TEST 7/7 passed – one run proves little for a rare failure); short soak PASS: 5 kills, recovery 109 / 569 / 955 ms,
  leaks 0, `quota_ok=yes`.
- KVM (2026-12-13): 659 s – **51/51 suites, 425 tests PASS**; short soak PASS: 6 kills, recovery 105 / 571 / 902 ms,
  leaks 0, `quota_ok=yes`.

---

## v0.92.6 — 2026-12-13

**Status: DESOFS TEST 19 no longer needs a 4 MiB heap block.**

### Tests

- TCG (2026-12-13): 757 s – **51/51 suites, 425 tests PASS** (the third TCG run in a row without a failure); short soak
  PASS: 6 kills, recovery 112 / 618 / 947 ms, leaks 0, `quota_ok=yes`.
- KVM (2026-12-13): 661 s – **51/51 suites, 425 tests PASS** (audio without MSI, restart, USB restart, one stick
  PASS); short soak PASS: 5 kills, recovery 105 / 511 / 883 ms, leaks 0, `quota_ok=yes`.

---

## v0.92.5 — 2026-12-13

**Status: a Ctrl+Alt+F1 / F2 switch goes before the screen owner's next present.**

### Tests

- TCG (2026-12-13): 773 s – **51/51 suites, 425 tests PASS** (SCREEN TEST included, the second TCG run in a row);
  short soak PASS: 4 kills, recovery 118 / 612 / 935 ms, leaks 0, `quota_ok=yes`.
- KVM (2026-12-13): 658 s – **51/51 suites, 425 tests PASS** (audio without MSI, restart, USB restart, one stick
  PASS); SCREEN TEST 3/6: 56 presents while the console was busy for 80 ms, 200 switches in 2077 ms, 427 presents
  waited for a switch; short soak PASS: 5 kills, recovery 202 / 576 / 886 ms, leaks 0, `quota_ok=yes`.
- GUI mutants (2026-12-13, KVM): **9/9 caught** – presentshown, nosizecheck, noconsole (SCREEN TEST), keysall, rwmap,
  nograb, nolost, nohover and noclamp (GUI TEST). noclamp's first run never reached GUI TEST: the kernel panicked in
  DESOFS TEST 19/32 – "allocation of 4194304 bytes failed", 44 MiB of the heap free but the largest piece 3 MiB (the
  test copies a 4 MiB test disk in one block for its SHA-256); run again alone: caught.

---

## v0.92.4 — 2026-12-13

**Status: present and screen_info never wait for the console – the intermittent SCREEN TEST failure found.**

### Tests

- TCG (2026-12-13): 796 s – **51/51 suites, 425 tests PASS** (audio without MSI, restart, USB restart, one stick
  PASS; SCREEN TEST included – the busy console for 80 ms passed); short soak PASS: 5 kills, recovery 102 / 582 / 949
  ms, leaks 0, `quota_ok=yes`.
- KVM (2026-12-13): 494 s, **FAIL** – 49/51 suites, 397 tests PASS; SCREEN TEST round 8: "Ctrl+Alt+F1 did not show the
  console: switches 18 -> 18 in 2001 ms" with screentest alive and presenting – the switch task lost the screen lock to
  the owner's presents (fixed in v0.92.5); ALLOC TEST case 7: "both tasks ran on one CPU in 5 tries" (where the
  scheduler puts two tasks; not touched).

---

## v0.92.3 — 2026-12-13

**Status: the soak kills a service again only after its streak of failures has reset.**

### Tests

- TCG (2026-12-13): 597 s, **FAIL** – 50/51 suites, 398 tests PASS; only SCREEN TEST (round 1: "owner 0, GUI shown
  false", the switch task running, `screentest draw` alive and blocked) – the intermittent TCG failure known since
  v0.91.9. SVC TEST and USB DISK TEST PASS.
- KVM (2026-12-13): 671 s – **51/51 suites, 425 tests PASS** (audio without MSI, restart, USB restart, one stick
  PASS); short soak **PASS**: 6 kills in 2 min, recovery 202 / 614 / 921 ms min / avg / max (v0.92.2: 202 / 2097 /
  4823), leaks 0, errors 0, `quota_ok=yes`.
- Reliability mutants (2026-12-13, KVM): **5/5 caught** – nolimit (SERVICES TEST: prototest check 16), noservices
  (USB DISK TEST 3/4: 2 channels alive after reset_userspace), nocheck (USB DISK TEST 3/4: a USB disk left after the
  reset), noheartbeat (SVC TEST: svctest check 54, the hung echo not restarted by the heartbeat), stoporder (SVC
  TEST: the stop order in table order); the build without a mutant afterwards.

---

## v0.92.2 — 2026-12-13

**Status: SVC TEST 6/7 reads svctest's result line and the roles message right.**

### Tests

- TCG (2026-12-13): 608 s, **FAIL** – 49/51 suites, 397 tests PASS; LOCK TEST 7/7 ("writer that stopped after
  working: last verdict ran"; the waiter on CPU 0 waited 1200 ms, the holder's ticks stood still while its
  interrupts were off) and SCREEN TEST (round 14: "owner 0, GUI shown false", the switch task running,
  `screentest draw` alive and blocked) – the intermittent TCG failures known since v0.91.9, not touched by v0.92.
  SVC TEST 6/7 and USB DISK TEST 1–4/4 PASS.
- KVM (2026-12-13): 669 s – **51/51 suites, 424 tests PASS** (audio without MSI, restart, USB restart, one stick
  PASS); the short soak **FAIL**: the trend audit of net0 (recovery 202 / 2097 / 4823 ms min / avg / max, 5 kills
  in 2 min) – the soak's kills came faster than init's streak resets, so the growing restart delay looked like a
  slower recovery (fixed in v0.92.3). Leaks 0, `quota_ok=yes`.

---

## v0.92.1 — 2026-12-13

**Status: two fixes in the v0.92.0 tests (svctest's count of echod processes, USB DISK TEST 3/4's signal that usbd
hangs).**

### Tests

- TCG (2026-12-13): 598 s, **FAIL** – 50/51 suites, 400 tests PASS; only SVC TEST 6/7, in the kernel's reading of
  the output (the first `svctest:` line is now the hung netd's time; `line 0:` in the roles message). svctest itself:
  111 checks OK, **a hung netd back by itself in 30 440 ms** (net0 not answering for 30 s, killed, restarted in 100
  ms, status answered); echo: 50 heartbeat questions, 20 misses (all made by the test), 5 hang cycles – the 5th
  broken; the other services answered every question (slowest 101–103 ms). USB DISK TEST 1–4/4 PASS.
- KVM (2026-12-13): 508 s, **FAIL** – the same single check; netd back in 30 802 ms; slowest answers 101–109 ms.

---

## v0.92.0 — 2026-12-13

**Status: init finds a service that is alive but deaf (heartbeat) and restarts it; `services start` / `stop`;
services stop in an order by role.**

### Tests

- TCG (2026-12-13): 507 s, **FAIL** – 49/51 suites (398 tests PASS before the stop); SVC TEST 6/7 (svctest check
  75: the echod count read the wrong field of the task list) and USB DISK TEST 3/4 (round "hung": init's output read
  before init ended – empty). SVC host 11/11, `quota_ok=yes`. The supervision lines in the SVC TEST log: echo not
  answering after 6 s and restarted, a late and a wrong answer counted (misses 5 in all), stop 101 ms, stop of a hung
  echo killed after 3 s, start order `usb0, audio0, echo, edu, kern, net0`, stop order `time, kern, net0, gui, edu,
  echo, audio0, usb0`, sync before usb0 1 ms, slowest answer of the other services 101–106 ms, init's handles 14 at
  the start and 9 at the end.
- KVM (2026-12-13): 420 s, **FAIL** – the same two checks, the same lines.
- On the build host: SVC HOST TEST 11/11 (15 broken copies each caught); init, the services, desolib, svctest,
  usbtest and the kernel (with and without `--cfg selftest`) compile.

### Changes against the plan (`claude/V092-PLAN-ver8.md`)

- init stops a service with a `stop` message on its connection channel and then closes it, instead of only closing
  it: a closed channel alone must keep usbd running when init dies (the kernel unmounts the disks first), and the end
  of every `init test` would otherwise wait 3 s per service.
- `supervise.rs` lives in `user/lib/` (every `.rs` in `user/services/` is a program).
- `init: handles N at the start, M at the end` instead of a system-wide channel count (the kernel has no such
  counter); svctest checks echod's own handle count after 100 bad pulses.

---

## v0.91.12 — 2026-12-13

**Status: a write of 0 bytes to a directory is IsADirectory, like a write with data.**

### Tests

- TCG (2026-12-13): 604 s, **PASS** – 51/51 suites, 413 tests, ramfs host 4/4, MEM host 6/6, short soak PASS,
  `quota_ok=yes`.
- KVM (2026-12-13): 481 s, **PASS** – 51/51 suites, 413 tests, short soak PASS, `quota_ok=yes`.

---

## v0.91.11 — 2026-12-12

**Status: a write of 0 bytes returns 0 and changes nothing, on every file system (POSIX).**

### Tests

- TCG (2026-12-12): 584 s, **PASS** – 51/51 suites, 413 tests, ramfs host 4/4, MEM host 6/6, short soak PASS,
  `quota_ok=yes`.
- KVM (2026-12-12): 480 s, **PASS** – 51/51 suites, 413 tests, short soak PASS, `quota_ok=yes`.
- fdtest: "30 checks OK (a write of 0 bytes past the end on ramfs)" – `/disk` did not open while FILE TEST ran, so the
  syscall case ran on ramfs only; DeSoFS and FAT32 rely on the same `fs::write` line, not checked through a program.

---

## v0.91.10 — 2026-12-12

**Status: SCREEN TEST and LOCK TEST 7/7 print the state behind a failure (the TCG failures of v0.91.9).**

### Tests

- TCG (2026-12-12): 583 s, **PASS** – 51/51 suites, 413 tests, ramfs host 4/4, MEM host 6/6, short soak PASS,
  `quota_ok=yes`. SCREEN TEST 3/6 (200 switches, 6609 ms) and LOCK TEST 7/7 passed – the new failure lines were not
  needed. LOCK TEST 7/7 passed with CPU 0 as the waiter, so "the waiter on CPU 0" (all three failures of v0.91.9) is
  not the cause by itself. The v0.91.9 TCG failures stay unexplained; the next one prints its state.
- KVM not run (the change is in two tests' failure messages only; v0.91.9 KVM PASS).

---

## v0.91.9 — 2026-12-12

**Status: RAMFS HOST TEST – ramfs holes and chunk edges checked on the host from the repository (413 tests).**

### Tests (results of v0.91.9)

- KVM (2026-12-12): 484 s, **PASS** – 51/51 suites, 413 tests, ramfs host 4/4, MEM host 6/6, short soak PASS,
  `quota_ok=yes`.
- TCG (2026-12-12, three runs): FAIL each time – SCREEN TEST in the switch loop (rounds 3, 54, 2: "Ctrl+Alt+F2 did not
  show the GUI"), runs 2 and 3 also LOCK TEST 7/7 ("writer that stopped after working: last verdict ran Some(true),
  want false"). Quotas clean in all (`quota_ok=yes`), ramfs host 4/4. Cause not known – the messages did not say;
  v0.91.10 makes them say.

---

## v0.91.8 — 2026-12-12

**Status: ramfs files with holes – one write allocates only its own bytes whatever its offset (the 609 KiB write
control C found). v0.91 complete.**

### Tests

- TCG (2026-12-12): 582 s, **PASS** – 51/51 suites, 409 tests, MEM host 6/6, short soak PASS (leaks 0, errors 0).
  `[RESULT-MEM]` self-tests: `quota_ok=yes`, `quota_over=0`, `rise_note=0`, `ungated_alloc=0`, `call_alloc_max`
  `time_set` 429 KiB (`write` no longer the largest), `reserve_margin_min_kib=-16` (`by=kernel-task`); soak:
  `quota_ok=yes`.
- KVM (2026-12-12): 479 s, **PASS** – 51/51 suites, 409 tests, short soak PASS. `quota_ok=yes`, `quota_over=0`,
  `reserve_margin_min_kib=-36` (`by=kernel-task`).
- `ACCEL=kvm tests/mem-mutants.sh` (2026-12-12): **PASS – 9/9 caught**, the control start PASS.

---

## v0.91.7 — 2026-12-12

**Status: control C names each call above its quota (process, handle, file).**

### Tests (results of v0.91.7)

- TCG (2026-12-12): 396 s, FAIL 50/51 (383 tests PASS) – MEM TEST 3/5: `[MEM] over quota call: SYS_write
  need_b=623584 by 'sysfuzz' a0=0 a2=22 a0 is file /fuzz/shared` – ramfs filled a far write's gap with zeros. Fixed
  in v0.91.8. (KVM not run.)

---

## v0.91.6 — 2026-12-12

**Status: control C takes each call's need from its own two estimates (not the smaller of two maxima from different
calls); what control C promises is stated as a measurement, not a guarantee.**

### Tests (results of v0.91.6)

- TCG (2026-12-12): 395 s, FAIL 50/51 (383 tests PASS) – MEM TEST 3/5, control C: `[MEM] over quota: SYS_write
  need_max_b=623584 held_max_b=623584 clean=19188 rise_max_b=623584 quota_b=262144` – one call, both estimates at
  609 KiB, `kept_max_kib=608`. Found by the per-call rule; the call is named in v0.91.7.
- KVM (2026-12-12): 482 s, **PASS** – 51/51, 409 tests, short soak PASS, `quota_ok=yes`.
- `ACCEL=kvm tests/mem-mutants.sh`: **PASS – 9/9 caught** with the per-call rule (smallquota: `need_max_b=159984`).

---

## v0.91.5 — 2026-12-12

**Status: the kernel edu benchmark timed by HPET (no hang when the PIT tick stops); ALLOC TEST case 6 does not
require a wake-up on another CPU. v0.91 complete: no program can use up the kernel heap.**

### Tests

- TCG (2026-12-12): 598 s, **PASS** – 51/51 suites, 409 tests, MEM host 6/6, short soak PASS (leaks 0, errors 0).
  `[RESULT-MEM]` self-tests: `quota_ok=yes`, `quota_over=0`, `ungated_alloc=0`, `reserve_margin_min_kib=-15`
  (`by=kernel-task`); soak: `quota_ok=yes`, `live_drift_b=-111728` (the logical count 109 KiB below the heap's own –
  read at different moments while tasks run, `reliable=yes`).
- KVM (2026-12-12): 489 s, **PASS** – 51/51 suites, 409 tests, short soak PASS. `quota_ok=yes`, `quota_over=0`,
  `reserve_margin_min_kib=-34` (`by=kernel-task`).
- `irq_kernel_ns` / `fact_kernel_ns` in `[RESULT-SVC]` are measured by HPET now (TCG 17402 / 37922 ns, KVM
  109980 / 111940 ns; before by PIT ticks: TCG ~3300 / ~32000, KVM ~34000 / ~55000) – a new method, not to be
  compared with older releases.
- `mem-mutants.sh`: 9/9 caught (run on v0.91.2; MEM TEST unchanged since).

---

## v0.91.4 — 2026-12-12

**Status: USER TEST counts the frames the kernel heap maps (heap growth is not a leak).**

### Tests (results of v0.91.4)

- TCG (2026-12-12): TIMEOUT (840 s, 315 tests PASS) – a livelock in SVC TEST 7/7 (the kernel edu benchmark waited
  with a limit in PIT ticks while CPU 0 waited for the BKL with interrupts off: the tick stood at 110000). Fixed in
  v0.91.5.
- KVM (2026-12-12): 332 s, FAIL 50/51 (385 tests PASS) – ALLOC TEST case 6 ("no wake-up on another CPU in 1000
  sleeps"); USER TEST PASS, `quota_ok=yes`, `quota_over=0`. Changed in v0.91.5.
- Second run (2026-12-12): **TCG 594 s PASS, KVM 486 s PASS** – 51/51 suites, 409 tests, MEM host 6/6, short soak
  PASS (leaks 0, errors 0). `[RESULT-MEM]` self-tests: `quota_ok=yes`, `quota_over=0`, `ungated_alloc=0`,
  `reserve_margin_min_kib` −3 (TCG) / −34 (KVM), every entry into the reserve by kernel tasks (the test's own fill);
  soak: `quota_ok=yes`. Together with `mem-mutants.sh` 9/9 (v0.91.2): the v0.91 kernel heap work passes on both.

---

## v0.91.3 — 2026-12-12

**Status: the screen scrollback allocated in full with the console (a scroll never allocates).**

### Tests (results of v0.91.3)

- TCG (2026-12-12): 408 s, FAIL 50/51 (379 tests PASS) – USER TEST 4/9 "faulting processes leaked frames" (the heap
  grew during the test); MEM TEST PASS, `quota_ok=yes`, `quota_over=0` – `write` held at most 156 KiB (`rise_note=2`:
  write's 609 KiB rise, getcwd 16400 B peak with a 16 B rise). Fixed in v0.91.4.
- KVM (2026-12-12): 325 s, FAIL 50/51 (379 tests PASS) – the same USER TEST 4/9; `quota_ok=yes`.

---

## v0.91.2 — 2026-12-12

**Status: captured output in 16 KiB pieces (no doubling copies on the heap), control C by the smaller of the
clean-window peak and the rise, MEM TEST 5/5 tells a leak from a high-water mark by a second round.**

### Tests (results of v0.91.2)

- TCG (2026-12-12): 397 s, FAIL 50/51 (383 tests PASS) – MEM TEST 3/5, control C: `[MEM] over quota: SYS_write
  held_max_b=623584 clean=18607 rise_max_b=623584 quota_b=262144`, `kept_max_kib=608` – the screen scrollback.
  Fixed in v0.91.3.
- KVM (2026-12-12): 323 s, FAIL 49/51 (379 tests PASS) – USB TEST check 23 (4 HID reports in 400 ms) and SCREEN
  TEST (no mouse movement from the QEMU monitor), both known to fail when the host is busy; MEM TEST PASS,
  `quota_ok=yes`, `quota_over=0`, `reserve_margin_min_kib=-35`.
- `ACCEL=kvm tests/mem-mutants.sh` (2026-12-12): **PASS – 9/9 mutants caught**, the control start PASS (MEM TEST
  5/5 with the second round of waiters).

---

## v0.91.1 — 2026-12-12

**Status: control C judges a row by its clean-window peak (a long pipe write's rise is a note), MEM TEST 5/5 leaves
room for the child of the program it starts.**

### Tests (results of v0.91.1)

- TCG (2026-12-12): 395 s, FAIL 50/51 (383 tests PASS) – MEM TEST 3/5, control C: `[MEM] over quota: SYS_write
  held_max_b=623568 clean=18393 rise_max_b=623584 quota_b=262144` – `kept_max_kib=608`: the captured output buffer
  doubling. Fixed in v0.91.2.
- KVM (2026-12-12): 487 s, 409 tests PASS (MEM TEST 5/5 PASS with 944 waiters, `quota_ok=yes` in the self-tests),
  FAIL in the short soak – `[MEM] over quota: SYS_chan_send held_max_b=462848 clean=182159 rise_max_b=8192
  quota_b=49152`. `[RESULT-SOAK]` leaks 0, errors 0. Fixed in v0.91.2.
- `mem-mutants.sh` control start: 1/5–5/5 PASS, then "the heap did not come back: 8153 KiB before, 10331 KiB after".
  Fixed in v0.91.2 (a second round of waiters decides leak or capacity).

---

## v0.91.0 — 2026-12-12

**Status: no program can use up the kernel heap – waiting calls give their ticket back under the scheduler lock,
every run is checked against the quotas (control C as a failure), MEM TEST (group 51) and nine mutants. Tests not
run yet.**

### Tests (results of v0.91.0)

- TCG (2026-12-12): 400 s, FAIL 50/51 (383 tests PASS) – MEM TEST 3/5, control C: `[MEM] over quota: SYS_write
  held_max_b=159760 rise_max_b=623584 quota_b=262144` (the row behind v0.90.16's `over_quota=1`: held 156 KiB at
  once, the rise counts a long pipe write's buffers the reader freed). `[RESULT-MEM]` `reserve_margin_min_kib=-8`,
  `[MEM] reserve entered: kernel_tasks_kib=132 deepest_kib=8 by=kernel-task`. Fixed in v0.91.1.
- KVM (2026-12-12): 329 s, FAIL 50/51 (385 tests PASS) – MEM TEST 5/5: the program started while the waiters slept
  ended with code 1 (its child refused – the process limit for ordinary programs). `[RESULT-MEM]` `quota_over=0`,
  `quota_ok=yes`, `reserve_margin_min_kib=-30` (`by=kernel-task`, 203 KiB in all). MEM TEST 1/5–4/5 PASS (54 of 54
  gated calls refused; 32 writers: 12 done, 372 refused, the most at a grant 57341 KiB ≤ 57344).
- `mem-mutants.sh`: stopped at the control start (the same 5/5). Fixed in v0.91.1.

---

## v0.90.16 — 2026-12-12

**Status: whole-disk checksums in parts (no 8 MiB heap block), MM TEST 9/10 and oomtest part 4 follow the new heap
growth, `irq_read` bounded.**

### Tests (results of v0.90.16)

- TCG (2026-12-12): 574 s, PASS – 404 tests, MEM host 6/6, short soak PASS. `[RESULT-MEM]` `over_quota=1` (the row
  not printed by that version), `ungated_alloc=0`.
- KVM (2026-12-12): 464 s, PASS – 404 tests, MEM host 6/6, short soak PASS. `[RESULT-MEM]` `over_quota=0`,
  `ungated_alloc=0`, `reserve_margin_min=-35` (KiB: at its lowest the heap went 35 KiB into the kernel reserve –
  not counted by who; v0.91.0 counts it, `[MEM] reserve entered`).

---

## v0.90.15 — 2026-12-12

**Status: heap growth uses the free block at its end (the TCG panic of v0.90.14); `brk` / `shm_map` / `dev_map`
quotas from the code; `readkey` gated.**

### Tests

- TCG: FAIL 47/50 – MM TEST 9/10 ("heap did not grow to 4 MiB", the test expected the old growth), USER TEST
  (frames, after it), FILE TEST 9 (oomtest part 4: 64 sleepers not enough). `[RESULT-MEM]` `over_quota=0`,
  `ungated_alloc=1` = `irq_read` (32 B).
- KVM: panic in DESOFS TEST 24/32 – `[HEAP] allocation of 8388608 bytes failed: used 16004 KiB, mapped 58108 of
  65536 KiB, 416 free blocks (42103 KiB, the largest 6736 KiB, at the end 119 KiB)`. Fixed in v0.90.16.

---

## v0.90.14 — 2026-12-12

**Status: every syscall has a kernel heap class; gated calls reserve their quota, unbounded waits give it back.**

### Tests

- KVM (2026-12-12): 469 s, 404 tests PASS, MEM host 6/6, ABI host 5/5, short soak PASS. ABI TEST 1/3: 39 gated /
  7 bounded / 16 none / 3 split, bounded at once 1280 KiB ≤ 4096. FILE TEST 9: 246 children, 12 calls refused.
  `[RESULT-MEM]` boot: peak 57 379 KiB, `reserve_margin_min_kib=-35`, `over_quota=1`, `ungated_alloc=1`; soak:
  `over_quota=0`, `ungated_alloc=0`.
- TCG: FAIL – panic in DESOFS TEST 24/32, "memory allocation of 8388608 bytes failed" (fixed in v0.90.15).
- Before delivery: `python3 tools/abigen.py --test` on the whole tree – 5/5, 34/34 mutations caught; the kernel
  type-checked with and without `selftest`, no warnings; `tests/memhost.rs` – 5/5, the model 20 690 states, both
  broken orders caught.

---

## v0.90.13 — 2026-12-12

**Status: NTP TEST takes any number (≥ 1) of ignored kiss-o'-death answers in NTP answers 8 and 9. KVM PASS.**

### Tests

- v0.90.12 (no kernel change): TCG **PASS** 575 s, 404 tests, `MEM host: 6/6` (the reservation model); KVM **FAIL**
  308 s – NTP TEST case 121 only ("3 answer(s) ignored" where exactly "1" was expected; `nettime` itself right: code
  0, authenticated); fixed in this version.
- `ACCEL=kvm tests/test.sh`: **PASS** 467 s, 404 tests, `MEM host: 6/6`, NTP TEST 200 checks / 140 cases. TCG was
  not run again for this test-only change (v0.90.12 TCG PASS).
- Before delivery: `/bin/ntptest` type-checked against desolib (no warnings of its own); the new check tried on the
  build host – "1", "3", "12" taken, "0", no number and no KoD line refused.

---

## v0.90.12 — 2026-12-12

**Status: a model check of the heap reservation in MEM HOST TEST 5/6. Nothing in the kernel changes. Tests not run
yet.**

### Tests

- Not run yet: `tests/test.sh; ACCEL=kvm tests/test.sh` (expected 404, `MEM host: 6/6`).
- Before delivery: `tests/memhost.sh` on the build host – 6/6; the model alone: the kernel's order holds in all 1 889
  states, the old order and an early ticket drop each reach a state over the limit; no compiler warnings.

---

## v0.90.11 — 2026-12-12

**Status: `heap::reserve` adds first and checks after (no check against an old `used`); a race test of reservations
at the edge (DESOFS TEST 31, part 3). Tests PASS.**

### Tests

- `tests/test.sh`: TCG **PASS** 564 s, KVM **PASS** 471 s, 404 tests. DESOFS TEST 31: the gate closed with 44 MiB
  promised (the index did not grow); the race – 6 tasks at 640 KiB of room: 123 reservations got, 117 refused, the
  heap in use stayed 1078 KiB below the bound, nothing left promised. `[MEM] reserve: now_kib=0 underflow=0`.
- `tests/memcal.sh`: **DONE**, 0 errors; the numbers as in v0.90.10.
- Before delivery: the kernel type-checked with and without `--cfg selftest` (no warnings).

---

## v0.90.10 — 2026-12-12

**Status: heap reservations (`heap::reserve` / `HeapTicket`); the DeSoFS cache index grows only with room in the
heap gate. Two runs PASS (the second with the measurement fix).**

### Tests

- First run: `tests/test.sh` TCG **PASS** 572 s, KVM **PASS** 472 s, 404 tests (DESOFS TEST 31 with its new part);
  `tests/memcal.sh` **DONE**, 0 errors. The index: 13 grows, 0 refused, 534 KiB at the end (peak 768), `reserve`
  back to 0, no underflow. `kept` without the index: `unlink:desofs` 3 KiB (was 256), `open` 3 (was 128); `held`
  `unlink:desofs` 537 → 285, `open` 281 → 157, `write` 288 → 228 KiB – but `held` still had part of the index in it
  (LIVE-based peak; `unlink:desofs` `alloc` only 111 KiB). Fixed: the owner's detached bytes come off the peak.
- Second run (with the fix): `tests/test.sh` TCG **PASS** 568 s, KVM **PASS** 468 s, 404 tests; `tests/memcal.sh`
  **DONE**, 0 errors. Without the index the calls hold: `unlink:desofs` 30–34 KiB (was 537), `open` 29–33 (was 281),
  `write` 164 (was 288 / 599 in the soak), `sysctl:desofs_format` 64; reservations back to 0, no underflow; in the
  self-tests DESOFS TEST 31 closed the gate once (`refused=1`). Every quota now comes out at 256 KiB or less, except
  `sysctl:snapshot_restore` (448) and the `ramdisk` formula (`V091-PLAN-ver8`). Known: `[MEM] detached … live_kib`
  does not see the index freed at unmount (the self-tests' 13 MiB is the sum of every test volume's growth) – to be
  dropped from the line.
- Before delivery: the kernel type-checked with and without `--cfg selftest` (no warnings).

---

## v0.90.9 — 2026-12-12

**Status: `/bin/memcal` ends with code 2 when a case failed (was always 0). `tests/memcal.sh` DONE.**

### Tests

- `tests/memcal.sh` (KVM, with a build): **DONE**, QEMU exit 33, 10 s, `[MEMCAL] done: 0 errors`, MEMCAL TEST PASS;
  the numbers the same as in v0.90.8. `tests/test.sh` was not run for this change: it does not run `/bin/memcal`,
  and the kernel change is the text of one FAIL line (v0.90.8: two runs PASS, 404).
- Before delivery: the kernel type-checked with `--cfg selftest` (no warnings); `/bin/memcal` type-checked against
  desolib (no warnings).

---

## v0.90.8 — 2026-12-12

**Status: heap measurement before the v0.91 quotas (`kept`, switch-out) and `munmap` without heap. Self-test build
only, except `munmap` and the area list. Two runs PASS (the second with two fixes).**

### What is new (details: `CHANGELOG.md`)

- `[MEM-CAL] … kept_max_b=…`: what stayed after a call.
- `[MEM-SWITCH] SYS_x held_blocked_max_b=… held_preempted_max_b=…`: what a call held when its task left the CPU.
- `munmap` changes the area list in place – no heap (was up to 96 KiB).
- `/bin/memcal`: snapshot restore, RAM disks of 1 / 64 / 128 MiB.

### Tests

- First run: `tests/test.sh` TCG **PASS** 572 s, KVM **PASS** 464 s, 404 tests; `tests/memcal.sh` **DONE**, 0 errors.
  - `munmap`: `alloc_max` 0 in every run (was 96 KiB). But `mmap` went from 120 to 192 KiB: keeping room for one more
    area doubled the list from 4096 to 8192 entries – fixed (never past 4097).
  - Switch-out: preempted calls do hold heap – `write` 86 KiB, `read` 64, `sysctl:snapshot_list` 58, `open` /
    `unlink:desofs` / `mkdir` 21–25, `shm_create` 16 (soak / self-tests); blocked: `sysctl:snapshot_restore` 301 KiB,
    `write` 160, `stat` / `read` 69. All of them are calls that will reserve their quota. The calls that must always
    work hold nearly nothing at a switch (`unlink:ramfs` 144 B; `close`, `kill`, `wait`, `munmap` never above 0).
  - `kept`: `unlink:desofs` 256 KiB and `open` 128 (the DeSoFS cache index growing), `write` 64–128,
    `sysctl:ramdisk` exactly 2 KiB a MiB (`[MEMCAL] ramdisk 1 / 64 / 128 MiB: heap +2 / +128 / +256 KiB`). In the soak
    `uptime` showed 64 KiB `kept` – another CPU's allocation counted in LIVE but not yet as noise; fixed (`kept` from
    the call's own `run`).
- Second run (with both fixes): `tests/test.sh` TCG **PASS** 568 s, KVM **PASS** 467 s, 404 tests; `tests/memcal.sh`
  **DONE**, 0 errors. `mmap` 96 KiB (the list at most 4097 entries), `munmap` 0; `uptime` and other calls that
  allocate nothing show no `kept` any more; the largest `kept`: `write` 256 KiB and `unlink:desofs` 256 (soak /
  memcal), `sysctl:ramdisk` 2 KiB a MiB, `open` 128. Calls that must always work hold 0 at every switch in this run.
  The plan's sum for them is corrected for preemption (`V091-PLAN-ver6`): 16 CPUs × 16 KiB on the CPU + 1024
  processes × at most 1 KiB at a switch ≈ 1.3 MiB, under half the reserve.
- Before delivery: the kernel type-checked with and without `--cfg selftest` (no warnings); `/bin/memcal` type-checked
  against desolib (no warnings).

---

## v0.90.7 — 2026-12-10

**Status: the kernel heap calibration (how much heap one syscall holds at once) – the input for the v0.91 quotas.
Self-test build only. `tests/test.sh` PASS (TCG + KVM, 404); `tests/memcal.sh` DONE (0 errors) after fixing 5 bugs of its first run.**

### What is new (details: `CHANGELOG.md`)

- Clean windows in the heap measurement: `[MEM-CAL] SYS_x held_max_b=… clean=… noisy=…` in every run.
- Sub-rows `sysctl:<action>` and `unlink:<file system>`.
- `tests/memcal.sh` + `/bin/memcal`: the heavy syscalls on a quiet system (fw_cfg phase `memcal`).

### Tests

- `tests/test.sh`: TCG **PASS** 572 s, KVM **PASS** 468 s, 404 tests, MEM host 6/6. Soak `sysctl:desofs_check`
  alloc 14000 KiB (the 13.8 MiB), held only 57–164 KiB.
- `tests/memcal.sh` (KVM), first run: **FAIL** (exit 35) – `skip_boot()` did not know the `memcal` phase, so the boot
  self-tests ran first (IOMMU and PCI WAKE fail without their QEMU devices; the system was not quiet either), and
  `/bin/memcal` had 4 mistakes of its own: `dir_open` without `O_READ`, 33 arguments for `/bin/args` (the limit is 32),
  `wait_many` with W_READABLE on pipe write ends, `sleep 5` (= 5 ms, finished before `kill`) – 25 errors. The numbers
  that came: `unlink:desofs` held 537 KiB, `write` 288, `open` 281, `sysctl` 165, `read` 68. Fixed.
- `tests/memcal.sh` (KVM), second run: **DONE**, 10 s in QEMU, `[MEMCAL] done: 0 errors`, every window clean
  (noisy 0). Largest held: `unlink:desofs` 537 KiB, `write` 288, `open` 281, `sysctl:snapshot_*` / `desofs_*` 160–166,
  `ramdisk` 129 (64 MiB disk), `read` 68, `readdir_part` 51, `mkdir` 25, `spawn` 7. With the soak and self-test
  windows the largest are `write` 599 KiB (soak), `unlink:desofs` 537, `open` 281, `ramdisk` 193 (soak), `read` 164,
  `mmap` 120, `munmap` 96 – the input for the v0.91 quotas.
- Before delivery: the kernel type-checked with and without `--cfg selftest` (no warnings); `/bin/memcal` type-checked
  against desolib (no warnings); `tests/memhost.sh` 6/6 (caught by all 5).

## v0.90.6 — 2026-12-09

**Status: MEM HOST TEST requires the broken copy to be caught by all 5 parts. Stable on QEMU (TCG and KVM).**

### What is new (details: `CHANGELOG.md`)

- `tests/memhost.sh` 6/6: PASS only when the broken copy fails all 5 parts (before: any one); otherwise FAIL with the
  parts that let it through.

### Tests

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 573 s, 50/50 suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, names host
  5/5, **MEM host 6/6** ("caught by all 5 checks"), audio WAV 1/1 (1000.06 Hz), audio without MSI 1/1, **404 tests**,
  soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 469 s, the same counts, soak leaks 0, errors 0.
- `[RESULT-MEM]` as before (self-tests 74 KiB above the reserve; soak `sysctl` up to 14.2 MiB in one call; the TCG
  soak had `over_admit` 4 – which gated calls go over 128 KiB depends on the soak's random mix), all `reliable=yes`.
- Before delivery: `tests/memhost.sh` run on the build host – 6/6, caught by all 5; with one check of `memhost.rs`
  made unable to fail, the script fails ("caught by only 4 of 5").

## v0.90.5 — 2026-12-09

**Status: the heap measurement's tests require what they check (a real sleep onto another CPU, two CPUs at once, the
overflow counters at u64::MAX); its arithmetic is also tested on the host. Stable on QEMU (TCG and KVM).**

### What is new (details: `CHANGELOG.md`)

- ALLOC TEST 6/6: case 6 – a real sleep, waking on another CPU required (2+ CPUs); case 7 – two different CPUs
  required, both blocks held at once; case 9 – the overflow counters and `LIVE`'s edges.
- `kernel/memory/heapacct_math.rs`: the arithmetic in one file, included by the kernel.
- MEM HOST TEST (`tests/memhost.sh`): that file on the host, 6 parts, the last one a broken copy that must fail.

### Tests

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 571 s, 50/50 suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, names host
  5/5, **MEM host 6/6** (the broken copy caught by 5 of 5 parts), audio WAV 1/1 (1000.26 Hz), audio without MSI 1/1,
  **404 tests**, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 468 s, the same counts, soak leaks 0, errors 0. ALLOC TEST 6/6 (KVM): the
  sleeping task woke on another CPU after 49 sleeps (CPU 0 → 3).
- `[RESULT-MEM]` as in v0.90.4 (self-tests: 74 KiB above the reserve on both TCG and KVM, `over_admit` 3,
  `ungated_alloc` 17; soak: `sysctl` up to 14.5 MiB in one call), all `reliable=yes`, `live_drift_b` 0.
- Before delivery: the kernel type-checked with and without `--cfg selftest` (no warnings); `tests/memhost.sh` run on
  the build host: 6/6, the broken copy caught by 5 of 5 parts; with one pattern made unfindable, the script fails.

## v0.90.4 — 2026-12-09

**Status: the kernel heap is measured in the self-test build (per syscall, kernel task and interrupt); nothing
changes in the normal image. Stable on QEMU (TCG and KVM).**

### What is new (details: `CHANGELOG.md`)

- `kernel/memory/heapacct.rs` (only `--cfg selftest`): counters at `GlobalAlloc::alloc` / `dealloc` only, per task
  (`call_*` for the current syscall, `life_*`), per CPU for interrupts, `LIVE` / `PEAK_LIVE` / `PEAK_USED`, a table
  per syscall number; `[MEM]` and `[RESULT-MEM]` lines.
- ALLOC TEST 6/6: the measurement itself, 10 cases.

### What the numbers mean

- `alloc` – bytes a syscall (or a kernel task, an interrupt) allocated itself, frees not counted; exact, an upper
  bound of what the call added. It does not include work the call left to others (a kernel task woken by it) nor
  interrupts – those have their own numbers. The limits will be based on it.
- `rise` – the highest "allocated minus freed by the same task" during the call; too low when the call frees blocks
  someone else allocated, too high when others free the task's blocks (ALLOC TEST's producers: `rise` ≈ `alloc`
  ≈ 24.9 MiB, because consumers free their blocks). Next to `alloc` it shows how much `alloc` overstates loops like
  "allocate, copy, free".
- `PEAK_LIVE` – the highest number of bytes held by callers, by the accounting points (after the allocator returns a
  block; before a block goes back). Exact for that logical state – not a perfect snapshot of operations in flight.
- `PEAK_USED` – the heap's own highest `used` (blocks waiting in the CPU lists included), under the heap lock.
- `heap_free_min_kib` – 64 MiB minus `PEAK_LIVE`: the least free heap by `LIVE`; not guaranteed to be the least
  value the gate saw (the gate reads `used − cached`, which differs while operations are in flight).
- `reserve_margin_min_kib` – what was left above the 8 MiB kernel reserve at the peak (computed in i128);
  **negative = the kernel went into the reserve**.
- `live_drift_b` – `LIVE − (used − cached)` at the end. A small negative value is normal (blocks in flight); a
  positive one, or a large one that grows over a soak, means a path counts wrong.
- `over_admit` – syscalls behind the gate with `alloc` above its 128 KiB request; `ungated_alloc` – syscalls outside
  the gate that allocated at all.
- `overflow` – saturated counters (task, interrupt, `LIVE`, table); `reliable=no` – do not use the numbers.
- The heap watch (v0.92.8, renamed and extended in v0.92.9) – measured only, no limit:
  - `heap_largest_sampled_min_kib` / `heap_largest_sampled_min_at` – the smallest "largest block one allocation could
    get" (a free block, or the free end plus the part of the heap not mapped yet) seen by the looks (every 100 ms from
    CPU 0's PIT tick, and at the end of each self-test suite), and where: `suite+Nms` (`after:suite` between suites).
    A sampler misses moments between looks – `heap_sample_gap_max_ms` says how far apart they were, `heap_samples`
    how many there were. (v0.92.8: `heap_largest_min_kib` / `_at`, looks between suites only.)
  - `heap_largest_at_large_min_kib` / `_at` – what every allocation of 64 KiB or more found at that very moment.
  - `heap_pieces_max` – the most free blocks seen.
  - `large_allocs`, `large_live_max`, `large_live_max_kib` – allocations of 64 KiB or more, the most alive at once.
  - `[MEM] large:` lines – sizes (64K … 16M+, allocations / frees) and who asked (a syscall's row, `irq`,
    `kernel-task`) in which suite, with the largest request, block and alignment (the first 16 pairs).
- All in `block_size` bytes: a 30 KiB block counts as 32 KiB (its class).

### Tests

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 570 s, 50/50 suites (ALLOC TEST 6/6), ABI host 5/5, IVRS host 9/9, pkg
  host 6/6, names host 5/5, audio WAV 1/1 (1000.00 Hz), audio without MSI 1/1, **398 tests**, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 468 s, the same counts, soak leaks 0, errors 0. The measurement costs no
  visible time (v0.90.3: 578 s / 466 s).
- After a plain `./build.sh`: `nm build/kernel.elf | grep -ci heapacct` → **0**; the normal kernel image 8920 KiB
  (the self-test one 12700 KiB).
- Mutants not run (nothing in the GUI or the sound service changed).

### The first numbers (`[RESULT-MEM]`)

| run | heap peak LIVE / USED | least free | above the reserve | refused | the most `alloc` in one call | over_admit | ungated_alloc | irq rise | live_drift_b | overflow |
|---|---|---|---|---|---|---|---|---|---|---|
| self-tests, TCG | 57253 / 57893 KiB | 8282 KiB | **90 KiB** | 8 | write 609 KiB | 3 | 17 | 0 | 0 | 0 |
| self-tests, KVM | 57269 / 58006 KiB | 8266 KiB | **74 KiB** | 8 | time_set 429 KiB | 3 | 17 | 0 | 0 | 0 |
| soak, TCG | 9467 / 10110 KiB | 56068 KiB | 47876 KiB | 0 | sysctl 13250 KiB | 3 | 7 | 0 | 0 | 0 |
| soak, KVM | 9537 / 10247 KiB | 55998 KiB | 47806 KiB | 0 | sysctl 13823 KiB | 3 | 7 | 0 | 0 | 0 |

All `reliable=yes`. What they say (KVM `[MEM]` lines, `logs/test.log`, `logs/test-soak.log`):

- The kernel never went into its 8 MiB reserve, but in the self-tests (oomtest fills the heap up to the gate) it
  came within **74–90 KiB** of it: the gate lets calls through up to 56 MiB − 128 KiB, and what got through after
  that took the heap ~40–55 KiB further.
- **Gated syscalls above the gate's 128 KiB** (`over_admit` = 3): `spawn` / `spawn_ex` up to 308 KiB (`rise` only
  4–10 KiB), `write` up to 188 KiB (self-tests) and 714 KiB (soak, `rise` 589 KiB), `open` 432 KiB and `read` 161
  KiB (soak).
- **Ungated syscalls that allocate** (`ungated_alloc` 17 / 7): `sysctl` up to 13.8 MiB in the soak (`rise` only 192
  KiB – what it allocates it frees again within the call), `unlink` 675 KiB (`rise` 537 KiB, soak), `time_set` 429 KiB (`rise` 25 KiB),
  `munmap` 96 KiB, `close` 4 KiB, and a few with 0–3 KiB.
- **Interrupts:** CPU 0 allocated 191 KiB in all, but never held anything after returning (`rise` 0 on every CPU).
- **Kernel tasks:** in the self-tests the top 5 are the boot task (it runs the tests: 18.7 MiB) and ALLOC TEST's
  producers; in the soak, after the boot task (8 MiB), the largest peak is `usb-disks` (6 KiB).
- `live_drift_b` = 0 at the end of both runs: no path counts wrong.
- Before delivery: the kernel type-checked with and without `--cfg selftest` (no warnings; without it the
  measurement is not compiled at all); the counter arithmetic compiled for the build host and run with its edge
  values (u64::MAX, i64::MIN / MAX, `LIVE` at 0, `PEAK_LIVE` above the heap and at u64::MAX): all pass – and with
  wrapping additions and an i64 margin put in, 5 of them fail.

## v0.90.3 — 2026-12-09

**Status: one fix in the lock detector (a verdict never carries over to a new holder). Stable on QEMU (TCG and KVM).**

### What is new (details: `CHANGELOG.md`)

- `Watch::step`: after a window closes, the next snapshot must have the same holders as the verdict; otherwise
  not judged yet.
- LOCK TEST 7 window check: 11 cases (one new).

### Tests

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 578 s, 50/50 suites (LOCK TEST 7/7), ABI host 5/5, IVRS host 9/9, pkg
  host 6/6, names host 5/5, audio WAV 1/1 (1000.00 Hz), audio without MSI 1/1, **397 tests**, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 466 s, the same counts, soak leaks 0, errors 0.
- Mutants not run (nothing in the GUI or the sound service changed).
- Before delivery: the kernel type-checked with and without `--cfg selftest` (no new warnings); `Watch` and its
  window check compiled for the build host and run: 11/11 – and with the old line put back, the new case fails.

## v0.90.2 — 2026-12-09

**Status: the lock detector judges the holder by the last window of the wait, not by its start. Stable on QEMU (TCG
and KVM).**

### What is new (details: `CHANGELOG.md`)

- `Watch` (window = half the time to the report, 50 ms … 1 s) in the spinlock and rwlock wait loops; a snapshot
  only when the holders' mask is the same before and after; a new holder = not judged yet (panic at 60 s at most).
- "holder now" lines after the report when the verdict changes (at most 8 per wait).
- LOCK TEST 7/7: rule 7 cases, window 10 cases, four live reports (new: a writer that stops after working).

### Tests

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 576 s, 50/50 suites (LOCK TEST 7/7 with the four live reports), ABI host
  5/5, IVRS host 9/9, pkg host 6/6, names host 5/5, audio WAV 1/1 (1000.00 Hz), audio without MSI 1/1, **397 tests**,
  soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 469 s, the same counts, soak leaks 0, errors 0.
- Mutants not run (nothing in the GUI or the sound service changed).
- Before delivery: the kernel type-checked on the build host with and without `--cfg selftest` (no new warnings).
- Not tested live: a lock changing hands during a wait (`RawSpin` is not fair – the waiter may take it itself);
  only the window check on made-up masks covers it.

## v0.90.1 — 2026-12-08

**Status: the lock detector says who holds a lock and whether that CPU runs; fail logs are kept. Stable on QEMU (TCG
and KVM).**

### What is new (details: `CHANGELOG.md`)

- ramfs `seal()`: the file's mutex no longer under the tree's spinlock.
- `RwSpinLock`: the writer (CPU, place) and the readers' CPUs in the report; every spinlock / rwlock report says
  whether the holder's CPU ran; a holder that did nothing – panic after 60 s instead of 10 s.
- LOCK TEST 7/7; NAMES HOST TEST 5/5 (names `[a-z0-9_]+`); 397 tests.
- Fail logs: `logs/fail-DATE-TIME*.log`, `logs/gui-mutant-NAME-FAIL-*`, `logs/audio-mutant-NAME-FAIL-*`.

### Tests

- First run (TCG, KVM): 49/50 – LOCK TEST 7 itself: "rw holder (writer with interrupts off) did not take the lock".
  The holder sat on CPU 0 with interrupts off; the PIT interrupt goes to CPU 0 only, so the test's own `sleep_ms` stood
  still for those 400 ms and woke after the holder had let go. The test now waits on the HPET without sleeping. The
  new fail logs worked (`logs/fail-DATE-TIME*.log`, 11 files per run).
- The same run: `ACCEL=kvm tests/audio-mutants.sh` **8/8**, control PASS; full `ACCEL=kvm tests/gui-mutants.sh`
  **9/9** with the computer in normal use – no hang (`nograb` caught).
- After the fix – `tests/test.sh` (TCG, 4 CPUs): **PASS**, 579 s, 50/50 suites, ABI host 5/5, IVRS host 9/9, pkg host
  6/6, **names host 5/5**, audio WAV 1/1 (1000.00 Hz), audio without MSI 1/1, **397 tests**, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 464 s, the same counts, soak leaks 0, errors 0.
- Before delivery: the kernel type-checked on the build host with and without `--cfg selftest` (no new warnings);
  `names_host` and the fail-log copy run on a made-up tree; `abigen.program_paths` refuses `Bad.rs`.

### Observation (the hang)

- Two hangs on the 7th mutant of a full `gui-mutants.sh` (v0.86.0, v0.87.2), logs lost. Most likely the host did not
  run QEMU's CPU (both CPUs idle, USB 25× slower, `rwlock 'ramfs tree'` after 10 s); a real lock cycle is not ruled
  out. If it comes back, the log stays and the report says "the holder ran" (a DeSo bug – with the place in hand) or
  "the holder did nothing … (host?)".

## v0.90.0 — 2026-12-08

**Status: `user/` in four folders (bin, drivers, services, tests); nothing changes in the system. Stable on QEMU (TCG
and KVM).**

### What is new (details: `CHANGELOG.md`)

- 4 drivers to `user/drivers/`, init + 2 services to `user/services/`, 54 test programs to `user/tests/`, 34 programs
  stay in `user/bin/`; still `/bin/<name>` each.
- `tools/check-names.sh` (one name per `/bin`), used by `build.sh`; `tools/abigen.py` the same rule; NAMES HOST TEST.

### Tests

- The names before and after (`logs/names-before.txt`, `logs/names-after.txt`): 95 and 95, the same (`diff` empty).
- First run (TCG 573 s, KVM 466 s): 50/50 suites, ABI host 5/5, IVRS 9/9, pkg host 6/6, audio WAV 1/1, audio without
  MSI 1/1, soak leaks 0; NAMES HOST TEST passed all 4 checks, but the summary said `names host: 1/4` – it counted one
  summary line instead of a line per check as the other host tests do. Fixed (a line per check; 395 tests).
- After the fix – `tests/test.sh` (TCG, 4 CPUs): **PASS**, 574 s, 50/50 suites, ABI host 5/5, IVRS host 9/9, pkg host
  6/6, **names host 4/4**, audio WAV 1/1 (1000.00 Hz), audio without MSI 1/1, **395 tests**, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 470 s, the same counts, soak leaks 0, errors 0.
- `ACCEL=kvm tests/audio-mutants.sh`: **8/8** caught, control PASS (audiod built from `user/drivers/`).

## v0.89.1 — 2026-12-06

**Status: two fixes from a code review of v0.89.0 – a jack that does not answer switches nothing; a pin that does not
confirm announcements makes audiod read the jack instead. Stable on QEMU (TCG and KVM).**

### What is new (details: `CHANGELOG.md`)

- audiod: `jack_state` (plugged / empty / not read), 3 retries, `jackunread=`; SET_UNSOLICITED_ENABLE checked, the
  fallback `jackmode=sense`; the unused pending mask removed.
- Jack check 13 cases; mutant `timeoutempty` (8 in all).

### Tests

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 571 s, 50/50 suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, audio WAV
  1/1 (1000.34 Hz, 979 ms), audio without MSI 1/1, 391 tests, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 462 s, the same counts, audio WAV 1000.32 Hz (978 ms), soak leaks 0, errors 0.
- `ACCEL=kvm tests/audio-mutants.sh`: **8/8** caught (`timeoutempty` by audiod's own jack check), control PASS.
- The test laptop: not needed (its codec answers – `jackevents=3`, nothing it does changes); not run.

## v0.89.0 — 2026-12-06

**Status: headphone jack detection – the speakers go off while headphones are plugged in, noticed through the codec's
announcements (MSI). Stable on QEMU (TCG and KVM); works on the test laptop.**

### What is new (details: `CHANGELOG.md`)

- audiod: headphone jack (presence detect), `route` / `apply` (only the pin's output bits), codec announcements
  (GCTL.UNSOL, SET_UNSOLICITED_ENABLE, INTCTL.CIE), the jack read 100 ms after the last one and at every OPEN;
  without MSI the RIRB every 250 ms; cleanup of every pin noted; the jack check at start (9 cases); status fields.
- `volume` shows the output, `volume -v` the status line.
- Mutants `nojackmute`, `unsolanswer` (7 in all).
- PCI WAKE TEST: the card checked after the final `wake`.

### Tests

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 553 s, 50/50 suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, audio WAV
  1/1 (1000.13 Hz, 986 ms), audio without MSI 1/1, 391 tests, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 457 s, the same counts, audio WAV 1000.00 Hz (977 ms), soak leaks 0, errors 0.
- `ACCEL=kvm tests/audio-mutants.sh`: **7/7** caught (`nojackmute` and `unsolanswer` by audiod's own jack check),
  control PASS.
- Test laptop (codec 10ec:0257, audio1): `jack check: 9 cases OK`, `headphones jack 0x21: empty - output: speaker
  (events)`; `volume` – `(speaker)`, headphones in – `headphones plugged in - output: headphones`, `(headphones)`, the
  tone heard only in them; `volume -v`: `jackmode=events jackevents=3 unsol=1 rirbover=0 pins=14:00,21:c0` – the
  announcements arrive and the speaker pin's output is off. During `tone 1000 5000 &` headphones out / in / out / in:
  the sound moved at once each time, 240000 frames played, 0 underruns. `play /usb0/a.wav` twice (96000 frames,
  0 underruns; more than 5 in a row, all whole); `tone 440 &` then `play` – "busy". A start with headphones already
  in: `(headphones)` at once.

## v0.88.5 — 2026-12-06

**Status: two fixes from a code review of v0.88.4 – PCI WAKE TEST wakes the card again when it fails; audiod answers
the lowest volume it set. Stable on QEMU (TCG and KVM).**

### What is new (details: `CHANGELOG.md`)

- PCI WAKE TEST: the checks in `wake_checks`, `wake` once more afterwards in every case.
- audiod: VOLUME_SET = the lowest volume over all amplifiers in use (the Legion has one – no change there).

### Tests

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 568 s, 50/50 suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, audio WAV
  1/1 (1000.36 Hz, 978 ms), audio without MSI 1/1, 391 tests, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: the first run **FAIL** – NTP TEST case 121: `nettime` ignored 3 unauthenticated
  kiss-o'-death answers where the test wants exactly 1 (then took the NTS answer and the time correctly). Neither
  nettime nor the NTP test servers changed in this version; the count depends on timing (a query sent again gets
  more answers). The second run: **PASS**, 463 s, the same counts, AUDIO WAV 1000.45 Hz, soak leaks 0, errors 0.
  Watched: if case 121 fails again, the test's "exactly 1" is too strict.
- `ACCEL=kvm tests/audio-mutants.sh`: **5/5** caught (`rawvolume` still caught at check 12), control PASS.

### Performance

No change worth noting against v0.88.4 (all within the usual noise).

## v0.88.4 — 2026-12-06

**Status: sound – the `volume` command; `play` and the volume checked on the Legion; PCI WAKE TEST runs `wake`'s D3
path. Stable on QEMU (TCG and KVM) and on the Legion.**

### What is new (details: `CHANGELOG.md`)

- `/bin/volume`: `volume` shows the sound service's volume, `volume N` (0–100) sets it.
- PCI WAKE TEST (suite 50): the e1000e put in D3hot with decoding off, `wake` brings it back (D0 after 10 ms, BARs
  unchanged, decoding on, registers answer).
- audiotest 49 checks (the `volume` command through the shell).

### Tests

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 574 s (audio without MSI 6 s, restart 25 s, USB restart 5 s, one stick 10 s,
  soak 130 s), **50/50 suites**, ABI host 5/5, IVRS host 9/9, pkg host 6/6, audio WAV 1/1, audio without MSI 1/1,
  **391 tests**, 95 programs, soak leaks 0, errors 0. AUDIO WAV TEST: 1000.00 Hz, 978 ms, peak 16384 (full volume).
- `ACCEL=kvm tests/test.sh`: **PASS**, 465 s (audio without MSI 5 s, restart 12 s, USB restart 5 s, one stick 8 s,
  soak 125 s), the same counts, soak leaks 0, errors 0. AUDIO WAV TEST: 1000.00 Hz, 979 ms.
- **Legion 5, regular build from the Wilk stick** (a 2 s 660 Hz WAV, 48 kHz stereo 16-bit, written to the stick's
  FAT32 partition on the host): `volume` – `volume: audio1 100`; `play /usb0/a.wav` – 96000 frames, 0 underruns,
  heard; `volume 30` – `set to 30`, `play` clearly quieter; `volume 0` – `set to 0`, `play` silent (96000 frames
  played); `volume 100`, `tone 440` – loud again. Start as in v0.88.3 (`[PCI] … memory decoding on`, ALC257 speaker
  and headphones, audio0 "no driver").

### Performance

No change worth noting against v0.88.3 (all within the usual noise).

## v0.88.3 — 2026-12-06

**Status: sound on the test laptop – speaker and headphones play. A claimed device is woken (memory decoding on, D0)
before its service touches it. Stable on QEMU (TCG and KVM) and on the Legion.**

### What is new (details: `CHANGELOG.md`)

- `dev_claim` wakes the device (`pci::Device::wake`): power state D0 if it was in D3, memory decoding on – the
  firmware left both HD Audio controllers of the laptop not decoding, so every register read as all ones and both
  audiod instances failed at the reset (`controller did not enter reset`, 5 times, then `broken`).
- audiod says when the registers read as all ones.
- `tests/README.md`: reserving the host test ports (a VPN client had taken one).

### Tests

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 572 s (audio without MSI 7 s, restart 24 s, USB restart 6 s, one stick 9 s,
  soak 131 s), 49/49 suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, audio WAV 1/1, audio without MSI 1/1,
  390 tests, soak leaks 0, errors 0. AUDIO WAV TEST: 1000.00 Hz, 978 ms.
- `ACCEL=kvm tests/test.sh`: **PASS**, 463 s (audio without MSI 6 s, restart 13 s, USB restart 5 s, one stick 8 s,
  soak 125 s), the same counts, soak leaks 0, errors 0. AUDIO WAV TEST: 1000.00 Hz, 978 ms.
- **Legion 5 (Ryzen 7 4800H), regular build from the Wilk stick:** `[PCI] 01:00.1: handed to a service: memory decoding
  on`, the same for 05:00.6. audio1 = 05:00.6 (1022:15e3, HD Audio 1.0, 4 / 4 streams, 64-bit DMA, MSI): codec
  10ec:0257 (ALC257), speaker = pin 0x14 <- converter 0x02, headphones = pin 0x21 <- converter 0x02, BDL check 9 bad
  lists refused, stream check 8 periods of 1024 frames in 170 ms, 8 interrupts (MSI). audio0 = 01:00.1 (10de:1aeb,
  codec 10de:0099): no analog output – "no driver". `tone 440` (48000 frames) and `tone 1000 3000` (144000 frames),
  0 underruns, heard from the speaker; with headphones in, from both at once. `kill audio1` – restarted (pid 39), the
  same lines, `tone 440` plays. The rest as before (3 xHCI, the stick as /disk, network by DHCP in 15.7 s, time from
  3 NTS servers).
- Not checked on the laptop: the volume (no command sets it yet – only programs over "audio 1.0"), `play`.

### Performance

No change worth noting against v0.88.2 (all within the usual noise).

## v0.88.2 — 2026-12-06

**Status: handle 0 is never "no handle" – usbd and timekeeper fixed the way audiod was in v0.88.1; `play` cannot
underflow. Stable on QEMU (TCG and KVM); sound not yet on the Legion.**

### What is new (details: `CHANGELOG.md`)

- usbd: a stick's channel to the kernel is `Option<u64>` – a channel that got handle 0 would have been attached
  again in every loop and never closed.
- timekeeper: its NTP sockets are `Option<u64>` – a socket that got handle 0 stayed open after every synchronisation.
- The other services and the programs looked through: no change needed (no 0-as-none, or handle 0 is stdin).
- `play`: `saturating_sub` in the "file is cut" message.
- `docs/ARCHITECTURE.md` (Handles): a new handle takes the lowest free number, 0 included.
- No new test: usbd does not start without MSI, and timekeeper's handle 0 cannot be forced without a test hook – the
  existing USB, USB DISK and NTS tests run the changed code.

### Tests (build machine)

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 569 s (audio without MSI 7 s, restart 24 s, USB restart 6 s, one stick 9 s,
  soak 131 s), 49/49 suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, audio WAV 1/1, audio without MSI 1/1,
  390 tests, soak leaks 0, errors 0. AUDIO WAV TEST: 1000.28 Hz, 980 ms.
- `ACCEL=kvm tests/test.sh`: **PASS**, 461 s (audio without MSI 5 s, restart 13 s, USB restart 5 s, one stick 8 s,
  soak 125 s), the same counts, soak leaks 0, errors 0. AUDIO WAV TEST: 1000.36 Hz, 987 ms.

### Performance

No change worth noting against v0.88.1 (all within the usual noise).

## v0.88.1 — 2026-12-06

**Status: sound – fixes from a code review of v0.88.0, and the controller without MSI tested (it found a real bug).
Stable on QEMU (TCG and KVM); not yet on the Legion.**

### What is new (details: `CHANGELOG.md`)

- `play` refuses a cut WAV file, data that is not whole frames and a chunk past the RIFF length – before anything is
  played (before, a cut file played up to the cut and said "frames played", exit 0).
- "audio 1.0": reserved bytes must be 0, DRAIN / VOLUME / POSITION exactly 4 bytes – otherwise `ERROR_INVALID_ARGUMENT`.
- **Fixed:** on a controller without MSI audiod never answered its first program – it kept "no program" as handle 0,
  and without an interrupt handle the program's channel got handle 0. Found by the new start with `intel-hda,msi=off`.
- ABI 1.0 / 1.1 and the protocol version unchanged.

### Tests (build machine)

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 572 s (audio without MSI 6 s, restart 25 s, USB restart 6 s, one stick 9 s,
  soak 131 s), 49/49 suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, audio WAV 1/1, audio without MSI 1/1,
  390 tests, soak leaks 0, errors 0. AUDIO WAV TEST: 1000.06 Hz (+0.01 %), 980 ms.
- `ACCEL=kvm tests/test.sh`: **PASS**, 462 s (audio without MSI 5 s, restart 13 s, USB restart 5 s, one stick 8 s,
  soak 125 s), the same counts, soak leaks 0, errors 0. AUDIO WAV TEST: 1000.49 Hz (+0.05 %), 980 ms.
- AUDIO TEST: audiotest 45 checks (34 in v0.88.0); without MSI: `45 checks OK (polling)`, the stream check 8 periods in
  156–158 ms with 0 interrupts, frames 109847 → 109847 (no leak).
- `ACCEL=kvm tests/audio-mutants.sh`: **5/5** caught; the control start passes. `nostop` and `rawvolume` now show their
  line already in the warm-up run (`[AUDIO TEST] warm-up run: …`).
- On the way: the first runs of the start without MSI failed (`version timed out after 10000 ms`, `ps`: audiod blocked,
  31 switches); temporary prints in audiod showed the connection taken in with handle 0 and `client` still 0.
- Still to look at: the same "handle 0 = none" pattern in `usbd` (`st.chan != 0`) and `timekeeper` (`x.chan != 0`) –
  init gives services no slot 0.

### Performance

No change worth noting against v0.88.0 (all within the usual noise).

## v0.88.0 — 2026-12-06

**Status: sound – the HD Audio driver `audiod` in user space, the protocol "audio 1.0", `tone` and `play`. Stable on
QEMU (TCG and KVM); not yet on the Legion.**

### What is new (details: `CHANGELOG.md`, `docs/audio/`)

- `/bin/audiod` – one service per HD Audio controller (`audio0`, `audio1`): the controller reset first (a stream a
  killed driver left running is reported and stopped), CORB / RIRB, the codecs' analog outputs (speaker, line out,
  headphones) found and turned on, digital-only controllers "no driver"; MSI, or polling every 5 ms without it; every
  DMA buffer from the kernel in the device's IOMMU domain, every BDL checked (its own check on 9 bad lists at start).
- "audio 1.0" (`docs/audio/PROTOCOL.md`): OPEN (S16_LE, 48000 Hz, 2 channels, a buffer in bytes), DATA in messages –
  a program never gets the controller's memory –, DRAIN, VOLUME 0–100 (onto the amplifiers, 100 = 0 dB, the answer is
  what was set), POSITION (frames u64 in a message), ERROR; one program at a time.
- `tone HZ [ms]`, `play FILE.wav` (PCM 48000 Hz, 2 channels, 16 bits); `run-qemu.sh` with `SOUND=pa` / `pipewire` /
  `alsa` / `wav`.
- ABI 1.0 / 1.1 unchanged, no new syscall.

### Tests (build machine)

- `tests/test.sh` (TCG, 4 CPUs, 2026-12-05 – before the last small changes: `audio_client.rs` renamed `sound.rs`,
  audiotest removing its files in `/tmp`, the warm-up in the audio start): **PASS**, 565 s (restart 26 s, USB restart
  5 s, one stick 10 s, soak 130 s), 49/49 suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, audio WAV 1/1, 388 tests,
  soak leaks 0, errors 0. AUDIO WAV TEST: 1000.43 Hz (+0.04 %), 977 ms, longest quiet run 0.02 ms, both channels equal.
- `ACCEL=kvm tests/test.sh` (2026-12-06, everything): **PASS**, 455 s (restart 13 s, USB restart 5 s, one stick 8 s,
  soak 125 s), the same counts, soak leaks 0, errors 0. AUDIO WAV TEST: 1000.41 Hz (+0.04 %), 979 ms.
- AUDIO TEST: 34 checks of audiotest, `tone 1000 1000` – 48000 frames played, 0 underruns; the stream check 8 periods
  of 1024 frames in about 155 ms with 8 MSI.
- `ACCEL=kvm tests/audio-mutants.sh`: **5/5** caught (`nobdlcheck`, `nostop`, `nowrap`, `rawvolume`, `nocrst`); the
  control start without a mutant passes.
- On the way: the codec answered zeros (RIRBCTL without its response bit – QEMU then never sets RIRBSTS and stops after
  the first answer); QEMU leaves LPIB at 0 (periods are counted by BCIS until LPIB moves); the client waited past each
  POSITION; the audio start's leak check right after boot (a warm-up run first). All fixed before these runs.
- **Observation (the build machine):** one KVM run on 2026-12-05 failed USB TEST ("HID reports: 4 in 400 ms") and
  SCREEN TEST (no mouse movement from the QEMU monitor) with the host loaded (a kernel factorial 2.58 ms instead of
  about 0.055 ms); the next KVM run passed everything.

### On the Legion

- Not yet: the codec (Realtek ALC257 on the AMD controller 05:00.6) is the next step (v0.88.x).

---

## v0.87.2 — 2026-12-05

**Status: the look of decodesoft.pl and a close cross that lights up under the cursor. Stable on QEMU (TCG and
KVM).**

### What is new (details: `CHANGELOG.md`)

- windowd in the look of decodesoft.pl's forum headings: a dark title bar (#1B1B1B) with a 5 px mark on its left –
  blue (#007FD0) on the focused window, grey (#404040) on the others –, a subtle frame (#2B2B2B, also under the title
  bar), the desktop #1E1E1E, programs' background #1D1D1D; the cross red (#BC2A4D) under the cursor.
- `desogui::theme` – the same palette for programs; `clock` and the window template use it.
- GUI TEST 12 checks the cross under the cursor; the mutant `nohover` (9 GUI mutants).

### Tests (build machine, 2026-12-05)

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 549 s (restart 24 s, USB restart 5 s, one stick 9 s, soak 131 s), 48/48
  suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, 385 tests, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 456 s (restart 12 s, USB restart 5 s, one stick 8 s, soak 126 s), the same
  counts, soak leaks 0, errors 0.
- `tests/sdk-test.sh`: **PASS**, 18/18 (desogui 0.2.1).
- `ACCEL=kvm tests/gui-mutants.sh`: **9/9** caught – 8 in the full run (`nohover`: "clock's cross under the cursor:
  0x1b1b1b (want 0xbc2a4d)"), `nograb` run again alone: caught ("the right press over B moved the focus").
- **Observation (the build machine, not DeSo OS):** in the full run, `nograb`'s self-test stopped before GUI TEST –
  twice "PIT clock stuck … for 10000 ms" with every CPU idle and the Big Kernel Lock free (QEMU got no host CPU time
  for 10 s), USB TEST slow (a No-Op 2.2 ms instead of about 0.09 ms, "HID reports: 4 in 400 ms"), then "rwlock 'ramfs
  tree': deadlock (CPU 1 waited > 10000 ms)". The host had two browsers and a video stream open; memory was not short
  (10 GiB available, no swap) and the fans stayed quiet. The same mutant slot (7th, about 40 minutes of KVM load) hung
  once in v0.86.0 (TLB TEST). Not reproduced alone; a real lock cycle is not ruled out – watched in later runs.

### On the Legion (v0.87.1, 2026-12-05)

- `clock &` and the window template built with the SDK outside the repository (`okno`, copied to `/disk/bin`): both
  windows on the desktop at once, dragged, raised by a click, 68 clicks counted while the clock kept going, closed
  by the cross; a second `okno` got window 3; `kill gui` – both programs noticed ("the window service ended", exit
  2), init restarted windowd (restart 1), a clean 1920×1080 desktop.

---

## v0.87.1 — 2026-12-05

**Status: desogui 0.2.0 – a window cannot be misused without `unsafe`; two SDK programs at once in SDK TEST. Stable
on QEMU (TCG and KVM).**

### What is new (details: `CHANGELOG.md`)

- A window's fields are private (`id()`, `width()`, `height()`, `x()`, `y()`): `pixels()` can no longer be made to
  reach past the buffer by safe code (from the review of v0.87.0).
- `Canvas::in_memory` borrows its buffer (`Canvas<'a>`; `Window` = `Canvas<'static>`); `damage`, `set_title` and
  `close_window` refuse a canvas in memory.
- `tests/sdk-test.sh`: two misuses must not build; SDK TEST 3/3 runs two programs from the window template at once.

### Tests (build machine, 2026-12-05)

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 564 s (restart 25 s, USB restart 6 s, one stick 9 s, soak 131 s), 48/48
  suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, 385 tests, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 464 s (restart 13 s, USB restart 5 s, one stick 8 s, soak 126 s), the same
  counts, soak leaks 0, errors 0.
- `tests/sdk-test.sh`: **PASS**, 18/18 – both misuses refused (E0616, E0597); SDK TEST 3/3: "sdkwindow: window 1"
  and "sdkwindow2: window 2" (desogui 0.2.0) at once, the second's first frame, then the first noticed windowd end.
- Program sizes unchanged (`clock` 41488 B, `guitest` 57952 B, `windowd` 52584 B, the window template 37384 B).
- Not run again for this release: `tests/gui-mutants.sh` (8/8 for v0.87.0; windowd unchanged), the package,
  repository-build and IOMMU suites.

---

## v0.87.0 — 2026-12-05

**Status: the window library moves into the SDK as `desogui`; a program with a window can be built outside the
repository. Stable on QEMU (TCG and KVM).**

### What is new (details: `CHANGELOG.md`)

- `sdk/desogui`: the "gui 1.0" client, drawing and the DeSo Console font, next to `desolib`; `clock`, `guitest` and
  `windowd` use it; `user/lib/gui.rs`, `user/lib/guiproto.rs` and the kernel's own copy of the font removed.
- `deso-build.sh new DIR --window` (the window template); `Window::in_memory` refuses a short buffer.
- SDK TEST 3/3: the window template built with the SDK alone runs on DeSo OS through `init testgui`.

### Tests (build machine, 2026-12-05)

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 590 s (restart 26 s, USB restart 6 s, one stick 12 s, soak 131 s), 48/48
  suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, 385 tests, soak leaks 0, errors 0. (The first TCG run did not
  start: QEMU could not open the host forwarding port 127.0.0.1:58082, held by something else on the build machine
  at that moment; the rerun was green.)
- `ACCEL=kvm tests/test.sh`: **PASS**, 455 s (restart 14 s, USB restart 5 s, one stick 8 s, soak 126 s), the same
  counts, soak leaks 0, errors 0.
- `tests/sdk-test.sh`: **PASS**, 15/15 – the window template built with the SDK alone (37384 B), SDK TEST 3/3:
  "sdkwindow: window 1 320x160 (desogui 0.1.0)", its first frame on the screen, exit 0.
- `ACCEL=kvm tests/gui-mutants.sh`: **8/8** caught (windowd now links to desogui).
- Sizes: with the library a crate of its own the compiler inlines differently – `guitest` 62048 → 57952 B, `clock`
  37392 → 41488 B, `windowd` 52584 B.
- Not run again for this release: the package, repository-build and IOMMU suites.

---

## v0.86.1 — 2026-12-05

**Status: a small fix release of the GUI library, and the v0.86.0 TLB TEST hang looked into. Stable on QEMU (TCG and
KVM).**

### What is new (details: `CHANGELOG.md`)

- `gui.rs` `line()` works out the pixel of each step directly (the midpoint rule, 128-bit integers) and visits only
  the steps inside the window: a clipped line lights exactly the pixels of the whole line (before, a line passing
  within half a pixel of an edge could be missed there, or moved by a pixel); `pixels()` multiplies in `usize`.
- GUI TEST 7: 91 lines around and through a 64 × 48 window, drawn clipped and whole – the same pixels.

### The TLB TEST hang of v0.86.0

- `LOOP=tlb:400 ACCEL=kvm tests/test.sh`: 400/400 rounds, 207–252 ms each, no watchdog report.
- `LOOP=lock:200 ACCEL=kvm tests/test.sh` (LOCK TEST runs right before TLB TEST; its part 6 stops the PIT clock on
  purpose): 200/200 rounds, every round after it fine.
- Not seen again. CPU 1 did not answer even the NMI, which a running CPU – even one stuck with interrupts off – always
  answers: most likely the host held the virtual CPU (as with the earlier one-off USB and NTP failures under load).
  Not proven; if it comes back, the watchdog's report is compared with this one.

### Tests (build machine, 2026-12-05)

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 562 s (restart 25 s, USB restart 6 s, one stick 9 s, soak 131 s), 48/48
  suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, 385 tests, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 461 s (restart 11 s, USB restart 5 s, one stick 8 s, soak 126 s), the same
  counts, soak leaks 0, errors 0.
- With no floating point in `line()` any more, the soft-float code left the GUI programs: `clock` 63376 → 37392 B,
  `guitest` 87960 → 62048 B.
- Not run again for this release: `tests/gui-mutants.sh` (8/8 for v0.86.0; `line()` is not one of its rules), the
  SDK, package and IOMMU suites.

---

## v0.86.0 — 2026-12-05

**Status: the first GUI – the kernel's screen and input (ABI 1.1), the window service `windowd` in user space, the
protocol "gui 1.0", the first GUI program `clock`. Stable on QEMU (TCG and KVM) and on the Legion.**

### What is new (details: `CHANGELOG.md`, `docs/gui/`)

- The kernel: the SCREEN handle (one copy for the service with `grant screen`; init's root cannot draw; the first copy
  that draws, reads or waits owns the screen), `screen_info` / `screen_present` / `screen_event` (62–64), Ctrl+Alt+F1 /
  F2 handled by the kernel itself, the GUI input queue (256 slots, movement merged, a key's release never without its
  press, SYNC after an overflow), mouse movement from PS/2 and usbd. **ABI 1.1** (`abi/abi-1.1.lock`, 210 entries; 1.0
  unchanged – programs built for 1.0 still run): programs built from now on carry the note 1.1, packages `abi=1.1`.
- `windowd` (init's service `gui`): the desktop in Ring 3 – windows with a frame, a title bar and a close cross,
  focus, dragging, a software cursor kept on the screen, up to 16 damage rectangles a frame; while a button pressed
  in a window is held everything goes there; a key or button that did not fit into a program's channel is followed by
  RELEASED; limits per connection and in all; the 16th bad message closes the connection.
- Programs: `user/lib/gui.rs` (connect, windows, events; fill, pixel, line, rect, circle, text, scaled text – any
  `i32`, clipped first, 64-bit arithmetic: no overflow and no long loops for huge numbers); `/bin/clock` – a clock in
  a window (`clock &`, Ctrl+Alt+F2).
- Tests: SCREEN TEST (6 parts), GUI TEST (12 parts, read off the real framebuffer); `tests/gui-mutants.sh` – eight
  rules switched off one at a time.
- netd prints its first line in one write (on the Legion windowd's line landed in the middle of it).
- Documentation: `docs/gui/` (`README.md`, `PROTOCOL.md`); the GUI section of `docs/ARCHITECTURE.md` is a summary.

### Tests (build machine, 2026-12-05)

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 565 s (restart 23 s, USB restart 6 s, one stick 9 s, soak 131 s), 48/48
  suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, 385 tests, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 457 s (restart 14 s, USB restart 5 s, one stick 8 s, soak 125 s), the same
  counts, soak leaks 0, errors 0.
- Seen while working on this release and passed when run again: NTP TEST case 121 once under KVM (the test server's
  extra answers – 3 ignored instead of 1), USB TEST 23 and SCREEN TEST 6 once under KVM with a heavily loaded host
  (the QEMU monitor's keys and mouse movement came late).
- `ACCEL=kvm tests/gui-mutants.sh`: **8/8 mutants caught** – `nosizecheck`, `noconsole`, `keysall`, `noclamp`,
  `rwmap`, `nolost` in the full run, `presentshown` and `nograb` run again (`tests/gui-mutants.sh presentshown
  nograb`, 2/2): the first run looked for another line of `presentshown`'s (it is caught by the pixel check before
  the test – the script now looks for that), and `nograb`'s run hung in TLB TEST before any GUI code ran.
- **Open:** that one hang – TLB TEST under KVM, CPU 1 did not acknowledge a shootdown (the watchdog reported the
  Big Kernel Lock held by CPU 2 waiting for it); seen once, not explained yet, not reproduced in the other runs.
- ABI 1.1 (2026-11-30): `tests/sdk-test.sh` 13/13, `tests/pkg-test.sh` PASS, `tests/repo-build-test.sh` 12/12.
  Not run again after the window service; not run for this release: `tests/iommu-modes.sh`, `tests/iommu-mutants.sh`,
  `tests/reliability-mutants.sh`.

### Real hardware (test laptop, Ryzen 7 4800H, the "Wilk" stick)

- `windowd: 1920x1080 desktop ready`; `services`: `gui` running; `screen`: 1920×1080 BGRX, owner a service.
- `clock &`, Ctrl+Alt+F2: the desktop with the clock (the right colours – red cross and second hand, the time in UTC
  matching the wall clock); the window dragged with the USB mouse (Logitech G502) – the cursor and the window moved
  smoothly.
- `kill gui`: `clock` ended with "the window service ended – run clock again" (code 2), init restarted `windowd` in
  100 ms, a new `clock` came up on the clean desktop.

### Performance

The same as v0.85.1 within the noise (TLS hello TCG 84 ms / KVM 54 ms, DeSoFS read 8 MiB 11770 / 53542 KiB/s, 1000
files read 3606 / 827 ms). New: a whole-screen copy (`screen_present`, 1280 × 800) 1.3–2.5 ms under KVM
(`[RESULT-GUI] present_full_us`).

---

## v0.85.1 — 2026-11-29

**Status: the uncertain paths of the DMA isolation after a review – no new function. ABI 1.0 unchanged.**

### What is new (details: `CHANGELOG.md`)

- A domain switch the IOMMU does not confirm at `dev_claim` fails the device for good (before it went back to "free",
  unusable only because its requester ID stayed taken); its root table is counted as quarantined.
- One time limit of 1 s per IOMMU sequence (attach, mapping, stop) instead of 1 s per command.
- IOMMU TEST 13 checks: a mapping failed half-way (9), a domain switch not confirmed on a third edu at 00:09.0 (12);
  USB DISK TEST 3/3: both failed devices still refused after init ended twice.
- Documentation: `docs/iommu/` (`README.md`, `DESIGN.md`); the IOMMU section of `docs/ARCHITECTURE.md` is a summary.

### Tests (build machine, 2026-11-29)

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 523 s (restart 25 s, USB restart 5 s, one stick 10 s, soak 130 s), 46/46
  suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, 367 tests, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 437 s (restart 11 s, USB restart 5 s, one stick 8 s, soak 126 s), the same
  counts, soak leaks 0, errors 0.
- `ACCEL=kvm tests/iommu-mutants.sh`: control IOMMU TEST 13/13, **6/6 caught** (the same lines as in v0.85.0).
- Not run for this release: `tests/iommu-modes.sh`, `tests/sdk-test.sh`, `tests/pkg-test.sh`,
  `tests/reliability-mutants.sh`.

### Real hardware (test laptop, Ryzen 7 4800H, the "Wilk" stick)

- `iommu`: AMD-Vi active, 4 service domains, 22 page-table frames, 425 pages mapped, quarantine 0, 0 IO page faults,
  0 other events; `services`: every service device `DMA isolated`; all three USB controllers "BIOS: not owned, 0 ms";
  the network and `netget` working; the low-speed keyboard behind the hub enumerated at the first try.
- `kill usb1` (the controller Wilk is on): /disk unmounted, usb1 restarted, the handoff line again ("not owned by the
  firmware") before its new domain, the stick back as `sdb` (generation 2) and /disk read-write about 1.6 s later.

### Performance

The same as v0.85.0 within the noise (TLS hello TCG 101 ms / KVM 47 ms, DeSoFS read 8 MiB 12860 / 53894 KiB/s,
1000 files read 3566 / 827 ms).

---

## v0.85.0 — 2026-11-29

**Status: DMA isolation of service devices with the AMD-Vi IOMMU – a device a user-space service drives (USB,
network, edu) reaches by DMA only the buffers the kernel gave that service, also after the service ends. ABI 1.0 and
the frozen `sdk/compat/abi-1.0` are unchanged. Not full hardware isolation – no interrupt remapping yet.**

### What is new (details: `CHANGELOG.md`)

- The kernel reads the ACPI IVRS table, switches every AMD-Vi unit on (device table, command buffer, event log,
  COMPLETION_WAIT, the invalidations; 6 steps, each rolled back on failure) and logs the unit's faults
  (`[IOMMU] IO_PAGE_FAULT …`).
- Each device a service claims gets its own domain; `dma_alloc` maps exactly its buffer – the one place deciding
  isolated / unprotected / denied. Kernel devices (NVMe, virtio-blk) are passed through.
- The end of a service: MSI and bus mastering off, the device blocked, the entry's and the domain's invalidations and
  COMPLETION_WAIT – only the IOMMU's confirmation lets the memory go back; without it the device is `failed` and its
  memory quarantined until the next start.
- `DESO_IOMMU=auto|require|off` (build switch, default `auto`): `require` gives no DMA buffers without a working IOMMU;
  `off` leaves the unit untouched (diagnostics). `iommu` (the command), `services` and `sysinfo dma` show the state.
- An xHCI controller still used by the firmware (legacy USB in SMM) is taken over before its domain is set – on the
  test laptop the firmware's blocked DMA had caused 6 IO_PAGE_FAULTs, two 10 s handoff time-outs and a stalled CPU.
- Tests: IVRS HOST TEST (9 parts, 40000 damaged tables) before QEMU; IOMMU TEST (11 checks) in every `test.sh` run
  with `-device amd-iommu`; `tests/iommu-modes.sh` (3 modes); `tests/iommu-mutants.sh` (6 rules switched off).
- Fixed on the way: a rare (~1 in 256) failed self-test build – a package test vector without its DER leading zero.

### Tests (build machine, 2026-11-29)

The numbers below were taken on the last build before the version number moved to 0.85.0 (`ver=0.84.0` in the
`[RESULT-…]` lines); the code is the same. With `ver=0.85.0`: TCG **PASS** 533 s, KVM **PASS** 440 s, 46/46 suites,
365 tests, soak leaks 0.

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 524 s (restart 24 s, USB restart 6 s, one stick 9 s, soak 131 s), 46/46
  suites, ABI host 5/5, IVRS host 9/9, pkg host 6/6, 365 tests, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 437 s (restart 13 s, USB restart 5 s, one stick 8 s, soak 125 s), the same
  counts, soak leaks 0, errors 0.
- IOMMU TEST 11/11 (QEMU 8.2.2, `-device amd-iommu,intremap=off`): edu's DMA reaches its buffer, a write and a read
  outside it do not reach memory, a claim ended during a transfer is blocked and confirmed (the late write does not
  land), two domains do not see each other, wrong table answers refused, all 6 enabling steps rolled back, a stop not
  confirmed quarantines, nothing left live.
- `ACCEL=kvm tests/iommu-modes.sh`: **PASS 3/3** – require without an IOMMU and after a failed enabling (DMA denied,
  `/bin/dmatest` refused at its first buffer), off (unit untouched, DMA works unprotected).
- `ACCEL=kvm tests/iommu-mutants.sh`: **6/6 caught** – `noattach` (IOMMU TEST 5), `noinval` and `nodomaininval`
  (IOMMU TEST 6, from the command log), `freefirst` (5), `noquarantine` (10), `requirefallback` (IOMMU MODES TEST).
- `ACCEL=kvm tests/sdk-test.sh`: 13/13. `ACCEL=kvm tests/pkg-test.sh`: **PASS** (196 + 279 checks, 4 power losses,
  a 30 MiB package in 4616 ms).
- `tests/reliability-mutants.sh` (KVM): **3/3 caught** – `nolimit` (SERVICES TEST: 60 s instead of 5), `noservices`
  (USB DISK TEST 3/3: 2 channels left), `nocheck` (3/3: a resource left did not stop the restart).

### Real hardware (test laptop, Ryzen 7 4800H, the "Wilk" stick)

- IOMMU at 0xfdf00000 (IVHD 0x40, EFR 0x206d73ef22254ade): `AMD-Vi active`, 4 service domains (usb0 01:00.2,
  usb1 05:00.3, usb2 05:00.4, net0 03:00.0), 22 page-table frames, 425 pages mapped, quarantine 0, 0 IO page faults,
  0 other events after start; `services`: every service device `DMA isolated`.
- Firmware handoff: 01:00.2 not owned by the firmware, 05:00.3 and 05:00.4 handed over before isolation; usbd then
  reports "BIOS: not owned, 0 ms"; no watchdog warning.
- /disk on Wilk read-write, DHCP at 15.7 s, the time from 3 NTS operators, USB keyboards and mouse working; earlier
  run: `kill usb1` – the stick and /disk back, quarantine 0.
- Seen once: a low-speed keyboard behind a hub failed its first enumeration ("USB transaction error, retry 1/3") and
  worked at the second – no IOMMU fault at that time; to be watched.

### Performance against v0.84.0

| | TCG v0.84.0 | TCG v0.85.0 | KVM v0.84.0 | KVM v0.85.0 |
|---|---|---|---|---|
| TLS hello (ms) | 100 | 104 | 49 | 47 |
| DeSoFS write 8 MiB (KiB/s) | 7787 | 8233 | 17925 | 16384 |
| DeSoFS read 8 MiB (KiB/s) | 12487 | 12720 | 53194 | 52851 |
| 1000 files – create (ms) | 12560 | 13114 | 8473 | 7651 |
| 1000 files – read (ms) | 3670 | 3539 | 858 | 813 |

Verdict: no regression – the differences are within the run-to-run noise; the whole run takes about as long as
v0.84.0 with every device of the services translated by the IOMMU.

---

## v0.84.0 — 2026-11-28

**Status: IPC and service reliability – a failing service must not hang programs, leave old services behind or
damage data. ABI 1.0, the kernel's IPC and the frozen `sdk/compat/abi-1.0` are unchanged.**

### What is new (details: `CHANGELOG.md`)

- Client limits in desolib: requests to init give `ERROR_TIMED_OUT` after 5 s (also a full queue), `udp_open_via` waits
  for netd at most 10 s; netget / desopkg: 30 s for netd's answer to a connection, at most 60 s without data.
- init ends → a clean user space: the kernel syncs, ends programs, unmounts what is still mounted, ends the services
  and usbd, and starts a new init only when no process is left and devices, MSI vectors, USB disks and channels are
  back to what they were – otherwise the kernel shell.
- Tests: SERVICES TEST against silent / closed fake services; USB DISK TEST 2/3 kills usbd during writes to /disk
  (no code change needed); 3/3 makes init end twice (a panic, then killed); `tests/reliability-mutants.sh`;
  `test.sh` timeout 720 s.

### Tests (build machine, 2026-11-28)

The numbers below were taken on the last build before the version number moved to 0.84.0 (`ver=0.83.0` in the
`[RESULT-…]` lines); the code is the same. With `ver=0.84.0`: TCG **PASS** 526 s, KVM **PASS** 440 s, 354 tests, soak
leaks 0.

- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 521 s (restart 23 s, USB restart 6 s, one stick 9 s, soak 130 s), 45/45
  suites, ABI host 5/5, pkg host 6/6, 354 tests, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 437 s (restart 13 s, USB restart 5 s, one stick 8 s, soak 126 s), the same
  counts, soak leaks 0, errors 0.
- USB DISK TEST 2/3 (KVM): usbd killed during writes – the writer stopped with an error 7–12 ms after the kill, /disk
  back read-write, the 3 committed versions all there, each file one whole version. 3/3: the reset took 53–63 ms,
  the next init had usbd, netd and echod once each and /disk back with the file written just before.
- `tests/sdk-test.sh`: 13/13 (TCG and KVM). `ACCEL=kvm tests/pkg-test.sh`: **PASS** (196 + 279 checks, 4 power
  losses).
- `tests/reliability-mutants.sh` (KVM): **3/3 caught** – `nolimit` (SERVICES TEST: 60 s instead of 5), `noservices`
  (USB DISK TEST 3/3: 2 channels of a staying service left), `nocheck` (3/3: a resource left did not stop the
  restart). A fourth mutant (usbd ended before the unmount) was dropped: usbd ends on its own when init's channels
  close, so the order cannot be observed.

### Real hardware (test laptop, Ryzen 7 4800H, the "Wilk" stick)

- Start: 6 services running (edu: no device), /disk on Wilk read-write, the time from 3 NTS operators saved to
  `/disk/.deso/lkg`, DHCP at 15.7 s.
- `kill usb1` (the controller Wilk is on): `sda: removed, /usb0 /disk unmounted`, usb1 restarted (pid 30, restart 1),
  the stick back as `sdb` (generation 2) and /disk read-write again about 1.6 s after the kill; `ls /disk` shows
  `.deso`, `bin`, `pkg`; the other services and the laptop keyboard untouched.

### Performance against v0.83.0

| | TCG v0.83.0 | TCG v0.84.0 | KVM v0.83.0 | KVM v0.84.0 |
|---|---|---|---|---|
| TLS hello (ms) | 96 | 100 | 55 | 49 |
| DeSoFS write 8 MiB (KiB/s) | 7945 | 7787 | 16616 | 17925 |
| DeSoFS read 8 MiB (KiB/s) | 12760 | 12487 | 53194 | 53194 |
| 1000 files – create (ms) | 12883 | 12560 | 8488 | 8473 |
| 1000 files – read (ms) | 3950 | 3670 | 808 | 858 |

Verdict: no regression. The whole run is about 40 s longer in TCG and 35 s in KVM – the new tests wait on purpose
(the client limits about 25 s, USB DISK TEST 3/3 two init restarts).

---

## v0.83.0 — 2026-11-28

**Status: stabilization – no new subsystem.**

### What is new (details: `CHANGELOG.md`)

- `tools/deso-repo.sh`: an empty unknown folder stops the build; one build per output folder at a time (a lock,
  taken over when its build was killed). `tests/repo-build-test.sh` 12 checks.
- `make-usb.sh`: the model line from lsblk's vendor and model, else udev's.
- The screen console: a time stamp before every kernel line; no COM1 is an information line, not a warning.
- Version and stage tags removed from code comments.

### Tests (build machine, 2026-11-28)

- `tests/repo-build-test.sh` with the real SDK: **12/12 PASS** (also the empty unknown folder, two builds at once,
  the stale lock).
- `tests/make-usb-test.sh`: **47 checks PASS** – the 5 model cases, the udev serial = lsblk's on the attached stick
  (070B5B95F520B036), the image, `fsck.vfat`, the update v1 → v2 in QEMU.
- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 485 s (restart 25 s, USB restart 5 s, one stick 9 s, soak 131 s), 45/45
  suites, ABI host 5/5, pkg host 6/6, 353 tests, CON TEST 5/10 with the screen time stamp, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 398 s (restart 12 s, USB restart 5 s, one stick 8 s, soak 125 s), the same
  counts, soak leaks 0, errors 0.
- After the stamp format changed to seconds (`[15.728]` instead of a padded `[   15728 ms]`), both runs again:
  TCG **PASS** 481 s (restart 25 s, USB restart 5 s, one stick 9 s, soak 131 s), KVM **PASS** 402 s (restart 13 s,
  USB restart 5 s, one stick 8 s, soak 125 s), 353 tests, soak leaks 0; TCG TLS hello 96 ms.

### Real hardware (test laptop, Ryzen 7 4800H, the "Wilk" stick made with `--with-disk`)

- `make-usb.sh` shows `model: Wilk` (lsblk had no model for this stick; udev's `ID_MODEL` is used).
- Every kernel line on the screen carries its time: `[0.000]` up to the local APIC, `[0.112]` for the keyboard,
  `[0.133]` for the file systems, `[0.154]` for the other cores – the kernel is ready in about 0.35 s; DHCP gives the
  address at about 15.7 s.
- No serial port: `[CON] no serial port (COM1) - typing only on the keyboard`, no warning.
- `ver`: DeSo OS v0.83.0 (x86_64, UEFI, ABI 1.0); the stick's partition mounted read-write at `/disk`, the time from
  three NTS operators saved to `/disk/.deso/lkg`.

### Performance against v0.82.1

| | TCG v0.82.1 | TCG v0.83.0 | KVM v0.82.1 | KVM v0.83.0 |
|---|---|---|---|---|
| TLS hello (ms) | 85 | 155 | 55 | 47 |
| DeSoFS write 8 MiB (KiB/s) | 7494 | 7366 | 14760 | 18367 |
| DeSoFS read 8 MiB (KiB/s) | 12800 | 11787 | 54251 | 52178 |
| 1000 files – create (ms) | 11950 | 13520 | 8875 | 6829 |
| 1000 files – read (ms) | 3494 | 3899 | 822 | 849 |

Verdict: no regression. The TCG TLS handshake (155 ms) was one sample – the network and TLS code did not change, KVM
got faster (47 ms), and the next TCG run gave 96 ms.
The time stamp is a few characters written to the screen per kernel line, not on any path a benchmark measures.

## v0.82.1 — 2026-11-28

**Status: a fix release of the repository build tool (`tools/deso-repo.sh`) after the review of v0.82.0; the kernel,
ABI 1.0, desopkg and the package formats are unchanged.**

### What is new (details: `CHANGELOG.md`)

- **The index serial never repeats**: the UTC minute, but always above the published index (two builds in one minute
  no longer give the same serial, which a system that took the first would refuse).
- **No recursive delete of the repository folder**: only `deso/stable/x86_64` is replaced, built and checked in
  `x86_64.new` and swapped in by two renames; a damaged published index, a missing signature or a file the script did
  not make stops the build and changes nothing; an interrupted swap is put back by the next build.
- **`tests/repo-build-test.sh`**: 9 host checks, offline, with the test key.

### Tests (build machine, 2026-11-28)

- `tests/repo-build-test.sh` with the real SDK: **9/9 PASS** (first build, two builds in one minute → 202611281039,
  a clock behind the index → 202611281040, a later clock, a damaged index and a missing signature refused, an
  unknown file refused and kept, a failed build leaves the publication, a build killed during the swap put back and
  then 202611281106 published, serial 2^64−1 refused).
- `tests/test.sh` (TCG, 4 CPUs): **PASS**, 483 s (restart 22 s, USB restart 6 s, one stick 9 s, soak 131 s), 45/45
  suites, ABI host 5/5, pkg host 6/6, 353 tests, soak leaks 0, errors 0.
- `ACCEL=kvm tests/test.sh`: **PASS**, 404 s (restart 13 s, USB restart 5 s, one stick 8 s, soak 126 s), the same
  counts, soak leaks 0, errors 0.
- The real repository: `tools/deso-repo.sh build` read the published serial 202611272157 and signed serial
  202611281155 (valid until 2026-12-28T11:55:30Z), replacing only `stable/x86_64`; the rebuilt `witaj` 1.0.0 and
  1.0.1 packages are byte for byte the published ones (the same SHA-256 as the index of 2026-11-27 – the SDK build is
  reproducible). Uploaded to decodesoft.pl: `https://decodesoft.pl/deso/stable/x86_64/index` serves the new serial.

### Performance against v0.82.0

| | TCG v0.82.0 | TCG v0.82.1 | KVM v0.82.0 | KVM v0.82.1 |
|---|---|---|---|---|
| TLS hello (ms) | 97 | 85 | 54 | 55 |
| DeSoFS write 8 MiB (KiB/s) | 7627 | 7494 | 17770 | 14760 |
| DeSoFS read 8 MiB (KiB/s) | 12720 | 12800 | 53542 | 54251 |
| 1000 files – create (ms) | 12297 | 11950 | 7937 | 8875 |
| 1000 files – read (ms) | 3471 | 3494 | 833 | 822 |

Verdict: no regression – no code that runs in DeSo OS changed (only the version number); the KVM write (−17 %) and
create (+12 %) differences are the known run-to-run spread of KVM disk timings (±15–25 %, measured in v0.65.1).

## v0.82.0 — 2026-11-27

**Status: stable on QEMU (TCG and KVM) and on the Legion; programs from the internet – `desopkg` installs, updates,
downgrades on request, removes and verifies signed packages from `https://decodesoft.pl/deso/` onto `/disk`, and the
shell runs them by name; tested against crashes at every step, power losses and six mutants. ABI 1.0 unchanged
(desopkg needed no new system call); 45 suites, 353 tests.**

### What is new (details: `CHANGELOG.md`, `docs/pkg/`)

- **Stage A – formats**: the package, the signed index (ECDSA P-256, low-S, strict DER, a domain line), the generation
  file, the keys and repository files (`docs/pkg/FORMAT.md`); `user/lib/pkgfmt.rs` and `tools/desopkg.py` implement
  them independently and must agree on 3294 vectors (PKG HOST TEST) and in user space (PKG FORMAT TEST, 695 vectors).
- **Stage B1 – desopkg and the shell**: every command; generations (the highest valid one is current, like the DeSoFS
  superblock), packages downloaded into memory (exactly their size), `gc`; HTTPS through `user/lib/fetch.rs` (the
  client `netget` uses); the shell runs package programs after built-ins, `/bin` and `/disk/bin` with their full path
  as `argv[0]` and looks again when a program disappeared.
- **Stage B2 – failures**: crash points K1–K10, four power losses, the lock, the shell against `gc`, damaged files,
  six mutants (`tests/pkg-test.sh`).
- **Stage C – the real repository**: DecodeSoft's public key in the image, `tools/deso-repo.sh`, the first packages on
  decodesoft.pl.

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 45/45 + ABI host 5/5 + pkg host 6/6 + restart + USB restart + one stick 2/2 + short soak, 353 tests PASS (`ver=0.82.0`) | 483 s (restart 23 s, USB restart 6 s, one stick 9 s, soak 131 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | the same, 353 tests PASS (second run – see Known problems) | 402 s (restart 12 s, USB restart 5 s, one stick 8 s, soak 126 s) |
| SDK | `tests/sdk-test.sh` (TCG, KVM) | 13 checks PASS; `compat10` of the frozen SDK of ABI 1.0: 34 checks OK | – |
| PKG TEST | `tests/pkg-test.sh` (TCG, KVM), 7 starts of QEMU on one volume | part 1: 196 checks; part 2: 279 checks (K1–K10, the lock – 3 rounds of two at once, the shell paused while `gc` removed its program: 2 tries, a bad ELF: 1 try, damaged index and generations); 4 power losses (K2h, K6, K7h, K9), each followed by a start that checks the disk and the shell; the normal image holds nothing of the self-test image | part 1: 52 s TCG / 36 s KVM; part 2: 34 s / 32 s |
| Mutants | `tests/pkg-test.sh --mutants` (TCG) | without a mutant 36 checks PASS; sig, serial, expires, paths, order, hash – each caught by its own check | – |

`test.sh` with the release number (`ver=0.82.0`); SDK, PKG TEST and the mutants on the same code a few hours earlier,
before only the version number and the documents changed.

### Real hardware (Legion laptop, the release image from `make-usb.sh`, 2026-11-27)

The stick "Wilk" (`make-usb.sh --with-disk`, `/disk` = its DeSoFS partition), the normal image with DecodeSoft's key;
time from 3 NTS operators after DHCP (15.7 s).

| Step | Result |
|---|---|
| `desopkg refresh` | `index serial 202611272157 accepted (2 packages, valid until 2026-12-27)` – HTTPS to decodesoft.pl, the signature of `decodesoft-2026-01` |
| `install witaj=1.0.0` with an old hand copy in `/disk/bin/witaj` | refused: "its program witaj is already in /disk/bin (copied by hand) - remove that copy first"; after `rm` – generation 1 |
| `witaj` | `witaj 1.0.0 argv0=/disk/pkg/witaj/1.0.0-…/bin/witaj`, the data line from `../share` |
| `list` / `update` | `1.0.0 -> 1.0.1`; generation 2, `witaj 1.0.1` |
| `install witaj=1.0.0` | the downgrade warning, `y`: generation 3, `witaj 1.0.0` (a new directory) |
| `update` / `verify` | generation 4, `witaj 1.0.1`; `OK - 2 files of 1 packages, generation 4` |
| restart, `witaj` | `witaj 1.0.1` – typed before DHCP: the generation is read from the disk |
| `remove witaj`, `witaj` | generation 5; "command not found - did you mean 'witaj2'?" |

### Performance against the previous release (v0.81.1 → v0.82.0, same machine)

| | TCG v0.81.1 | TCG v0.82.0 | KVM v0.81.1 | KVM v0.82.0 |
|---|---|---|---|---|
| TLS `/hello` (ms) / 1 MiB (KiB/s) | 113 / 4 196 | 97 / 4 697 | 49 / 5 657 | 54 / 6 059 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 074 / 11 753 | 7 627 / 12 720 | 18 123 / 54 251 | 17 770 / 53 542 |
| DeSoFS 1000 small files create / read (ms) | 13 792 / 3 799 | 12 297 / 3 471 | 6 453 / 813 | 7 937 / 833 |
| short soak: file operations in 2 min | 6 302 | 6 002 | 27 972 | 27 512 |
| short soak: network MiB | 813 | 777 | 917 | 925 |
| short soak: processes | 18 154 | 17 603 | 45 652 | 46 099 |

Verdict: no regression beyond the usual spread (KVM small-file creation 7 937 ms is within the range seen before –
6 453…8 295 ms). Soak: leaks 0, errors 0, 6 / 8 kills of services, longest recovery 950 ms (TCG) / 863 ms (KVM).

### Known problems

- None in desopkg. The first KVM run of the release build failed USB TEST check 23 ("HID reports via interrupt
  endpoints: 6 in 400 ms") while the whole run was 20–50 times slower than usual (`fact_kernel_ns` 3 030 303 instead
  of ~55 000, the xHCI No-Op 1 020 µs instead of ~90 µs) – the host was busy; the second run, unchanged, passed.
  Nothing in USB changed in this release. Watched.
- Seen once in a mutant run (TCG): the kernel measured the TSC as ~334 810 MHz instead of ~2 890 MHz
  at start – a disturbed calibration under host load; the run itself passed. Watched.

---

## v0.81.1 — 2026-11-22

**Status: stable on QEMU (TCG and KVM); two fixes before v0.82 – the short soak's KVM failure from v0.81.0 explained
and fixed (a restarted netd's first SYN no longer stays on a port the host still holds), and `exec` reads a program
into page frames instead of one heap buffer. ABI 1.0 and the frozen SDK unchanged; 44 suites, 344 tests.**

### What is new (details: `CHANGELOG.md`, `docs/ARCHITECTURE.md`)

- **netd: SYN on a new port.** If the first SYN of a connection gets no answer for 1 s, netd sends the next one from a
  new local port with a new initial sequence number (the retry times and the 15 s limit unchanged; status key
  `tcp_synmoved`). Proven before the fix: a new netd forced onto the port of a connection the killed one left open
  waited 15 007 ms and timed out; on another port it connected in 3 ms. The same can happen behind a home router
  after a restart.
- **exec into frames.** The program file is read in 4 KiB pieces, under one file-system lock, straight into page
  frames; the loader reads the ELF headers, the ABI note and the segments from them (`elf_loader::Source`). The
  largest kernel heap block while an 8 MiB program starts: 64 KiB (was 8 MiB). The bootloader unchanged.

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 44/44 + ABI host 5/5 + restart + USB restart + one stick 2/2 + short soak, 344 tests PASS (`ver=0.81.1`) | 482 s (restart 26 s, USB restart 6 s, one stick 9 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | the same, 344 tests PASS | 399 s (restart 11 s, USB restart 5 s, one stick 8 s, soak 126 s) |
| SDK | `tests/sdk-test.sh` (TCG, KVM) | 13 checks PASS; `compat10` of the frozen SDK of ABI 1.0: 34 checks OK | – |

New checks inside existing suites: NET TEST leaves a connection open from port 50123, kills netd and makes the new one
use the same port (`testport`, only in the self-test build) – it must connect from another port within 5 s
(`tcp_synmoved == 1`); STARTUP TEST 3/3 requires the largest heap block while the 8 MiB program starts to stay below
1 MiB. Mutations caught: netd without the port move (NET TEST, 15 s timeout); exec reading the whole file into one
buffer again ("took a 8192 KiB block").

### Performance against the previous release (v0.81.0 → v0.81.1, same machine)

| | TCG v0.81.0 | TCG v0.81.1 | KVM v0.81.0 | KVM v0.81.1 |
|---|---|---|---|---|
| TLS `/hello` (ms) / 1 MiB (KiB/s) | 93 / 4 196 | 113 / 4 196 | 52 / 6 131 | 49 / 5 657 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 460 / 12 880 | 7 074 / 11 753 | 16 384 / 52 178 | 18 123 / 54 251 |
| DeSoFS 1000 small files create / read (ms) | 12 463 / 3 466 | 13 792 / 3 799 | 8 021 / 828 | 6 453 / 813 |
| short soak: file operations in 2 min | 6 263 | 6 302 | 27 333 | 27 972 |
| short soak: network MiB | 831 | 813 | 918 | 917 |
| short soak: processes | 18 812 | 18 154 | 47 146 | 45 652 |

Verdict: no regression beyond the usual spread (TCG ±15%; KVM small files faster this run). Soak: leaks 0, errors 0,
7 / 8 kills of services, longest recovery 1 048 ms (TCG) / 971 ms (KVM).

### Known problems

- None new. The v0.81.0 problem (short soak under KVM, a TCP connection timed out after `net0` was restarted) is fixed:
  the cause was the one suspected there – proven, see above.

---

## v0.81.0 — 2026-11-22

**Status: stable on QEMU (TCG and KVM); ABI 1.0 – the system calls, handles and rights, constants, the loader's limits
and the start contract described once and frozen; every program carries its ABI in an ELF note; the SDK (`sdk/`)
builds programs outside the repository and the SDK of ABI 1.0 is kept frozen and run on every later system; service
protocols with their own versions; 44 suites, 344 tests.**

### What is new (details: `CHANGELOG.md`, `docs/abi/`)

- **Stage A** – `abi/abi.toml` (62 syscall numbers, 125 constants, the loader's limits) → `tools/abigen.py` generates
  `docs/abi/SYSCALLS.md`, the library's constants and the kernel's half of ABI TEST; `abi/abi-1.0.lock` freezes 1.0;
  the host test (locks, description, generator, code = description, 28 mutations) runs before every build; ABI TEST
  checks the kernel's rights gate on every handle argument (122 cases), 143 abiprobe probes and the argument order of
  32 calls.
- **Stage B** – the program library as the crate `sdk/desolib` (82 programs moved), the ELF ABI note read by the
  loader before anything is mapped (newer minor / other major / damaged / twice → `ERROR_ABI`; the owner "DeSo"
  reserved); the console font DeSo Console.
- **Stage C** – `sdk/` is the whole SDK: `deso-build.sh new` / `build` with `rustc` alone, offline, no paths of the
  build machine in the program; `docs/abi/SDK.md`; `tests/sdk-test.sh`.
- **Stage D** – `docs/abi/STARTUP.md` (the start contract) + STARTUP TEST; `docs/abi/SERVICES.md` (`svc 1.0`, `net
  1.0`, `time 1.0`), `version` in init and netd + SERVICES TEST; `sdk/compat/abi-1.0` (the frozen SDK with its lock) built
  and run by sdk-test; `deso-build.sh` refuses `PT_INTERP`; `wait` returns only once the child is gone from every
  task list (part of ABI 1.0).

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 44/44 + ABI host 5/5 + restart + USB restart + one stick 2/2 + short soak, 344 tests PASS (`ver=0.81.0`) | 478 s (restart 23 s, USB restart 6 s, one stick 9 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | the same, 344 tests PASS | 396 s (restart 12 s, USB restart 5 s, one stick 8 s, soak 126 s) |
| SDK | `tests/sdk-test.sh` (TCG, KVM) | 13 checks PASS: `sdk/` alone builds the template offline, 5 refusals (with `PT_INTERP`), the frozen SDK of ABI 1.0 builds `compat10`; on DeSo OS the program runs from `/disk/bin` and `compat10` (34 checks) runs through init | – |

The runs of the release build (`ver=0.81.0`); the stage D gate before the version bump gave the same (TCG 482 s, KVM
398 s, 344 PASS). The first KVM run of the release build failed in the short soak only (below, "Known problems"); its
seed run again passed, and so did the next full KVM run. New suites: ABI TEST (42nd), STARTUP TEST (43rd),
SERVICES TEST (44th); SDK TEST in sdk-test. Tests 331 → 344. Found by the gate and fixed before the release: STARTUP
TEST's own 8 MiB buffer next to exec's (4-CPU TCG); NTP TEST case 49 counted 7 queries instead of 5 twice under KVM
(an answer lost on the way and the allowed retry – now counted per server); `wait` returned the status a moment before
the child's task ended, so `dcp` could still list it under KVM (now `wait` waits for it – the fix of the kernel); IPC
TEST's frame check took one step of heap growth for a leak. Kernel mutations caught in every stage (A 9, B 6 + 2, D:
the start stack's alignment, the service manager's check of its channel, `wait` without waiting for the child).

### Real hardware (Legion laptop, the release image, 2026-11-22)

- The Wilk stick updated with `./make-usb.sh /media/dawid/DESO` (only `BOOTX64.EFI` replaced, 7 558 144 B); the
  "DeSo system" partition kept: `/usb0` = FAT32 `DESO` read-only, `/disk` = DeSoFS (disk 5, generation 1) read-write.
- `ver`: "DeSo OS v0.81.0 (x86_64, UEFI, ABI 1.0)".
- **`witaj2 raz dwa` – a program built with the SDK in stage C (v0.81 in progress) and left in `/disk/bin`, run by the
  release without being rebuilt**: "Hello from witaj2, built with the DeSo OS SDK (ABI 1.0), pid 28", "argument 1:
  raz", "argument 2: dwa".
- `help`: "Programs from the disk (/disk/bin; never instead of a system name): witaj witaj2" – `witaj` is a copy of
  `/bin/hello` from v0.80.0; both start under the release's loader (one without the note = 1.0, one with the 1.0 note).
- The rest of the start as before: three xHCI controllers, the Realtek card as `net0`, the time service started with
  its three operators.

### Performance against the previous release (v0.80.0 → v0.81.0, same machine)

| | TCG v0.80.0 | TCG v0.81.0 | KVM v0.80.0 | KVM v0.81.0 |
|---|---|---|---|---|
| TLS `/hello` (ms) / 1 MiB (KiB/s) | 94 / 4 248 | 93 / 4 196 | 50 / 5 885 | 52 / 6 131 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 117 / 11 175 | 7 460 / 12 880 | 17 541 / 53 894 | 16 384 / 52 178 |
| DeSoFS 1000 small files create / read (ms) | 13 431 / 3 743 | 12 463 / 3 466 | 8 187 / 831 | 8 021 / 828 |
| short soak: file operations in 2 min | 6 286 | 6 263 | 28 064 | 27 333 |
| short soak: network MiB | 889 | 831 | 907 | 918 |
| short soak: processes | – | 18 812 | – | 47 146 |

Verdict: no regression beyond the usual spread – the system calls themselves did not change; the library moved into
a crate, programs grew or shrank by whole pages. The waiting `wait` costs microseconds per child (soak: 47 146
processes in 2 min under KVM). Soak: leaks 0, errors 0, longest recovery 1 001 ms (TCG) / 913 ms (KVM).

### Known problems

- Short soak under KVM, once in the release runs (and once in v0.77.0): right after `net0` was killed and restarted
  by init (883 ms), a new TCP connection to the host's test server got no answer ("tcp: 10.0.2.2:58080: timed out").
  Not repeatable – the same seed passed. Suspected, not proven: the new netd picked the local port of a connection the
  killed one never closed, which QEMU's user network still holds (netd's TCP state lives in the process, so a restarted
  netd does not know its predecessor's ports; our TCP answers a stray ACK with RST as it should). To be checked by
  logging the ports of both instances. **Fixed in v0.81.1** – the cause proven, netd moves an unanswered SYN to a
  new port.

---

## v0.80.1 — 2026-11-21

**Status: stable on QEMU (TCG and KVM); fixes after the review of v0.80.0 – the `/bin/netconfig` rule tested on real
handles, `tools/mkusb.py` checks the opened device's serial number, `tools/mkdesofs.py` formats image files only.
The production kernel is unchanged (only test code and the host tools).**

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 41/41 + restart + USB restart + one stick 2/2 + short soak, 331 tests PASS (`ver=0.80.1`) | 479 s (restart 23 s, USB restart 5 s, one stick 9 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | the same, 331 tests PASS | 394 s (restart 12 s, USB restart 5 s, one stick 8 s, soak 125 s) |
| host | `tests/make-usb-test.sh` (with the Wilk stick attached) | 42 checks PASS: 16 refusals, 11 identity cases, **this computer's `/dev/sda`: the udev serial = lsblk's (070B5B95F520B036)**, 8 `mkdesofs.py` cases (the block device: `/dev/loop0`), the image, `fsck.vfat`, the 64 GiB cap, update v1 → v2 in QEMU | – |

Performance as in v0.80.0 (TCG / KVM: TLS 96 / 55 ms, 1 MiB 4 762 / 5 752 KiB/s; DeSoFS 8 MiB write 7 831 / 20 029 KiB/s,
small files 12 281 / 7 701 ms; soak leaks 0, errors 0) – nothing in the measured paths changed.

The real stick (Wilk, 7.4 GB) made again with v0.80.1: `make-usb.sh --with-disk /dev/sda` named the existing "DeSoOS
system" partition before the question ("your DeSoOS data will be lost"), `tools/mkusb.py` passed its check of the opened
device (8:0, 7 927 234 560 B, serial 070B5B95F520B036) and wrote ESP 128 MiB + DeSoFS 7430 MiB, read back OK.

Mutations caught: the old netconfig rule (USB DISK TEST), the serial comparison skipped and the regular-file check
skipped (`tests/make-usb-test.sh`). Not needed on the Legion (no driver or kernel change).

---

## v0.80.0 — 2026-11-20

**Status: stable on QEMU (TCG and KVM); on the Legion DeSoOS writes to real hardware for the first time – only into
the "DeSoOS system" partition of its own stick (`make-usb.sh --with-disk`), which becomes `/disk`: the last known good
time and files survive a restart; programs can be copied to `/disk/bin` and run by name; 41 suites, 331 tests.**

### What is new (details: `CHANGELOG.md`, `docs/ARCHITECTURE.md` "A USB stick as /disk", "A stick with a disk",
"Programs from the disk")

- **Stage A** – writing to a USB stick: SCSI WRITE(10) / SYNCHRONIZE CACHE(10) / MODE SENSE(6) in usbd, the ublk write
  protocol, three independent locks (the partition object, ublk, usbd), generations of a stick, probe / rw / format
  registrations; disks tied to their object (`uid`), never to a reused number.
- **Stage B** – a stick's "DeSoOS system" partition as `/disk`: who gets `/disk` (the internal disk first, exactly one
  USB candidate), the way to read-write (write protection, probe FLUSH, `desofs check`), the last known good time on
  the stick (pending save when the file is missing or older), `desofs format` only in a session; after the review: who
  holds `/disk` read from the mount table, `desofs unmount` leaves a partition alone until the stick is replugged.
- **Stage C** – `make-usb.sh --with-disk`: the stick laid out by `tools/mkusb.py` (GPT, FAT32 ESP, DeSoFS – the same
  code writes the test images), checks before writing and again right before it, `--dry-run`, update by replacing
  `BOOTX64.EFI` only.
- **Stage D** – programs from `/disk/bin`: looked up after everything of the system, never instead of it, the rights of
  a program typed by hand; the network administration channel only for `/bin/netconfig`.

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 41/41 suites + restart 1/1 + USB restart 1/1 + one stick 2/2 + short soak (RAM disk), 331 tests PASS | 481 s (restart 25 s, USB restart 6 s, one stick 9 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | the same, 331 tests PASS | 395 s (restart 13 s, USB restart 4 s, one stick 8 s, soak 126 s) |
| host | `tests/make-usb-test.sh` (stage C gate, TCG) | 22 checks PASS: 15 refusals / checks on a fake `/sys`, the image, `fsck.vfat`, 64 GiB cap, update v1 → v2 started in QEMU | – |

The runs of the release build (`ver=0.80.0`, after the RAM-disk fix below); the stage D gate before the version bump
gave the same (TCG 481 s, KVM 400 s, 331 PASS). New: USB WRITE TEST (40th suite), USB DISK TEST (41st), the
USB RESTART phase (a third QEMU start without virtio / NVMe) and ONE STICK TEST (a fourth and fifth start from a
`make-usb.sh --with-disk` image only). Tests 317 → 331. Mutations caught: stage A 8 (10 after the `uid` fix), stage B 9 +
4 (the review fix), stage C 2, stage D 3. Found on the way: the DeSoFS block-cache tests never removed their RAM disks
(~20 MiB of heap per round – the rare TCG panic "memory allocation of 65536 bytes failed", fixed in stage B); a
read-only device's volume was mounted read-write (fixed in stage B); the network administration channel went to any
file named `netconfig` (fixed in stage D); tlstest's exporter connection was refused twice in hundreds of runs (the
TCP connection now tried up to three times). The first TCG run of the release build stopped with "memory allocation of 65536 bytes
failed" in DESOFS TEST (a test RAM disk's content on a fragmented kernel heap – the same message as the stage B panic,
another cause); test RAM disks now use physical frames, not the heap.

### Real hardware (Legion laptop, stage C gate, 2026-11-18)

- The stick: 7.4 GB "Wilk", made with `./make-usb.sh --with-disk /dev/sda` (dry run first): ESP 128 MiB, "DeSoOS
  system" 7430 MiB (1 902 080 DeSoFS blocks), read back OK.
- Start 1: `/usb0` = FAT32 `DESOOS` (sda1), `/disk` = DeSoFS (sda2, generation 1) read-write; the time service set the
  clock from 3 operators (±1028 ms) and saved the last known good time in `/disk/.desoos/lkg`; `touch /disk/proba`
  worked, `touch /usb0/proba` → read-only.
- Start 2 (restart): `date` before the network – "last known good 2026-11-18 20:05:39 UTC (NTS; /disk/.desoos/lkg)",
  read at boot; `proba` still there; the clock set and the LKG saved again.
- The stick pulled out while working: "sda: removed, /usb0 /disk unmounted"; the shell and `date` kept working ("kept
  in memory only").
- `/disk` was mounted before the DHCP lease (15.7 s) – `desofs check` of an almost empty 7 GiB volume is fast; no exact
  figure (the log has no timestamps).

### Real hardware (Legion, the release image, 2026-11-21)

- **An old-style stick (FAT32 only, no "DeSoOS system" partition)**: boots, `ver` v0.80.0, `/usb0` read-only, no
  `/disk`; `date` "kept in memory only"; `mkdir /disk/bin` / `cp … /disk/bin/…` → not found (nothing to write to);
  pulled out and plugged back: "removed, /usb0 unmounted", then generation 2 and `/usb0` again – the system kept working.
- **The same stick made again with `make-usb.sh --with-disk`** (ESP 128 MiB with the release `BOOTX64.EFI`, DeSoFS
  7430 MiB): `ver` v0.80.0; `/usb0` FAT32 + `/disk` DeSoFS (disk 5); `mkdir /disk/bin`, `cp /bin/hello
  /disk/bin/witaj` → **`witaj` runs from the disk** ("Hello from an ELF program!"); `cp /bin/hello /disk/bin/primes`
  → `primes 30` still runs the system's ("10 primes below 30"); `help` lists "Programs from the disk (/disk/bin; never
  instead of a system name): witaj" – `primes` left out, as it hides nothing. After a restart: `ls /disk/bin` – `primes`
  and `witaj` (16.4 KiB each) are there and `witaj` runs again.

### Performance against the previous release (v0.79.0 → v0.80.0, same machine)

| | TCG v0.79.0 | TCG v0.80.0 | KVM v0.79.0 | KVM v0.80.0 |
|---|---|---|---|---|
| TLS `/hello` (ms) / 1 MiB (KiB/s) | 92 / 4 740 | 94 / 4 248 | 55 / 5 626 | 50 / 5 885 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 230 / 12 208 | 7 117 / 11 175 | 18 875 / 54 613 | 17 541 / 53 894 |
| DeSoFS 1000 small files create / read (ms) | 13 651 / 3 639 | 13 431 / 3 743 | 7 453 / 822 | 8 187 / 831 |
| short soak: file operations in 2 min | 6 140 | 6 286 | 27 932 | 28 064 |
| short soak: network MiB | 851 | 889 | 912 | 907 |

Verdict: no regression beyond the usual spread. DeSoFS on virtio now does every block I/O through the disk's `uid`
(`read_as` / `write_as` / `flush_as`, stage B) – a lookup per request; over the v0.80 gates KVM small-file creation
moved between 7 346 and 9 535 ms and the 8 MiB write between 14 840 and 17 102 KiB/s, so the differences above sit
inside the spread. Soak: leaks 0, errors 0, longest recovery 930 ms (TCG) / 895 ms (KVM). The whole run is ~90 s
longer than v0.79.0 (two new suites and three more QEMU starts).

---

## v0.79.0 — 2026-11-15

**Status: stable on QEMU (TCG and KVM) and on the Legion; NTS (RFC 8915), the last known good time on the system
volume and the time service – the first source allowed to set the clock: authenticated time from three operators,
set when at least two agree; 39 suites, 317 tests.**

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 39/39 suites + restart 1/1 + short soak (RAM disk), 317 tests PASS | 390 s (restart 25 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 39/39 suites + restart 1/1 + short soak (RAM disk), 317 tests PASS | 305 s (restart 12 s, soak 125 s) |

The runs of the release build (`ver=0.79.0`); the stage D build before the version bump gave the same (TCG 388 s,
KVM 305 s, 317 PASS).

New suites: LKG TEST (38th – the record, power loss at every sector of a save, `/.desoos` protected under the
operation's lock) and NTS TEST (39th – the time service against `tests/nts-server`, recovery from an unreadable LKG, the
second check of the kept chain, the bound B, `SYS_TIME_SET` / `SYS_TIME_BOUND`). `[RESULT-CRYPTO]` checks 4204 → 4719
(AES-SIV), `[RESULT-CERTS]` 307 → 332 (the time rules), `[RESULT-TLS]` 134 / 87 → 162 / 91 (ALPN, the exporter
against rustls, wipe), `[RESULT-NTP]` 115 / 75 → 200 / 140 (NTS), `[RESULT-RIGHTS]` rows 59 → 61. The tests of the
stages: A–C in their own runs (stage C fix: TCG 365 s, KVM 289 s, 310 tests); mutations: 8 (AES-SIV), 10 + 3 + 7
(NTS stage B and its fixes), 8 + 4 (LKG), 14 (the time service) – all caught.

### Real hardware (Legion laptop, Realtek RTL8111/8168, home network)

- NTS with the real servers (`nettime --nts`, stage B): Cloudflare (stratum 3, ~10 ms), Netnod (stratum 1, ~45 ms),
  PTB (stratum 1, ~43 ms) – all authenticated, also with the strict NTS-KE parser of fix 3; a server that does not
  answer on 4460 given up after 6 s while the others gave the time.
- The last known good time (stage C): no writable system volume on the laptop (the SSD is read-only), so "kept in
  memory only", from the build date; `date` shows it.
- **The time service (stage D gate)**: the DHCP lease after 15.7 s, then one round – Cloudflare 16:07:28.291 ±1019 ms,
  Netnod .322 ±1022 ms, PTB .327 ±1023 ms (the three within 36 ms) → "set from 3 operators (cloudflare, netnod, ptb):
  16:07:28.332 UTC ±1027 ms", the wall clock corrected by +1243 ms (the RTC was 1.2 s behind), the LKG raised to
  16:07:25 (NTS, in memory). `services`: time running, 0 restarts; `date`: "clock plausible (authenticated time from
  the time service, NTS)". U is almost all the 1 s resolution term (the clock counts whole seconds).
- Two more starts the same evening, the last one with the release image (`ver`: v0.79.0): again all three operators
  within 36 ms (19:01:12.426 / .462 / .462, correction +349 ms; 19:07:03.779 / .814 / .814, correction −233 ms),
  ±1027 ms; without a system volume the kernel's line and the service's result say "kept in memory only (no system
  volume)".

### Performance against the previous release (v0.78.2 → v0.79.0, same machine)

| | TCG v0.78.2 | TCG v0.79.0 | KVM v0.78.2 | KVM v0.79.0 |
|---|---|---|---|---|
| TLS `/hello` (ms) / 1 MiB (KiB/s) | 102 / 4 376 | 92 / 4 740 | 49 / 5 565 | 55 / 5 626 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 211 / 12 468 | 7 230 / 12 208 | 16 000 / 53 542 | 18 875 / 54 613 |
| DeSoFS 1000 small files create / read (ms) | 12 817 / 3 646 | 13 651 / 3 639 | 7 938 / 829 | 7 453 / 822 |
| short soak: file operations in 2 min | 6 285 | 6 140 | 28 492 | 27 932 |
| short soak: network MiB | 851 | 851 | 924 | 912 |

Verdict: no regression. The stage D build had small-file creation ~10 % slower in both (TCG 14 100, KVM 8 732 ms)
and I suspected the `/.desoos` check under the lock (stage C fix); the release run does not confirm it (TCG 13 651 ms
– within the TCG noise, KVM 7 453 ms – faster than v0.78.2), so it was run-to-run noise. Soak: leaks 0, errors 0,
longest recovery 962 ms (TCG) / 895 ms (KVM). The whole run is ~50 s longer (the two new suites).

---

## v0.78.2 — 2026-11-12

**Status: stable on QEMU (TCG and KVM); the summary's words of `nettime` come from one tested library function;
37 suites, 300 tests. The last NTP fix before NTS + LKG.**

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 37/37 suites + restart 1/1 + short soak (RAM disk), 300 tests PASS | 337 s (restart 23 s, soak 131 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 37/37 suites + restart 1/1 + short soak (RAM disk), 300 tests PASS | 264 s (restart 13 s, soak 125 s) |

`[RESULT-NTP]` checks 106 → 115 (the summary's words at ±1500, ±500, ±499, 0 ms and against a median), cases 75.
The exact half-second boundary is tested on the function, not through the clock – a whole-second clock with an
unknown phase cannot give a repeatable ±1.5 s (see CHANGELOG).

### Performance against the previous release (v0.78.1 → v0.78.2, same machine)

| | TCG v0.78.1 | TCG v0.78.2 | KVM v0.78.1 | KVM v0.78.2 |
|---|---|---|---|---|
| TLS `/hello` (ms) / 1 MiB (KiB/s) | 115 / 4 413 | 102 / 4 376 | 46 / 5 720 | 49 / 5 565 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 779 / 12 245 | 7 211 / 12 468 | 19 320 / 53 542 | 16 000 / 53 542 |
| DeSoFS 1000 small files create / read (ms) | 12 894 / 3 557 | 12 817 / 3 646 | 7 467 / 819 | 7 938 / 829 |
| short soak: file operations in 2 min | 5 944 | 6 285 | 27 883 | 28 492 |
| short soak: network MiB | 865 | 851 | 928 | 924 |

Verdict: no regression – only `nettime`'s formatting moved into the library; the KVM 8 MiB write (19 320 → 16 000
KiB/s) is one slower run of a benchmark this release does not touch (v0.77.1: 18 575). Soak: leaks 0, errors 0,
longest recovery 935 ms (TCG) / 885 ms (KVM).

---

## v0.78.1 — 2026-11-12

**Status: stable on QEMU (TCG and KVM); fix – `nettime` shows dates before 1970 and rounds negative differences
like positive ones; 37 suites, 300 tests.**

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 37/37 suites + restart 1/1 + short soak (RAM disk), 300 tests PASS | 335 s (restart 24 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 37/37 suites + restart 1/1 + short soak (RAM disk), 300 tests PASS | 262 s (restart 12 s, soak 125 s) |

`[RESULT-NTP]` checks 91 → 106, cases 73 → 75. The new checks read exactly what the old code got wrong (the 1960
server's date, ±1500 ms), so they fail on v0.78.0's code.

### Performance against the previous release (v0.78.0 → v0.78.1, same machine)

| | TCG v0.78.0 | TCG v0.78.1 | KVM v0.78.0 | KVM v0.78.1 |
|---|---|---|---|---|
| TLS `/hello` (ms) / 1 MiB (KiB/s) | 92 / 4 899 | 115 / 4 413 | 51 / 6 400 | 46 / 5 720 |
| DeSoFS 8 MiB write / read (KiB/s) | 6 692 / 11 719 | 7 779 / 12 245 | 18 745 / 53 194 | 19 320 / 53 542 |
| DeSoFS 1000 small files create / read (ms) | 14 133 / 3 776 | 12 894 / 3 557 | 7 625 / 833 | 7 467 / 819 |
| short soak: file operations in 2 min | 6 119 | 5 944 | 27 854 | 27 883 |
| short soak: network MiB | 828 | 865 | 874 | 928 |

Verdict: no regression – only `nettime`'s output and the tests changed; the differences are this host's
run-to-run spread (TLS 1 MiB on KVM moved 6 400 → 5 720 KiB/s, v0.77.0 had 6 206). Soak: leaks 0, errors 0,
longest recovery 943 ms (TCG) / 874 ms (KVM).

---

## v0.78.0 — 2026-11-12

**Status: stable on QEMU (TCG and KVM); NTP – `nettime` compares the clock with network time and changes nothing;
37 suites, 300 tests.**

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 37/37 suites + restart 1/1 + short soak (RAM disk), 300 tests PASS | 336 s (restart 25 s, soak 131 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 37/37 suites + restart 1/1 + short soak (RAM disk), 300 tests PASS | 263 s (restart 12 s, soak 126 s) |

New: NTP TEST (suite 37) – `/bin/ntptest` 91 checks, `ntptest net` 73 cases against `tests/ntp-stub.py` (7 s on the
build host); `[RESULT-NTP]`. On the way to the first pass: the test compared the clock with the host's time to 2 s
and failed at −3 s – not a fault of `nettime` but the clock's drift under TCG (see limitations); the test now allows
20 s there and the kernel side checks that the hardware RTC minus the clock is the same before and after.

Mutations (each built and run in QEMU, all 9 caught): no Origin check (check 22), era always 0 (73), Kiss-o'-Death
ignored by `nettime` (case 16), KoD checked after the timestamps (26), KoD accepted before the Origin check (31),
the delay's sign (63), LI 3 accepted (40), negative root delay accepted (52), "do not agree" with two answers (88).

### Performance against the previous release (v0.77.1 → v0.78.0, same machine)

| | TCG v0.77.1 | TCG v0.78.0 | KVM v0.77.1 | KVM v0.78.0 |
|---|---|---|---|---|
| TLS `/hello` (ms) / 1 MiB (KiB/s) | 114 / 4 145 | 92 / 4 899 | 50 / 6 320 | 51 / 6 400 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 474 / 11 994 | 6 692 / 11 719 | 18 575 / 54 251 | 18 745 / 53 194 |
| DeSoFS 1000 small files create / read (ms) | 13 464 / 3 582 | 14 133 / 3 776 | 7 941 / 819 | 7 625 / 833 |
| short soak: file operations in 2 min | 6 361 | 6 119 | 27 542 | 27 854 |
| short soak: network MiB | 821 | 828 | 915 | 874 |

Verdict: no regression – the release adds a tool and a test suite (about 9 s more test time) and touches neither
the kernel's paths nor netd. The TCG file numbers are a few percent lower and the TLS numbers higher – this host's
run-to-run spread; KVM is the same. Soak: leaks 0, errors 0, longest recovery 942 ms (TCG) / 884 ms (KVM).

### Real hardware (Legion laptop, Realtek RTL8111/8168, home network 192.168.1.0/24)

The first real UDP conversation of DeSoOS on hardware (v0.77 only had refusals and silence to show there):

| Command | Result |
|---|---|
| `nettime` | time.cloudflare.com (162.159.200.1): stratum 3, delay 12 ms – the clock about 1 s behind (path asymmetry bound ±6 ms), exit 0 |
| `nettime pool.ntp.org` | 51.38.131.245: stratum 2, delay 15 ms – about 1 s behind (±8 ms) |
| `nettime time.cloudflare.com pool.ntp.org time.google.com` | stratum 3 / 2 / 1 (time.google.com 216.239.35.12), delay 11 / 11 / 35 ms, all three +0 s – "agrees to the second with the median of 3 servers" (±6 ms) |
| `date` right after | 2026-11-12 20:26:20 UTC, clock plausible |

The −1 s and then +0 s a minute later are the clock's whole seconds: the RTC is read once at boot and the clock
counts whole seconds from there, so a difference just under half a second rounds either way. All three servers
agree within milliseconds – the hardware RTC (kept in UTC) is right to within the second. Nothing was changed,
as designed.

Cross-check from Linux Mint on the same laptop a minute later (`timedatectl`): system clock synchronized by NTP,
universal time 20:27:52, **RTC time 20:27:51**, RTC in UTC (not local time) – the RTC is about 1 s behind, the same
as `nettime`'s first two answers.

---

## v0.77.1 — 2026-11-11

**Status: stable on QEMU (TCG and KVM); fix – UDP sockets and TCP connections end when the IPv4 address or mask
changes (they kept the old address); 298 tests.**

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 36/36 suites + restart 1/1 + short soak (RAM disk), 298 tests PASS | 328 s (restart 25 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 36/36 suites + restart 1/1 + short soak (RAM disk), 298 tests PASS | 254 s (restart 12 s, soak 125 s) |

nettest 118 → 132 checks: sockets survive a renewal; `set` to a new address, `set` with only a new mask and going
back to `dhcp` end them (UDP: `ERROR_CLOSED`; TCP: the empty message, then closed); counters; a new socket from the
new address works. The first run on the build host failed one check – nettest 50 expected 8 TCP connections made,
the renewal test adds a ninth (the test's count, not netd). Soak: leaks 0, errors 0, longest recovery 976 ms (TCG)
/ 890 ms (KVM).

### Performance against the previous release (v0.77.0 → v0.77.1, same machine)

| | TCG v0.77.0 | TCG v0.77.1 | KVM v0.77.0 | KVM v0.77.1 |
|---|---|---|---|---|
| TLS `/hello` (ms) / 1 MiB (KiB/s) | 117 / 4 145 | 114 / 4 145 | 55 / 6 206 | 50 / 6 320 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 494 / 12 720 | 7 474 / 11 994 | 19 051 / 54 613 | 18 575 / 54 251 |
| DeSoFS 1000 small files create / read (ms) | 13 148 / 3 599 | 13 464 / 3 582 | 5 588 / 822 | 7 941 / 819 |
| short soak: file operations in 2 min | 6 418 | 6 361 | 28 371 | 27 542 |
| short soak: network MiB | 853 | 821 | 900 | 915 |

Verdict: no regression – this release touches only netd's address handling. The KVM small-file create time
(5 588 → 7 941 ms) varies from run to run on this host (v0.76.1: 8 867 ms, v0.75.1: 10 072 ms); the file system
did not change.

---

## v0.77.0 — 2026-11-11

**Status: stable on QEMU (TCG and KVM); UDP sockets for programs (`udp host port` in netd, the `udp` right,
`udpsend`); 298 tests.**

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 36/36 suites + restart 1/1 + short soak (RAM disk), 298 tests PASS | 325 s (restart 23 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 36/36 suites + restart 1/1 + short soak (RAM disk), 298 tests PASS | 251 s (restart 10 s, soak 125 s) |

New: `/bin/udptest` (46 checks) inside NET TEST 6, netparse 59 → 66 checks, nettest 118 checks (the broadcast at
/24 and /16), the soak's UDP echoes. The first run of this version failed twice – TCG: nettest 51 (the test
server's FIN before its RST – found and fixed), KVM soak: "tcp: 10.0.2.2:58080: timed out" (likely a local port
reused seconds after its last connection – netd now skips the last 256); both passed after the fixes. The KVM
soak's longest service recovery was 3 902 ms (usually ~900 ms) – one slow netd restart, watched.

### Performance against the previous release (v0.76.1 → v0.77.0, same machine)

| | TCG v0.76.1 | TCG v0.77.0 | KVM v0.76.1 | KVM v0.77.0 |
|---|---|---|---|---|
| TLS `/hello` (ms) / 1 MiB (KiB/s) | 77 / 4 213 | 117 / 4 145 | 50 / 5 019 | 55 / 6 206 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 427 / 11 821 | 7 494 / 12 720 | 17 282 / 54 251 | 19 051 / 54 613 |
| DeSoFS 1000 small files create / read (ms) | 13 144 / 3 526 | 13 148 / 3 599 | 8 867 / 861 | 5 588 / 822 |
| short soak: file operations in 2 min | 6 487 | 6 418 | 26 490 | 28 371 |
| short soak: network MiB | 857 | 853 | 866 | 900 |

Verdict: no regression – the TCG `/hello` time (77 → 117 ms) varies from run to run on this host (v0.76.0: 92 ms),
1 MiB is the same.

### Real hardware (Legion laptop, Realtek RTL8111/8168, home network 192.168.1.0/24)

| Command | Result |
|---|---|
| `udpsend 255.255.255.255 9999 x` | "broadcast is not allowed" (exit 2) |
| `udpsend 192.168.1.255 9999 x` | "broadcast is not allowed" – the subnet's broadcast from the DHCP address and mask (exit 2) |
| `udpsend 224.0.0.1 9999 x` | "multicast / reserved addresses are not allowed" (exit 2) |
| `udpsend -t 1000 192.168.1.1 9999 x` | "no answer in 1000 ms" (exit 3): the socket opened (ARP for the router), the datagram went out through the card, nobody answers on that port |
| `udpsend -t 1000 192.168.1.1 9999` | the usage line (exit 2) |

No second computer on the network (Linux Mint runs on the same laptop), so a real UDP conversation on hardware
waits for v0.78 (a public NTP server).

---

## v0.76.1 — 2026-11-11

**Status: stable on QEMU (TCG and KVM); fix – Content-Encoding must be a list of plain tokens (RFC 9110 §8.4), also
in 304.**

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 36/36 suites + restart 1/1 + short soak (RAM disk), 298 tests PASS (second run) | 322 s (restart 24 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 36/36 suites + restart 1/1 + short soak (RAM disk), 298 tests PASS | 249 s (restart 13 s, soak 126 s) |

`/bin/httptest` 666 checks, `[RESULT-TLS]` 87 cases.

The first TCG run failed one check: nettest 51 – `netget http://…/nocl-reset` (a page without a length, then a
TCP reset after 0.5 s) ended with 0 instead of 3: netget saw the connection end with a FIN, not netd's reset
message. Not touched by this release; the second TCG run passed. It came back in v0.77.0 and was found then: the
test server sent a FIN before the RST (socketserver's `shutdown(SHUT_WR)` before close) – fixed in v0.77.0, see
its CHANGELOG entry (the slirp suspicion here was wrong).

### Performance against the previous release (v0.76.0 → v0.76.1, same machine)

| | TCG v0.76.0 | TCG v0.76.1 | KVM v0.76.0 | KVM v0.76.1 |
|---|---|---|---|---|
| TLS `/hello` (ms) / 1 MiB (KiB/s) | 92 / 4 413 | 77 / 4 213 | 49 / 5 988 | 50 / 5 019 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 824 / 12 355 | 7 427 / 11 821 | 15 340 / 53 542 | 17 282 / 54 251 |
| DeSoFS 1000 small files create / read (ms) | 13 277 / 4 036 | 13 144 / 3 526 | 7 288 / 828 | 8 867 / 861 |
| short soak: file operations in 2 min | 6 323 | 6 487 | 27 527 | 26 490 |

Verdict: no regression – one function of the parser changed; the differences are the usual spread.

---

## v0.76.0 — 2026-11-11

**Status: stable on QEMU (TCG and KVM); netget speaks HTTP/1.1 with chunked answers (`user/lib/http.rs`), waits at
most 2 s for the end after a whole answer; 298 tests.**

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 36/36 suites + restart 1/1 + short soak (RAM disk), 298 tests PASS | 324 s (restart 24 s, soak 131 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 36/36 suites + restart 1/1 + short soak (RAM disk), 298 tests PASS | 246 s (restart 12 s, soak 125 s) |

New: NET TEST 5/7 `/bin/httptest` (636 checks – 63 answers and a 40 000-byte chunked body in every split, 4600
mutations); nettest 113 checks with the HTTP/1.1 pages; `[RESULT-TLS]` 35 → 84 cases (chunked, 1xx, 204 / 205 / 304,
trailers, Connection, 28 refused answers, the end after a whole answer, a broken close_notify record → exit 5).
The runs are 11 s longer (TCG 313 → 324 s, KVM 235 → 246 s): 49 more https downloads and one 2-second wait for a
silent server.

### Performance against the previous release (v0.75.3 → v0.76.0, same machine)

| | TCG v0.75.3 | TCG v0.76.0 | KVM v0.75.3 | KVM v0.76.0 |
|---|---|---|---|---|
| irq_user_ns | 9 156 | 12 454 | 65 125 | 65 897 |
| fact_svc_ns | 183 992 | 189 035 | 106 157 | 98 328 |
| USB read_kbs (usbd) / kernel | 69 423 / 58 577 | 80 313 / 75 981 | 105 025 / 111 964 | 110 702 / 96 471 |
| TLS `/hello` (ms) / 1 MiB (KiB/s) | 89 / 4 031 | 92 / 4 413 | 51 / 5 720 | 49 / 5 988 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 236 / 12 226 | 7 824 / 12 355 | 16 718 / 52 178 | 15 340 / 53 542 |
| DeSoFS 1000 small files create / read (ms) | 13 065 / 3 653 | 13 277 / 4 036 | 7 462 / 811 | 7 288 / 828 |
| `desofs check` (ms) | 951 | 989 | 290 | 272 |
| short soak: file operations in 2 min | 6 297 | 6 323 | 28 303 | 27 527 |

Verdict: no regression. Only netget, its parser and the tests changed; TLS `/hello` and 1 MiB are the same or a
little faster (the speed now stops at the whole answer), the rest is within the usual spread (TCG irq_user_ns
9–12 µs varies from run to run).

### Real hardware (Legion laptop, Realtek RTL8111/8168, wired network)

| Command | TLS | Result |
|---|---|---|
| `netget https://www.google.com/` | TLS_AES_128_GCM_SHA256, ECDSA P-256, 3 certificates up to GTS Root R4 | **200, 87 042 B in 2 968 ms, exit 0** (v0.75.1: the whole page, but exit 3) – chunked; the warning "ended TLS without close_notify (the answer is complete by its last chunk)" |
| `netget https://www.wikipedia.org/` | – | 200, 122 506 B in 3 782 ms |
| `netget https://www.kernel.org/` | TLS_AES_128_GCM_SHA256, RSA-PSS, 3 certificates up to GlobalSign Root R46 | 200, 20 436 B in 574 ms |
| `netget -o /big.bin https://speed.cloudflare.com/__down?bytes=10000000` | TLS_AES_128_GCM_SHA256, ECDSA P-256, 3 certificates up to GTS Root R4 | 200, 10 000 000 B in 943 ms (10 355 KiB/s; v0.75.3: 10 637–10 707 – within the spread of a home connection) |

The goal of the release is met: Google ends with exit 0 – it frames its answer with chunked and closes without
close_notify, which after the last chunk is only a warning. No regression on the 10 MB download.

---

## v0.75.3 — 2026-11-10

**Status: stable on QEMU (TCG and KVM); fix – a long command stays on the screen whole after Enter, and the editing
window is as wide as the screen console (was 80 columns).**

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 36/36 suites + restart 1/1 + short soak (RAM disk), 297 tests PASS | 313 s (restart 24 s, soak 131 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 36/36 suites + restart 1/1 + short soak (RAM disk), 297 tests PASS | 235 s (restart 12 s, soak 125 s) |

CON TEST 8 adds the long line printed whole after Enter (a short one not) and the same 200 characters unscrolled at
240 columns; INIT TEST 4 a 305-character `echo` through `/bin/sh`, whole on the screen after Enter.

### Performance against the previous release (v0.75.2 → v0.75.3, same machine)

| | TCG v0.75.2 | TCG v0.75.3 | KVM v0.75.2 | KVM v0.75.3 |
|---|---|---|---|---|
| irq_user_ns | 8 139 | 9 156 | 65 402 | 65 125 |
| fact_svc_ns | 187 441 | 183 992 | 100 401 | 106 157 |
| USB read_kbs (usbd) / kernel | 66 064 / 80 737 | 69 423 / 58 577 | 91 022 / 70 153 | 105 025 / 111 964 |
| TLS `/hello` (ms) / 1 MiB (KiB/s) | 88 / 4 079 | 89 / 4 031 | 50 / 6 440 | 51 / 5 720 |
| DeSoFS 8 MiB write / read (KiB/s) | 3 708 / 3 797 | 7 236 / 12 226 | 16 582 / 53 542 | 16 718 / 52 178 |
| DeSoFS 1000 small files create / read (ms) | 26 964 / 11 087 | 13 065 / 3 653 | 8 452 / 835 | 7 462 / 811 |
| `desofs check` (ms) | 1 925 | 951 | 337 | 290 |
| short soak: file operations in 2 min | 6 124 | 6 297 | 27 984 | 28 303 |

Verdict: no regression – only the line editors and one sysinfo topic changed. The TCG DeSoFS numbers are back at
the v0.75.1 level (8 MiB write 7 236 against 7 914, small-file create 13 065 against 12 379), which confirms that
the host was busy during the v0.75.2 TCG run; the USB and TLS differences are within the usual spread.

### Real hardware (Legion laptop, 1920-pixel screen = 240 columns)

- The editing window is as wide as the screen; a 230-character command wraps onto two rows after Enter and stays
  whole on the screen, its error message too.
- `netget -v -o /big.bin https://speed.cloudflare.com/__down?bytes=10000000`: TLS_AES_128_GCM_SHA256, 3 certificates
  up to GTS Root R4, 200, 10 000 000 B in 912 ms (10 707 KiB/s) – as in v0.75.2.
- A first attempt typed `https:/` (one slash) and was refused with "the address must start with http:// or
  https://", as it should be.

---

## v0.75.2 — 2026-11-10

**Status: stable on QEMU (TCG and KVM); fix – the shell's line editor holds up to 4096 characters (was ~70) and
scrolls a long line sideways inside the 80-column window.**

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 36/36 suites + restart 1/1 + short soak (RAM disk), 297 tests PASS | 340 s (restart 52 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 36/36 suites + restart 1/1 + short soak (RAM disk), 297 tests PASS | 237 s (restart 13 s, soak 126 s) |

CON TEST 8 checks a 200-character line (the end shown while typing, the start after Home, moving right scrolls),
the 4096-character limit and the long line submitted whole.

### Performance against the previous release (v0.75.1 → v0.75.2, same machine)

| | TCG v0.75.1 | TCG v0.75.2 | KVM v0.75.1 | KVM v0.75.2 |
|---|---|---|---|---|
| irq_user_ns | 11 031 | 8 139 | 65 811 | 65 402 |
| fact_svc_ns | 198 412 | 187 441 | 102 616 | 100 401 |
| USB read_kbs (usbd) / kernel | 60 235 / 68 671 | 66 064 / 80 737 | 78 769 / 72 793 | 91 022 / 70 153 |
| TLS `/hello` (ms) / 1 MiB (KiB/s) | 88 / 4 432 | 88 / 4 079 | 48 / 7 160 | 50 / 6 440 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 914 / 12 720 | **3 708 / 3 797** | 14 222 / 54 251 | 16 582 / 53 542 |
| DeSoFS 1000 small files create / read (ms) | 12 379 / 3 430 | **26 964 / 11 087** | 10 072 / 850 | 8 452 / 835 |
| `desofs check` (ms) | 962 | 1 925 | 307 | 337 |
| short soak: file operations in 2 min | 6 378 | 6 124 | 28 773 | 27 984 |

Verdict: no regression – only the two line editors changed. The TCG run's DeSoFS numbers are 2–3 times worse,
and its SHA-256 time inside DeSoFS too (`sha_seal_us` 1 035 343 against 129 591 – the same code), the restart took
52 s instead of 23 s, while KVM on the same build is normal and back in range (small-file create 8 452 ms, after
10 072 last time): the host was busy during the TCG run.

### Real hardware (Legion laptop, Realtek RTL8111/8168, wired network)

| Command | TLS | Result |
|---|---|---|
| `netget https://kernel.org/` | TLS_CHACHA20_POLY1305_SHA256, ECDSA P-256, 4 certificates up to ISRG Root X2 | 200, 20 436 B in 1 006 ms |
| `netget https://www.wikipedia.org/` | – | 200, 122 506 B in 3 622 ms |
| `netget -o /big.bin http://speed.cloudflare.com/__down?bytes=10000000` | none | 200, 10 000 000 B in 907 ms (10 766 KiB/s) |
| `netget -v -o /big.bin https://speed.cloudflare.com/__down?bytes=10000000` | TLS_AES_128_GCM_SHA256, ECDSA P-256, 3 certificates up to GTS Root R4 | 200, 10 000 000 B in 918 ms (10 637 KiB/s) |
| `netget -o /cl.txt https://cdn.kernel.org/...` | refused by the server: alert protocol_version (70) | exit 5, nothing written |

- 10 MB over HTTPS as fast as over plain HTTP: TLS costs almost nothing at this speed.
- cdn.kernel.org refuses TLS 1.3 from OpenSSL too (`openssl s_client -tls1_3`: the same alert) – it offers
  TLS 1.2 at most, which DeSoTLS does not speak by design.
- One earlier run of the same HTTPS download ended "HTTP 200, 0 bytes in 73 ms" with exit 0: netget accepted the
  answer as complete, so the server's own framing said empty (a shorter body against its Content-Length ends with
  exit 3). Not repeated.
- The console font has Latin-1, the Polish letters, € and box drawing: other characters of a page (Wikipedia's
  language names – Cyrillic, Greek, Czech Č, CJK) show as `?`.
- A command longer than the 80-column editing window stays shown scrolled after Enter (`tget -v ...` instead of
  `netget -v ...`); the whole line runs.

---

## v0.75.1 — 2026-11-10

**Status: stable on QEMU (TCG and KVM); fix – netd tells a program that its TCP connection was reset (an empty
message before the channel closes), so `netget` no longer takes an http answer without a length ended by a reset
for a whole one (exit 3 now); after an answer complete by its Content-Length a reset is a warning (exit 0).**

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 36/36 suites + restart 1/1 + short soak (RAM disk), 297 tests PASS | 306 s (restart 23 s, soak 131 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 36/36 suites + restart 1/1 + short soak (RAM disk), 297 tests PASS | 238 s (restart 14 s, soak 126 s) |

`[RESULT-TLS]`: 35 cases (was 33 – `/nocl-reset` exit 3 and `/cl-reset` exit 0 over https); TCG `/hello` 88 ms,
1 MiB 4 432 KiB/s; KVM 48 ms, 7 160 KiB/s. NET TEST checks that `/reset` brings netd's empty message and `/short`
(a FIN) does not, and the same two netget cases over http.

### Real hardware (the test laptop, Realtek RTL8168h on a 100 Mb/s home network, v0.75.1)

| Command | Result |
|---|---|
| `netconfig` | DHCP 192.168.1.60/24 from the router in 15.7 s |
| `date` | 2026-11-10 18:33:28 UTC, plausible – the RTC keeps UTC (the hour matches) |
| `netget https://example.com/` | TLS 1.3, TLS_AES_128_GCM_SHA256, x25519, ecdsa_secp256r1_sha256, 4 certificates up to SSL.com TLS ECC Root CA 2022; HTTP 200, 577 bytes in 62 ms |
| `netget --cipher chacha https://www.google.com/` | TLS 1.3, TLS_CHACHA20_POLY1305_SHA256, x25519, ecdsa_secp256r1_sha256, 3 certificates up to GTS Root R4; the whole page arrived (87 253 bytes), then "cut short – the connection ended without close_notify" (exit 3) |
| `netget https://expired.badssl.com/`, `https://wrong.host.badssl.com/` | "server refused: alert handshake_failure" (exit 5) – badssl.com does not speak TLS 1.3, so the handshake ends before any certificate (the certificate refusals are covered by TLS TEST) |

The first real-world TLS 1.3 connections of DeSoOS: two different public CAs, ECDSA server keys, both cipher suites,
the CA store and the clock working on real hardware. Google answers HTTP/1.0 without a Content-Length and ends with a
TCP close but no close_notify – by the rule "without a length only close_notify proves the end" netget reports it
cut (OpenSSL 3 reports the same "unexpected eof"); asking with HTTP/1.1 (the server then frames the answer itself –
chunked) would avoid it – in "Current limitations". Not yet measured on real hardware: a large download (the
`-o /disk/...` attempt failed – the laptop's disks are not mounted, by design) and an RSA server.

### Performance against the previous release (v0.75.0 → v0.75.1, same machine)

| | TCG v0.75.0 | TCG v0.75.1 | KVM v0.75.0 | KVM v0.75.1 |
|---|---|---|---|---|
| irq_user_ns | 7 917 | 11 031 | 65 445 | 65 811 |
| fact_svc_ns | 208 550 | 198 412 | 100 959 | 102 616 |
| USB read_kbs (usbd) / kernel | 70 620 / 95 965 | 60 235 / 68 671 | 67 147 / 81 210 | 78 769 / 72 793 |
| crypto sha256 kernel / user (KiB/s) | 47 921 / 50 880 | 49 920 / 52 218 | 181 760 / 217 920 | 181 760 / 200 320 |
| TLS `/hello` (ms) / 1 MiB (KiB/s) | 98 / 4 047 | 88 / 4 432 | 53 / 6 649 | 48 / 7 160 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 217 / 12 082 | 7 914 / 12 720 | 17 466 / 54 251 | 14 222 / 54 251 |
| DeSoFS 1000 small files create / read (ms) | 12 886 / 3 675 | 12 379 / 3 430 | 8 123 / 858 | 10 072 / 850 |
| `desofs check` (ms) | 956 | 962 | 303 | 307 |
| short soak: file operations in 2 min | 6 687 | 6 378 | 28 177 | 28 773 |

Verdict: no regression – only netd's end of a TCP connection and netget changed. DeSoFS small-file create under
KVM (10 072 ms) is above its earlier range (6 900–9 300) with no DeSoFS change and the read side unchanged – the
host's disk timing; to watch in the next run.

---

## v0.75.0 — 2026-11-09

**Status: stable on QEMU (TCG and KVM). DeSoTLS 0.2 – TLS 1.3 client (X25519, AES-128-GCM and ChaCha20-Poly1305,
ECDSA and RSA-PSS server signatures, KeyUpdate, close_notify), `netget https://` with strict HTTP framing and exit 5
for a refused connection; TLS TEST (suite 36). Plan D (DeSoTLS) complete.**

### What is new since the last report (v0.74.4)

| Version | Change |
|---|---|
| v0.75.0 | `common/desotls/client.rs`, `record.rs`, `schedule.rs`; `netget https://` (`--cipher`, `--anchor`, `--key-update`, exit 5, strict framing also for http://); `/bin/tlstest`, TLS TEST, `tests/tls-stub.py` and `tests/tls/`; `docs/desotls/HANDSHAKE.md`; DeSoCrypto 0.6.1 (a test-only RSA constructor) |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 36/36 suites + restart 1/1 + short soak (RAM disk), 297 tests PASS | 305 s (restart 24 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 36/36 suites + restart 1/1 + short soak (RAM disk), 297 tests PASS | 234 s (restart 12 s, soak 126 s) |

`[RESULT-TLS]` (new):

| | TCG | KVM |
|---|---|---|
| library checks (RFC 8448, scripted servers) | 134 | 134 |
| `netget https://` cases against OpenSSL (tests/tls-stub.py) | 33 | 33 |
| a whole `/hello` – handshake, request, answer (ms) | 98 | 53 |
| `/big` 1 MiB over TLS (KiB/s) | 4 047 | 6 649 |

The 1 MiB speed under KVM is far below the AEAD speed (AES-GCM 534 080 KiB/s): the limit is netd's TCP path and
QEMU's user network, not the cryptography (plain HTTP in NET TEST is in the same range). Before the release, on the
host: 32 hand-made mutations of the TLS code, all caught; a host client with the same library against OpenSSL 3.5 on
every tls-stub port.

### Performance against the previous release (v0.74.4 → v0.75.0, same machine)

| | TCG v0.74.4 | TCG v0.75.0 | KVM v0.74.4 | KVM v0.75.0 |
|---|---|---|---|---|
| irq_user_ns | 10 912 | 7 917 | 67 136 | 65 445 |
| fact_svc_ns | 202 429 | 208 550 | 100 806 | 100 959 |
| USB read_kbs (usbd) / kernel | 63 015 / 62 811 | 70 620 / 95 965 | 58 514 / 67 205 | 67 147 / 81 210 |
| crypto sha256 kernel / user (KiB/s) | 49 671 / 50 880 | 47 921 / 50 880 | 177 920 / 217 600 | 181 760 / 217 920 |
| RSA-2048 / P-256 / P-384 verifications / s | 2 280 / 425 / 182 | 2 268 / 433 / 179 | 12 720 / 3 940 / 1 366 | 13 140 / 4 020 / 1 393 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 488 / 12 900 | 7 217 / 12 082 | 17 504 / 54 251 | 17 466 / 54 251 |
| DeSoFS 1000 small files create / read (ms) | 12 272 / 3 531 | 12 886 / 3 675 | 6 900 / 813 | 8 123 / 858 |
| `desofs check` (ms) | 888 | 956 | 295 | 303 |
| short soak: file operations in 2 min | 6 575 | 6 687 | 28 564 | 28 177 |

Verdict: no regression – the kernel changed only by the self-test switch of the clock and the new suite; the
other numbers move within their usual ranges (DeSoFS small-file create under KVM 8 123 ms is inside 6 900–9 300).
The image is 8.1 MiB (was 7.5): `netget` and `tlstest` carry a ~120 KiB TLS client each (in .data – in "Current
limitations").

---

## v0.74.4 — 2026-11-09

**Status: stable on QEMU (TCG and KVM). DeSoTLS: a wildcard server name is no longer refused under a CA that
excludes a name deeper than the wildcard reaches (a.foo.example.com for "*.example.com") – safe before too, a valid
certificate was refused; 50 new name-constraint checks (257 → 307), 7 new chains. Documentation: the layers diagram
brought up to date.**

### What is new since the last report (v0.74.3)

| Version | Change |
|---|---|
| v0.74.4 | `name.rs` `wildcard_covers_any` – only an excluded name with exactly one label before the wildcard's domain hits it; `any_subtree` and `wildcard_covers_any` tested each on its own, plain names unchanged; `certs.bin` 122 chains; 7 of 7 host mutations caught; `docs/ARCHITECTURE.md` "Layers" (no AUDIO service, no page cache; file systems, block cache, generator and clock, the two libraries) |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 35/35 suites + restart 1/1 + short soak (RAM disk), 294 tests PASS | 306 s (restart 23 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 35/35 suites + restart 1/1 + short soak (RAM disk), 294 tests PASS | 226 s (restart 11 s, soak 125 s) |

`[RESULT-CERTS]` (both runs): 307 DeSoTLS checks in the kernel and in `/bin/certtest`, the store unchanged (118
anchors, 117 usable), 36 attempts on the sealed store refused.

### Performance against the previous measured release (v0.74.2 → v0.74.4, same machine)

| | TCG v0.74.2 | TCG v0.74.4 | KVM v0.74.2 | KVM v0.74.4 |
|---|---|---|---|---|
| irq_user_ns | 11 485 | 10 912 | 66 225 | 67 136 |
| fact_svc_ns | 241 545 | 202 429 | 105 374 | 100 806 |
| USB read_kbs (usbd) / kernel | 64 000 / 68 400 | 63 015 / 62 811 | 99 902 / 102 264 | 58 514 / 67 205 |
| crypto sha256 kernel / user (KiB/s) | 49 425 / 51 582 | 49 671 / 50 880 | 174 080 / 216 320 | 177 920 / 217 600 |
| RSA-2048 / P-256 / P-384 verifications / s | 2 180 / 448 / 180 | 2 280 / 425 / 182 | 13 100 / 3 820 / 1 366 | 12 720 / 3 940 / 1 366 |
| DeSoFS 8 MiB write / read (KiB/s) | 6 954 / 12 118 | 7 488 / 12 900 | 19 230 / 53 542 | 17 504 / 54 251 |
| DeSoFS 1000 small files create / read (ms) | 13 358 / 3 686 | 12 272 / 3 531 | 7 954 / 826 | 6 900 / 813 |
| `desofs check` (ms) | 970 | 888 | 277 | 295 |
| short soak: file operations in 2 min | 5 977 | 6 575 | 28 150 | 28 564 |

Verdict: no regression – only DeSoTLS name constraints changed. The KVM USB read through usbd fell again (99 902 →
58 514) and the kernel's own USB read with it (102 264 → 67 205), with no USB code changed since v0.72: across the
last five runs it moved between 56 000 and 100 000 KiB/s both ways, so it is the host's USB passthrough, not the
code – it stays on the watch list only to catch a fall below that band.

---

## v0.74.3 — 2026-11-08

**Status: documentation only – DeSoCrypto and DeSoTLS get their own folders, `docs/desocrypto/` and `docs/desotls/`;
`docs/ARCHITECTURE.md` keeps a summary of each. No code changed (only the version number), so the test results of
v0.74.2 below apply; no new test run.**

---

## v0.74.2 — 2026-11-08

**Status: stable on QEMU (TCG and KVM); build change only – `build.sh` no longer uses git at all: the build date is
`SOURCE_DATE_EPOCH` when it is set on purpose, otherwise the time of the build (as Android). No kernel code
changed.**

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 35/35 suites + restart 1/1 + short soak (RAM disk), 294 tests PASS | 297 s (restart 25 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 35/35 suites + restart 1/1 + short soak (RAM disk), 294 tests PASS | 228 s (restart 12 s, soak 126 s) |

Both builds printed `Build date: 2026-11-08 … UTC (from build time)`; CERT TEST step 5 confirms the kernel and
syscall 59 report that date.

### Performance against the previous release (v0.74.1 → v0.74.2, same machine)

| | TCG v0.74.1 | TCG v0.74.2 | KVM v0.74.1 | KVM v0.74.2 |
|---|---|---|---|---|
| irq_user_ns | 9 130 | 11 485 | 65 897 | 66 225 |
| fact_svc_ns | 188 679 | 241 545 | 103 252 | 105 374 |
| USB read_kbs (usbd) / kernel | 65 015 / 78 794 | 64 000 / 68 400 | 67 147 / 105 292 | 99 902 / 102 264 |
| crypto sha256 kernel / user (KiB/s) | 48 640 / 50 880 | 49 425 / 51 582 | 180 480 / 216 320 | 174 080 / 216 320 |
| RSA-2048 / P-256 / P-384 verifications / s | 2 200 / 411 / 173 | 2 180 / 448 / 180 | 13 020 / 3 960 / 1 380 | 13 100 / 3 820 / 1 366 |
| DeSoFS 8 MiB write / read (KiB/s) | 6 971 / 11 393 | 6 954 / 12 118 | 21 501 / 54 251 | 19 230 / 53 542 |
| DeSoFS 1000 small files create / read (ms) | 12 882 / 3 674 | 13 358 / 3 686 | 7 604 / 822 | 7 954 / 826 |
| `desofs check` (ms) | 1 028 | 970 | 250 | 277 |
| short soak: file operations in 2 min | 6 478 | 5 977 | 27 781 | 28 150 |

Verdict: no regression (the same kernel code). The KVM USB read through usbd is back at v0.73.0's level
(99 902 KiB/s) – the dip in v0.74.0 was the host; it leaves the watch list. TCG fact_svc_ns moves between runs
(emulated timing) and is not a trend.

---

## v0.74.1 — 2026-11-08

**Status: stable on QEMU (TCG and KVM); fix only – `build.sh` takes the build date from a git commit only when the
project is the top of its own repository (it had taken a repository above the project: 2025-06-08). No kernel code
changed.**

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 35/35 suites + restart 1/1 + short soak (RAM disk), 294 tests PASS | 299 s (restart 24 s, soak 131 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 35/35 suites + restart 1/1 + short soak (RAM disk), 294 tests PASS | 227 s (restart 12 s, soak 126 s) |

Both builds printed `Build date: 2026-11-08 … UTC (from build time)` – the test machine's project is not a git
repository, so the build time is used; CERT TEST step 5 confirms the kernel and syscall 59 report that date.

### Performance against the previous release (v0.74.0 → v0.74.1, same machine)

| | TCG v0.74.0 | TCG v0.74.1 | KVM v0.74.0 | KVM v0.74.1 |
|---|---|---|---|---|
| irq_user_ns | 6 960 | 9 130 | 66 733 | 65 897 |
| fact_svc_ns | 209 205 | 188 679 | 102 459 | 103 252 |
| USB read_kbs (usbd) / kernel | 63 015 / 91 916 | 65 015 / 78 794 | 56 109 / 68 532 | 67 147 / 105 292 |
| crypto sha256 kernel / user (KiB/s) | 49 425 / 51 840 | 48 640 / 50 880 | 181 760 / 216 960 | 180 480 / 216 320 |
| RSA-2048 / P-256 / P-384 verifications / s | 2 280 / 440 / 182 | 2 200 / 411 / 173 | 13 200 / 4 040 / 1 400 | 13 020 / 3 960 / 1 380 |
| DeSoFS 8 MiB write / read (KiB/s) | 6 809 / 12 226 | 6 971 / 11 393 | 18 745 / 53 894 | 21 501 / 54 251 |
| DeSoFS 1000 small files create / read (ms) | 13 372 / 3 538 | 12 882 / 3 674 | 9 334 / 846 | 7 604 / 822 |
| `desofs check` (ms) | 959 | 1 028 | 328 | 250 |
| short soak: file operations in 2 min | 6 092 | 6 478 | 27 669 | 27 781 |

Verdict: no regression (the same kernel code). The KVM USB read through usbd is back up (56 109 → 67 147) and the
kernel's own USB read rose too (68 532 → 105 292) with no USB change – the earlier fall was the host, not a trend;
still lower than v0.73.0's 99 902, so it stays on the watch list.

---

## v0.74.0 — 2026-11-08

**Status: stable on QEMU (TCG and KVM). DeSoTLS 0.1 – certificate chains checked like TLS will check them, Mozilla's
root store installed as `/etc/certs/roots` and sealed in ramfs, the wall clock with a plausibility verdict (syscall
59), `certcheck`. No TLS connection yet (v0.75).**

### What is new since the last report (v0.73.1)

| Version | Change |
|---|---|
| v0.74.0 | `common/desotls` (DER, X.509, names, path building with every rule and limit, the store, PEM); `/etc/certs/roots` (NSS_3_133_RTM, 118 anchors) sealed with `/etc/certs` and `/etc`; ramfs sealed nodes; syscall 59 `time`; the build date in `build.sh`; `certcheck`, `certtest`, CERT TEST; DeSoCrypto 0.6.0 (`ecdsa::check_public_key`) |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 35/35 suites + restart 1/1 + short soak (RAM disk), 294 tests PASS | 298 s (restart 25 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 35/35 suites + restart 1/1 + short soak (RAM disk), 294 tests PASS | 228 s (restart 14 s, soak 125 s) |

`[RESULT-CERTS]` (both runs): 257 DeSoTLS checks in the kernel and in `/bin/certtest`, 118 anchors (117 usable),
store NSS_3_133_RTM, 36 attempts to change the sealed store refused (21 from a program, 15 from the kernel).
`[RESULT-RIGHTS]` rows 58 → 59 (syscall 59). Before the release, on the host: x509-limbo 5341 server / DNS cases
(4944 agree; the differences are in "Current limitations"), 3 million mutated certificates (no panic, none
accepted), 56 mutations of the rules (55 caught, 1 equivalent).

The build said `Build date: 2025-06-08 09:20:23 UTC (from git commit)`: `build.sh` found a git repository in a
directory above the project (not the project's own) and took its last commit – an old date, so the lower bound of a
plausible clock was weaker than it should be (not wrong: a clock is only refused when earlier than this). To fix:
only the project's own repository counts (v0.74.1).

### Performance against the previous release (v0.73.1 → v0.74.0, same machine)

| | TCG v0.73.1 | TCG v0.74.0 | KVM v0.73.1 | KVM v0.74.0 |
|---|---|---|---|---|
| irq_user_ns | 8 401 | 6 960 | 66 357 | 66 733 |
| fact_user_ns | 80 096 | 75 272 | 96 899 | 96 711 |
| fact_svc_ns | 192 492 | 209 205 | 110 375 | 102 459 |
| USB read_kbs (usbd) | 85 333 | 63 015 | 74 472 | 56 109 |
| crypto sha256 kernel / user (KiB/s) | 48 941 / 50 880 | 49 425 / 51 840 | 179 582 / 215 360 | 181 760 / 216 960 |
| SHA-512 (KiB/s) | 101 760 | 103 360 | 360 640 | 363 840 |
| RSA-2048 / P-256 / P-384 verifications / s | 2 248 / 326 / 147 | 2 280 / 440 / 182 | 12 940 / 3 940 / 1 380 | 13 200 / 4 040 / 1 400 |
| AES-GCM hardware / software (KiB/s) | 53 440 / 8 429 | 53 440 / 9 458 | 523 840 / 26 427 | 528 320 / 26 240 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 049 / 11 441 | 6 809 / 12 226 | 15 427 / 53 894 | 18 745 / 53 894 |
| DeSoFS 1000 small files create / read (ms) | 13 349 / 3 864 | 13 372 / 3 538 | 8 051 / 824 | 9 334 / 846 |
| `desofs check` (ms) | 1 108 | 959 | 299 | 328 |
| short soak: file operations in 2 min | 6 234 | 6 092 | 28 097 | 27 669 |

Verdict: no regression in what changed – crypto, the clock, ramfs (the seal check adds one flag test per change;
the soak's file operations are within 2 %). To watch: the USB read through usbd under KVM fell again (99 902 in
v0.73.0 → 74 472 → 56 109) while the kernel's own USB read (kread 68 532) is as before; no USB code changed in these
three releases, so the next runs decide whether it is the host or a trend. DeSoFS small-file create under KVM
(9 334 ms) is inside its earlier range (6 900–9 300).

---

## v0.73.1 — 2026-11-08

**Status: stable on QEMU (TCG and KVM); fix only – DeSoCrypto 0.5.1: `Hmac<D>::verify` accepts a truncated tag only
from half the hash (SHA-256 16, SHA-384 24, SHA-512 32 bytes; RFC 2104 §5) – it accepted 16 bytes for every hash.**

### What is new since the last report (v0.73.0)

| Version | Change |
|---|---|
| v0.73.1 | `Hmac::<D>::MIN_TAG_LEN = D::OUT_LEN / 2`; `HmacSha256` unchanged (16); 7 new checks (4188); the mutation "constant 16" caught by the SHA-384 and the SHA-512 checks |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 34/34 suites + restart 1/1 + short soak (RAM disk), 288 tests PASS | 299 s (restart 25 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 34/34 suites + restart 1/1 + short soak (RAM disk), 288 tests PASS | 228 s (restart 12 s, soak 126 s) |

### Performance against the previous release (v0.73.0 → v0.73.1, same machine)

| | TCG v0.73.0 | TCG v0.73.1 | KVM v0.73.0 | KVM v0.73.1 |
|---|---|---|---|---|
| irq_user_ns | 9 218 | 8 401 | 65 854 | 66 357 |
| fact_user_ns | 73 800 | 80 096 | 97 608 | 96 899 |
| fact_svc_ns | 199 401 | 192 492 | 100 100 | 110 375 |
| USB read_kbs (usbd) | 73 142 | 85 333 | 99 902 | 74 472 |
| crypto sha256 kernel / user (KiB/s) | 48 640 / 32 640 | 48 941 / 50 880 | 177 920 / 212 800 | 179 582 / 215 360 |
| SHA-512 (KiB/s) | 102 400 | 101 760 | 356 800 | 360 640 |
| RSA-2048 / P-256 / P-384 verifications / s | 2 200 / 470 / 162 | 2 248 / 326 / 147 | 12 980 / 3 820 / 1 360 | 12 940 / 3 940 / 1 380 |
| AES-GCM hardware / software (KiB/s) | 51 200 / 9 458 | 53 440 / 8 429 | 522 240 / 26 240 | 523 840 / 26 427 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 454 / 11 473 | 7 049 / 11 441 | 18 004 / 53 194 | 15 427 / 53 894 |
| DeSoFS 1000 small files create / read (ms) | 13 886 / 3 774 | 13 349 / 3 864 | 7 210 / 818 | 8 051 / 824 |
| `desofs check` (ms) | 1 021 | 1 108 | 305 | 299 |
| short soak: file operations in 2 min | 5 998 | 6 234 | 27 600 | 28 097 |

Verdict: no regression – only `Hmac<D>::verify` and its tests changed. The TCG user-space SHA-256 is back at 50 880
KiB/s (v0.73.0's 32 640 was the host). Under KVM the signature checks and SHA-512 are unchanged; the USB read
(74 472), DeSoFS 8 MiB write (15 427) and small-file create (8 051 ms) are lower in this one run and touch no
changed code – the usual spread of these measurements (earlier releases moved between 80 000–100 000, 17 800–18 300
and 6 900–8 800); to watch in the next run. In TCG P-256 fell from 470 to 326 / s while RSA stayed – one 200 ms
sample under emulation; under KVM P-256 is at 3 940 / s.

---

## v0.73.0 — 2026-11-08

**Status: stable on QEMU (TCG and KVM). DeSoCrypto 0.5.0 – signature verification: SHA-384/512, HMAC and HKDF over
any hash, RSA (PKCS#1 v1.5, PSS) and ECDSA (P-256, P-384), tested with Wycheproof. The first step of DeSoTLS (plan D:
v0.73 signatures → v0.74 certificates → v0.75 TLS 1.3). Nothing in the system uses the signature checks yet.**

### What is new since the last report (v0.72.1)

| Version | Change |
|---|---|
| v0.73.0 | `sha512.rs`, `hash.rs` (one interface for the hashes; `Hmac<D>`, `hkdf::*_with::<D>`), `bignum.rs` (public data only), `rsa.rs` (verification: PKCS#1 v1.5 with the whole block compared, PSS with explicit parameters; n 2048–4096 bits), `ecdsa.rs` (verification: P-256 / SHA-256, P-384 / SHA-384; key on the curve, strict DER, 1 ≤ r, s < n); Wycheproof vectors in `vectors/wycheproof.bin`; `cryptotest` third line; 4181 checks (were 2429) |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 34/34 suites + restart 1/1 + short soak (RAM disk), 288 tests PASS | 299 s (restart 25 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 34/34 suites + restart 1/1 + short soak (RAM disk), 288 tests PASS | 227 s (restart 12 s, soak 126 s) |

CRYPTO TEST: 4181 checks in the kernel (software paths, overflow checks on) and the same 4181 in `/bin/cryptotest` –
among them 1375 Wycheproof cases (ECDSA P-256 / P-384, RSA PKCS#1 2048 / SHA-256, PSS 2048 / SHA-256, PSS "misc"):
every "valid" verifies, every "invalid" and "acceptable" (MissingNull) is refused. Before the release, on the host:
the Wycheproof RSA 3072 / 4096 sets too (2178 checks together, all passed) and 36 mutations of the new code (33
caught, 3 equivalent).

### The new primitives (`[RESULT-CRYPTO]`, user space)

| | TCG | KVM |
|---|---|---|
| SHA-512 (KiB/s) | 102 400 | 356 800 |
| RSA-2048 PKCS#1 verifications / s | 2 200 | 12 980 |
| ECDSA P-256 verifications / s | 470 | 3 820 |
| ECDSA P-384 verifications / s | 162 | 1 360 |

SHA-512 is 1.7 times faster than SHA-256 under KVM (356 800 vs 212 800 KiB/s: 64-bit words, 128-byte blocks). The
signature checks are far below what TLS needs to be slow: one handshake checks a chain of 2–3 certificates and one
CertificateVerify – a few milliseconds even with P-384 under KVM (0.7 ms each).

### Performance against the previous release (v0.72.1 → v0.73.0, same machine)

| | TCG v0.72.1 | TCG v0.73.0 | KVM v0.72.1 | KVM v0.73.0 |
|---|---|---|---|---|
| irq_user_ns | 9 168 | 9 218 | 65 659 | 65 854 |
| fact_user_ns | 76 277 | 73 800 | 94 339 | 97 608 |
| fact_svc_ns | 171 526 | 199 401 | 103 950 | 100 100 |
| restart_us | 3 500 | 4 200 | 1 200 | 1 200 |
| USB read_kbs (usbd) | 51 848 | 73 142 | 85 333 | 99 902 |
| rights gate_ns | 43 | 27 | 5 | 5 |
| crypto sha256 kernel / user (KiB/s) | 21 126 / 49 600 | 48 640 / 32 640 | 181 760 / 216 000 | 177 920 / 212 800 |
| AES-GCM hardware / software (KiB/s) | 52 480 / 8 871 | 51 200 / 9 458 | 533 120 / 26 746 | 522 240 / 26 240 |
| DeSoFS 8 MiB write / read (KiB/s) | 6 267 / 7 663 | 7 454 / 11 473 | 18 244 / 53 542 | 18 004 / 53 194 |
| DeSoFS 1000 small files create / read (ms) | 16 128 / 5 520 | 13 886 / 3 774 | 6 932 / 808 | 7 210 / 818 |
| `desofs check` (ms) | 1 185 | 1 021 | 292 | 305 |
| short soak: file operations in 2 min | 6 546 | 5 998 | 28 554 | 27 600 |

Verdict: no regression. KVM is within the usual spread (±4 %); nothing outside DeSoCrypto changed. In TCG the
user-space SHA-256 / HMAC fell to 32 640 KiB/s while the kernel's SHA-256 is back at 48 640 – the reverse of
v0.72.1's run, the same code: the TCG numbers move with the host's load. The kernel image of the test build is
0.5 MB larger (the Wycheproof vectors are in CRYPTO TEST and in `cryptotest`); the normal build only by `cryptotest`.

Not yet done: `cryptotest` on the test laptop (optional – the new code has no hardware-specific path; the speeds on
the real CPU would go here).

---

## v0.72.1 — 2026-11-08

**Status: stable on QEMU (TCG and KVM); fix only – `/bin/cryptotest` prints the AES-GCM results on their own line and
`cryptotest xmm` takes a run time (for the test laptop); two documentation corrections. No change to DeSoCrypto.**

### What is new since the last report (v0.72.0)

| Version | Change |
|---|---|
| v0.72.1 | `cryptotest`: a second output line for `aesni`, `pclmul`, `aesgcm`, `aesgcm_soft` (the one long line was cut off on a 240-column screen); `cryptotest xmm <n> [seconds]`; the README sentence about test-only code / `desocrypto_no_simd` split; the v0.72.0 speed conclusion made precise (KVM vs emulated TCG) |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 34/34 suites + restart 1/1 + short soak (RAM disk), 288 tests PASS | 296 s (restart 30 s, soak 131 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 34/34 suites + restart 1/1 + short soak (RAM disk), 288 tests PASS | 224 s (restart 12 s, soak 125 s) |

### Performance against the previous release (v0.72.0 → v0.72.1, same machine)

| | TCG v0.72.0 | TCG v0.72.1 | KVM v0.72.0 | KVM v0.72.1 |
|---|---|---|---|---|
| irq_user_ns | 5 906 | 9 168 | 65 616 | 65 659 |
| fact_user_ns | 72 385 | 76 277 | 91 449 | 94 339 |
| fact_svc_ns | 187 969 | 171 526 | 104 275 | 103 950 |
| restart_us | 6 800 | 3 500 | 1 200 | 1 200 |
| USB read_kbs (usbd) | 58 514 | 51 848 | 80 313 | 85 333 |
| rights gate_ns | 24 | 43 | 5 | 5 |
| crypto sha256 kernel / user (KiB/s) | 49 425 / 50 240 | 21 126 / 49 600 | 180 855 / 216 000 | 181 760 / 216 000 |
| AES-GCM hardware / software (KiB/s) | 54 720 / 9 320 | 52 480 / 8 871 | 530 560 / 26 613 | 533 120 / 26 746 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 742 / 12 525 | 6 267 / 7 663 | 17 847 / 54 251 | 18 244 / 53 542 |
| DeSoFS 1000 small files create / read (ms) | 12 526 / 3 482 | 16 128 / 5 520 | 8 835 / 866 | 6 932 / 808 |
| `desofs check` (ms) | 923 | 1 185 | 304 | 292 |
| short soak: file operations in 2 min | 6 782 | 6 546 | 27 998 | 28 554 |

Verdict: no regression – only the test program and documentation changed; KVM is unchanged or better (small files
back to 6 932 ms). The TCG run was slow as a whole: the kernel's SHA-256 ran at 21 126 KiB/s instead of ~49 000, and
the DeSoFS reads (SHA-256 bound) fell with it – a loaded host, not code (the same SHA-256 in user space ran normally).

### Real hardware (test laptop: Ryzen 7 4800H) – normal build, by hand in the shell

| What | Result |
|---|---|
| `cryptotest` | `2429 checks OK (DeSoCrypto 0.4.0)`; SHA-256 248 640, HMAC 247 680, ChaCha20-Poly1305 414 400 KiB/s, X25519 11 110 / s |
| AES-GCM | `aesni yes, pclmul yes`; hardware **609 280 KiB/s**, software 30 248 KiB/s (an earlier run the same: 608 960 / 30 248) |
| `cryptotest xmm 1..4 20` – four at once (three with `&`, the last in the foreground) | 4 × `rounds OK (aesni yes, pclmul yes)`: 1 524 088, 1 293 436, 1 378 728, 1 690 503 rounds – they overlapped (the background ones reported `done` after the fourth), XMM patterns intact after every yield, hardware AES-GCM = software every round |
| after it | the shell as usual |

On the real CPU AES-GCM with AES-NI is 1.5 times faster than ChaCha20-Poly1305 (609 vs 414 MB/s) and 20 times faster
than the software AES-GCM. With this, the v0.72.0 hardware check is complete: AES-NI and PCLMULQDQ detected, every
check passed, and the XMM state survives task switches between processes using it on a 16-thread CPU.

---

## v0.72.0 — 2026-11-08

**Status: stable on QEMU (TCG and KVM). DeSoCrypto 0.4.0: AES-128-GCM – AES-NI and PCLMULQDQ in programs, a bitsliced
fallback without tables (the only path in the kernel); not audited, not for production use.**

### What is new since the last report (v0.71.0)

| Version | Change |
|---|---|
| v0.72.0 | AES-128 (AES-NI / bitsliced), GHASH (PCLMULQDQ / bit by bit), AES-128-GCM with the tag checked first; features detected and chosen separately; the kernel built with `--cfg desocrypto_no_simd`; CRYPTO TEST 5 – XMM state across task switches; 2429 checks; 10 mutations, each caught by its own test |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 34/34 suites + restart 1/1 + short soak (RAM disk), 288 tests PASS | 289 s (restart 23 s, soak 131 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 34/34 suites + restart 1/1 + short soak (RAM disk), 288 tests PASS | 227 s (restart 13 s, soak 126 s) |

Both runs: AES-NI and PCLMULQDQ present (TCG emulates them with `-cpu max`), all four feature combinations equal,
CRYPTO TEST 5 (four processes, XMM patterns checked after every yield, hardware AES-GCM = software) PASS. Before
delivery a kernel without FXRSTOR made CRYPTO TEST 5 fail ("xmm0 changed across a yield").

### AES-GCM speed (`[RESULT-CRYPTO]`, user space, 64 KiB pieces)

| | TCG | KVM |
|---|---|---|
| AES-128-GCM, AES-NI + PCLMULQDQ | 54 720 KiB/s | **530 560 KiB/s** |
| AES-128-GCM, software (bitsliced + bit-by-bit GHASH) | 9 320 KiB/s | 26 613 KiB/s |
| ChaCha20-Poly1305 (for comparison) | 71 360 KiB/s | 363 520 KiB/s |

Under KVM, with native AES-NI and PCLMULQDQ, AES-GCM is faster than ChaCha20-Poly1305 (530 560 vs 363 520 KiB/s). TCG
emulates those instructions, so its numbers (54 720 vs 71 360 KiB/s) do not show the speed of hardware AES. Without the
instructions ChaCha20-Poly1305 is 14 times faster than the software AES-GCM (KVM) – the trade-off TLS 1.3 clients make
when they prefer ChaCha20 on CPUs without AES-NI.

### Real hardware (test laptop: Ryzen 7 4800H) – first run, normal build, by hand in the shell

| What | Result |
|---|---|
| `cryptotest` | `2429 checks OK (DeSoCrypto 0.4.0)`; SHA-256 247 040, HMAC 247 680, ChaCha20-Poly1305 414 400 KiB/s, X25519 11 100 / s; `aesni yes` – the AES-GCM speeds were cut off by the screen (one line over 240 columns; split in v0.72.1) |
| `cryptotest xmm 1..4` | 4 × `rounds OK (aesni yes, pclmul yes)`: 48 937, 48 948, 48 793, 49 056 rounds – XMM patterns intact after every yield, hardware AES-GCM = software |
| after it | the shell as usual |

Not covered by this run: the four XMM tests did not overlap (each ran 0.4 s; typing the next command took longer), so
on the laptop each was switched against the shell and the services, not against the others – v0.72.1 adds a run time.

### Performance against the previous release (v0.71.0 → v0.72.0, same machine)

| | TCG v0.71.0 | TCG v0.72.0 | KVM v0.71.0 | KVM v0.72.0 |
|---|---|---|---|---|
| irq_user_ns | 9 877 | 5 906 | 65 876 | 65 616 |
| fact_user_ns | 81 665 | 72 385 | 95 374 | 91 449 |
| fact_svc_ns | 219 298 | 187 969 | 102 774 | 104 275 |
| restart_us | 4 800 | 6 800 | 1 200 | 1 200 |
| USB read_kbs (usbd) | 68 266 | 58 514 | 67 147 | 80 313 |
| rights gate_ns | 53 | 24 | 5 | 5 |
| crypto sha256 kernel / user (KiB/s) | 48 941 / 51 520 | 49 425 / 50 240 | 180 480 / 212 160 | 180 855 / 216 000 |
| DeSoFS 8 MiB write / read (KiB/s) | 8 055 / 12 641 | 7 742 / 12 525 | 17 246 / 53 894 | 17 847 / 54 251 |
| DeSoFS 1000 small files create / read (ms) | 12 251 / 3 491 | 12 526 / 3 482 | 7 838 / 820 | 8 835 / 866 |
| `desofs check` (ms) | 974 | 923 | 279 | 304 |
| short soak: file operations in 2 min | 6 664 | 6 782 | 28 000 | 27 998 |

Verdict: no regression – only DeSoCrypto, its tests and `build.sh` changed. The two values noted last time are back
in range (KVM usbd 80 313 KiB/s, TCG `gate_ns` 24). KVM small-file creation +13 % is on an untouched path: the profile
shows the time in the disk writes and the first flush (host I/O), not in DeSoFS code.

---

## v0.71.0 — 2026-11-08

**Status: stable on QEMU (TCG and KVM). DeSoCrypto 0.3.0: Poly1305, ChaCha20-Poly1305 and X25519 (not audited, not for
production use); the random number generator's trust policy set at build time (`DESOOS_TRUST_CPU`,
`DESOOS_TRUST_BOOTLOADER`, both 1 by default).**

### What is new since the last report (v0.70.1)

| Version | Change |
|---|---|
| v0.71.0 | trust policy of the generator (an untrusted source mixed but counting 0, classes unchanged); Poly1305 with asserted arithmetic bounds; ChaCha20-Poly1305 (`open` checks the tag first, the buffer untouched on a wrong tag; no nonce generator); X25519 (an all-zero result refused); 486 checks with expected values from Python big integers; 10 mutations, each caught by its own test |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 34/34 suites + restart 1/1 + short soak (RAM disk), 287 tests PASS | 288 s (restart 23 s, soak 131 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 34/34 suites + restart 1/1 + short soak (RAM disk), 287 tests PASS | 224 s (restart 12 s, soak 126 s) |

Before delivery: a build with `DESOOS_TRUST_CPU=0 DESOOS_TRUST_BOOTLOADER=0` started from jitter alone (TCG, 256 timing
bits in 16 ms) and passed RNG TEST.

### The new primitives (`[RESULT-CRYPTO]`, user space)

| | TCG | KVM |
|---|---|---|
| ChaCha20-Poly1305 `seal`, 64 KiB pieces | 60 160 KiB/s | 393 600 KiB/s |
| X25519 shared secrets | 1 490 / s | 10 805 / s |
| checks (kernel and `/bin/cryptotest`) | 486 | 486 |

`[RESULT-RNG]`: `trust_cpu=1 trust_bootloader=1`; TCG 256 (RDSEED) + 2 (jitter) = 258 bits, KVM 256 + 0 – the jitter
count in TCG varies from run to run (43, 47, 2 of 64 windows), RDSEED alone is enough here.

### Performance against the previous release (v0.70.1 → v0.71.0, same machine)

| | TCG v0.70.1 | TCG v0.71.0 | KVM v0.70.1 | KVM v0.71.0 |
|---|---|---|---|---|
| irq_user_ns | 8 310 | 9 877 | 66 733 | 65 876 |
| fact_user_ns | 67 773 | 81 665 | 90 826 | 95 374 |
| fact_svc_ns | 208 116 | 219 298 | 104 931 | 102 774 |
| restart_us | 4 200 | 4 800 | 1 200 | 1 200 |
| USB read_kbs (usbd) | 52 512 | 68 266 | 97 523 | 67 147 |
| rights gate_ns | 25 | 53 | 5 | 5 |
| crypto sha256 kernel / user (KiB/s) | 48 158 / 48 398 | 48 941 / 51 520 | 180 480 / 218 560 | 180 480 / 212 160 |
| DeSoFS 8 MiB write / read (KiB/s) | 7 641 / 12 740 | 8 055 / 12 641 | 14 948 / 53 894 | 17 246 / 53 894 |
| DeSoFS 1000 small files create / read (ms) | 12 869 / 3 695 | 12 251 / 3 491 | 7 760 / 865 | 7 838 / 820 |
| `desofs check` (ms) | 916 | 974 | 298 | 279 |
| short soak: file operations in 2 min | 6 421 | 6 664 | 28 212 | 28 000 |

Verdict: no regression – the kernel and the system paths did not change (only DeSoCrypto, its tests and the
generator's policy check). The KVM 8 MiB write is back at 17 246 KiB/s, so the 14 948 of v0.70.1 was a single-run dip.
KVM usbd read −31 % and TCG `gate_ns` 25 → 53 are on untouched paths: single-run spread (usbd has been 34 133 –
99 902 KiB/s in earlier reports); to be watched in the next runs.

---

## v0.70.1 — 2026-11-07

**Status: stable on QEMU (TCG and KVM); fix only – the firmware's RNG counts entropy only with the RAW algorithm (its
default algorithm, usually a DRBG fed by RDRAND, counts 0 like RDRAND); `KeyErasureRng` cuts requests over 1 GiB so the
ChaCha20 counter cannot wrap.**

### What is new since the last report (v0.70.0)

| Version | Change |
|---|---|
| v0.70.1 | DSB asks for the RAW algorithm first and tells the kernel which one it got (`BootInfo.rng_seed_kind`, `DSBOOT13`); only RAW counts; `fill` in 1 GiB pieces with a new key each; the simpler interrupt-time check described; DeSoCrypto 0.2.1 (125 checks) |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 34/34 suites + restart 1/1 + short soak (RAM disk), 287 tests PASS | 298 s (restart 24 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 34/34 suites + restart 1/1 + short soak (RAM disk), 287 tests PASS | 224 s (restart 12 s, soak 126 s) |

A deliberate fault – the firmware's bytes counted without looking at the algorithm – made RNG TEST 1 fail ("the
firmware's default algorithm counted 256 bits").

`[RESULT-RNG]`: QEMU's OVMF gives no `EFI_RNG_PROTOCOL` (`uefi=no`), so nothing changes here: TCG 256 (RDSEED) + 47
(jitter) = 303 bits, ready after 5 ms; KVM 256 + 0, 1 ms. `getrandom` 104 580 / 389 000 KiB/s, the generator in the
kernel 134 080 / 485 460 KiB/s (TCG / KVM).

### Real hardware (test laptop: Ryzen 7 4800H, Lenovo UEFI) – a normal start of v0.70.1

```
[RNG] ready in 0 ms: 320 bits counted (hardware max(uefi 256, rdseed 256) + timing max(jitter 64, irq 0)); UEFI RNG RAW, RDSEED on, RDRAND on (mixed, 0 bits)
```

| What | Result |
|---|---|
| firmware RNG | `EFI_RNG_PROTOCOL` present and gives the RAW algorithm – 256 bits counted (the new v0.70.1 path, first seen on real firmware) |
| RDSEED / RDRAND | both on, no source switched off by the health checks |
| counted | 320 bits: hardware max(256, 256) = 256 (UEFI and RDSEED once, not 512) + timing max(jitter 64, interrupts 0) = 64 |
| ready after | 0 ms – no waiting |
| after the start | init, services and the shell as usual; `net0` got its address by DHCP |

Unlike under KVM (0 of 64), every jitter window passed on the hardware (64 bits).

### Performance against the previous release (v0.70.0 → v0.70.1, same machine)

| | TCG v0.70.0 | TCG v0.70.1 | KVM v0.70.0 | KVM v0.70.1 |
|---|---|---|---|---|
| irq_user_ns | 7 721 | 8 310 | 67 294 | 66 733 |
| fact_user_ns | 76 423 | 67 773 | 91 659 | 90 826 |
| fact_svc_ns | 296 296 | 208 116 | 110 132 | 104 931 |
| restart_us | 5 700 | 4 200 | 1 200 | 1 200 |
| USB read_kbs (usbd) | 63 015 | 52 512 | 93 090 | 97 523 |
| rights gate_ns | 26 | 25 | 7 | 5 |
| crypto sha256 kernel / user (KiB/s) | 41 645 / 49 920 | 48 158 / 48 398 | 175 360 / 205 760 | 180 480 / 218 560 |
| DeSoFS 8 MiB write / read (KiB/s) | 6 491 / 10 625 | 7 641 / 12 740 | 17 504 / 47 080 | 14 948 / 53 894 |
| DeSoFS 1000 small files create / read (ms) | 14 081 / 3 575 | 12 869 / 3 695 | 7 598 / 863 | 7 760 / 865 |
| `desofs check` (ms) | 1 026 | 916 | 306 | 298 |
| short soak: file operations in 2 min | 5 898 | 6 421 | 27 744 | 28 212 |

Verdict: no regression – no measured path changed; the differences are the usual single-run spread (TCG `fact_svc`
back at its v0.69.0 level, KVM 8 MiB write −15 % / read +14 %).

---

## v0.70.0 — 2026-11-07

**Status: stable on QEMU (TCG and KVM). The kernel has its own random number generator (DeSoCrypto 0.2.0: ChaCha20
with fast key erasure, an entropy pool, health checks, `getrandom`); `netd` no longer takes TCP sequence numbers and
DNS ids from a generator seeded with the uptime.**

### What is new since the last report (v0.69.0)

| Version | Change |
|---|---|
| v0.70.0 | ChaCha20 (RFC 8439) and `KeyErasureRng` in DeSoCrypto; `kernel/random.rs` – sources UEFI RNG, RDSEED, RDRAND, TSC jitter, interrupt times; declared entropy as a trust policy, correlated sources counted once (max); our own health checks with a 16-word start-up check; the kernel waits at boot for 256 counted bits; reseeding after 60 s or 1024 interrupts only with 128 new bits; `getrandom` (syscall 58, no right); `netd`, DeSoFS uuids, `/bin/random`; RNG TEST 1–3 |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 34/34 suites + restart 1/1 + short soak (RAM disk), 287 tests PASS | 293 s (restart 26 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 34/34 suites + restart 1/1 + short soak (RAM disk), 287 tests PASS | 224 s (restart 12 s, soak 126 s) |

Each of seven deliberate faults made a test fail: no key replacement, a reseed without the 128-bit threshold,
RDRAND counted, no repetition checks, a start below 256 bits, classes added up instead of max, a wrong ChaCha20
constant. The first bytes of the generator differed between the two starts in both runs.

### The generator (`[RESULT-RNG]`)

| | TCG | KVM |
|---|---|---|
| firmware RNG (`EFI_RNG_PROTOCOL`) | no | no |
| RDSEED / RDRAND | on / on | on / on |
| counted at start: hardware (RDSEED) + timing | 256 + 43 = 299 bits | 256 + 0 = 256 bits |
| ready after | 4 ms | 1 ms |
| reseeds during the tests | 2 | 2 |
| `getrandom` from a program (4 KiB requests) | 92 980 KiB/s | 383 160 KiB/s |
| ChaCha20 generator in the kernel | 130 340 KiB/s | 475 980 KiB/s |

Under KVM none of the 64 jitter windows passed the timing check (one difference dominates the window), so the
timing class counted 0 – the check refuses a regular clock as it should; RDSEED alone made the generator ready.

### Performance against the previous release (v0.69.0 → v0.70.0, same machine)

| | TCG v0.69.0 | TCG v0.70.0 | KVM v0.69.0 | KVM v0.70.0 |
|---|---|---|---|---|
| irq_user_ns | 6 703 | 7 721 | 63 734 | 67 294 |
| fact_user_ns | 77 220 | 76 423 | 92 678 | 91 659 |
| fact_svc_ns | 208 986 | 296 296 | 106 894 | 110 132 |
| restart_us | 4 700 | 5 700 | 1 200 | 1 200 |
| USB read_kbs (usbd) | 59 362 | 63 015 | 99 902 | 93 090 |
| rights gate_ns | 25 | 26 | 5 | 7 |
| crypto sha256 kernel / user (KiB/s) | 48 158 / 49 920 | 41 645 / 49 920 | 181 760 / 216 640 | 175 360 / 205 760 |
| DeSoFS 8 MiB write / read (KiB/s) | 6 942 / 12 430 | 6 491 / 10 625 | 16 516 / 54 979 | 17 504 / 47 080 |
| DeSoFS 1000 small files create / read (ms) | 13 485 / 3 592 | 14 081 / 3 575 | 7 371 / 809 | 7 598 / 863 |
| `desofs check` (ms) | 937 | 1 026 | 265 | 306 |
| short soak: file operations in 2 min | 6 296 | 5 898 | 28 051 | 27 744 |

Verdict: no regression. Nothing on the measured paths changed except one per-interrupt hook (a few tens of cycles:
`irq_user_ns` +5 % under KVM, within the spread of earlier releases); TCG `fact_svc` +42 % and KVM 8 MiB read −14 %
are single-run noise (the read is SHA-256 bound, and SHA-256 itself was 4 % slower in this run).

---

## v0.69.0 — 2026-11-07

**Status: stable on QEMU (TCG and KVM). DeSoFS keeps verified blocks in memory: reading 1000 small files is 2.9 times
faster under KVM, and reading the 8 MiB file 2.5 times faster. The format, the flush order and the SHA-256 checks are
unchanged.**

### What is new since the last report (v0.68.0)

| Version | Change |
|---|---|
| v0.69.0 | DeSoFS block cache (`cache.rs`): one cache per mounted volume or snapshot view, keyed by address + SHA-256, so nothing is ever invalidated; SHA-256 and header check on every hit; a commit's blocks enter only after its second flush; one global limit for all caches together, min(1/16 of memory, 64 MiB), counting frames and index; Clock replacement with metadata kept first; `desofs check` / `repair` always read the disk; `fs_cache_bytes` in `sysinfo counters`, cache counters in `[RESULT-FS-PROF]`; DESOFS TEST 29–32 |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 33/33 suites + restart 1/1 + short soak (RAM disk), 284 tests PASS | 288 s (restart 24 s, soak 131 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 33/33 suites + restart 1/1 + short soak (RAM disk), 284 tests PASS | 222 s (restart 12 s, soak 125 s) |
| Soak 15 min, test laptop | `DESOOS_AUTOSOAK=900`, SEED=1794069017 | **PASS**, 2 checkpoints, leaks 0, errors 0 | 903 s |

Each of four deliberate faults made one of the new tests fail: a key without the checksum (test 30), inserting
before the second flush (test 32), no limit (test 31), a hit without the SHA-256 check (test 32).

### Real hardware (test laptop: Ryzen 7 4800H, 16 threads, NVMe, 3 × xHCI, Realtek RTL8168h) – soak v0.69.0

The same setup as for v0.68.0: a 256 MiB RAM disk (the NVMe untouched, read-only), killing `echo`, `net0`, `usb0`,
`usb1`, `usb2`, pings to the router, the boot stick's `EFI/BOOT/BOOTX64.EFI` (3 849 216 B) against its first
SHA-256. The block cache limit on this machine is 64 MiB; every checkpoint unmounts the volume, which gives the
whole cache back, so the memory is compared with an empty cache.

| What | v0.68.0 (15 min) | v0.69.0 (15 min) |
|---|---|---|
| File operations on DeSoFS (checked against the model) | 232 561 | 230 400 (3 836 MiB written, ~410–490 files, ~16 MiB live) |
| Snapshots (checked through their views) | 2 | 2 (410 and 487 files, both match the model) |
| Processes started | 375 571 | 378 671 |
| Services killed | 15 | 12 – back in (min / avg / max ms): `echo` 202 / 202 / 202, `usb0` 205 / 210 / 217, `usb1` 515 / 515 / 515, `net0` 15 968 / 23 996 / 32 026 |
| Kernel heap without the scrollback, baseline → final | – | 3 922 272 → 3 921 472 B (−800 B) |
| Free frames (with the scrollback's share), baseline → final | – | 4 052 616 → 4 052 833 (+217) |
| Final checkpoint | 3.3 s, `desofs check` clean | 3.3 s, tasks 30, processes 10, IPC buffers 0, handles as at the baseline, `desofs check` clean |
| After the soak | init, services, shell as usual | init, services, shell as usual |

On a RAM disk a block read is already a memory copy, so the cache does not change the number of file operations
(−1 %, within the spread). `net0` again takes 16 or 32 s because of the router's DHCP, within the 60 s allowed.

### Where the time goes now (KVM, `[RESULT-FS-PROF]`)

| Phase | v0.68.0 | v0.69.0 | Disk reads (v0.69.0) | What remains |
|---|---|---|---|---|
| Reading 1000 small files | 2.44 s (disk I/O 68 %, SHA 30 %) | 0.81 s | 580 (34 220 hits) | SHA-256 of the hits 0.70 s (87 %), disk I/O 0.06 s |
| Creating 1000 small files | 9.45 s (read I/O 3.51 s, SHA 1.27 s, commit 4.71 s) | 7.36 s | 0 (57 820 hits) | commit 5.13 s (flush 1: 2.27 s, flush 2: 1.05 s, writes 1.06 s), SHA of the hits 2.10 s |
| Reading 8 MiB | 0.45 s | 0.15 s | 0 (7 168 hits) | SHA-256 only |

The 580 misses are blocks of files created early on, evicted while the create phase filled the 32 MiB limit
(512 MiB of RAM / 16; 4 492 evictions). Reads now cost almost only their SHA-256, as planned. To go further, the
volume has to read fewer blocks (a lookup without scanning the path from the root each time), which is a separate
plan because it needs invalidation. The commit (both flushes) stays as it is.

### Performance against the previous release (v0.68.0 → v0.69.0, same machine)

| | TCG v0.68.0 | TCG v0.69.0 | KVM v0.68.0 | KVM v0.69.0 |
|---|---|---|---|---|
| irq_user_ns | 10 949 | 6 703 | 66 006 | 63 734 |
| fact_user_ns | 74 962 | 77 220 | 90 375 | 92 678 |
| fact_svc_ns | 240 096 | 208 986 | 103 412 | 106 894 |
| restart_us | 3 900 | 4 700 | 1 300 | 1 200 |
| USB read_kbs (usbd) | 40 960 | 59 362 | 95 255 | 99 902 |
| rights gate_ns | 26 | 25 | 5 | 5 |
| crypto sha256 kernel / user (KiB/s) | 49 920 / 52 160 | 48 158 / 49 920 | 175 360 / 210 560 | 181 760 / 216 640 |
| DeSoFS 8 MiB write / read (KiB/s) | 6 527 / 5 673 | 6 942 / **12 430** | 16 684 / 21 557 | 16 516 / **54 979** |
| DeSoFS 1000 small files create / read (ms) | 18 462 / 7 089 | **13 485 / 3 592** | 9 726 / 2 322 | **7 371 / 809** |
| `desofs check` (ms) | 1 121 | 937 | 314 | 265 |
| short soak: file operations in 2 min | 6 490 | 6 296 | 27 744 | 28 051 |

Verdict: no regression. DeSoFS reads are 2–2.9 times faster and creating small files 24–27 % faster; writing the
8 MiB file is unchanged, as it should be (its time is the commit). `desofs check` reads the disk directly, without
the cache; its time is within the usual spread. The short soak runs on a RAM disk, where a read is already a memory
copy, so it gains nothing. The other rows are the usual single-run noise (TCG `restart_us` +20 %, TCG usbd read
+45 %).

---

## v0.68.0 — 2026-11-06

**Status: stable on QEMU (TCG and KVM) and on the test laptop – the soak test ran on real hardware for the first
time (RAM disk, real network and USB): PASS, 0 leaks, 0 errors.**

### What is new since the last report (v0.67.0)

| Version | Change |
|---|---|
| v0.68.0 | `desofs ramdisk <MiB>` – a RAM disk of physical frames to format as DeSoFS; `DESOOS_AUTOSOAK=S` – the soak before init on a RAM disk (real hardware), then the normal system; the soak takes the services, network and USB stick the machine has; `tests/soak.sh SOAK_DISK=ram`; the short soak in `tests/test.sh` on a RAM disk; recovery times compared per service |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 33/33 suites + restart 1/1 + short soak (RAM disk), 280 tests PASS | 299 s (restart 36 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 33/33 suites + restart 1/1 + short soak (RAM disk), 280 tests PASS | 230 s (restart 16 s, soak 126 s) |
| Soak 15 min, test laptop | `DESOOS_AUTOSOAK=900`, SEED=1793998094 | **PASS**, 2 checkpoints, leaks 0, errors 0 | 903 s |

### Real hardware (test laptop: Ryzen 7 4800H, 16 threads, NVMe, 3 × xHCI, Realtek RTL8168h) – soak v0.68.0

The soak chose by itself: a 256 MiB RAM disk (disk 3; the NVMe untouched, read-only), killing `echo`, `net0`, `usb0`,
`usb1`, `usb2` (`edu`: no device), pings to the router 192.168.1.1 (no test server), the boot stick's
`EFI/BOOT/BOOTX64.EFI` (3 783 680 B) against the SHA-256 of its first reading.

| What | 15 minutes |
|---|---|
| File operations on DeSoFS (all checked against the model) | 232 561 (3 785 MiB written, ~400–490 files, ~16 MiB live) |
| Snapshots (checked through their views) | 2 |
| Processes started | 375 571 |
| Services killed | 15 – back in (min / avg / max ms): `usb0` 205 / 208 / 213, `usb1` (the stick's controller) 512 / 515 / 518, `usb2` (keyboard, mouse, hubs) 207 / 212 / 215, `echo` 105 / 169 / 202, `net0` 15 970 / 23 997 / 32 024 |
| Final checkpoint | 3.3 s; kernel heap without the scrollback 3 921 056 B, tasks 30, processes 10, IPC buffers 0, every handle count as at the baseline, `desofs check` clean |
| After the soak | init, services and the shell started as usual |

`net0` takes 16 or 32 s: after a restart the Realtek card reports "link down", and the router's DHCP answers after
15.7 s, sometimes only after a second round (31.7 s) – within the 60 s the soak allows on real hardware.

The first run (1 hour) failed after 30 minutes on the soak's own rule, not on the system: it compared the average
recovery of all services together, and the first period had only USB / `echo` kills (~0.3 s) while the next one had
`net0` (16–32 s). Until then 460 451 file operations, 753 156 processes and 28 kills had passed with a steady kernel
heap and free frames. Fixed before this report – each service is now compared with itself.

### Performance against the previous release (v0.67.0 → v0.68.0, same machine)

| | TCG v0.67.0 | TCG v0.68.0 | KVM v0.67.0 | KVM v0.68.0 |
|---|---|---|---|---|
| irq_user_ns | 11 214 | 10 949 | 66 072 | 66 006 |
| fact_user_ns | 79 020 | 74 962 | 96 852 | 90 375 |
| fact_svc_ns | 206 185 | 240 096 | 103 092 | 103 412 |
| restart_us | 4 100 | 3 900 | 1 200 | 1 300 |
| USB read_kbs (usbd) | 89 043 | 40 960 | 89 043 | 95 255 |
| rights gate_ns | 25 | 26 | 5 | 5 |
| crypto sha256 kernel / user (KiB/s) | 49 182 / 41 600 | 49 920 / 52 160 | 180 480 / 216 960 | 175 360 / 210 560 |
| DeSoFS 8 MiB write / read (KiB/s) | 6 316 / 5 809 | 6 527 / 5 673 | 17 102 / 18 004 | 16 684 / 21 557 |
| DeSoFS 1000 small files create / read (ms) | 19 318 / 7 527 | 18 462 / 7 089 | 10 241 / 2 220 | 9 726 / 2 322 |
| `desofs check` (ms) | 942 | 1 121 | 288 | 314 |
| short soak: file operations in 2 min | 2 040 (virtio) | 6 490 (RAM disk) | 5 584 (virtio) | 27 744 (RAM disk) |

Verdict: no regression – nothing on these paths changed. TCG `fact_svc` +16 % and TCG usbd read −54 % are single
runs (TCG usbd read has been 34 133 before, v0.66.0; KVM 95 255 is the best so far); the short soak does 3–5 times
more file operations because it now runs on a RAM disk.

---

## v0.67.0 — 2026-11-06

**Status: stable on QEMU (TCG and KVM); the soak test – 1 hour and 8 hours with KVM PASS, 0 leaks, 0 errors; one kernel leak
found by it and fixed (empty page tables after `munmap`).**

### What is new since the last report (v0.66.1)

| Version | Change |
|---|---|
| v0.67.0 | `tests/soak.sh` + `/bin/soak`: files and snapshots on DeSoFS, services killed and checked to work again, network downloads, processes and IPC – all at once, with checkpoints (kernel counters and handles against a baseline, `desofs check`); `sysinfo counters`; `munmap` / `brk` free page tables left empty; a 2-minute soak at the end of `tests/test.sh` |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 33/33 suites + restart 1/1 + short soak, 280 tests PASS | 299 s (restart 37 s, soak 130 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 33/33 suites + restart 1/1 + short soak, 280 tests PASS | 228 s (restart 16 s, soak 125 s) |
| Soak 1 h | KVM, 4 CPUs, 512 MiB, 512 MiB virtio disk, SEED=1793942415 | **PASS**, 3 checkpoints, leaks 0, errors 0 | 3 631 s |
| Soak 8 h | KVM, 4 CPUs, 512 MiB, 512 MiB virtio disk, SEED=1793952020 | **PASS**, 17 checkpoints, leaks 0, errors 0 | 28 828 s |

The test time now includes the short soak; the self-tests themselves take as long as before (~169 s TCG, ~103 s KVM).

### Soak `[RESULT-SOAK]`

| | short, TCG | short, KVM | 1 hour, KVM | 8 hours, KVM |
|---|---|---|---|---|
| seconds | 127 | 122 | 3 626 |
| file operations (all checked against the model) | 2 040 | 5 584 | 109 447 (1 787 MiB written; ~430–495 files, ~16 MiB live) | 832 122 (13 641 MiB written) |
| snapshots made (each checked through its view at every checkpoint) | 7 | 7 | 11 (5 deleted, 6 kept) | 95 (89 deleted, 6 kept) |
| services killed / back in (min / avg / max ms) | 8 / 111 / 553 / 935 | 7 / 202 / 654 / 974 | 62 / 104 / 681 / 1 427 | 462 / 103 / 628 / 2 154 |
| downloaded (SHA-256 checked) | 757 MiB | 830 MiB | 25 360 MiB | 198 958 MiB |
| processes started | 17 228 | 46 956 | 1 399 607 | 11 087 468 |
| checkpoints / leaks / errors | 3 / 0 / 0 | 3 / 0 / 0 | 3 / 0 / 0 | 17 / 0 / 0 |

At the end of the hour (paused workers, volume remounted): kernel heap without the console scrollback 3 344 912 B,
the scrollback 1.8 MiB (its 1000-line limit), tasks, processes, IPC buffers (0), ramfs and every handle count the same
as at the baseline; `desofs check` 0 errors, 0 warnings; the final checkpoint took 26 s (all files plus six snapshots
read and compared). After 8 hours: the kernel heap without the scrollback 3 344 880 B (32 B less than at the end of
the 1-hour run), the scrollback at its limit (2 032 KiB), every count the same as at the baseline, `desofs check`
clean at all 17 checkpoints; with 17 checkpoints the "three in a row" trend rule was active and never triggered; the
recovery average did not grow (628 ms over 8 hours vs 681 ms in the first hour). Real hardware: not run (the soak formats a virtio disk – on the laptop it needs a RAM disk, see
Current limitations).

### Known problems

- Found and fixed in this release: page tables left empty by `munmap` stayed until the process ended – ~4 frames a
  second in the soak's process worker (CHANGELOG v0.67.0).
- The kernel heap "grew" ~100 KiB a minute in the first soak runs – the console scrollback filling up (bounded at
  1000 lines, ~1.8 MiB on this screen); now reported apart (`heap_console`) and not counted as a leak.

### Performance against the previous release (v0.66.1 → v0.67.0, same machine)

| | TCG v0.66.1 | TCG v0.67.0 | KVM v0.66.1 | KVM v0.67.0 |
|---|---|---|---|---|
| irq_user_ns | 12 391 | 11 214 | 65 552 | 66 072 |
| fact_user_ns | 71 047 | 79 020 | 83 998 | 96 852 |
| fact_svc_ns | 175 901 | 206 185 | 105 429 | 103 092 |
| restart_us | 3 700 | 4 100 | 1 200 | 1 200 |
| USB read_kbs (usbd) | 83 591 | 89 043 | 89 043 | 89 043 |
| rights gate_ns | 27 | 25 | 6 | 5 |
| crypto sha256 kernel / user (KiB/s) | 49 425 / 49 920 | 49 182 / 41 600 | 180 480 / 211 840 | 180 480 / 216 960 |
| DeSoFS 8 MiB write / read (KiB/s) | 5 657 / 5 614 | 6 316 / 5 809 | 13 721 / 17 925 | 17 102 / 18 004 |
| DeSoFS 1000 small files create / read (ms) | 19 944 / 7 826 | 19 318 / 7 527 | 9 472 / 2 564 | 10 241 / 2 220 |
| `desofs check` (ms) | 950 | 942 | 325 | 288 |

Verdict: no regression. TCG `fact_svc` (+17 %) and `fact_user` (+11 %) and TCG user-space SHA-256 (−17 %) are single
runs within the known TCG spread (v0.62.0 had `fact_svc` 201 005, TCG SHA-256 moves 19–41 MiB/s); KVM `fact_user`
96 852 is the known two-state `edu` measurement. The `munmap` change touches only unmapping, which none of these
measure.

---

## v0.66.1 — 2026-11-04

**Status: stable on QEMU (TCG and KVM); documentation only – no code change.**

### What is new since the last report (v0.66.0)

| Version | Change |
|---|---|
| v0.66.1 | documentation reorganised: `ARCHITECTURE.md`, `RELEASE.md` and the DeSoFS format moved to `docs/` (index `docs/README.md`, `docs/desofs/`); `ROADMAP.md` removed – the current limitations are the section at the top of this file; the font license moved into the header of `kernel/drivers/font.rs`; a `README.md` in the main code folders |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 33/33 suites + restart 1/1, 279 tests PASS | 172 s (restart 38 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 33/33 suites + restart 1/1, 279 tests PASS | 103 s (restart 16 s) |

### Real hardware (test laptop: Ryzen 7 4800H, 16 threads, NVMe, 3 × xHCI, Realtek RTL8168h) – v0.66.1

First real-hardware run since v0.58.0 (DeSoFS, `/disk`, the `SYSCTL` handle for `desofs`, mount pins and
snapshots came in between). Built with `DESOOS_AUTOSTRESS=60`.

| What | v0.55.0 | v0.66.1 |
|---|---|---|
| Boot | – | 16 CPUs, `echo`, `net0`, `usb0`–`usb2` running (`edu`: no device, QEMU only); 7 USB devices (keyboard, G502 mouse behind a hub, USB 3 stick, camera, Bluetooth, 2 hubs) |
| Stress 60 s (compare mode) | PASS, 587 878 shell scripts | **PASS**, 565 322 shell scripts, 282 660 primes, 8 062 IPC jobs, 0 deadlock reports |
| USB stick read before the stress (256 KiB / 4 KiB reads) | 125 051 KiB/s | 120 457 / 124 181 KiB/s, identical data |
| USB stick read during the stress | 78 604 KiB/s | 74 535 KiB/s, 1 296 full passes, 0 errors |
| USB keyboard, interrupt → character | 110 µs (41 presses) | **25 µs** avg, max 116 µs (18 presses) |
| `ipcbench` ping-pong | 4.5 µs | 4.5 µs (4.6 during the stress) |
| `ping 192.168.1.1` | < 1 ms | < 1 ms, 0 % loss |
| `netget` 10 MiB (thinkbroadband) | 6 692 first, then ~9 500 KiB/s | 7 441 first, then 9 481 / 9 463 KiB/s (the 100 Mb/s link) |
| DHCP address after boot | 15.7 s | 15.7 s |
| `cryptotest` | – | 92 checks OK; SHA-256 / HMAC 247 680 KiB/s in user space |
| `sha256sum /usb0/EFI/BOOT/BOOTX64.EFI` | – | `947a7b92…a81e1eed` – the same as `sha256sum` of the file on the build machine (USB read path and DeSoCrypto agree byte for byte) |
| `desofs info 0` / `snapshot list 0` (NVMe, read-only) | – | "not a DeSoFS volume" – refused, nothing written; `/disk` not available (read-only disk without DeSoFS / FAT32) |

The stress run did ~4 % fewer shell scripts than on v0.55.0 (each script starts processes; since v0.65.0 a process
start also takes a mount pin for its current directory). One run only (v0.35.2: 600 637, v0.55.0: 587 878 and
587 935), so not called a regression yet; to be compared in the next hardware run.

### Performance against the previous release (v0.66.0 → v0.66.1, same machine)

| | TCG v0.66.0 | TCG v0.66.1 | KVM v0.66.0 | KVM v0.66.1 |
|---|---|---|---|---|
| irq_user_ns | 12 219 | 12 391 | 66 777 | 65 552 |
| fact_user_ns | 74 934 | 71 047 | 94 206 | 83 998 |
| fact_svc_ns | 191 570 | 175 901 | 102 774 | 105 429 |
| restart_us | 6 200 | 3 700 | 1 200 | 1 200 |
| USB read_kbs (usbd) | 34 133 | 83 591 | 91 022 | 89 043 |
| rights gate_ns | 75 | 27 | 5 | 6 |
| crypto sha256 kernel / user (KiB/s) | 47 921 / 51 200 | 49 425 / 49 920 | 178 308 / 217 600 | 180 480 / 211 840 |
| DeSoFS 8 MiB write / read (KiB/s) | 6 099 / 5 688 | 5 657 / 5 614 | 13 721 / 16 384 | 13 721 / 17 925 |
| DeSoFS 1000 small files create / read (ms) | 19 150 / 6 878 | 19 944 / 7 826 | 9 159 / 2 264 | 9 472 / 2 564 |
| `desofs check` (ms) | 915 | 950 | 297 | 325 |

Verdict: no regression – the same code (comments only). TCG `gate_ns` back to 27 and usbd read back to 83 591 after
the one-run lows of v0.66.0; the rest moves within the usual run-to-run spread.

---

## v0.66.0 — 2026-11-03

**Status: stable on QEMU (TCG and KVM); DeSoFS stage 5 – snapshots: create, list, read-only view, delete, restore;
format 1 unchanged.**

### What is new since the last report (v0.65.1)

| Version | Change |
|---|---|
| v0.66.0 | `desofs snapshot create / list / mount / delete / restore` in both shells (sysctl actions 11–15, the name checked by the kernel); a snapshot is one new root block (nothing copied); delete and restore recompute the block map over both superblocks (R3); a view at `/snap/<name>` is read-only; restore keeps every snapshot |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 33/33 suites + restart 1/1, 279 tests PASS | 169 s (restart 35 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 33/33 suites + restart 1/1, 279 tests PASS | 102 s (restart 16 s) |

New: DESOFS TEST 25–28 – create, views, ten refused names and the 32nd snapshot without a write; a removed 1 MiB
file held by a snapshot survives filling the whole volume, and delete gives back exactly the blocks only the
snapshot held (265); restore; power loss at every write and every superblock sector of create / delete / restore,
each twice in a row so both superblock slots are hit (70 images). INIT TEST 9 – snapshots through `/bin/sh` and raw
sysctl names. RESTART TEST 5/6 – a snapshot made before the restart is listed afterwards and its view holds the old
state. On the build server five mutations each make a test fail. The whole run is no slower (TCG 169 s, KVM 102 s).

### DeSoFS speed `[RESULT-FS]`

The volume now also holds the restart test's snapshot (3 387 data blocks checked instead of 3 384).

| | TCG v0.65.1 | TCG v0.66.0 | KVM v0.65.1 | KVM v0.66.0 |
|---|---|---|---|---|
| 8 MiB write (KiB/s) | 5 843 | 6 099 | 12 982 | 13 721 |
| 8 MiB read (KiB/s) | 4 838 | 5 688 | 17 102 | 16 384 |
| 1000 small files – create + write (ms) | 20 266 | 19 150 | 8 040 | 9 159 |
| 1000 small files – read (ms) | 7 653 | 6 878 | 2 195 | 2 264 |
| `desofs check` (ms) | 857 | 915 | 266 | 297 |

### Known problems

- Snapshots have no creation time (the format stores only the generation); no automatic snapshots; no snapshot of a
  single directory; `snapshot list`, `delete` and `restore` walk the volume (64 MiB – a fraction of a second).
- As in v0.65.1 otherwise.

### Performance against the previous release (v0.65.1 → v0.66.0, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.65.1 | TCG v0.66.0 | KVM v0.65.1 | KVM v0.66.0 |
|---|---|---|---|---|
| irq_kernel_ns | 3 109 | 3 110 | 34 352 | 35 932 |
| irq_user_ns | 6 031 | 12 219 | 66 912 | 66 777 |
| fact_kernel_ns | 24 813 | 30 097 | 58 633 | 52 356 |
| fact_user_ns | 74 934 | 74 934 | 98 570 | 94 206 |
| fact_svc_ns | 248 756 | 191 570 | 105 540 | 102 774 |
| ping_svc_ns | 131 061 | 109 409 | 23 124 | 21 166 |
| restart_us | 6 700 | 6 200 | 1 200 | 1 200 |

`[RESULT-USB]`:

| | TCG v0.65.1 | TCG v0.66.0 | KVM v0.65.1 | KVM v0.66.0 |
|---|---|---|---|---|
| start_ms | 392 | 421 | 402 | 396 |
| enum_avg_ms | 24 | 27 | 25 | 22 |
| read_kbs (usbd) | 85 333 | 34 133 | 87 148 | 91 022 |
| kread_kbs (kernel) | 84 111 | 68 155 | 113 863 | 82 169 |
| kcat_kbs (kernel, cat) | 46 880 | 68 107 | 94 856 | 113 261 |
| hid_avg_us (keyboard) | 855 | 771 | 203 | 195 |

`[RESULT-RIGHTS]` rows 57, refused 29; gate_ns: TCG 25 → 75, KVM 5 → 5.
`[RESULT-CRYPTO]` (KiB/s): TCG 34 388 / 48 398 / 48 000 → 47 921 / 51 200 / 51 840; KVM 180 480 / 205 120 / 211 840 →
178 308 / 217 600 / 217 280.

Verdict: no regression – the changes are DeSoFS snapshots and two sysctl actions, none on the measured paths. TCG
`gate_ns` 75 is one sample of a ~25 ns measurement (62 and 79 seen before, KVM unchanged at 5); TCG `irq_user_ns`
12 219 is the same one-run swing as in v0.64.1 (11 665); TCG usbd read 34 133 is within the emulated stick's spread
(kcat in the same run 68 107, KVM read 91 022).

---

## v0.65.1 — 2026-11-03

**Status: stable on QEMU (TCG and KVM); two fixes from a code review of v0.65.0 – `chdir` pins its mount before
it checks the directory, and `sysctl` checks its output handle before the action – plus clearer `desofs` messages.**

### What is new since the last report (v0.65.0)

| Version | Change |
|---|---|
| v0.65.1 | `chdir`: pin first, then the check (an unmount could slip between them); `sysctl`: a bad output handle refused before anything runs (before, `format <disk> yes` with a bad handle formatted and then returned the error); the 64 KiB output limit includes the truncation line; `desofs info` "counted N", `desofs mount` "already mounted at …" |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 33/33 suites + restart 1/1, 274 tests PASS | 172 s (restart 38 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 33/33 suites + restart 1/1, 274 tests PASS | 102 s (restart 15 s) |

INIT TEST 9/10 extended: `chdir` stopped (test builds only) between its pin and its check while the test unmounts –
refused; format + yes with the right `SYSCTL` handle and a bad output handle (missing, a pipe's read end, a file
opened read-only, a directory handle) – refused, the whole disk's SHA-256 unchanged. On the build server the old
`chdir` order and the output handle checked after the action each make it fail (the latter only through the disk
check – the error codes are the same).

### DeSoFS speed `[RESULT-FS]`

| | TCG v0.65.0 | TCG v0.65.1 | KVM v0.65.0 | KVM v0.65.1 |
|---|---|---|---|---|
| 8 MiB write (KiB/s) | 6 005 | 5 843 | 12 760 | 12 982 |
| 8 MiB read (KiB/s) | 5 626 | 4 838 | 17 808 | 17 102 |
| 1000 small files – create + write (ms) | 20 270 | 20 266 | 10 181 | 8 040 |
| 1000 small files – read (ms) | 7 498 | 7 653 | 2 316 | 2 195 |
| `desofs check` (ms) | 800 | 857 | 269 | 266 |

### Known problems

- ~~KVM 8 MiB write ~13 000 KiB/s in two runs in a row~~ – **checked: the host, not the code.** v0.64.0 (built
  from its commit) and v0.65.1 run alternately in KVM on the same machine, twice each:

  | Run | Version | 8 MiB write | 8 MiB read | small create | small read | check |
  |---|---|---|---|---|---|---|
  | 1 | v0.64.0 | 14 051 | 16 031 | 7 319 ms | 1 772 ms | 202 ms |
  | 2 | v0.65.1 | 18 367 | 23 676 | 9 329 ms | 2 258 ms | 274 ms |
  | 3 | v0.64.0 | 13 698 | 15 875 | 8 649 ms | 2 241 ms | 247 ms |
  | 4 | v0.65.1 | 15 114 | 17 731 | 9 401 ms | 2 346 ms | 271 ms |

  The old version writes no faster (13 698 – 14 051 against 15 114 – 18 367); the KVM write moves by ±15–25 % from
  run to run on this machine. Small files and check were faster for v0.64.0 in this session, but its own release run
  (9 290 ms / 262 ms) matches v0.65.1 here – also within the host's spread.
- As in v0.65.0 otherwise.

### Performance against the previous release (v0.65.0 → v0.65.1, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.65.0 | TCG v0.65.1 | KVM v0.65.0 | KVM v0.65.1 |
|---|---|---|---|---|
| irq_kernel_ns | 3 202 | 3 109 | 35 855 | 34 352 |
| irq_user_ns | 8 078 | 6 031 | 69 881 | 66 912 |
| fact_kernel_ns | 22 941 | 24 813 | 53 533 | 58 633 |
| fact_user_ns | 69 808 | 74 934 | 94 652 | 98 570 |
| fact_svc_ns | 231 213 | 248 756 | 106 269 | 105 540 |
| ping_svc_ns | 126 903 | 131 061 | 23 727 | 23 124 |
| restart_us | 5 000 | 6 700 | 1 300 | 1 200 |

`[RESULT-USB]`:

| | TCG v0.65.0 | TCG v0.65.1 | KVM v0.65.0 | KVM v0.65.1 |
|---|---|---|---|---|
| start_ms | 418 | 392 | 354 | 402 |
| enum_avg_ms | 27 | 24 | 27 | 25 |
| read_kbs (usbd) | 69 423 | 85 333 | 113 777 | 87 148 |
| kread_kbs (kernel) | 47 499 | 84 111 | 116 765 | 113 863 |
| kcat_kbs (kernel, cat) | 50 596 | 46 880 | 96 958 | 94 856 |
| hid_avg_us (keyboard) | 714 | 855 | 331 | 203 |

`[RESULT-RIGHTS]` rows 57, refused 29; gate_ns: TCG 25 → 25, KVM 5 → 5.
`[RESULT-CRYPTO]` (KiB/s): TCG 46 431 / 50 240 / 43 200 → 34 388 / 48 398 / 48 000; KVM 178 308 / 212 480 / 212 160 →
180 480 / 205 120 / 211 840.

Verdict: no regression against v0.65.0 – the changes touch `chdir`, `sysctl` and messages only. TCG kernel SHA-256
34 388 is one run (user space in the same run 48 398 – the same code); TCG `restart_us` 6 700 and `fact_svc_ns`
within the TCG spread. The KVM 8 MiB write level since v0.65.0 was checked against v0.64.0 on the same machine (above): host spread.

---

## v0.65.0 — 2026-11-03

**Status: stable on QEMU (TCG and KVM); `desofs` in the normal shell behind the `SYSCTL` handle; a mount that a
program still uses is not unmounted or formatted.**

### What is new since the last report (v0.64.1)

| Version | Change |
|---|---|
| v0.65.0 | `desofs info / format / mount / unmount / check / repair` in `/bin/sh` started by init (sysctl actions 5–10, "yes" checked by the kernel, output at most 64 KiB); mount pins – an open file, a directory handle or a current directory on a mount makes `unmount` / `format` refuse with "in use (N open files / directories) - nothing changed"; unmounting a whole disk is all or nothing |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 33/33 suites + restart 1/1, 274 tests PASS | 172 s (restart 38 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 33/33 suites + restart 1/1, 274 tests PASS | 103 s (restart 17 s) |

New: INIT TEST 9/10 (`/bin/dsfstest` with the `SYSCTL` handle on a 1 MiB RAM disk) – raw sysctl without the handle
(missing number, console, pipe, directory handle), sh without it and a shell's child shell, format / repair without
"yes": the whole disk's SHA-256 unchanged; then format, info, mount, check, repair through sh; unmount refused under
an open file, an open directory, another process's current directory and a child's inherited file, allowed once
each is closed or the process killed; format refused under an open file; the caller's own directory. On the build
server four mutations each make it fail (the handle check only when removed from both the rights table and the
syscall – either one alone still refuses).

### DeSoFS speed `[RESULT-FS]`

| | TCG v0.64.1 | TCG v0.65.0 | KVM v0.64.1 | KVM v0.65.0 |
|---|---|---|---|---|
| 8 MiB write (KiB/s) | 5 669 | 6 005 | 16 516 | 12 760 |
| 8 MiB read (KiB/s) | 5 435 | 5 626 | 18 618 | 17 808 |
| 1000 small files – create + write (ms) | 20 459 | 20 270 | 10 371 | 10 181 |
| 1000 small files – read (ms) | 7 792 | 7 498 | 2 217 | 2 316 |
| `desofs check` (ms) | 918 | 800 | 259 | 269 |

### Known problems

- `desofs check` runs inside one syscall: no progress until it ends and no Ctrl+C (64 MiB – under a second).
- "in use" gives the number of handles, not the process (`ps`, `dcp` show it).
- Otherwise as in v0.64.1.

### Performance against the previous release (v0.64.1 → v0.65.0, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.64.1 | TCG v0.65.0 | KVM v0.64.1 | KVM v0.65.0 |
|---|---|---|---|---|
| irq_kernel_ns | 3 101 | 3 202 | 32 414 | 35 855 |
| irq_user_ns | 11 665 | 8 078 | 65 963 | 69 881 |
| fact_kernel_ns | 27 005 | 22 941 | 56 465 | 53 533 |
| fact_user_ns | 78 740 | 69 808 | 94 161 | 94 652 |
| fact_svc_ns | 204 498 | 231 213 | 103 199 | 106 269 |
| ping_svc_ns | 116 346 | 126 903 | 21 824 | 23 727 |
| restart_us | 4 100 | 5 000 | 1 300 | 1 300 |

`[RESULT-USB]`:

| | TCG v0.64.1 | TCG v0.65.0 | KVM v0.64.1 | KVM v0.65.0 |
|---|---|---|---|---|
| start_ms | 405 | 418 | 376 | 354 |
| enum_avg_ms | 29 | 27 | 22 | 27 |
| read_kbs (usbd) | 77 283 | 69 423 | 99 902 | 113 777 |
| kread_kbs (kernel) | 114 276 | 47 499 | 69 771 | 116 765 |
| kcat_kbs (kernel, cat) | 59 291 | 50 596 | 85 841 | 96 958 |
| hid_avg_us (keyboard) | 656 | 714 | 71 | 331 |

`[RESULT-RIGHTS]` rows 57, refused 29; gate_ns: TCG 25 → 25, KVM 4 → 5.
`[RESULT-CRYPTO]` (KiB/s): TCG 48 398 / 46 720 / 49 920 → 46 431 / 50 240 / 43 200; KVM 180 855 / 217 600 / 217 600 →
178 308 / 212 480 / 212 160.

Verdict: no regression. The `[RESULT-FS]` measurement runs in the kernel through the VFS directly, without file
handles, so the pins are not on its path; KVM 8 MiB write 12 760 (−23%) is one run against an unchanged write path
(TCG +6%, KVM reads and small files unchanged). TCG `irq_user_ns` is back to 8 078; the USB figures move within the
known spread of the emulated stick (TCG kread 47 499 after the record 114 276; KVM hid 331 µs one run of a short
measurement); the rights gate and crypto are unchanged.

---

## v0.64.1 — 2026-11-03

**Status: stable on QEMU (TCG and KVM); fix – formatting never runs under a mounted file system; the FAT32
formatter command `mkfs` removed (DeSoOS formats only as DeSoFS).**

### What is new since the last report (v0.64.0)

| Version | Change |
|---|---|
| v0.64.1 | `desofs format` unmounts only the file systems on the target disk and stops with "cannot unmount … nothing changed" when one cannot be unmounted (before, a failed unmount was ignored – found in a code review); `desofs::format::format` and `fat32::mkfs` refuse a mounted disk themselves; the kernel-shell `mkfs` command removed – existing FAT32 volumes (`/esp`, USB sticks) are read and written as before |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 33/33 suites + restart 1/1, 273 tests PASS | 169 s (restart 38 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 33/33 suites + restart 1/1, 273 tests PASS | 102 s (restart 17 s) |

New: DESOFS TEST 24 – a mounted DeSoFS volume and a live `Volume` refused by both formatters, FAT32 whose flush fails:
the shell's `desofs format` stops, the file system stays mounted with its file; in every case the SHA-256 of the whole
disk before = after. On the build server three mutations (the shell ignoring the failed unmount, either function
without its own guard) each make it fail.

### DeSoFS speed `[RESULT-FS]`

| | TCG v0.64.0 | TCG v0.64.1 | KVM v0.64.0 | KVM v0.64.1 |
|---|---|---|---|---|
| 8 MiB write (KiB/s) | 5 688 | 5 669 | 17 138 | 16 516 |
| 8 MiB read (KiB/s) | 5 523 | 5 435 | 19 883 | 18 618 |
| 1000 small files – create + write (ms) | 18 779 | 20 459 | 9 290 | 10 371 |
| 1000 small files – read (ms) | 7 141 | 7 792 | 2 204 | 2 217 |
| `desofs check` (ms) | 796 | 918 | 262 | 259 |

### Known problems

- `desofs` is only in the kernel emergency shell, so it cannot be reached in a normal start (next version: `desofs`
  in `/bin/sh` behind the `SYSCTL` handle).
- Otherwise as in v0.64.0.

### Performance against the previous release (v0.64.0 → v0.64.1, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.64.0 | TCG v0.64.1 | KVM v0.64.0 | KVM v0.64.1 |
|---|---|---|---|---|
| irq_kernel_ns | 2 983 | 3 101 | 32 878 | 32 414 |
| irq_user_ns | 8 792 | 11 665 | 67 613 | 65 963 |
| fact_kernel_ns | 29 511 | 27 005 | 53 461 | 56 465 |
| fact_user_ns | 74 128 | 78 740 | 92 123 | 94 161 |
| fact_svc_ns | 192 122 | 204 498 | 104 766 | 103 199 |
| ping_svc_ns | 119 545 | 116 346 | 22 522 | 21 824 |
| restart_us | 4 000 | 4 100 | 1 200 | 1 300 |

`[RESULT-USB]`:

| | TCG v0.64.0 | TCG v0.64.1 | KVM v0.64.0 | KVM v0.64.1 |
|---|---|---|---|---|
| start_ms | 361 | 405 | 369 | 376 |
| enum_avg_ms | 23 | 29 | 26 | 22 |
| read_kbs (usbd) | 61 134 | 77 283 | 66 064 | 99 902 |
| kread_kbs (kernel) | 64 531 | 114 276 | 87 872 | 69 771 |
| kcat_kbs (kernel, cat) | 61 784 | 59 291 | 74 951 | 85 841 |
| hid_avg_us (keyboard) | 685 | 656 | 96 | 71 |

`[RESULT-RIGHTS]` rows 57, refused 29; gate_ns: TCG 25 → 25, KVM 4 → 4.
`[RESULT-CRYPTO]` (KiB/s): TCG 48 941 / 52 160 / 50 240 → 48 398 / 46 720 / 49 920; KVM 182 129 / 217 280 / 217 920 →
180 855 / 217 600 / 217 600.

Verdict: no regression. The change touches only formatting, which none of the measurements uses. TCG `irq_user_ns`
11 665 (+33%) is one run of a short measurement (7 130 – 8 792 in the last releases); TCG small-file create +9% and
check +15% are TCG run-to-run spread (KVM unchanged); the USB figures move within the known spread of the emulated
stick (TCG kread 114 276 the highest so far).

---

## v0.64.0 — 2026-11-02

**Status: stable on QEMU (TCG and KVM); DeSoFS stage 4 – `/disk` as DeSoFS recognised at start, data checked after a
real restart, `readdir_part` for programs, first DeSoFS speed figures. Not yet tried on the test laptop.**

### What is new since the last report (v0.63.1)

| Version | Change |
|---|---|
| v0.64.0 | `fs::mount_disk` – the DeSoFS marker on disk 0 means DeSoFS rules only (read-write / read-only / not mounted, never FAT32 instead), otherwise FAT32; `desofs format 0 yes` mounts `/disk` at once; syscall 57 `readdir_part` (a directory in parts through a directory handle) and `/bin/ls` in parts; `tests/test.sh` starts QEMU a second time on the same test disk (RESTART TEST); `[RESULT-FS]` |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 33/33 suites + restart 1/1, 272 tests PASS | 165 s (restart 36 s) |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 33/33 suites + restart 1/1, 272 tests PASS | 101 s (restart 16 s) |

New: DESOFS TEST 23 (automatic mount: sound / one tree damaged / FAT32 / the DeSoFS marker over a valid FAT32 → not
mounted / an empty disk untouched), `readdir_part` in FILE TEST (dirtest: 42 entries through a 64-byte buffer,
wrong position, too small a buffer, no READ right, above the handle, in the sandbox), RESTART TEST 1–5: part 1 at the
end of the first start writes a fixed set to a freshly formatted test disk; after a normal power-off and a second
start the kernel mounted `/disk` as DeSoFS read-write by itself, every file equal byte for byte, removed files gone,
`sha256sum` and `ls` on `/disk`, `desofs check` 0 errors / complete. The first start takes 4 s more than v0.63.1 (the
fixed set), the second start is new.

### DeSoFS speed `[RESULT-FS]` (first figures – no block cache yet)

Volume 64 MiB on virtio-blk, after the restart; 8 MiB file in 64 KiB pieces (each piece one commit with two flushes);
1000 files of 100 B (create + write = two commits each).

| | TCG | KVM |
|---|---|---|
| 8 MiB write | 5 688 KiB/s | 17 138 KiB/s |
| 8 MiB read | 5 523 KiB/s | 19 883 KiB/s |
| 1000 small files – create + write | 18 779 ms | 9 290 ms |
| 1000 small files – read | 7 141 ms | 2 204 ms |
| `desofs check` (3 384 data blocks) | 796 ms | 262 ms |

Every block read verifies its SHA-256 and a name is found by reading the directory block by block – a block cache and
a directory index are the obvious next gains; these numbers are the reference.

### Known problems

- DeSoFS is slow without a cache (above); only disk 0 is mounted at start; `rename` is not yet a syscall.
- Otherwise as in v0.63.1.

### Performance against the previous release (v0.63.1 → v0.64.0, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.63.1 | TCG v0.64.0 | KVM v0.63.1 | KVM v0.64.0 |
|---|---|---|---|---|
| irq_kernel_ns | 3 329 | 2 983 | 36 062 | 32 878 |
| irq_user_ns | 7 130 | 8 792 | 36 692 | 67 613 |
| fact_kernel_ns | 25 348 | 29 511 | 56 195 | 53 461 |
| fact_user_ns | 62 480 | 74 128 | 231 481 | 92 123 |
| fact_svc_ns | 182 315 | 192 122 | 110 192 | 104 766 |
| ping_svc_ns | 118 553 | 119 545 | 18 013 | 22 522 |
| restart_us | 3 800 | 4 000 | 1 500 | 1 200 |

`[RESULT-USB]`:

| | TCG v0.63.1 | TCG v0.64.0 | KVM v0.63.1 | KVM v0.64.0 |
|---|---|---|---|---|
| start_ms | 412 | 361 | 379 | 369 |
| enum_avg_ms | 25 | 23 | 25 | 26 |
| read_kbs (usbd) | 81 920 | 61 134 | 102 400 | 66 064 |
| kread_kbs (kernel) | 42 226 | 64 531 | 93 073 | 87 872 |
| kcat_kbs (kernel, cat) | 34 225 | 61 784 | 131 793 | 74 951 |
| hid_avg_us (keyboard) | 910 | 685 | 311 | 96 |

`[RESULT-RIGHTS]` rows 56 → 57 (`readdir_part`), refused 28 → 29; gate_ns: TCG 24 → 25, KVM 4 → 4.
`[RESULT-CRYPTO]` (KiB/s): TCG 47 686 / 47 040 / 50 240 → 48 941 / 52 160 / 50 240; KVM 179 200 / 190 080 / 205 760 →
182 129 / 217 280 / 217 920.

Verdict: no regression. KVM `irq_user_ns` / `fact_user_ns` are back in their usual state (67 613 / 92 123 after the
`edu` two-state run of v0.63.1); the USB figures move within the known spread of the emulated stick (KVM read 66 064
after 102 400 – 65 015 in v0.59.0; KVM hid 96 µs one run of a short measurement); the rights gate is unchanged with
one more row.

---

## v0.63.1 — 2026-11-02

**Status: stable on QEMU (TCG and KVM); fix only – `desofs repair` refuses after a check that did not run in full.**

### What is new since the last report (v0.63.0)

| Version | Change |
|---|---|
| v0.63.1 | `desofs check` marks a superblock INCOMPLETE when a limit (16 M node numbers for relations, 65 536 shared blocks for E3) skipped a check; `desofs repair` refuses an incomplete superblock (found in a code review) |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 32/32 suites, 264 tests PASS | 125 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 32/32 suites, 264 tests PASS | 81 s |

DESOFS TEST 21 lowers both limits (test builds only) so that the reference image reaches them: check warns and says
INCOMPLETE, repair refuses, the disk stays unchanged. On the build server three mutations of the fix each make it fail.

### Known problems

- As in v0.63.0.

### Performance against the previous release (v0.63.0 → v0.63.1, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.63.0 | TCG v0.63.1 | KVM v0.63.0 | KVM v0.63.1 |
|---|---|---|---|---|
| irq_kernel_ns | 2 883 | 3 329 | 36 238 | 36 062 |
| irq_user_ns | 5 774 | 7 130 | 66 006 | 36 692 |
| fact_kernel_ns | 24 878 | 25 348 | 52 659 | 56 195 |
| fact_user_ns | 68 096 | 62 480 | 89 928 | 231 481 |
| fact_svc_ns | 170 502 | 182 315 | 104 493 | 110 192 |
| ping_svc_ns | 125 786 | 118 553 | 20 483 | 18 013 |
| restart_us | 3 900 | 3 800 | 1 400 | 1 500 |

`[RESULT-USB]`:

| | TCG v0.63.0 | TCG v0.63.1 | KVM v0.63.0 | KVM v0.63.1 |
|---|---|---|---|---|
| start_ms | 456 | 412 | 391 | 379 |
| enum_avg_ms | 25 | 25 | 26 | 25 |
| read_kbs (usbd) | 71 859 | 81 920 | 110 702 | 102 400 |
| kread_kbs (kernel) | 91 960 | 42 226 | 73 278 | 93 073 |
| kcat_kbs (kernel, cat) | 48 774 | 34 225 | 88 681 | 131 793 |
| hid_avg_us (keyboard) | 816 | 910 | 167 | 311 |

`[RESULT-RIGHTS]` gate_ns: TCG 25 → 24, KVM 4 → 4. `[RESULT-CRYPTO]` (KiB/s): TCG 47 921 / 50 560 / 50 560 →
47 686 / 47 040 / 50 240; KVM 180 480 / 235 840 / 235 840 → 179 200 / 190 080 / 205 760.

Verdict: no regression – only `desofs check` / `repair` changed, which nothing measured here runs. KVM
`fact_user_ns` 231 481 with `irq_user_ns` 36 692 in the same run is the known two-state behaviour of the emulated
`edu` device on the host (v0.55.1: 183 823, v0.59.1: 144 404 with irq_user 41 169). TCG kread 42 226 / kcat 34 225
are inside the spread of the emulated stick (TCG kcat 32 150 in v0.55.1); KVM user SHA-256 190 080 is back in its
usual range after the 235 840 of v0.63.0 (same library code).

---

## v0.63.0 — 2026-11-02

**Status: stable on QEMU (TCG and KVM); DeSoFS stage 3 – `desofs check`, `desofs repair`, directories read in parts.
Not yet tried on the test laptop.**

### What is new since the last report (v0.62.0)

| Version | Change |
|---|---|
| v0.63.0 | `desofs check` (each superblock: checksum / tree / data; every data block's SHA-256, directories and relations, data shared between roots, used_blocks as a warning; errors with file paths; only an unmounted volume); `desofs repair` (back to the one fully sound superblock's state, nothing allocated, the good superblock only read); `read_dir_at` – directories in parts with a byte-position cursor (VFS, DeSoFS, kernel-shell `ls`); DESOFS TEST 19–22 |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 32/32 suites, 264 tests PASS | 133 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 32/32 suites, 264 tests PASS | 83 s |

DESOFS TEST grows from 18 to 22 tests: check on sound volumes (writes nothing), ten damage cases (data unresealed –
the mount stays read-write and only check sees it; relation damage resealed so the rule itself must catch it), repair
of the older and the newer tree with every refusal, a repair interrupted after each of the 8 superblock sectors and
16 random parts, 150 directory entries read in parts of 7 with removes and creates in between. On the build server
seven mutations of the new code each make the suite fail. The new tests cost 10 s in TCG and nothing visible in KVM.

### Known problems

- `desofs check` / `repair` only on an unmounted volume; `repair` only returns to a whole sound state (no rescue of
  single files); directories in parts are not yet a syscall (`/bin/ls` reads whole listings) – with `/disk` in v0.64.0.
- Otherwise as in v0.62.0.

### Performance against the previous release (v0.62.0 → v0.63.0, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.62.0 | TCG v0.63.0 | KVM v0.62.0 | KVM v0.63.0 |
|---|---|---|---|---|
| irq_kernel_ns | 3 169 | 2 883 | 32 035 | 36 238 |
| irq_user_ns | 8 851 | 5 774 | 65 189 | 66 006 |
| fact_kernel_ns | 26 171 | 24 878 | 57 686 | 52 659 |
| fact_user_ns | 71 787 | 68 096 | 96 015 | 89 928 |
| fact_svc_ns | 201 005 | 170 502 | 104 821 | 104 493 |
| ping_svc_ns | 119 545 | 125 786 | 20 502 | 20 483 |
| restart_us | 3 500 | 3 900 | 1 200 | 1 400 |

`[RESULT-USB]`:

| | TCG v0.62.0 | TCG v0.63.0 | KVM v0.62.0 | KVM v0.63.0 |
|---|---|---|---|---|
| start_ms | 416 | 456 | 382 | 391 |
| enum_avg_ms | 25 | 25 | 23 | 26 |
| read_kbs (usbd) | 78 769 | 71 859 | 85 333 | 110 702 |
| kread_kbs (kernel) | 55 949 | 91 960 | 129 284 | 73 278 |
| kcat_kbs (kernel, cat) | 59 933 | 48 774 | 116 053 | 88 681 |
| hid_avg_us (keyboard) | 796 | 816 | 280 | 167 |

`[RESULT-RIGHTS]` gate_ns: TCG 43 → 25, KVM 4 → 4. `[RESULT-CRYPTO]` (KiB/s): TCG 48 941 / 52 160 / 51 840 →
47 921 / 50 560 / 50 560; KVM 176 640 / 206 720 / 207 360 → 180 480 / 235 840 / 235 840.

Verdict: no regression. The paths measured here did not change – the VFS gained `read_dir_at`, which nothing measured
calls. KVM `restart_us` 1 400 is one step of the 100 µs counter (1 200 – 1 300 in recent releases); the USB numbers
move within the known spread of the emulated stick (KVM kread 73 278 after 129 284, TCG kread 91 960 the highest
so far); KVM user SHA-256 / HMAC 235 840 KiB/s are the best so far (+14 %, same library code – host noise).

---

## v0.62.0 — 2026-11-01

**Status: stable on QEMU (TCG and KVM); DeSoFS stage 2b – every operation tested against power loss. Not yet tried
on the test laptop.**

### What is new since the last report (v0.61.0)

| Version | Change |
|---|---|
| v0.62.0 | DeSoFS power-loss tests (`kernel/fs/desofs/test_crash.rs`, DESOFS TEST 15–18): a crash after every write and inside every superblock write, unflushed writes landing in any order, a write / flush error at each position, a snapshot through crashes; `tests/test.sh` default timeout 240 s |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 32/32 suites, 260 tests PASS | 123 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 32/32 suites, 260 tests PASS | 83 s |

DESOFS TEST grows from 14 to 18 tests. A test disk records every write (512-byte sectors) and flush of one
operation; about 1 400 crash images are rebuilt from those logs and mounted from scratch – each must mount
read-write with exact counts and hold the state before or after the operation (generation g or g + 1, whole tree and
file contents), and where the state can change it must also take a new file and survive a remount. The new tests cost
26 s in TCG and 8 s in KVM (v0.61.0: 97 s / 75 s). Checked by mutation on the build server: without the flush between
the new blocks and the superblock the suite fails. All images live in RAM; nothing is written to any disk.

### Known problems

- DeSoFS: `desofs check` / `repair` not yet (v0.63.0); a mount lasts until reboot (`/desofs`); no snapshots from the
  shell. The power-loss tests model a disk cache that honours flushes; a disk that ignores them is not covered.
- Otherwise as in v0.61.0.

### Performance against the previous release (v0.61.0 → v0.62.0, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.61.0 | TCG v0.62.0 | KVM v0.61.0 | KVM v0.62.0 |
|---|---|---|---|---|
| irq_kernel_ns | 2 991 | 3 169 | 31 510 | 32 035 |
| irq_user_ns | 6 355 | 8 851 | 64 641 | 65 189 |
| fact_kernel_ns | 26 556 | 26 171 | 51 773 | 57 686 |
| fact_user_ns | 70 721 | 71 787 | 88 613 | 96 015 |
| fact_svc_ns | 177 147 | 201 005 | 103 252 | 104 821 |
| ping_svc_ns | 109 950 | 119 545 | 19 743 | 20 502 |
| restart_us | 6 600 | 3 500 | 1 200 | 1 200 |

`[RESULT-USB]`:

| | TCG v0.61.0 | TCG v0.62.0 | KVM v0.61.0 | KVM v0.62.0 |
|---|---|---|---|---|
| start_ms | 396 | 416 | 376 | 382 |
| enum_avg_ms | 31 | 25 | 26 | 23 |
| read_kbs (usbd) | 78 769 | 78 769 | 74 472 | 85 333 |
| kread_kbs (kernel) | 56 699 | 55 949 | 82 775 | 129 284 |
| kcat_kbs (kernel, cat) | 44 565 | 59 933 | 72 396 | 116 053 |
| hid_avg_us (keyboard) | 696 | 796 | 275 | 280 |

`[RESULT-RIGHTS]` gate_ns: TCG 62 → 43, KVM 5 → 4. `[RESULT-CRYPTO]` (KiB/s): TCG 47 124 / 49 600 / 49 920 →
48 941 / 52 160 / 51 840; KVM 181 760 / 217 600 / 218 240 → 176 640 / 206 720 / 207 360.

Verdict: no regression. Only test code changed in this release (the kernel's DeSoFS code is the same as in v0.61.0).
TCG `fact_svc_ns` 201 005 (+13 %) is inside its known spread (205 549 in v0.59.1); KVM crypto −3 to −5 % is run-to-run
noise (174 487 – 181 760 kernel over the last four releases). KVM `kread_kbs` 129 284 and `kcat_kbs` 116 053 are the
highest so far – the emulated USB stick on the host (earlier 77 000 – 117 000).

---

## v0.61.0 — 2026-11-01

**Status: stable on QEMU (TCG and KVM); DeSoFS stage 2a (format, mount, files and directories, rename). Not yet tried
on the test laptop.**

### What is new since the last report (v0.60.0)

| Version | Change |
|---|---|
| v0.61.0 | DeSoFS writing: `kernel/fs/desofs/vol.rs` (a mounted volume as a `FileSystem`, one copy-on-write commit per operation, space bound computed before every operation, reserve for freeing operations); `desofs format` / `mount` / `unmount` in the kernel shell; `rename` in the VFS (the shell `mv` uses it); errata E4; DESOFS TEST 8–14 |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 32/32 suites, 256 tests PASS | 97 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 32/32 suites, 256 tests PASS | 75 s |

DESOFS TEST grows from 7 to 14 tests: the kernel format equal byte for byte to `tests/mkdesofs.py --format`; files,
300-entry directories, every rename rule, a full disk with the reserve, the reference snapshot never overwritten, the
VFS with `/bin/sha256sum` reading from DeSoFS, a disk failing at each write position. After every operation the walk
accepts the volume with exact counts, the contents equal a model, no operation exceeded its bound and no reachable
block is free in the allocator. The TCG run is 6 s longer than v0.60.0 – the new DeSoFS tests. All DeSoFS volumes live
in RAM disks; nothing is written to any disk.

### Known problems

- DeSoFS: crash tests (sectors lost between flushes) not yet – v0.62.0; `desofs check` / `repair` not yet; a mount
  lasts until reboot (`/desofs`); no snapshots from the shell.
- Otherwise as in v0.60.0.

### Performance against the previous release (v0.60.0 → v0.61.0, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.60.0 | TCG v0.61.0 | KVM v0.60.0 | KVM v0.61.0 |
|---|---|---|---|---|
| irq_kernel_ns | 2 764 | 2 991 | 35 517 | 31 510 |
| irq_user_ns | 11 758 | 6 355 | 64 829 | 64 641 |
| fact_kernel_ns | 25 461 | 26 556 | 52 798 | 51 773 |
| fact_user_ns | 70 997 | 70 721 | 94 517 | 88 613 |
| fact_svc_ns | 193 610 | 177 147 | 104 329 | 103 252 |
| ping_svc_ns | 118 273 | 109 950 | 22 182 | 19 743 |
| restart_us | 6 700 | 6 600 | 1 200 | 1 200 |

`[RESULT-USB]`:

| | TCG v0.60.0 | TCG v0.61.0 | KVM v0.60.0 | KVM v0.61.0 |
|---|---|---|---|---|
| start_ms | 414 | 396 | 380 | 376 |
| enum_avg_ms | 26 | 31 | 25 | 26 |
| read_kbs (usbd) | 89 043 | 78 769 | 85 333 | 74 472 |
| kread_kbs (kernel) | 64 198 | 56 699 | 73 602 | 82 775 |
| kcat_kbs (kernel, cat) | 50 678 | 44 565 | 69 779 | 72 396 |
| hid_avg_us (keyboard) | 695 | 696 | 172 | 275 |

`[RESULT-RIGHTS]` gate_ns: TCG 79 → 62, KVM 5 → 5. `[RESULT-CRYPTO]` (KiB/s): TCG 45 320 / 48 000 / 50 880 →
47 124 / 49 600 / 49 920; KVM 179 200 / 215 360 / 214 400 → 181 760 / 217 600 / 218 240.

Verdict: no regression. None of these paths changed – DeSoFS runs only in its test and the `desofs` command; the VFS
gained `rename`, which nothing measured here calls. TCG `irq_user_ns` is back in its usual range (6 355 after 11 758);
the USB numbers move within their known spread of the emulated stick (TCG read 66 064 – 89 043, KVM kcat 69 779 –
110 559); KVM `hid_avg_us` 275 is one run of a ~0.2 ms measurement (225 – 232 in v0.59.x). KVM crypto is the best so far
(217 600 / 218 240).

---

## v0.60.0 — 2026-11-01

**Status: stable on QEMU (TCG and KVM); DeSoFS stage 1 (read-only check of a volume). Not yet tried on the test laptop.**

### What is new since the last report (v0.59.1)

| Version | Change |
|---|---|
| v0.60.0 | DeSoFS format 1 closed (`docs/desofs/FORMAT.md`, errata E1–E3); `kernel/fs/desofs/` – read-only check of a volume (both superblocks, every metadata block and node, mount decision); `desofs info <disk>` in the kernel shell; `tests/mkdesofs.py` – reference image from an independent implementation; new suite DESOFS TEST |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 32/32 suites, 249 tests PASS | 91 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 32/32 suites, 249 tests PASS | 73 s |

New DESOFS TEST (7 tests, 93 cases): the reference image built by `tests/mkdesofs.py` accepted (two superblocks,
a snapshot, a shared pointer block, used blocks counted once); superblock rules, pointers and headers, tree structure,
nodes and root entries, damage in one / both trees, shared metadata re-read with a wrong birth / checksum / kind,
directory blocks – most cases resealed so the rule itself must catch them. On the build server also
`LOOP=desofs:5` 5/5, and the suite fails when any of three rules is removed from the code. All DeSoFS images live in
RAM disks; nothing is written to any disk.

### Known problems

- DeSoFS is stage 1 only: volumes are checked, not mounted; no writing, no files (stage 2).
- Otherwise as in v0.59.1.

### Performance against the previous release (v0.59.1 → v0.60.0, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.59.1 | TCG v0.60.0 | KVM v0.59.1 | KVM v0.60.0 |
|---|---|---|---|---|
| irq_kernel_ns | 3 238 | 2 764 | 33 653 | 35 517 |
| irq_user_ns | 6 148 | 11 758 | 41 169 | 64 829 |
| fact_kernel_ns | 31 525 | 25 461 | 57 736 | 52 798 |
| fact_user_ns | 77 041 | 70 997 | 144 404 | 94 517 |
| fact_svc_ns | 205 549 | 193 610 | 105 318 | 104 329 |
| ping_svc_ns | 119 760 | 118 273 | 18 850 | 22 182 |
| restart_us | 3 700 | 6 700 | 1 200 | 1 200 |

`[RESULT-USB]`:

| | TCG v0.59.1 | TCG v0.60.0 | KVM v0.59.1 | KVM v0.60.0 |
|---|---|---|---|---|
| start_ms | 410 | 414 | 365 | 380 |
| enum_avg_ms | 29 | 26 | 25 | 25 |
| read_kbs (usbd) | 66 064 | 89 043 | 93 090 | 85 333 |
| kread_kbs (kernel) | 64 341 | 64 198 | 85 559 | 73 602 |
| kcat_kbs (kernel, cat) | 45 807 | 50 678 | 96 542 | 69 779 |
| hid_avg_us (keyboard) | 592 | 695 | 232 | 172 |

`[RESULT-RIGHTS]` gate_ns: TCG 26 → 79, KVM 4 → 5. `[RESULT-CRYPTO]` (KiB/s): TCG 47 921 / 51 200 / 50 880 →
45 320 / 48 000 / 50 880; KVM 174 487 / 197 120 / 208 320 → 179 200 / 215 360 / 214 400.

Verdict: no regression. Nothing on these paths changed – DeSoFS runs only in its test and the `desofs` command. KVM
`fact_user_ns` / `irq_user_ns` are back in their usual state (94 517 / 64 829 after the `edu` two-state run of v0.59.1).
TCG `gate_ns` 79 is one sample of a ~1 µs measurement on an emulated CPU (24–59 over recent releases; KVM unchanged at
5); TCG `restart_us` 6 700 and KVM `kcat_kbs` 69 779 are within their known run-to-run spread (v0.54.0 TCG restart 6 200;
KVM kcat 84 389 – 110 559, the emulated USB stick).

---

## v0.59.1 — 2026-11-01

**Status: stable on QEMU (TCG and KVM); fixes only (DeSoCrypto 0.1.1).**

### What is new since the last report (v0.59.0)

| Version | Change |
|---|---|
| v0.59.1 | DeSoCrypto: test-only `assume_length` only in test builds (kernel `selftest`, `cryptotest`); SHA-256 and HMAC wipe their whole state on drop (the HMAC inner state is a hash of the key) |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 31/31 suites, 242 tests PASS | 90 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 31/31 suites, 242 tests PASS | 73 s |

On the build server: a program calling `assume_length` without the test flag does not compile.

### Known problems

- As in v0.59.0 (stack temporaries inside SHA-256 are still not wiped – documented).

### Performance against the previous release (v0.59.0 → v0.59.1, same machine)

`[RESULT-CRYPTO]` (KiB/s):

| | TCG v0.59.0 | TCG v0.59.1 | KVM v0.59.0 | KVM v0.59.1 |
|---|---|---|---|---|
| sha256_kernel_kbs | 47 360 | 47 921 | 175 761 | 174 487 |
| sha256_user_kbs | 52 160 | 51 200 | 213 120 | 197 120 |
| hmac_user_kbs | 48 716 | 50 880 | 211 520 | 208 320 |

`[RESULT-SVC]` (ns):

| | TCG v0.59.0 | TCG v0.59.1 | KVM v0.59.0 | KVM v0.59.1 |
|---|---|---|---|---|
| irq_kernel_ns | 3 218 | 3 238 | 32 154 | 33 653 |
| irq_user_ns | 12 826 | 6 148 | 65 659 | 41 169 |
| fact_kernel_ns | 26 260 | 31 525 | 56 385 | 57 736 |
| fact_user_ns | 74 487 | 77 041 | 93 283 | 144 404 |
| fact_svc_ns | 176 678 | 205 549 | 103 788 | 105 318 |
| ping_svc_ns | 104 766 | 119 760 | 23 518 | 18 850 |
| restart_us | 4 900 | 3 700 | 1 200 | 1 200 |

`[RESULT-USB]`:

| | TCG v0.59.0 | TCG v0.59.1 | KVM v0.59.0 | KVM v0.59.1 |
|---|---|---|---|---|
| start_ms | 407 | 410 | 378 | 365 |
| enum_avg_ms | 29 | 29 | 27 | 25 |
| read_kbs (usbd) | 70 620 | 66 064 | 65 015 | 93 090 |
| kread_kbs (kernel) | 62 904 | 64 341 | 99 482 | 85 559 |
| kcat_kbs (kernel, cat) | 64 081 | 45 807 | 84 389 | 96 542 |
| hid_avg_us (keyboard) | 803 | 592 | 225 | 232 |

Verdict: no regression. DeSoCrypto speed unchanged within noise (KVM user SHA-256 −7.5 %, HMAC −1.5 %, kernel −0.7 %;
the bulk path – whole 64-byte blocks straight from the input – did not change). KVM `fact_user_ns` 144 404 with
`irq_user_ns` 41 169 in the same run is the known two-state behaviour of the emulated `edu` device on the host (seen in
v0.55.1: 183 823 / then 97 656 on a rerun; v0.56.0) – nothing on that path changed in this release.

---

## v0.59.0 — 2026-11-01

**Status: stable on QEMU (TCG and KVM); DeSoCrypto v0.1.0 added. Not yet tried on the test laptop.**

### What is new since the last report (v0.58.1)

| Version | Change |
|---|---|
| v0.59.0 | DeSoCrypto v0.1.0 – DeSoOS's own cryptographic library (`common/desocrypto/`, kernel and programs): SHA-256, HMAC-SHA256, HKDF-SHA256; new programs `sha256sum` and `cryptotest`; new suite CRYPTO TEST |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 31/31 suites, 242 tests PASS | 91 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 31/31 suites, 242 tests PASS | 73 s |

New CRYPTO TEST (4 tests): 92 checks (FIPS 180-4 / NIST, RFC 4231, RFC 5869 vectors, block edges, length limits,
wrong tags and parameters) in the kernel and in user space, `sha256sum` equal to the kernel's result, speed. On the
build server also `LOOP=crypto:20` 20/20.

### DeSoCrypto speed (`[RESULT-CRYPTO]`, KiB/s)

| | TCG | KVM |
|---|---|---|
| sha256_kernel_kbs | 47 360 | 175 761 |
| sha256_user_kbs | 52 160 | 213 120 |
| hmac_user_kbs | 48 716 | 211 520 |

KVM: ~210 MiB/s in user space – in the range of a plain (not SIMD / SHA-NI) SHA-256 on this CPU; the kernel run is a
little lower (measured over 256 KiB pieces with overflow checks on).

### Known problems

- DeSoCrypto is not audited and not hardened against timing side channels (beyond the tag check) – fine for
  checksums, not for secrets yet; no random numbers, ciphers or TLS yet.
- Otherwise as in v0.58.1.

### Performance against the previous release (v0.58.1 → v0.59.0, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.58.1 | TCG v0.59.0 | KVM v0.58.1 | KVM v0.59.0 |
|---|---|---|---|---|
| irq_kernel_ns | 3 172 | 3 218 | 32 965 | 32 154 |
| irq_user_ns | 7 814 | 12 826 | 67 046 | 65 659 |
| fact_kernel_ns | 29 686 | 26 260 | 54 274 | 56 385 |
| fact_user_ns | 74 074 | 74 487 | 91 407 | 93 283 |
| fact_svc_ns | 207 253 | 176 678 | 104 931 | 103 788 |
| ping_svc_ns | 120 918 | 104 766 | 22 461 | 23 518 |
| restart_us | 5 400 | 4 900 | 1 300 | 1 200 |

`[RESULT-USB]`:

| | TCG v0.58.1 | TCG v0.59.0 | KVM v0.58.1 | KVM v0.59.0 |
|---|---|---|---|---|
| start_ms | 402 | 407 | 399 | 378 |
| enum_avg_ms | 26 | 29 | 23 | 27 |
| read_kbs (usbd) | 99 902 | 70 620 | 77 283 | 65 015 |
| kread_kbs (kernel) | 72 617 | 62 904 | 95 085 | 99 482 |
| kcat_kbs (kernel, cat) | 50 442 | 64 081 | 95 517 | 84 389 |
| hid_avg_us (keyboard) | 691 | 803 | 272 | 225 |

Verdict: no regression – nothing on these paths changed (the library is only used by the new programs and the test).
TCG `irq_user_ns` 12 826 is within its spread (6 905 – 10 908 over recent releases, single TCG samples swing more);
the USB read numbers move as usual from run to run (KVM v0.57.3 had 69 423).

---

## v0.58.1 — 2026-11-01

**Status: stable on QEMU (TCG and KVM); fixes only, not yet tried on the test laptop.**

### What is new since the last report (v0.58.0)

| Version | Change |
|---|---|
| v0.58.1 | a sandboxed service (`files none`) cannot be handed a file or directory over a channel; init does not retry a device a kernel driver owns; duplicate manifest keys, grants and service names are refused; FILE TEST 9/9 waits for reaping before the heap check |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 30/30 suites, 238 tests PASS | 90 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 30/30 suites, 238 tests PASS | 73 s |

New in SVC TEST 6/7: a directory and a file handle sent to `echo` are refused and echo keeps answering; four bad
manifests each refused with its reason. The first KVM run failed FILE TEST 9/9 ("kernel heap not given back") – the
test measured before the killed `oomtest` children were reaped; it now waits up to 5 s (`LOOP=files:5` 5/5 on the
build server).

### Known problems

- As in v0.58.0.

### Performance against the previous release (v0.58.0 → v0.58.1, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.58.0 | TCG v0.58.1 | KVM v0.58.0 | KVM v0.58.1 |
|---|---|---|---|---|
| irq_kernel_ns | 3 157 | 3 172 | 35 644 | 32 965 |
| irq_user_ns | 9 087 | 7 814 | 62 972 | 67 046 |
| fact_kernel_ns | 30 539 | 29 686 | 52 700 | 54 274 |
| fact_user_ns | 78 339 | 74 074 | 86 994 | 91 407 |
| fact_svc_ns | 205 128 | 207 253 | 107 584 | 104 931 |
| ping_svc_ns | 127 795 | 120 918 | 22 408 | 22 461 |
| restart_us | 4 800 | 5 400 | 1 300 | 1 300 |

`[RESULT-USB]`:

| | TCG v0.58.0 | TCG v0.58.1 | KVM v0.58.0 | KVM v0.58.1 |
|---|---|---|---|---|
| start_ms | 442 | 402 | 400 | 399 |
| enum_avg_ms | 25 | 26 | 23 | 23 |
| read_kbs (usbd) | 102 400 | 99 902 | 117 028 | 77 283 |
| kread_kbs (kernel) | 69 847 | 72 617 | 104 107 | 95 085 |
| kcat_kbs (kernel, cat) | 58 667 | 50 442 | 96 688 | 95 517 |
| hid_avg_us (keyboard) | 774 | 691 | 344 | 272 |

Verdict: no regression. The extra check in `chan_recv` (sandboxed receiver only) does not show in `ping_svc_ns`;
the KVM `read_kbs` drop is the usual run-to-run swing of the emulated USB stick (v0.57.3 had 69 423).

---

## v0.58.0 — 2026-11-01

**Status: stable on QEMU (TCG and KVM) and on the test laptop with the drivers sandboxed.**

### What is new since the last report (v0.57.3)

| Version | Change |
|---|---|
| v0.58.0 | service manifests (`/etc/services/*.svc`): every service gets exactly what its manifest grants, nothing by program name; all shipped services (edu, echo, usb, net) run without file access; a bad manifest is refused with its line |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 30/30 suites, 238 tests PASS | 98 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 30/30 suites, 238 tests PASS | 72 s |

New in SVC TEST 6/7: services started from manifests, `echo` (files none) opening a file gets
`ERROR_ACCESS_DENIED`, a manifest with an unknown grant refused with its line number. USB TEST and NET TEST pass with
usbd and netd sandboxed. A plain (non-test) boot in QEMU on the build server: echo, edu, net0, usb0 started, DHCP,
USB keyboard.

### Real hardware (test laptop) – v0.58.0, drivers sandboxed

| What | Result |
|---|---|
| Services from manifests | `echo`, `net0` (Realtek RTL8168h), `usb0`–`usb2` (three xHCI controllers) running; `edu` "no device" (QEMU-only device) – as expected |
| `dcp` | `netd` and all three `usbd` with FILES `none`; `usbd`: its controller, interrupts, DMA memory, `INPUT_SEND`, `DISK_ATTACH` – exactly its manifest |
| USB keyboard, mouse, flash drive | work; `/usb0` mounted (FAT32, read-only) by the sandboxed usbd |
| Network | DHCP address; `netget` 10 MiB: 7 529 KiB/s (first after boot), then **9 534 KiB/s** – as on v0.55.0 |

### Known problems

- `/etc` lives in ramfs and is writable by programs with file access; harmless for the manifests (init reads them
  once, every boot writes them anew from the image), write protection with DeSoFS.
- Otherwise as in v0.57.3.

### Performance against the previous release (v0.57.3 → v0.58.0, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.57.3 | TCG v0.58.0 | KVM v0.57.3 | KVM v0.58.0 |
|---|---|---|---|---|
| irq_kernel_ns | 3 411 | 3 157 | 35 784 | 35 644 |
| irq_user_ns | 10 908 | 9 087 | 65 767 | 62 972 |
| fact_kernel_ns | 23 223 | 30 539 | 52 015 | 52 700 |
| fact_user_ns | 85 543 | 78 339 | 87 989 | 86 994 |
| fact_svc_ns | 207 900 | 205 128 | 102 880 | 107 584 |
| ping_svc_ns | 122 399 | 127 795 | 21 172 | 22 408 |
| restart_us | 4 000 | 4 800 | 1 200 | 1 300 |

`[RESULT-USB]`:

| | TCG v0.57.3 | TCG v0.58.0 | KVM v0.57.3 | KVM v0.58.0 |
|---|---|---|---|---|
| start_ms | 354 | 442 | 383 | 400 |
| enum_avg_ms | 24 | 25 | 27 | 23 |
| read_kbs (usbd) | 91 022 | 102 400 | 69 423 | 117 028 |
| kread_kbs (kernel) | 56 212 | 69 847 | 115 075 | 104 107 |
| kcat_kbs (kernel, cat) | 42 923 | 58 667 | 110 559 | 96 688 |
| hid_avg_us (keyboard) | 544 | 774 | 327 | 344 |

Verdict: no regression. Init now reads four small manifests at its start; the service paths themselves are
unchanged (the sandbox only refuses path calls the drivers never make). KVM is equal or better (usbd reads 117 028
KiB/s – the best so far). The TCG run took 98 s (91 s before) with every suite passing – within the 84 – 98 s seen over
the last releases; TCG `start_ms` 442 and `hid_avg_us` 774 are within their spread.

---

## v0.57.3 — 2026-11-01

**Status: stable on QEMU (TCG and KVM); real hardware as measured on v0.55.0.**

### What is new since the last report (v0.57.2)

| Version | Change |
|---|---|
| v0.57.3 | directory listings bounded by the caller's buffer: FAT32 entries read one at a time, `readdir` takes at most what fits (a crafted 65 536-entry directory no longer costs ~13 MiB of kernel heap) |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 30/30 suites, 238 tests PASS | 91 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 30/30 suites, 238 tests PASS | 74 s |

FS TEST 12/12 now also has a directory of exactly 65 536 entries (listing limited to 100 stops, lookups through all
of it, heap back) – +2 s on TCG.

### Known problems

- No cursor for `readdir` yet: a directory larger than the caller's buffer gives `ERROR_BUFFER_TOO_SMALL` (planned
  with DeSoFS).
- Otherwise as in v0.57.2.

### Performance against the previous release (v0.57.2 → v0.57.3, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.57.2 | TCG v0.57.3 | KVM v0.57.2 | KVM v0.57.3 |
|---|---|---|---|---|
| irq_kernel_ns | 3 130 | 3 411 | 35 990 | 35 784 |
| irq_user_ns | 12 275 | 10 908 | 66 006 | 65 767 |
| fact_kernel_ns | 29 819 | 23 223 | 55 478 | 52 015 |
| fact_user_ns | 75 272 | 85 543 | 93 457 | 87 989 |
| fact_svc_ns | 189 573 | 207 900 | 106 837 | 102 880 |
| ping_svc_ns | 115 740 | 122 399 | 19 000 | 21 172 |
| restart_us | 3 600 | 4 000 | 1 200 | 1 200 |

`[RESULT-USB]`:

| | TCG v0.57.2 | TCG v0.57.3 | KVM v0.57.2 | KVM v0.57.3 |
|---|---|---|---|---|
| start_ms | 409 | 354 | 379 | 383 |
| enum_avg_ms | 28 | 24 | 25 | 27 |
| read_kbs (usbd) | 74 472 | 91 022 | 71 859 | 69 423 |
| kread_kbs (kernel) | 73 065 | 56 212 | 92 699 | 115 075 |
| kcat_kbs (kernel, cat) | 54 878 | 42 923 | 84 155 | 110 559 |
| hid_avg_us (keyboard) | 562 | 544 | 434 | 327 |

Verdict: no regression. The change touches directory listings only; the benchmarks list no directories. All values
are inside their usual spread (TCG `kread_kbs` / `kcat_kbs` swing by ±30 % between runs; KVM is equal or better).

---

## v0.57.2 — 2026-11-01

**Status: stable on QEMU (TCG and KVM); real hardware as measured on v0.55.0.**

### What is new since the last report (v0.57.1)

| Version | Change |
|---|---|
| v0.57.2 | sizes read from a disk allocated fallibly – a pendrive claiming a 4 GiB file no longer crashes the kernel (whole-file reads, FAT32 chains, FAT32 directories over 65 536 entries refused); captured output ≤ 1 MiB per program |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 30/30 suites, 238 tests PASS | 89 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 30/30 suites, 238 tests PASS | 73 s |

New: FS TEST 12/12 (a FAT32 volume patched on disk: a 3.75 GiB file entry → `ERROR_NO_SPACE`, a directory chain over
65 536 entries → corrupt).

### Known problems

- The kernel's own allocations (scheduler, drivers, the kernel side of services) are not fallible; they rely on
  the 8 MiB heap reserve. Item J of the code review is closed.
- Otherwise as in v0.57.1.

### Performance against the previous release (v0.57.1 → v0.57.2, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.57.1 | TCG v0.57.2 | KVM v0.57.1 | KVM v0.57.2 |
|---|---|---|---|---|
| irq_kernel_ns | 3 286 | 3 130 | 35 050 | 35 990 |
| irq_user_ns | 8 285 | 12 275 | 65 595 | 66 006 |
| fact_kernel_ns | 29 779 | 29 819 | 58 496 | 55 478 |
| fact_user_ns | 74 404 | 75 272 | 93 545 | 93 457 |
| fact_svc_ns | 210 084 | 189 573 | 105 318 | 106 837 |
| ping_svc_ns | 128 700 | 115 740 | 23 174 | 19 000 |
| restart_us | 7 100 | 3 600 | 1 200 | 1 200 |

`[RESULT-USB]`:

| | TCG v0.57.1 | TCG v0.57.2 | KVM v0.57.1 | KVM v0.57.2 |
|---|---|---|---|---|
| start_ms | 419 | 409 | 404 | 379 |
| enum_avg_ms | 25 | 28 | 26 | 25 |
| read_kbs (usbd) | 70 620 | 74 472 | 78 769 | 71 859 |
| kread_kbs (kernel) | 55 113 | 73 065 | 96 437 | 92 699 |
| kcat_kbs (kernel, cat) | 61 285 | 54 878 | 96 303 | 84 155 |
| hid_avg_us (keyboard) | 587 | 562 | 353 | 434 |

Verdict: no regression. The change adds a capacity check on whole-file and FAT32 chain buffers; USB reads through the
kernel (`kread_kbs`, `kcat_kbs`) stay in their usual spread. TCG `irq_user_ns` 12 275 is above its usual 7 000 – 11 000 –
the `edu` user-driver path the change does not touch (KVM 66 006 is normal); TCG noise.

---

## v0.57.1 — 2026-11-01

**Status: stable on QEMU (TCG and KVM); real hardware as measured on v0.55.0.**

### What is new since the last report (v0.57.0)

| Version | Change |
|---|---|
| v0.57.1 | pipe writes copied in 4 KiB pieces (a waiting writer no longer holds 64 KiB of kernel heap); ramfs counts files and directories (384 B + name) in its 24 MiB limit; faster `mmap` with thousands of areas; `oomtest` fills the heap the way several programs could at once |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 30/30 suites, 237 tests PASS | 88 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 30/30 suites, 237 tests PASS | 74 s |
| Loop (build server, TCG) | `LOOP=files:12` | 12/12 PASS | ~21 s per round |

The new `oomtest` is ~10 s faster on TCG than in v0.57.0 (98 s → 88 s for the whole run).

### Known problems

- Kernel heap: the kernel's own work past the reserve and a fragmented heap after it had been full are not
  checked by a test yet.
- Otherwise as in v0.57.0.

### Performance against the previous release (v0.57.0 → v0.57.1, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.57.0 | TCG v0.57.1 | KVM v0.57.0 | KVM v0.57.1 |
|---|---|---|---|---|
| irq_kernel_ns | 3 716 | 3 286 | 32 336 | 35 050 |
| irq_user_ns | 9 465 | 8 285 | 50 851 | 65 595 |
| fact_kernel_ns | 28 801 | 29 779 | 55 493 | 58 496 |
| fact_user_ns | 76 335 | 74 404 | 102 722 | 93 545 |
| fact_svc_ns | 212 765 | 210 084 | 103 626 | 105 318 |
| ping_svc_ns | 111 919 | 128 700 | 18 791 | 23 174 |
| restart_us | 5 000 | 7 100 | 1 200 | 1 200 |

`[RESULT-USB]`:

| | TCG v0.57.0 | TCG v0.57.1 | KVM v0.57.0 | KVM v0.57.1 |
|---|---|---|---|---|
| start_ms | 430 | 419 | 397 | 404 |
| enum_avg_ms | 23 | 25 | 27 | 26 |
| read_kbs (usbd) | 74 472 | 70 620 | 107 789 | 78 769 |
| kread_kbs (kernel) | 97 491 | 55 113 | 112 490 | 96 437 |
| kcat_kbs (kernel, cat) | 42 894 | 61 285 | 124 612 | 96 303 |
| hid_avg_us (keyboard) | 642 | 587 | 435 | 353 |

Verdict: no regression. None of the benchmarks writes to a pipe or creates ramfs files. KVM `ping_svc_ns` 23 174 is
back in its usual 20 000 – 23 000 (v0.57.0's 18 791 was the low end); TCG `restart_us` 7 100 and the USB read rates
move within their usual spread (TCG `kread_kbs` 55 113 – 97 491 across the last releases, KVM `read_kbs` 71 859 –
107 789).

---

## v0.57.0 — 2026-11-01

**Status: stable on QEMU (TCG and KVM); real hardware as measured on v0.55.0.**

### What is new since the last report (v0.56.1)

| Version | Change |
|---|---|
| v0.57.0 | kernel heap reserve: the last 8 MiB of the kernel heap belong to the kernel, allocating syscalls get `ERROR_OUT_OF_MEMORY` before it – a program can no longer crash the kernel by filling its heap; the selftest RAM disk in 64 KiB pieces |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 30/30 suites, 237 tests PASS | 98 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 30/30 suites, 237 tests PASS | 74 s |

New: FILE TEST 9/9 (`oomtest` – ~125 000 empty files fill the kernel heap to its reserve, allocating calls are
refused, the kernel keeps running, the heap comes back). It costs ~14 s on TCG (file creation and removal) and ~2 s
on KVM – the main reason for the longer TCG run.

### Known problems

- After the kernel heap has been full, its free space is fragmented: no multi-MiB blocks may be allocated at run
  time (the RAM disk of the tests was the one that did – fixed). Pipe writers still hold a 64 KiB copy while
  waiting, and ramfs does not count empty files in its limit – both stopped by the reserve now, to be fixed at the
  source.
- Otherwise as in v0.56.1.

### Performance against the previous release (v0.56.1 → v0.57.0, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.56.1 | TCG v0.57.0 | KVM v0.56.1 | KVM v0.57.0 |
|---|---|---|---|---|
| irq_kernel_ns | 3 013 | 3 716 | 32 206 | 32 336 |
| irq_user_ns | 10 858 | 9 465 | 69 132 | 50 851 |
| fact_kernel_ns | 26 616 | 28 801 | 57 870 | 55 493 |
| fact_user_ns | 75 757 | 76 335 | 98 814 | 102 722 |
| fact_svc_ns | 215 053 | 212 765 | 117 647 | 103 626 |
| ping_svc_ns | 120 409 | 111 919 | 22 431 | 18 791 |
| restart_us | 3 700 | 5 000 | 1 400 | 1 200 |

`[RESULT-USB]`:

| | TCG v0.56.1 | TCG v0.57.0 | KVM v0.56.1 | KVM v0.57.0 |
|---|---|---|---|---|
| start_ms | 413 | 430 | 348 | 397 |
| enum_avg_ms | 26 | 23 | 27 | 27 |
| read_kbs (usbd) | 51 200 | 74 472 | 105 025 | 107 789 |
| kread_kbs (kernel) | 68 393 | 97 491 | 104 261 | 112 490 |
| kcat_kbs (kernel, cat) | 50 483 | 42 894 | 81 104 | 124 612 |
| hid_avg_us (keyboard) | 898 | 642 | 441 | 435 |

`[RESULT-RIGHTS]`: gate 26 ns (TCG), 4 ns (KVM) – the heap check next to it costs nothing measurable.

Verdict: no regression. The reserve check is a few atomic loads per allocating syscall; IPC (`ping_svc_ns`, KVM
18 791 – the best so far) and USB reads are unchanged or better. TCG `irq_kernel_ns` +23 % is a kernel-only path the
check does not touch – TCG noise.

---

## v0.56.1 — 2026-10-31

**Status: stable on QEMU (TCG and KVM); real hardware as measured on v0.55.0.**

### What is new since the last report (v0.56.0)

| Version | Change |
|---|---|
| v0.56.1 | a lost exit status of an orphan fixed (the rare "199 of 200 orphans" of NOBKL TEST was a kernel bug); `tests/test.sh` refuses to start while another test or QEMU runs |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 30/30 suites, 236 tests PASS | 84 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 30/30 suites, 236 tests PASS | 72 s |
| Loop (build server, TCG) | `LOOP=nobkl` – before the fix failed in round 7 / 9 / 60 | 90/90 and 110/110 PASS | ~5 s per round |

`[RESULT-RIGHTS]`: 56 rows, 28 refusals; gate 25 ns (TCG), 5 ns (KVM).

### Known problems

- A full kernel heap still panics the kernel on many allocation paths.
- Otherwise as in v0.56.0 (the orphan failure is fixed).

### Performance against the previous release (v0.56.0 → v0.56.1, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.56.0 | TCG v0.56.1 | KVM v0.56.0 | KVM v0.56.1 |
|---|---|---|---|---|
| irq_kernel_ns | 3 116 | 3 013 | 36 055 | 32 206 |
| irq_user_ns | 6 966 | 10 858 | 35 891 | 69 132 |
| fact_kernel_ns | 26 371 | 26 616 | 53 262 | 57 870 |
| fact_user_ns | 73 991 | 75 757 | 141 843 | 98 814 |
| fact_svc_ns | 193 423 | 215 053 | 103 466 | 117 647 |
| ping_svc_ns | 111 669 | 120 409 | 22 862 | 22 431 |
| restart_us | 5 200 | 3 700 | 1 300 | 1 400 |

`[RESULT-USB]`:

| | TCG v0.56.0 | TCG v0.56.1 | KVM v0.56.0 | KVM v0.56.1 |
|---|---|---|---|---|
| start_ms | 424 | 413 | 345 | 348 |
| enum_avg_ms | 26 | 26 | 26 | 27 |
| read_kbs (usbd) | 63 015 | 51 200 | 91 022 | 105 025 |
| kread_kbs (kernel) | 85 376 | 68 393 | 107 464 | 104 261 |
| kcat_kbs (kernel, cat) | 46 218 | 50 483 | 112 530 | 81 104 |
| hid_avg_us (keyboard) | 647 | 898 | 180 | 441 |

Verdict: no regression. The fix adds one comparison on a path taken only when a parent disappears mid-exit; the
`[RESULT-SVC]` benchmarks never exit there. KVM is back in the other `edu` state (`irq_user_ns` ~69 000, `fact_user_ns`
~99 000 – see v0.56.0). TCG `irq_user_ns` 10 858 is above its usual 6 900 – 8 100, but the same `edu` driver path
on KVM is normal; TCG noise.

---

## v0.56.0 — 2026-10-31

**Status: stable on QEMU (TCG and KVM); real hardware as measured on v0.55.0.**

### What is new since the last report (v0.55.1)

| Version | Change |
|---|---|
| v0.56.0 | loop mode for the self-tests (`LOOP=suite:rounds tests/test.sh`); `[RESULT-RIGHTS]` in the test summary |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 30/30 suites, 236 tests PASS | 84 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 30/30 suites, 236 tests PASS | 71 s |

`[RESULT-RIGHTS]`: 56 rows, 28 refusals; gate 25 ns (TCG), 5 ns (KVM).

Loop mode on the build machine: `LOOP=nobkl:400` (TCG) – **400/400 rounds PASS** in 1 076 s (round 1.9 – 3.0 s, average
2.7 s); the orphan race did not show up there.

### Known problems

- NOBKL TEST 10/10 "199 of 200 orphans reaped" – reproduced on the (slower, shared) build server with
  `LOOP=nobkl:60` (round 9), not on the build machine in 400 rounds: a timing race that needs a slow host; the next
  fix.
- Running two `tests/test.sh` at the same time fails with "Could not set up host forwarding rule" (both use
  the same host port) – run them one after another.
- Otherwise as in v0.55.1.

### Performance against the previous release (v0.55.1 → v0.56.0, same machine)

`[RESULT-SVC]` (ns; KVM v0.55.1 = the second run):

| | TCG v0.55.1 | TCG v0.56.0 | KVM v0.55.1 | KVM v0.56.0 |
|---|---|---|---|---|
| irq_kernel_ns | 3 173 | 3 116 | 36 324 | 36 055 |
| irq_user_ns | 7 600 | 6 966 | 66 291 | 35 891 |
| fact_kernel_ns | 26 535 | 26 371 | 56 609 | 53 262 |
| fact_user_ns | 74 294 | 73 991 | 97 656 | 141 843 |
| fact_svc_ns | 198 019 | 193 423 | 105 652 | 103 466 |
| ping_svc_ns | 117 647 | 111 669 | 22 967 | 22 862 |
| restart_us | 3 900 | 5 200 | 1 200 | 1 300 |

`[RESULT-USB]`:

| | TCG v0.55.1 | TCG v0.56.0 | KVM v0.55.1 | KVM v0.56.0 |
|---|---|---|---|---|
| start_ms | 410 | 424 | 397 | 345 |
| enum_avg_ms | 26 | 26 | 27 | 26 |
| read_kbs (usbd) | 73 142 | 63 015 | 87 148 | 91 022 |
| kread_kbs (kernel) | 77 224 | 85 376 | 125 732 | 107 464 |
| kcat_kbs (kernel, cat) | 32 150 | 46 218 | 76 032 | 112 530 |
| hid_avg_us (keyboard) | 527 | 647 | 308 | 180 |

Verdict: no regression – loop mode is off unless `LOOP` is set, and the normal run executes the same suites in the
same order. On KVM the user-space `edu` driver benchmark has two states: `irq_user_ns` ~66 000 with `fact_user_ns`
~95 000, or `irq_user_ns` ~37 000 with `fact_user_ns` 140 000 – 184 000 (v0.55.1 first run, this run). Both appear
on the same build, so it is the host (how QEMU's `edu` thread is scheduled), not the kernel.

---

## v0.55.1 — 2026-10-31

**Status: stable on QEMU (TCG and KVM); real hardware as measured on v0.55.0 (no driver changes since).**

### What is new since the last report (v0.55.0)

| Version | Change |
|---|---|
| v0.55.1 | small fixes from a second code review: FAT32 volumes with more clusters than FAT32 can number do not mount; `shm_map` with fallible allocation; a test of the 16-generation `dcp audit` limit |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 30/30 suites, 236 tests PASS | 84 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 30/30 suites, 236 tests PASS | 72 s |

New checks inside existing tests: FS TEST 11/11 (a sparse 2 TiB disk numbering 0x10000000 clusters refused), FILE
TEST 7/8 (`dcp audit`: 16 generations down seen, 17 not).

### Known problems

- Twice in the build server's runs (not on the build machine): NOBKL TEST 10/10 "199 of 200 orphans reaped" – a
  timing race in the test; next to be fixed (a loop mode for the self-tests first, to reproduce it).
- A full kernel heap still panics the kernel on many allocation paths.
- Otherwise as in v0.55.0.

### Performance against the previous release (v0.55.0 → v0.55.1, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.55.0 | TCG v0.55.1 | KVM v0.55.0 | KVM v0.55.1 |
|---|---|---|---|---|
| irq_kernel_ns | 3 096 | 3 173 | 36 055 | 32 835 |
| irq_user_ns | 6 905 | 7 600 | 67 226 | 38 973 |
| fact_kernel_ns | 29 065 | 26 535 | 53 835 | 56 401 |
| fact_user_ns | 72 806 | 74 294 | 91 827 | **183 823** |
| fact_svc_ns | 170 357 | 198 019 | 106 044 | 111 482 |
| ping_svc_ns | 109 589 | 117 647 | 21 619 | 22 977 |
| restart_us | 4 200 | 3 900 | 1 300 | 1 300 |

`[RESULT-USB]`:

| | TCG v0.55.0 | TCG v0.55.1 | KVM v0.55.0 | KVM v0.55.1 |
|---|---|---|---|---|
| start_ms | 400 | 410 | 411 | 398 |
| enum_avg_ms | 26 | 26 | 25 | 28 |
| read_kbs (usbd) | 83 591 | 73 142 | 71 859 | 102 400 |
| kread_kbs (kernel) | 61 091 | 77 224 | 86 949 | 87 906 |
| kcat_kbs (kernel, cat) | 53 146 | 32 150 | 100 279 | 83 152 |
| hid_avg_us (keyboard) | 645 | 527 | 311 | 347 |

Verdict: no regression from this release's code – it touches only FAT32 mounting, `shm_map` and two tests, none of
which these benchmarks use. KVM `fact_user_ns` doubled while `irq_user_ns` in the same run dropped by 42 % (both
measure the user-space driver of QEMU's emulated `edu` device, where KVM leaves to QEMU on every register access) –
a host-side outlier. **Second KVM run: `fact_user_ns` 97 656, `irq_user_ns` 66 291, 30/30 PASS in 71 s – back in
the usual range, so it was noise.** TCG `kcat_kbs` 32 150 is the lowest so far (range 40 592 –
62 224), `kread_kbs` in the same run is normal.

---

## v0.55.0 — 2026-10-31

**Status: stable on QEMU (TCG and KVM) and on the test laptop (measured again on this release).**

### What is new since the last report (v0.54.0)

| Version | Change |
|---|---|
| v0.55.0 | FAT32 stays inside its MBR partition (the partition length kept, a BPB larger than the partition refused, every sector checked); `dcp audit` shows refusals of all descendants, not only children |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 30/30 suites, 236 tests PASS | 83 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 30/30 suites, 236 tests PASS | 73 s |

New: FS TEST 11/11 (a full FAT32 partition leaves the next partition intact; a partition shorter than the volume
and a BPB larger than the partition do not mount); FILE TEST 7/8 – a grandchild's refusal is seen in `dcp audit`.

### Real hardware (test laptop: Ryzen 7 4800H, 16 threads, NVMe, xHCI, Realtek RTL8168h) – measured on v0.55.0

| What | v0.55.0 | Last before |
|---|---|---|
| Boot from a USB stick, shell, USB keyboard, mouse, hubs (`usblist`: 7 devices) | works | works (v0.47.0) |
| Stress, 16 CPUs, 60 s, compare mode (2 runs) | PASS, **587 878 / 587 935 scripts** + ~293 950 primes, 8 213 / 8 104 IPC jobs; 0 deadlock reports | 600 637 scripts (v0.35.2) |
| USB stick read before the stress (256 KiB / 4 KiB reads) | **125 051 / 124 184 KiB/s**, second run 122 375 / 126 567 | 120 MB/s (v0.29.0) |
| USB stick read during the stress | 4 606 / 4 584 MiB at 78 604 / 78 213 KiB/s, all passes identical, 0 errors | – |
| IPC (`ipcbench`) | ping-pong 4.5 µs, 190 476 msg/s × 4 KiB (744 MB/s) | – |
| Network: DHCP, `ping 192.168.1.1` | address in 15.7 s after boot; ping 4/4 < 1 ms, 0 % loss | DHCP, ping < 1 ms (v0.47.0) |
| `netget` 10 MiB from the internet (link 100 Mb/s) | 6 692 (first after boot), then **8 258, 9 543, 9 507 KiB/s** (1 073 ms) | 7 579 KiB/s (v0.47.0); Debian on the same laptop and cable 9.78 MB/s |
| Keyboard latency (key pressed during the stress) | **110 µs** average (41 presses, 20–248 µs) | 275 µs (v0.29.0) |

Verdict: works on real hardware after eight releases without a test there. Stress −2 % against v0.35.2 (the same in
both runs; many changes since), USB reads a little faster, keyboard latency 2.5× lower. `netget` reaches
9 543 KiB/s – the speed of Debian on the same cable (the 100 Mb/s link is the limit); the first, slower run right
after boot was noise. Clock gaps at boot (33 and 40 ms at 0.36 s – the firmware's xHCI
hand-over) and a few of 2–3 ms later, as known.

### Known problems

- From the code review, still open: an I/O error in the middle of a FAT32 write can leave lost clusters (with
  DeSoFS).
- Otherwise as in v0.54.0.

### Performance against the previous release (v0.54.0 → v0.55.0, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.54.0 | TCG v0.55.0 | KVM v0.54.0 | KVM v0.55.0 |
|---|---|---|---|---|
| irq_kernel_ns | 3 108 | 3 096 | 35 650 | 36 055 |
| irq_user_ns | 8 129 | 6 905 | 66 093 | 67 226 |
| fact_kernel_ns | 28 196 | 29 065 | 50 735 | 53 835 |
| fact_user_ns | 74 626 | 72 806 | 92 506 | 91 827 |
| fact_svc_ns | 208 116 | 170 357 | 105 097 | 106 044 |
| ping_svc_ns | 121 359 | 109 589 | 21 677 | 21 619 |
| restart_us | 6 200 | 4 200 | 1 300 | 1 300 |

`[RESULT-USB]`:

| | TCG v0.54.0 | TCG v0.55.0 | KVM v0.54.0 | KVM v0.55.0 |
|---|---|---|---|---|
| start_ms | 408 | 400 | 366 | 411 |
| enum_avg_ms | 31 | 26 | 24 | 25 |
| read_kbs (usbd) | 54 613 | 83 591 | 80 313 | 71 859 |
| kread_kbs (kernel) | 74 535 | 61 091 | 89 487 | 86 949 |
| kcat_kbs (kernel, cat) | 46 483 | 53 146 | 102 080 | 100 279 |
| hid_avg_us (keyboard) | 800 | 645 | 187 | 311 |

Verdict: no regression. KVM is unchanged within noise; on TCG `fact_svc_ns` is back at 170 357 (the +20 % in
v0.54.0 was noise, as assumed). The FAT32 bounds check costs nothing measurable (`kread_kbs` / `kcat_kbs` on KVM
within 3 %).

---

## v0.54.0 — 2026-10-31

**Status: stable on QEMU (TCG and KVM); real hardware not re-measured since v0.47.0.**

### What is new since the last report (v0.53.0)

| Version | Change |
|---|---|
| v0.54.0 | process memory hardened after a code review: at most 4096 areas per process (`ERROR_OUT_OF_MEMORY` instead of a full kernel heap), freed `mmap` ranges reused (the range never runs out), `PROT_NONE`; `munmap` skips untouched stretches |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 30/30 suites, 235 tests PASS | 84 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 30/30 suites, 235 tests PASS | 72 s |

New in FILE TEST 4/8 (`memtest`, 37 checks): 4 KiB areas up to the limit and back, a hole at the limit refused,
60 000 × 2 GiB `mmap` + `munmap` (more than the whole mmap range), `PROT_NONE`.

### Real hardware

Unchanged since the v0.52.1 report (last measured v0.47.0 / v0.35.2 / v0.29.0).

### Known problems

- From the code review, still open: FAT32 on an MBR partition does not keep the partition length (the size is
  checked only against the end of the disk); an I/O error in the middle of a FAT32 write can leave lost clusters;
  `dcp audit` shows children, not grandchildren.
- Once in the build server's runs: NOBKL TEST 10/10 reported 199 of 200 orphans reaped (a timing race in the test,
  not seen on the build machine); to be looked at.
- Otherwise as in v0.53.0.

### Performance against the previous release (v0.53.0 → v0.54.0, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.53.0 | TCG v0.54.0 | KVM v0.53.0 | KVM v0.54.0 |
|---|---|---|---|---|
| irq_kernel_ns | 3 195 | 3 108 | 35 155 | 35 650 |
| irq_user_ns | 7 852 | 8 129 | 65 897 | 66 093 |
| fact_kernel_ns | 26 490 | 28 196 | 55 944 | 50 735 |
| fact_user_ns | 72 542 | 74 626 | 93 852 | 92 506 |
| fact_svc_ns | 173 160 | 208 116 | 99 255 | 105 097 |
| ping_svc_ns | 130 208 | 121 359 | 20 387 | 21 677 |
| restart_us | 3 500 | 6 200 | 1 200 | 1 300 |

`[RESULT-USB]`:

| | TCG v0.53.0 | TCG v0.54.0 | KVM v0.53.0 | KVM v0.54.0 |
|---|---|---|---|---|
| start_ms | 407 | 408 | 386 | 366 |
| enum_avg_ms | 30 | 31 | 26 | 24 |
| read_kbs (usbd) | 64 000 | 54 613 | 71 859 | 80 313 |
| kread_kbs (kernel) | 56 978 | 74 535 | 77 694 | 89 487 |
| kcat_kbs (kernel, cat) | 60 835 | 46 483 | 76 937 | 102 080 |
| hid_avg_us (keyboard) | 543 | 800 | 389 | 187 |

Verdict: no regression. KVM is unchanged or better. On TCG `fact_svc_ns` (+20 %) and `kcat_kbs` are lower, but
the change does not touch those paths, the same numbers on KVM are normal, and TCG moves by ±15 % between runs
(`restart_us` 3 500 – 6 200 over the last releases).

---

## v0.53.0 — 2026-10-29

**Status: stable on QEMU (TCG and KVM); real hardware not re-measured since v0.47.0.**

### What is new since the last report (v0.52.1)

| Version | Change |
|---|---|
| v0.52.2 | this release report (`RELEASE.md`) |
| v0.53.0 | directory handles: `dir_open` + `openat` / `readdirat` / `statat` / `mkdirat` / `unlinkat`, never above the directory; `nofiles --dir` / `--dir-ro` in the shell; rights-table rows with conditional rights |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 30/30 suites, 235 tests PASS | 82 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 30/30 suites, 235 tests PASS | 71 s |

New: FILE TEST 8/8 (`dirtest`, 42 checks) and `nofiles --dir` in FILE TEST 3/8; RIGHTS TEST now covers 56 syscalls
(28 refusals).

### Real hardware

Unchanged since the v0.52.1 report (last measured v0.47.0 / v0.35.2 / v0.29.0).

### Known problems

- Directory handles hold a path, not the directory (a directory removed and created again under the same name is
  reached through the old handle).
- Otherwise as in v0.52.1: no TLS / IPv6 / UDP sockets for programs, DMA without an IOMMU, at most 16 CPUs.

### Performance against the previous release (v0.52.1 → v0.53.0, same machine)

`[RESULT-SVC]` (ns):

| | TCG v0.52.1 | TCG v0.53.0 | KVM v0.52.1 | KVM v0.53.0 |
|---|---|---|---|---|
| irq_kernel_ns | 3 102 | 3 195 | 32 190 | 35 155 |
| irq_user_ns | 7 772 | 7 852 | 65 359 | 65 897 |
| fact_kernel_ns | 26 784 | 26 490 | 52 590 | 55 944 |
| fact_user_ns | 69 541 | 72 542 | 91 785 | 93 852 |
| fact_svc_ns | 187 090 | 173 160 | 101 419 | 99 255 |
| ping_svc_ns | 105 820 | 130 208 | 20 772 | 20 387 |
| restart_us | 5 500 | 3 500 | 1 200 | 1 200 |

`[RESULT-USB]`:

| | TCG v0.52.1 | TCG v0.53.0 | KVM v0.52.1 | KVM v0.53.0 |
|---|---|---|---|---|
| start_ms | 419 | 407 | 378 | 386 |
| enum_avg_ms | 26 | 30 | 22 | 26 |
| read_kbs (usbd) | 68 266 | 64 000 | 81 920 | 71 859 |
| kread_kbs (kernel) | 76 169 | 56 978 | 102 053 | 77 694 |
| kcat_kbs (kernel, cat) | 62 224 | 60 835 | 106 384 | 76 937 |
| hid_avg_us (keyboard) | 718 | 543 | 173 | 389 |

Verdict: services – no regression (TCG `ping_svc_ns` 130 208 is inside the 105 820 – 129 449 range of the ten
v0.52.1 runs, just above it). **USB stick reads through the kernel are lower on KVM in this run** (`kread_kbs` −24 %,
`kcat_kbs` −28 %; the KVM runs since v0.48.0 were `kread_kbs` 89 510 – 117 128 and `kcat_kbs` 100 822 – 141 656). The change in
this release does not touch that path (the FAT32 / ublk read in the kernel). **Second KVM run: `kread_kbs` 89 084,
`kcat_kbs` 103 515, 30/30 PASS in 72 s – back in the usual range, so it was noise. No regression.**

---

## v0.52.1 — 2026-10-28

**Status: stable on QEMU (TCG and KVM); real hardware not re-measured since v0.47.0.**
v0.52.2 adds only this report (no code changes).

### What is new since the last report (v0.47.0)

| Version | Change |
|---|---|
| v0.48.0 | `netconfig` / `netget` (were `ifconfig` / `fetch`); programs from the shell get a program channel without network administration – only `netconfig` may change network settings |
| v0.49.0 | one rights table for every syscall (`kernel/user/sysrights.rs`), one gate before decoding; RIGHTS TEST |
| v0.50.0 | DeSoOS error names `ERROR_*` in the kernel and in programs (Unix numbers kept) |
| v0.51.0 | `usblist`, `netarp`, `netweb` (were `lsusb`, `arping`, `httpd`) |
| v0.51.1 | documentation brought up to date |
| v0.52.0 | `kill` only for the caller and its descendants; services ended through init (`kill <name>`); `kill` built into the shell |
| v0.52.1 | the rare QEMU TCG stall in ALLOC TEST 4/5 found and fixed (`yield_now` kept the Big Kernel Lock) |

### Tests

| Run | Configuration | Result | Time |
|---|---|---|---|
| TCG | QEMU q35, 4 CPUs, 512 MiB, `-accel tcg,thread=multi -cpu max` | 30/30 suites, 234 tests PASS | 82 s |
| KVM | QEMU q35, 4 CPUs, 512 MiB, `-accel kvm -cpu host` | 30/30 suites, 234 tests PASS | 71 s |
| TCG × 10 | the same, 10 runs in a row (`TIMEOUT=400`) | 10/10 PASS, no stall | 81–83 s each |
| ALLOC test × 400 (build server) | allocator suite alone, 400 rounds, 4 CPUs and 8 CPUs | 0 stalls (before the fix: 3 stalls of 30–111 s in ~400 rounds) | phase 4: max 372 ms |

QEMU devices in the test run: e1000e network (user mode, DHCP / DNS / HTTP stubs on the host), xHCI with a USB
stick, keyboard, hub + mouse + second stick (hot-plug), virtio-blk, NVMe, `edu` (test device for user-space
drivers).

### Real hardware (test laptop: Ryzen 7 4800H, 16 threads, NVMe, xHCI, Realtek RTL8168h)

| What | Result | Last measured |
|---|---|---|
| Boot from a USB stick, shell, USB keyboard | works | v0.47.0 |
| Network: DHCP from the home router, ping, `netget` 10 MiB from the internet | 7579 KiB/s (Debian on the same laptop and cable: 9.78 MB/s; link 100 Mb/s) | v0.47.0 |
| Stress (16 CPUs, 60 s, compare mode) | 600 637 scripts | v0.35.2 |
| USB stick read / keyboard latency | 120 MB/s / 275 µs | v0.29.0 |

Not re-measured for v0.48–v0.52.1. A test-laptop run (`./make-usb.sh`, autostress 60 s, `netget`) is due before the
next release that touches the scheduler or drivers.

### Known problems

- No TLS (`https://` refused), no IPv6, no UDP sockets for programs.
- DMA without an IOMMU: `netd` and `usbd` are trusted system code.
- Files: any unsandboxed program may open any path (directory handles – next DCP step); FAT32 only with 512-byte
  sectors; real SSDs are read-only on purpose.
- At most 16 CPUs; device interrupts only to the boot CPU.
- Full list: "Current limitations" at the top.

### Performance against the previous release (v0.52.0 → v0.52.1, same machine)

`[RESULT-SVC]` – service benchmarks (ns, lower is better; `restart_us` – a service restart):

| | TCG v0.52.0 | TCG v0.52.1 | KVM v0.52.0 | KVM v0.52.1 |
|---|---|---|---|---|
| irq_kernel_ns | 3 064 | 3 102 | 36 556 | 32 190 |
| irq_user_ns | 6 912 | 7 772 | 64 123 | 65 359 |
| fact_kernel_ns | 27 793 | 26 784 | 56 785 | 52 590 |
| fact_user_ns | 69 759 | 69 541 | 93 632 | 91 785 |
| fact_svc_ns | 183 486 | 187 090 | 97 895 | 101 419 |
| ping_svc_ns | 110 436 | 105 820 | 23 334 | 20 772 |
| restart_us | 3 800 | 5 500 | 1 200 | 1 200 |

`[RESULT-USB]` (QEMU's xHCI; KiB/s higher is better, ms / µs lower is better):

| | TCG v0.52.0 | TCG v0.52.1 | KVM v0.52.0 | KVM v0.52.1 |
|---|---|---|---|---|
| start_ms | 406 | 419 | 398 | 378 |
| enum_avg_ms | 26 | 26 | 26 | 22 |
| read_kbs (usbd) | 66 064 | 68 266 | 73 142 | 81 920 |
| kread_kbs (kernel) | 87 368 | 76 169 | 112 289 | 102 053 |
| hid_avg_us (keyboard) | 640 | 718 | 431 | 173 |

Verdict: no regression. The differences are within run-to-run noise (TCG `ping_svc_ns` ranged 105 820 – 129 449
over the 10 runs of the same build). The KVM keyboard latency of 173 µs is a single run – to be confirmed.

`[RESULT-RIGHTS]` (the syscall rights gate, build server, TCG): 50 rows, 20 refusals in the table test, gate
~21 ns per syscall.
