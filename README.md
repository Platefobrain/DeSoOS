# DeSo OS <img src="https://img.shields.io/badge/version-0.95.7-1f6feb?style=for-the-badge" alt="Version 0.95.7">
<p>
  Written from scratch in Rust: its own boot loader, kernel, file system, TCP/IP, TLS 1.3, authenticated time and a
  graphical desktop
</p>

<p>
  <img src="https://img.shields.io/badge/kernel-hybrid-6f42c1" alt="Hybrid kernel">
  <img src="https://img.shields.io/badge/isolation-ring%203-0969da" alt="Ring 3">
  <img src="https://img.shields.io/badge/multicore-SMP-fb8500" alt="SMP">
  <img src="https://img.shields.io/badge/IPC-channels%20%26%20SHM-2ea043" alt="IPC: channels and shared memory">
  <img src="https://img.shields.io/badge/security-DCP-cf222e" alt="DCP">
  <img src="https://img.shields.io/badge/file%20system-DeSoFS-0969da" alt="DeSoFS">
  <img src="https://img.shields.io/badge/network-TCP%2FIP-0969da" alt="TCP/IP">
  <img src="https://img.shields.io/badge/TLS-1.3-d4a72c" alt="TLS 1.3">
  <img src="https://img.shields.io/badge/time-NTS-d4a72c" alt="NTS">
  <img src="https://img.shields.io/badge/USB-xHCI-6e7781" alt="USB xHCI">
  <img src="https://img.shields.io/badge/GUI-windowd-2ea043" alt="GUI: windowd">
</p>

<p align="center">
  <a href="docs/README.md">Documentation</a> ·
  <a href="docs/GUIDE.md">Guide</a> ·
  <a href="docs/ARCHITECTURE.md">Architecture</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="docs/RELEASE.md">Release notes</a> ·
  <a href="https://decodesoft.pl/wiki/">Wiki</a>
</p>

---

DeSo OS is a hobby operating system for x86_64 PCs and laptops with UEFI firmware, written in Rust. It uses a hybrid
design: a small kernel, with drivers and services running as ordinary user-space processes that talk to the kernel
and to each other over IPC (handles, channels and shared memory).

```
UEFI firmware (OVMF in QEMU) -> DSB (DeSo OS boot loader) -> DeSo OS kernel
```

It has been tested in QEMU and on a real 16-thread AMD laptop with xHCI USB, an NVMe SSD and Realtek Ethernet.

## Features

