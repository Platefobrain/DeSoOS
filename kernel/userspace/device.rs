// PCI device claimed by a user-space service.
// Design: docs/ARCHITECTURE.md, "User-space services".
//
// * `HW_ROOT` (a handle without DUP / TRANSFER rights) is given only to /bin/init –
//   `dev_claim` takes individual devices out of it.
// * `DevClaim` – a claim: reference-counted with Arc (DEVICE handles and register
//   mappings in processes).  When the last one goes away, Drop returns the device
//   (pci::release_user); it first disables interrupts and bus
//   mastering, then frees the vector and the DMA buffers.
// * BAR mapping: register pages uncached (UC), never executable;
//   pages with the MSI-X table / PBA are skipped.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::waitset::Observers;
use crate::arch::x86_64::msi;
use crate::drivers::pci::{self, Bar, Device};
use crate::sched::spin::{level, IrqSpinLock};

pub struct DevClaim {
    index: usize,
    /// The device's DMA buffers (and their total size) – they live as long as the
    /// claim: the device could write to a buffer the service has already closed – and its
    /// IOMMU domain (None: no working IOMMU; the buffers are then not isolated).  An
    /// `IrqSpinLock`: taken with the BKL (dma_alloc) and without it (drop); a buffer is made
    /// and zeroed outside it (`dma_alloc`).
    dma: IrqSpinLock<(Vec<Arc<super::shm::ShmObj>>, u64, Option<crate::iommu::amdvi::Domain>)>,
    /// Bound interrupt (one per device).
    irq: AtomicBool,
    /// The device was granted bus mastering (MSI, later DMA) – on
    /// release it is disabled BEFORE anything else returns to the kernel.
    bus_master: AtomicBool,
}

impl DevClaim {
    pub fn claim(addr: pci::Address) -> Result<DevClaim, pci::ClaimError> {
        let index = pci::claim_user(addr)?;
        // With a working IOMMU: the device's own domain (it reaches nothing until dma_alloc),
        // or a refusal (no clear unit, its group taken, the unit did not confirm).
        let domain = match crate::iommu::attach_device(addr) {
            Ok(d) => d,
            Err(e) => {
                pci::release_user(index);
                return Err(e);
            }
        };
        // Awake and decoding before the service reads its first register.
        let dev = &pci::devices()[index];
        let (state, off) = dev.wake();
        if state != 0 || off {
            crate::serial_println!(
                "[PCI] {}: handed to a service: {}{}",
                dev.address,
                if state != 0 { alloc::format!("power state D{} -> D0", state) } else { alloc::string::String::new() },
                if off { if state != 0 { ", memory decoding on" } else { "memory decoding on" } } else { "" }
            );
        }
        Ok(DevClaim {
            index,
            dma: IrqSpinLock::new("dma-buffers", level::PROCESS, (Vec::new(), 0, domain)),
            irq: AtomicBool::new(false),
            bus_master: AtomicBool::new(false),
        })
    }

    pub fn dev(&self) -> &'static Device {
        &pci::devices()[self.index]
    }

    /// Pages of BAR `bar` to map: Some(physical page address) or None
    /// (a hole – MSI-X).  Error: no memory BAR, a BAR smaller than a page
    /// or not aligned (registers of another device could lie on the same
    /// page), larger than MAX_BAR.
    pub fn bar_pages(&self, bar: usize) -> Result<Vec<Option<u64>>, i64> {
        use super::syscalls::ERROR_INVALID_ARGUMENT;
        const PAGE: u64 = 4096;
        const MAX_BAR: u64 = 256 * 1024 * 1024;
        let d = self.dev();
        let Some(&Bar::Memory { base, size, .. }) = d.bars.get(bar) else { return Err(ERROR_INVALID_ARGUMENT) };
        if size < PAGE || base % PAGE != 0 || size > MAX_BAR {
            return Err(ERROR_INVALID_ARGUMENT);
        }
        let holes = d.msix_regions(bar);
        let pages = size.div_ceil(PAGE);
        let mut out = Vec::with_capacity(pages as usize);
        for p in 0..pages {
            let (lo, hi) = (p * PAGE, (p + 1) * PAGE);
            let hole = holes.iter().any(|&(off, len)| off < hi && off + len > lo);
            out.push(if hole { None } else { Some(base + lo) });
        }
        Ok(out)
    }
}

/// Largest DMA buffer, and the total per device.
pub const DMA_BUF_MAX: u64 = 2 * 1024 * 1024;
pub const DMA_DEV_MAX: u64 = 16 * 1024 * 1024;

