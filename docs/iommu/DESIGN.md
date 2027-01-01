# DMA isolation – design

How the kernel finds the AMD-Vi IOMMU, switches it on, gives each service device its own domain and stops a device
so that its memory can be reused. What it protects and how to check it: [README.md](README.md). References are to the
AMD I/O Virtualization Technology (IOMMU) Specification, 48882.

## 1. The IVRS table (`kernel/iommu/ivrs.rs`)

Pure parsing – no hardware access, also compiled for the host (IVRS HOST TEST).

- **Checks**: signature, length, checksum, every block and entry inside the table, every range closed. Anything that
  does not fit refuses the whole table with a reason – the state becomes `failed: <reason>` (never "half known").
- **Units** (IVHD 0x10 / 0x11 / 0x40): register address, PCI segment, the IOMMU's own requester ID, the EFR copy of
  0x11 / 0x40. A unit described in several IVHD types counts once, with the highest type (like Linux).
- **Device entries**: all, select, range, alias select / range (a PCIe-to-PCI bridge: the unit sees every device behind
  it under the bridge's ID), extended, special (I/O APIC, HPET), ACPI devices (type 0xF0). IVMD blocks (memory a device
  must always reach) are checked for size only – not mapped (see the limits).
- **Lookup** of a requester ID: explicit entries before "all"; two different answers (two units, two aliases) =
  `Ambiguous`, none = `Uncovered`, otherwise `Unit { unit, seen }` – the ID under which that unit sees the device.
- **Groups**: the devices present that one unit sees under the same `seen` ID cannot be told apart by the IOMMU – they
  share one entry, so they go to one claim whole or not at all.

**An ambiguous or uncovered device is refused at `dev_claim`** – guessing which unit protects a device would be a
hole.

## 2. Switching a unit on (`kernel/iommu/amdvi.rs`)

Per unit, at start after the PCI scan, six steps – each bounded in time, a failure on any unit switches every unit off
in reverse order and frees the memory (`failed`, never half on):

1. memory: a device table of 65536 entries (2 MiB), a command buffer and an event log of 256 entries each, a
   semaphore word and the empty level-1 table for blocked entries;
2. the device table: every entry "pass through";
3. the command buffer; 4. the event log;
5. translation on – the control register keeps what the firmware set except the bits the kernel owns (translation,
   command buffer, event log and their interrupts, PPR, guest translation); the unit's IVHD flags (HT tunnel, PassPW,
   ResPassPW, Isoc, Coherent) and a 1 s invalidation time-out are added;
6. the first invalidation: INVALIDATE_IOMMU_ALL (if the EFR says the unit has it), otherwise every entry and both
   fixed domains one by one; then COMPLETION_WAIT.

`active` = all six done on every unit. A test hook makes any step fail (IOMMU TEST 10, IOMMU MODES TEST
`require-failed`).

## 3. The device table entry (DTE)

| Kind | DomainID | Entry | Effect |
|---|---|---|---|
| pass through | 1 | V, TV, paging mode 0, IR, IW | the device sees physical memory – kernel devices, devices no service holds |
| blocked | 2 | V, TV, paging mode 1, **no** IR / IW, a level-1 table of 512 not-present entries that name a next level | every access faults with an IO_PAGE_FAULT in the event log |
| a service's domain | 3 and up | V, TV, paging mode 4, the root of a 4-level I/O page table, IR, IW | only what is mapped – at first nothing |

The blocked shape is chosen because QEMU 8.2 ignores the rights in paging mode 0 and denies an all-zero entry without
an event; this shape faults with an event there and on real hardware. DomainIDs come from a bitmap of 65536 (level
`IOMMU_IDS`, 228, taken only under the unit lock).

## 4. Commands and time limits

| Command | Opcode | Used for |
|---|---|---|
| COMPLETION_WAIT | 1 | stores a sequence number into memory once every older command has finished |
| INVALIDATE_DEVTAB_ENTRY | 2 | an entry changed |
| INVALIDATE_IOMMU_PAGES | 3 | every page of one domain (address 0x7FFF_FFFF_FFFF_F000, S = 1, PDE = 1) |
| INVALIDATE_IOMMU_ALL | 8 | the first invalidation, if supported |

Commands are written and awaited under one lock (`iommu units`, level 226 – a leaf: MMIO and memory only, never in an
interrupt). Every wait is bounded – 1 s by the HPET, with an iteration bound in case the clock stands – and so is each
whole sequence: one attach, one mapping or one stop takes at most 1 s for all its commands and its COMPLETION_WAIT.
A unit that stalls costs a dying service at most that long; the other CPUs keep running.

## 5. A service claims a device

`dev_claim` → `iommu::attach_device`:

1. the IOMMU is not `active` → no domain (the mode decides at `dma_alloc`, section 6);
2. the device's lookup is not one clear unit → refused (`ERROR_ACCESS_DENIED`);
3. its group (`seen` ID) is claimed already → refused (`ERROR_BUSY`);
4. an xHCI controller (class 0C0330) is taken from the firmware first, while still passed through: USB Legacy
   Support – OS Owned, up to 1 s for BIOS Owned to clear, else BIOS Owned cleared by force, USB SMIs off and their
   pending bits cleared (like Linux's `quirk_usb_handoff_xhci`). The firmware's own DMA would otherwise hit the empty
   domain: it never lets go and the CPU stalls in SMM;
5. a DomainID and an empty root table; the entry switched to the domain; INVALIDATE_DEVTAB_ENTRY, both fixed domains'
   pages, COMPLETION_WAIT. **Not confirmed** → the entry set to blocked (also unconfirmed), the claim refused, the
   device `failed` for good, the root table counted as quarantined, the DomainID and the `seen` ID never reused – an
   unknown state is not protection.

## 6. Who gets DMA – `DevClaim::dma_alloc`

The one place that decides, with no other path:

- the claim has a domain → the buffer's frames are mapped at the device address equal to the physical address (ABI
  1.0 unchanged: `dma_phys` is what the device is told), read and write, 4 KiB pages, exactly the buffer; then
  INVALIDATE_IOMMU_PAGES of the domain (some units cache not-present entries) and COMPLETION_WAIT;
- no domain, no working IOMMU, mode `auto` or `off` → the old unprotected buffer;
- no domain, mode `require` → `ERROR_ACCESS_DENIED` ("DMA denied") – never the old path.

A mapping that fails half-way gives `ERROR_OUT_OF_MEMORY` and leaves the pages mapped so far: they point only into
that claim's own buffer, which stays with the claim until its stop; the counters count exactly them (IOMMU TEST 9).

## 7. The stop of a device – the order and what guarantees it

When the last handle of a claim disappears (`Drop for DevClaim`):

1. MSI / MSI-X and bus mastering off, a register read back (PCI writes are posted – the read guarantees they arrived);
2. PCI Express "Transactions Pending" read and logged only;
3. the buffers taken from the claim – still allocated;
4. the entry set to blocked; INVALIDATE_DEVTAB_ENTRY, INVALIDATE_IOMMU_PAGES of the device's domain and of the
   blocked domain, COMPLETION_WAIT;
5. confirmed → the page tables and the DomainID freed, then the buffers, then the claim released;
6. not confirmed (1 s) → the buffers and page tables quarantined (never freed until a restart), the device `failed`.

**Why the IOMMU's confirmation is the proof** (48882 §2.4.11.2): an invalidation command is complete only when no DMA
it affects is in flight – the answers to all affected reads received and every already translated write pushed to the
host bridge – and both hold before a later COMPLETION_WAIT finishes. §2.4.2: INVALIDATE_DEVTAB_ENTRY does not drop
cached translations, so a device leaving a domain also needs INVALIDATE_IOMMU_PAGES for that domain. Linux relies on
the same guarantee when it drops mappings.

**Why not something else**: "Transactions Pending" tracks only non-posted requests (reads), never writes – it cannot
prove that DMA stopped. Function Level Reset itself first waits for the same bit (PCIe r3.0 §6.6.2), and no service
device on the test laptop has it. Time passing proves nothing.

The kernel has no proof beyond the specification – that is stated in the limits.

## 8. The event log

A kernel task (`iommu-events`) reads it every 100 ms: `[IOMMU] IO_PAGE_FAULT device … address … (write|read)` – the
first 16, then every 1000th; other events the first 16; an overflowing log is restarted. QEMU 8.2 blocks but logs no
IO_PAGE_FAULT; QEMU 10.2 blocks only with `dma-remap=on` (`tests/iommu/device.sh`) and logs the fault with address 0, as a read; on the test laptop the faults appear (seen with the firmware's USB DMA before the handoff existed).

## 9. Tests

| Where | What |
|---|---|
| IVRS HOST TEST (`tests/iommu/ivrs-host.sh`, before QEMU in `test.sh`) | 9 parts: good shapes, groups, ambiguous answers, every refusal, 40000 randomly damaged tables |
| IOMMU TEST (every `test.sh` run, QEMU `-device amd-iommu,intremap=off`, edu at 00:06.0, 00:08.0, 00:09.0) | 13 checks: detection, registers, every device mapped, PCI Express read; isolation (edu reaches its buffer, a write and a read outside do not reach memory, a buffer only the claim holds still allocated at the stop); a claim ended during a transfer (the late write does not land; the entry's and the domain's invalidations and COMPLETION_WAIT read from a command log); two domains; wrong table answers (ambiguous refused, a group handed out once); a mapping failed half-way; all six enabling steps rolled back; a stop not confirmed (quarantine, 00:08.0 failed); a domain switch not confirmed (00:09.0 failed); nothing left live |
| USB DISK TEST 3/3 | after init ended twice: 00:08.0 and 00:09.0 still failed and refused |
| `tests/iommu-modes.sh` | `require` without an IOMMU, `require` after a failed enabling, `off` with an IOMMU present |
| `tests/iommu-mutants.sh` | six rules switched off one at a time (`DESO_IOMMU_MUTANT`), each must fail with its own line: no entry switch, no invalidation at the stop, buffers freed first, no quarantine, no INVALIDATE_IOMMU_PAGES of the domain, `require` falling back |

Self-test builds keep a ring of the last 64 commands sent, so a test checks what the unit was told instead of relying
on QEMU showing stale translations.

## 10. Limits

- no interrupt remapping (MSI writes are not translated by the page tables); AMD-Vi only (no Intel VT-d);
- kernel devices passed through; buffers always read-write; identity mapping;
- IVMD blocks are not mapped – a service device that needs one would stop working when isolated (none on the test
  laptop);
- the stop guarantee is the specification's; QEMU cannot show a missing invalidation, the tests check the commands;
- the firmware's handoff exists only for xHCI controllers;
- a `failed` device and the quarantine last until the next start.