| Area | What | More |
|---|---|---|
| Kernel | higher-half kernel, 4-level paging, NX / SMEP, preemptive SMP scheduler (up to 16 CPUs), ring 3 processes | [ARCHITECTURE](docs/ARCHITECTURE.md) |
| IPC and services | handles, channels, shared memory; drivers run in user space, supervised by `init` (restart with backoff, a heartbeat for hung services, `services start` / `stop`) | [ARCHITECTURE](docs/ARCHITECTURE.md#user-space-services) |
| Permissions (DCP) | a process may do exactly what its handles allow; file and network sandboxes | [ARCHITECTURE](docs/ARCHITECTURE.md#syscalls-and-handles) |
| ABI | ABI 1.5 – every system call and constant written down and frozen (1.2: rename for programs; 1.3: the A/B start actions; 1.4: installation; 1.5: repairing an installed system); an SDK for programs outside the repository | [abi/](docs/abi/README.md) |
| GUI | a desktop with windows: the window service `windowd` in user space, Ctrl+Alt+F2 / F1 | [gui/](docs/gui/README.md) |
| Sound | HD Audio driver `audiod` in user space (QEMU and Realtek ALC257 on real hardware); `tone`, `play`, `volume`, headphone jack detection, the "audio 1.0" protocol | [audio/](docs/audio/README.md) |
| Files | VFS, ramfs, FAT32 and DeSoFS – its own copy-on-write file system with SHA-256 over every block, snapshots, atomic rename and safe file replacement (`write_atomic`) | [desofs/](docs/desofs/README.md) |
| Hardware | ACPI, PCI, NVMe, virtio-blk, GPT, USB xHCI (keyboard, mouse, sticks, hubs) | [ARCHITECTURE](docs/ARCHITECTURE.md#usb) |
| DMA isolation | AMD-Vi IOMMU: a service's device reaches only its own buffers | [iommu/](docs/iommu/README.md) |
| Network | Intel e1000/e1000e, Realtek RTL8111/8168; ARP, IPv4, ICMP, UDP, DHCP, DNS, TCP | [ARCHITECTURE](docs/ARCHITECTURE.md#network) |
| Cryptography | DeSoCrypto – its own library (SHA-2, ChaCha20-Poly1305, AES-GCM, X25519, RSA, ECDSA) | [desocrypto/](docs/desocrypto/README.md) |
| TLS | DeSoTLS – TLS 1.3 client, X.509 checked against Mozilla's root store; `netget https://` | [desotls/](docs/desotls/README.md) |
| Time | authenticated time with NTS from three operators, the last known good time | [time/](docs/time/README.md) |
| Packages | `desopkg` – signed programs from DecodeSoft's repository | [pkg/](docs/pkg/README.md) |
| A/B start | two kernel slots on a "DeSo boot" partition: a new kernel (`desoupdate`, signed) is tried once and kept only when the system confirms it started well – otherwise the next start goes back by itself (tested in QEMU) | [ARCHITECTURE](docs/ARCHITECTURE.md#ab-start) |
| Installing | `desoinstall`: from the USB stick onto an internal NVMe disk, into two prepared partitions and nothing else (tested in QEMU, not yet on a real SSD) | [GUIDE](docs/GUIDE.md#installing-on-a-disk) |
| Recovery | a disk that does not start any more: `desoinstall --repair` from the stick makes the start anew and leaves the files alone; damaged files: `desofs check`, `repair`, snapshots (tested in QEMU) | [GUIDE](docs/GUIDE.md#when-deso-os-does-not-start) |
| Kernel heap | every system call has a heap class; gated calls reserve their quota first, waiting calls hold none, every run is checked against the quotas – no program can use up the kernel heap | [SECURITY](docs/SECURITY.md) |
| Tests | 52 self-test suites, 455 tests, stress and soak tests, in QEMU or on real hardware | [tests/](tests/README.md) |

## Quick start

Needs a Linux host with a Rust toolchain (1.95 or newer), binutils, `python3`, and for QEMU `qemu-system-x86` and OVMF
(`sudo apt install ovmf qemu-system-x86`).

```bash
./build.sh          # build (do not run it with sudo)
./run-qemu.sh       # start in QEMU – the shell is deso:/$, type help
tests/test.sh       # all self-tests in headless QEMU
```

On a real PC or laptop DeSo OS starts from a USB stick in UEFI mode (Secure Boot off) and **does not write to any of
the computer's disks**:

```bash
./make-usb.sh --list                 # list USB disks
./make-usb.sh /media/$USER/<LABEL>   # build and copy DeSo OS to a FAT32 stick
```

Newer desktops mount a stick in `/run/media/$USER/` instead of `/media/$USER/`: `lsblk` shows where.

Every build option, the QEMU settings, the test scripts, real hardware step by step and the shell's commands:
[`docs/GUIDE.md`](docs/GUIDE.md).

## Documentation

- [`docs/README.md`](docs/README.md) – the index of all documentation.
- [`docs/GUIDE.md`](docs/GUIDE.md) – building, running, testing, real hardware, the shell, the project layout.
- [`CHANGELOG.md`](CHANGELOG.md) – every change, version by version; [`docs/RELEASE.md`](docs/RELEASE.md) – tests,
  real hardware and the current limitations per release.
- A `README.md` in the main code folders (`kernel/`, `user/`, `common/desocrypto/`, `common/desotls/`, `tests/`).
- The wiki: [decodesoft.pl/wiki](https://decodesoft.pl/wiki/).

## What it looks like

The desktop with `clock` in QEMU (1280 × 800) – Ctrl+Alt+F2 shows it, Ctrl+Alt+F1 the console:

![The DeSo OS desktop: the clock and a window built with the SDK](docs/images/desktop.png)

## License

DeSo OS is licensed under the GNU General Public License v3 or later (`GPL-3.0-or-later`); full text in `LICENSE`.

The console font, DeSo Console (`sdk/desogui/font/DeSoConsole-Regular.ttf`, and `sdk/desogui/src/font.rs` generated
from it), is part of DeSo OS under the same license.