impl DevClaim {
    /// dma_alloc: a buffer of contiguous frames below `2^bits` (24..=64), enables
    /// bus mastering for the device.  ERROR_INVALID_ARGUMENT: size 0 / > 2 MiB, bad `bits`;
    /// ERROR_OUT_OF_MEMORY: the 16 MiB per-device limit or no contiguous memory;
    /// ERROR_ACCESS_DENIED: DESO_IOMMU=require and no working IOMMU ("DMA denied").
    /// With an IOMMU the buffer is mapped in the device's domain at its physical address –
    /// the only memory the device reaches.
    pub fn dma_alloc(&self, size: u64, bits: u64) -> Result<Arc<super::shm::ShmObj>, i64> {
        use super::syscalls::{ERROR_ACCESS_DENIED, ERROR_INVALID_ARGUMENT, ERROR_OUT_OF_MEMORY};
        if size == 0 || size > DMA_BUF_MAX || !(24..=64).contains(&bits) {
            return Err(ERROR_INVALID_ARGUMENT);
        }
        let len = size.div_ceil(4096) * 4096;
        let limit = if bits >= 64 { u64::MAX } else { 1u64 << bits };
        // 1. Under the lock: the decision and room in the device's limit, reserved – two calls
        // at once cannot pass it together.
        {
            let mut dma = self.dma.lock();
            // The one place that decides whether this device gets DMA: isolated (a domain),
            // unprotected (no IOMMU, mode auto / off), or denied (mode require) – no other path.
            if dma.2.is_none() && !crate::iommu::unprotected_dma_allowed() {
                return Err(ERROR_ACCESS_DENIED);
            }
            if dma.1 + len > DMA_DEV_MAX {
                return Err(ERROR_OUT_OF_MEMORY);
            }
            dma.1 += len;
        }
        // 2. Without it: the frames and their zeroing (up to 2 MiB – not with interrupts off).
        // The claim cannot be dropped meanwhile (the caller holds it), so the buffer always
        // reaches the list below and `drop` always sees it.
        let buf = match super::shm::ShmObj::new_dma(len, limit) {
            Ok(b) => b,
            Err(e) => {
                self.dma.lock().1 -= len;
                return Err(e);
            }
        };
        // 3. Under it again: on the list, then mapped.  Kept even if mapping fails (counted, its
        // pages mapped so far point only into it): freed only after the claim (and its domain)
        // is gone.
        let mut dma = self.dma.lock();
        dma.0.push(buf.clone());
        if let Some(domain) = dma.2.as_mut() {
            if let Err(e) = crate::iommu::amdvi::map(domain, buf.dma_phys().unwrap_or(0), len) {
                crate::serial_println!("[IOMMU] {}: mapping a DMA buffer failed: {}", self.dev().address, e);
                return Err(ERROR_OUT_OF_MEMORY);
            }
        }
        drop(dma);
        if !self.bus_master.swap(true, Ordering::SeqCst) {
            self.dev().set_bus_master(true);
        }
        Ok(buf)
    }

    /// Whether the device has an IOMMU domain.
    #[cfg_attr(not(selftest), allow(dead_code))]
    pub fn isolated(&self) -> bool {
        self.dma.lock().2.is_some()
    }

    /// The DomainID of the device's IOMMU domain (self-test).
    #[cfg(selftest)]
    pub fn domain_id(&self) -> Option<u16> {
        self.dma.lock().2.as_ref().map(|d| d.id)
    }

    /// Self-test: (buffers on the list, their sizes summed, the limit counter) – read together.
    #[cfg(selftest)]
    pub fn dma_counts(&self) -> (usize, u64, u64) {
        let dma = self.dma.lock();
        (dma.0.len(), dma.0.iter().map(|b| b.len()).sum(), dma.1)
    }
}

impl Drop for DevClaim {
    fn drop(&mut self) {
        // 1. The device goes quiet: no MSI, no bus mastering (the read-back makes sure the
        // posted writes arrived).
        if self.bus_master.load(Ordering::SeqCst) {
            self.dev().disable_msi();
            self.dev().set_bus_master(false);
            let _ = self.dev().command();
        }
        crate::iommu::log_pending(self.dev());
        // 2. With an IOMMU: the domain blocked and the stop confirmed by the unit – only then
        // the buffers may go back.  Not confirmed: buffers and tables kept for good, the device
        // never handed out again (quarantine).
        let (buffers, _, domain) = core::mem::take(&mut *self.dma.lock());
        // Mutant (tests/iommu-mutants.sh): the buffers go back before the domain is blocked.
        #[cfg(iommu_mutant = "freefirst")]
        let buffers = {
            drop(buffers);
            Vec::new()
        };
        if let Some(d) = domain {
            if let Err(d) = crate::iommu::release_device(self.dev().address, d) {
                // Mutant (tests/iommu-mutants.sh): no quarantine – everything freed as if confirmed.
                #[cfg(iommu_mutant = "noquarantine")]
                let _ = (d, crate::iommu::quarantine, pci::fail_user);
                #[cfg(not(iommu_mutant = "noquarantine"))]
                {
                    crate::iommu::quarantine(self.dev().address, d, buffers);
                    pci::fail_user(self.index);
                    return;
                }
            }
        }
        // 3. Only now the DMA buffers (the frames come back once the last mapping in
        // processes is gone too) and the device itself.
        drop(buffers);
        pci::release_user(self.index);
    }
}

