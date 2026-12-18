# DMA isolation of service devices (AMD-Vi IOMMU)

DeSo OS runs its drivers for USB and the network as user-space services (usbd, netd). A device such a service drives
writes to and reads from memory on its own, by DMA, at addresses the service gives it. Without an IOMMU the kernel
cannot check those addresses: a buggy or hostile service could make its device overwrite any memory, the kernel's too.

With the IOMMU the kernel puts a gate between every such device and memory: **the device reaches only the buffers the
kernel gave its service** – nothing else, also not after the service ends. Since v0.85.

The technical side – the IVRS table, the device table, the commands, the stop of a device and what guarantees it,
the tests: [DESIGN.md](DESIGN.md).

## In plain words

The devices are couriers, the IOMMU is the porter at the gate. Each courier may enter only the rooms the kernel
allotted to its service. When the service ends, the porter first locks the rooms and confirms that no courier is still
inside – only then does the kernel give the rooms to someone else. If the porter does not confirm, the rooms stay
locked until the next start (quarantine) and that courier never gets in again (`failed`).

## What is protected and what is not

| | |
|---|---|
| Protected | DMA to memory by every device a service claims (USB controllers, network cards, the test device edu): only its own buffers, read and write |
| Not protected | **interrupts** – a device can still send any interrupt by a write to the MSI addresses (0xFEE00000–0xFEEFFFFF); that needs interrupt remapping, not done yet |
| Not protected | **kernel devices** (NVMe, virtio-blk) – passed through, like Linux's `iommu=pt`; their DMA is the kernel's own code |
| Not protected | machines without an AMD IOMMU – Intel VT-d is not supported yet; the system works as before v0.85 and says so |

It is DMA isolation of service devices, not full hardware isolation.

## The three modes

Chosen when the system is built: `DESO_IOMMU=auto ./build.sh` (the default), `require` or `off`.

| Mode | An IOMMU that works | No IOMMU, or one that failed to start |
|---|---|---|
| `auto` | every service device isolated – "DMA isolated" | everything works as before v0.85 – "DMA unprotected", with a warning at start |
| `require` | every service device isolated | **no DMA buffers for services** – "DMA denied": USB and the network stop, the rest of the system works |
| `off` | the IOMMU is not touched at all (diagnostics) – "DMA unprotected" | the same |

`auto` is for every day: on an old machine without an IOMMU USB and the network still work. `require` is for when no
DMA is better than unprotected DMA. `off` is for finding out whether the IOMMU is the cause of a problem.

## How to check it

In the DeSo OS shell:

- `iommu` – the mode, the state (`active`, `absent`, `failed: <reason>`, `disabled by build`), faults and other
  events, the live domains with their page tables and mapped pages, the quarantine, every PCI device with its unit and
  requester ID.
- `services` – after the table: `DMA of services: isolated by the IOMMU (mode auto)` and one line per claimed device
  (`DMA isolated`, `DMA unprotected`, `DMA denied`, `failed …`). The same text: `sysinfo dma`.
- `lspci` – a device that will not be handed out again shows its owner as failed.
- `usblist -v` – for each USB controller who owned it at start (`BIOS: not owned` / `handed over`).

At start the kernel prints one `[IOMMU]` line – `AMD-Vi active at 0x…`, `absent`, `failed: …` or `disabled by
build` – and a line per device a service may claim. A device that tries to reach memory it was not given produces
`[IOMMU] IO_PAGE_FAULT device … address … (write|read)` (the first 16, then every 1000th).

## failed and quarantine

The kernel hands memory back only when the IOMMU has confirmed that the device can no longer reach it. Two moments
can end without that confirmation (each wait at most 1 s):

- **the end of a service** (the device is blocked, the IOMMU does not confirm): the device's buffers and page tables
  are not freed – they stay in quarantine until the next start; the device is `failed`;
- **`dev_claim`** (the switch of the device to its new domain is not confirmed): the claim is refused, the device is
  `failed`, its root table kept.

A `failed` device is never handed out again before a restart – not by a new service, not after init restarts. Both
are unknown states, and an unknown state is not protection. `iommu` counts the quarantined frames.

## The firmware's USB

On laptops the firmware often keeps driving the USB controllers itself after start (a USB keyboard in the setup
screen, "legacy USB"), with DMA of its own. Before the kernel closes such a controller into an empty domain, it takes
the controller over from the firmware (like Linux's `quirk_usb_handoff_xhci`): it asks for it, waits up to 1 s,
otherwise takes it by force and switches the firmware's USB interrupts (SMI) off. Without this the firmware's DMA was
blocked, the firmware never let go and the processor stalled – seen on the test laptop before v0.85.0.

## Compared with other systems

| System | How |
|---|---|
| Linux | `amd_iommu` / `intel_iommu`; each device in its own domain, groups handed out whole (VFIO); kernel devices without translation with `iommu=pt`; `amd_iommu=off` for diagnostics; VFIO without an IOMMU only in an explicit "unsafe" mode; the same COMPLETION_WAIT guarantee when mappings are dropped |
| Windows | Kernel DMA Protection – for external and hot-plugged devices (Thunderbolt), on when firmware and hardware support it, otherwise shown as off; with VBS a wider isolation |
| DeSo OS | like Linux with VFIO for the services' devices (`auto` / `require` / `off`), kernel devices passed through, AMD-Vi only, no interrupt remapping yet |

## Where things are

| Path | What |
|---|---|
| `kernel/iommu/ivrs.rs` | the ACPI IVRS table: units, devices, aliases, groups (pure parsing, also compiled for the host) |
| `kernel/iommu/amdvi.rs` | an AMD-Vi unit: device table, command buffer, event log, invalidations, domains and their page tables |
| `kernel/iommu/mod.rs` | the mode and state, a domain per claimed device, the stop and the quarantine, the firmware's USB, `iommu`, `dma`, IOMMU TEST |
| `kernel/userspace/device.rs` | `dev_claim`, `dma_alloc` (the one place deciding isolated / unprotected / denied), the end of a claim |
| `tests/iommu/` | IVRS HOST TEST; `qemu-phase.sh` for the short starts below |
| `tests/iommu-modes.sh`, `tests/iommu-mutants.sh` | the modes `test.sh` never builds; the rules switched off one at a time |