/// PCI address from the service number: bus << 8 | device << 3 | function.
pub fn address(bdf: u64) -> Option<pci::Address> {
    if bdf > 0xFFFF {
        return None;
    }
    Some(pci::Address { bus: (bdf >> 8) as u8, device: ((bdf >> 3) & 31) as u8, function: (bdf & 7) as u8 })
}

// ------------------------------------------------------------
// Device interrupts for services.
//
// MSI vector 0x30 + i ↔ slot i (static – the interrupt handler does not touch
// memory that could be freed).  Handler: counter + waking
// observers (`wait_many` with W_IRQ) – nothing more.  MSI is edge-triggered, so
// the line does not need masking; several interrupts before handling = one wakeup
// with a counter.
// ------------------------------------------------------------

pub struct IrqSlot {
    count: AtomicU64,
    /// Timestamp (`clock::stamp`) of the last interrupt – for
    /// measuring "USB keyboard interrupt -> character in the kernel".
    last: AtomicU64,
    obs: Observers,
}

static SLOTS: [IrqSlot; msi::MSI_VECTORS] =
    [const { IrqSlot { count: AtomicU64::new(0), last: AtomicU64::new(0), obs: Observers::new() } }; msi::MSI_VECTORS];

fn user_irq(vector: u8) {
    let i = vector as usize - msi::MSI_BASE;
    if let Some(s) = SLOTS.get(i) {
        s.last.store(crate::arch::x86_64::clock::stamp(), Ordering::Relaxed);
        s.count.fetch_add(1, Ordering::SeqCst);
        s.obs.notify();
    }
}

/// A device interrupt bound to a service (IRQ handle).  Holds the
/// device claim; Drop disables MSI and frees the vector.
pub struct IrqObj {
    vector: u8,
    claim: Arc<DevClaim>,
}

impl IrqObj {
    /// irq_bind: MSI vector (or MSI-X entry 0), bus mastering (MSI is the device
    /// writing to memory).  ERROR_BUSY – interrupt already bound or no
    /// free vectors; ERROR_NO_DEVICE – device without MSI / MSI-X.
    pub fn bind(claim: Arc<DevClaim>) -> Result<IrqObj, i64> {
        use super::syscalls::{ERROR_BUSY, ERROR_NO_DEVICE};
        use crate::drivers::pci::{CAP_MSI, CAP_MSIX};
        let d = claim.dev();
        let has_msi = d.find_capability(CAP_MSI).is_some();
        if !has_msi && d.find_capability(CAP_MSIX).is_none() {
            return Err(ERROR_NO_DEVICE);
        }
        if claim.irq.swap(true, Ordering::SeqCst) {
            return Err(ERROR_BUSY);
        }
        let Some(vector) = msi::alloc(user_irq) else {
            claim.irq.store(false, Ordering::SeqCst);
            return Err(ERROR_BUSY);
        };
        let slot = &SLOTS[vector as usize - msi::MSI_BASE];
        slot.count.store(0, Ordering::SeqCst);
        slot.last.store(0, Ordering::Relaxed);
        claim.bus_master.store(true, Ordering::SeqCst);
        d.set_bus_master(true);
        let ok = if has_msi { d.enable_msi(vector) } else { d.enable_msix(0, vector) };
        if ok.is_err() {
            d.disable_msi();
            msi::free(vector);
            claim.irq.store(false, Ordering::SeqCst);
            return Err(ERROR_NO_DEVICE);
        }
        Ok(IrqObj { vector, claim })
    }

    fn slot(&self) -> &'static IrqSlot {
        &SLOTS[self.vector as usize - msi::MSI_BASE]
    }

    /// MSI vector (`dcp`).
    pub fn vector(&self) -> u8 {
        self.vector
    }

    /// The claimed device (`dcp`).
    pub fn device(&self) -> &'static crate::drivers::pci::Device {
        self.claim.dev()
    }

    /// Interrupts since the last read (resets the counter).
    pub fn take(&self) -> u64 {
        self.slot().count.swap(0, Ordering::SeqCst)
    }

    /// Timestamp of the last interrupt (0 – none yet).
    pub fn last_stamp(&self) -> u64 {
        self.slot().last.load(Ordering::Relaxed)
    }

    pub fn pending(&self) -> bool {
        self.slot().count.load(Ordering::SeqCst) > 0
    }

    pub fn observers(&self) -> &Observers {
        &self.slot().obs
    }
}

impl Drop for IrqObj {
    fn drop(&mut self) {
        // The device stops sending (register read – the write has landed), then
        // the vector is returned; a late interrupt will hit an empty handler.
        let d = self.claim.dev();
        d.disable_msi();
        let _ = d.command();
        msi::free(self.vector);
        self.slot().count.store(0, Ordering::SeqCst);
        self.claim.irq.store(false, Ordering::SeqCst);
    }
}
