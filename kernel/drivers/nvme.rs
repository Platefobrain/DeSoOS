// NVMe disk driver (PCIe, class 01:08:02).
//
// How NVMe is driven:
//   * Registers in BAR0: CAP (capabilities), CC (configuration / enable),
//     CSTS (status), AQA/ASQ/ACQ (admin queues) and doorbells
//     – one for the submission queue tail and one for the completion queue
//     head.
//   * The kernel writes commands (64 B) to the submission queue (SQ) in RAM
//     and rings the doorbell; the controller fetches them itself (DMA), executes them and
//     writes the completion (16 B) to the completion queue (CQ).  The phase bit in the completion
//     tells whether the entry is new (it flips on every pass through the queue).
//   * Admin queue (0): Identify, creating I/O queues.
//     I/O queue (1): Read / Write.  Data via PRP – a list of physical
//     addresses of the buffer pages.
//   * Interrupt: MSI-X (or MSI) on a vector from arch/msi.rs.  Without them –
//     polling.  The waiting task checks the queue itself anyway; the interrupt
//     only wakes it up.
//
// "Multi-request queue": a single read/write is split into commands of at
// most MAX_CMD bytes, all of them go into the queue at once (one doorbell),
// and completions are collected as the controller finishes them (in any order).
//
// DATA SAFETY (for testing on real hardware):
//   * free writes are allowed ONLY for the controller emulated by QEMU
//     (PCI 1b36:0010); any other (a real SSD) is LOCKED – "read-only" as a whole, always:
//     write() returns ReadOnly before anything reaches the device, and the block
//     layer does not pass writes to such a disk anyway,
//   * a locked disk may get writes to at most two ranges, its "DeSo boot" and "DeSo system"
//     partitions (block/grants.rs decides; write_range() checks the driver's own list of ranges
//     once more).  Without such a grant it is only read,
//   * besides Read, Write (only inside those ranges) and Flush the driver sends only Identify,
//     Set Features (number of queues – a volatile setting) and queue creation; never
//     Write Zeroes, DSM/TRIM, Format, Sanitize or Firmware,
//   * a command that is not finished in time still belongs to the controller: the controller is
//     stopped and the disk is off until the next start (`give_up`).  Nothing is tried again,
//   * the controller is told before the computer goes off (`shut_down`),
//   * every OS resets the controller (CC.EN = 0) at boot (Linux
//     too) – it writes nothing to the medium.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, AtomicBool, AtomicU64, Ordering};

use super::pci::{self, Bar, Device};
use crate::arch::x86_64::{interrupts, msi};
use crate::block::{self, BlockDevice, BlockError, Control, SECTOR_SIZE};
use crate::memory::{alloc_frames, map_mmio, phys_to_virt};
use crate::serial_println;

/// NVMe controller emulated by QEMU – the only one we may write to.
pub const QEMU_VENDOR: u16 = 0x1B36;
pub const QEMU_DEVICE: u16 = 0x0010;

/// The ranges a locked disk may have: "DeSo boot" and "DeSo system".
const MAX_ALLOWED: usize = 2;

const REG_CAP: u64 = 0x00;
const REG_VS: u64 = 0x08;
const REG_CC: u64 = 0x14;
const REG_CSTS: u64 = 0x1C;
const REG_AQA: u64 = 0x24;
const REG_ASQ: u64 = 0x28;
const REG_ACQ: u64 = 0x30;
const DOORBELLS: u64 = 0x1000;

const CC_EN: u32 = 1;
const CC_SHN: u32 = 3 << 14; // shutdown notification: 01 = normal
const CC_SHN_NORMAL: u32 = 1 << 14;
const CC_IOSQES: u32 = 6 << 16; // 64 B
const CC_IOCQES: u32 = 4 << 20; // 16 B
const CSTS_RDY: u32 = 1;
const CSTS_CFS: u32 = 2;
const CSTS_SHST: u32 = 3 << 2; // shutdown status: 10 = complete
const CSTS_SHST_DONE: u32 = 2 << 2;

// Admin commands.
const ADM_CREATE_SQ: u8 = 0x01;
const ADM_CREATE_CQ: u8 = 0x05;
const ADM_IDENTIFY: u8 = 0x06;
const ADM_SET_FEATURES: u8 = 0x09;
// I/O commands.
const IO_FLUSH: u8 = 0x00;
const IO_WRITE: u8 = 0x01;
const IO_READ: u8 = 0x02;

const PAGE: usize = 4096;
const QUEUE_ENTRIES: u16 = 64;
/// DMA data buffer (physically contiguous): 128 KiB.
const DATA_FRAMES: usize = 32;
const DATA_BUFFER: usize = DATA_FRAMES * PAGE;
/// Largest single command (smaller if the controller has a lower MDTS).
const MAX_CMD: usize = 32 * 1024;
const PRP_SLOT: usize = 64; // bytes of PRP list per command (up to 8 pages)
const ADMIN_TIMEOUT_MS: u64 = 5000;
const IO_TIMEOUT_MS: u64 = 10_000;
/// A shutdown takes as long as the disk says (RTD3E), within these limits.
const SHUTDOWN_MIN_MS: u64 = 5_000;
const SHUTDOWN_MAX_MS: u64 = 60_000;

/// Tasks waiting for a completion from any controller (woken by MSI).
static NVME_WAIT: crate::sched::sync::WaitQueue = crate::sched::sync::WaitQueue::new();
static IRQS: AtomicU64 = AtomicU64::new(0);
static COMMANDS: AtomicU64 = AtomicU64::new(0);
static MAX_IN_FLIGHT: AtomicU64 = AtomicU64::new(0);
/// Tests: force "read-only" for QEMU too.
static FORCE_READ_ONLY: AtomicBool = AtomicBool::new(false);

fn on_msi(_vector: u8) {
    IRQS.fetch_add(1, Ordering::Relaxed);
    NVME_WAIT.wake_all();
}

fn r32(a: u64) -> u32 {
    unsafe { read_volatile(a as *const u32) }
}
fn w32(a: u64, v: u32) {
    unsafe { write_volatile(a as *mut u32, v) }
}
fn r64(a: u64) -> u64 {
    (r32(a) as u64) | ((r32(a + 4) as u64) << 32)
}
fn w64(a: u64, v: u64) {
    w32(a, v as u32);
    w32(a + 4, (v >> 32) as u32);
}

/// A moment between two looks at a register.
fn pause() {
    if interrupts::are_enabled() && crate::sched::can_block() {
        crate::time::sleep_ms(1);
    } else {
        core::hint::spin_loop();
    }
}

/// Stops the controller: CC.EN = 0, then at most `limit_ms` (the disk's own CAP.TO) for CSTS.RDY = 0.
/// One that does not stop loses its access to memory.  Afterwards nothing it still had can reach
/// memory or read from it.
fn stop(name: &str, address: pci::Address, regs: u64, limit_ms: u64) {
    w32(regs + REG_CC, r32(regs + REG_CC) & !CC_EN);
    let deadline = crate::time::ticks() + limit_ms;
    #[cfg(selftest)]
    let stuck = test::STUCK.load(Ordering::SeqCst);
    #[cfg(not(selftest))]
    let stuck = false;
    while stuck || r32(regs + REG_CSTS) & CSTS_RDY != 0 {
        if crate::time::ticks() > deadline {
            if let Some(d) = pci::devices().iter().find(|d| d.address == address) {
                d.set_bus_master(false);
            }
            serial_println!("[NVMe] {}: the controller does not stop after {} ms - its access to memory is taken away", name, limit_ms);
            return;
        }
        pause();
    }
}

/// Zeroed, physically contiguous block of `frames` pages.  Never given back: a controller that
/// stopped answering may still have its address.
fn dma(frames: usize) -> Option<u64> {
    let p = alloc_frames(frames, 1)?;
    unsafe { core::ptr::write_bytes(phys_to_virt(p) as *mut u8, 0, frames * PAGE) };
    Some(p)
}

struct Queue {
    sq: u64, // physical addresses
    cq: u64,
    size: u16,
    sq_tail: u16,
    cq_head: u16,
    phase: bool,
    sq_doorbell: u64,
    cq_doorbell: u64,
}

impl Queue {
    fn new(regs: u64, stride: u64, qid: u16, size: u16) -> Option<Queue> {
        let sq_pages = (size as usize * 64).div_ceil(PAGE);
        let cq_pages = (size as usize * 16).div_ceil(PAGE);
        Some(Queue {
            sq: dma(sq_pages)?,
            cq: dma(cq_pages)?,
            size,
            sq_tail: 0,
            cq_head: 0,
            phase: true,
            sq_doorbell: regs + DOORBELLS + (2 * qid as u64) * stride,
            cq_doorbell: regs + DOORBELLS + (2 * qid as u64 + 1) * stride,
        })
    }

    /// Writes a command (without ringing the doorbell).
    fn push(&mut self, cmd: &[u32; 16]) {
        let slot = phys_to_virt(self.sq) + self.sq_tail as u64 * 64;
        for (i, &dw) in cmd.iter().enumerate() {
            unsafe { write_volatile((slot + i as u64 * 4) as *mut u32, dw) };
        }
        self.sq_tail = (self.sq_tail + 1) % self.size;
    }

    fn ring(&self) {
        fence(Ordering::SeqCst);
        w32(self.sq_doorbell, self.sq_tail as u32);
    }

    /// Address of DW3 of the current CQ entry.
    fn head_dw3(&self) -> u64 {
        phys_to_virt(self.cq) + self.cq_head as u64 * 16 + 12
    }

    fn has_completion(&self) -> bool {
        let dw3 = unsafe { read_volatile(self.head_dw3() as *const u32) };
        (dw3 >> 16 & 1 == 1) == self.phase
    }

    /// Pops a completion: (CID, status, DW0).
    fn pop(&mut self) -> (u16, u16, u32) {
        let e = phys_to_virt(self.cq) + self.cq_head as u64 * 16;
        fence(Ordering::SeqCst);
        let dw0 = unsafe { read_volatile(e as *const u32) };
        let dw3 = unsafe { read_volatile((e + 12) as *const u32) };
        self.cq_head += 1;
        if self.cq_head == self.size {
            self.cq_head = 0;
            self.phase = !self.phase;
        }
        w32(self.cq_doorbell, self.cq_head as u32);
        (dw3 as u16, (dw3 >> 17) as u16 & 0x7FFF, dw0)
    }
}

pub struct Nvme {
    name: String,
    pci: pci::Address,
    vendor: u16,
    device: u16,
    regs: u64,
    admin: Queue,
    io: Option<Queue>,
    next_cid: u16,
    model: String,
    serial: String,
    firmware: String,
    version: u32,
    nsid: u32,
    /// Namespace block size (512 or 4096) and number of blocks.
    lba_size: usize,
    lba_count: u64,
    max_cmd: usize,
    data: u64, // DMA buffer (physical)
    prp: u64,  // PRP list page (physical)
    vector: Option<u8>,
    irq_kind: &'static str,
    /// Free writes to the whole disk (QEMU's controller).
    write_allowed: bool,
    /// (first, number of) 512 B sectors allowed on a locked disk.
    allowed: Vec<(u64, u64)>,
    /// How long the controller may take to stop (CAP.TO) and to shut down (RTD3E).
    stop_ms: u64,
    shutdown_ms: u64,
    /// Off until the next start: it did not answer in time, or the system is going down.  No
    /// command is sent any more, and nobody touches its memory (data buffer, PRP list, queues).
    off: bool,
}

impl Nvme {
    fn cmd_id(&mut self) -> u16 {
        self.next_cid = self.next_cid.wrapping_add(1);
        if self.next_cid == 0xFFFF {
            self.next_cid = 1;
        }
        self.next_cid
    }

    /// Waits until there is a completion in the queue (interrupt or polling).
    fn wait_completion(&self, admin: bool, deadline: u64) -> Result<(), BlockError> {
        let q = if admin { &self.admin } else { self.io.as_ref().unwrap() };
        loop {
            if q.has_completion() {
                return Ok(());
            }
            if r32(self.regs + REG_CSTS) & CSTS_CFS != 0 {
                serial_println!("[NVMe] {}: controller fatal status", self.name);
                return Err(BlockError::Io);
            }
            if crate::time::ticks() > deadline {
                return Err(BlockError::Timeout);
            }
            if interrupts::are_enabled() && crate::sched::can_block() {
                // Sleep until the interrupt (MSI) or at most 10 ms – in case MSI
                // never arrives, we check the queue anyway.
                let cq = q.head_dw3();
                let phase = q.phase;
                NVME_WAIT.wait_until(
                    || ((unsafe { read_volatile(cq as *const u32) } >> 16 & 1) == 1) == phase,
                    Some(if self.vector.is_some() { 10 } else { 1 }),
                );
            } else {
                core::hint::spin_loop();
            }
        }
    }

    /// Sends the commands at once (one doorbell) and waits for all of them.
    /// Returns the completions' DW0 (in command order).
    fn run(&mut self, admin: bool, cmds: &mut [[u32; 16]], timeout_ms: u64) -> Result<Vec<u32>, BlockError> {
        self.working()?;
        let n = cmds.len();
        let mut cids = Vec::with_capacity(n);
        for c in cmds.iter_mut() {
            let cid = self.cmd_id();
            c[0] = (c[0] & 0xFFFF) | (cid as u32) << 16;
            cids.push(cid);
        }
        {
            let q = if admin { &mut self.admin } else { self.io.as_mut().ok_or(BlockError::Io)? };
            if n >= q.size as usize {
                return Err(BlockError::Io);
            }
            for c in cmds.iter() {
                q.push(c);
            }
            q.ring();
        }
        COMMANDS.fetch_add(n as u64, Ordering::Relaxed);
        MAX_IN_FLIGHT.fetch_max(n as u64, Ordering::Relaxed);

        let deadline = crate::time::ticks() + timeout_ms;
        let mut results = alloc::vec![None::<u32>; n];
        let mut error = None;
        let mut done = 0;
        #[cfg(selftest)]
        let late = !admin && test::late(cmds[0][0] as u8);
        #[cfg(not(selftest))]
        let late = false;
        while done < n {
            let waited = if late { Err(BlockError::Timeout) } else { self.wait_completion(admin, deadline) };
            if let Err(e) = waited {
                serial_println!("[NVMe] {}: {} of {} commands not finished ({})", self.name, n - done, n, e);
                self.give_up();
                return Err(e);
            }
            let q = if admin { &mut self.admin } else { self.io.as_mut().unwrap() };
            while q.has_completion() {
                let (cid, status, dw0) = q.pop();
                if let Some(i) = cids.iter().position(|&c| c == cid) {
                    if results[i].is_none() {
                        done += 1;
                    }
                    results[i] = Some(dw0);
                    if status != 0 && error.is_none() {
                        error = Some(status);
                    }
                }
            }
        }
        if let Some(status) = error {
            serial_println!(
                "[NVMe] {}: command failed, status type {} code {:#x}",
                self.name,
                (status >> 8) & 7,
                status & 0xFF
            );
            return Err(BlockError::Io);
        }
        Ok(results.into_iter().map(|r| r.unwrap_or(0)).collect())
    }

    /// Err – the disk is off.  Asked before anything of its memory is touched.
    fn working(&self) -> Result<(), BlockError> {
        if self.off { Err(BlockError::Io) } else { Ok(()) }
    }

    /// The controller did not finish in time, or failed: what it still has it may do at any moment –
    /// a late write would send whatever the shared buffer holds by then.  So nothing more is sent, the
    /// controller is stopped, and its memory stays as it is until the next start.
    fn give_up(&mut self) {
        #[cfg(not(install_mutant = "lateio"))]
        {
            self.off = true;
            stop(&self.name, self.pci, self.regs, self.stop_ms);
            serial_println!("[NVMe] {}: NO ANSWER FROM THE DISK - it is off until the computer is started again.", self.name);
            serial_println!("[NVMe] {}: whether the last write is on it is not known. Check it after the restart: 'desofs check' from a DeSo OS stick.", self.name);
        }
    }

    /// Tells the controller that the power goes (CC.SHN = 01) and waits until it is ready for that.
    /// No command is sent afterwards.
    fn shut_down(&mut self) {
        if self.off {
            return;
        }
        self.off = true;
        w32(self.regs + REG_CC, r32(self.regs + REG_CC) & !CC_SHN | CC_SHN_NORMAL);
        let start = crate::time::ticks();
        while r32(self.regs + REG_CSTS) & CSTS_SHST != CSTS_SHST_DONE {
            if crate::time::ticks() > start + self.shutdown_ms {
                serial_println!("[NVMe] {}: not ready for the power to go after {} ms - going on", self.name, self.shutdown_ms);
                return;
            }
            pause();
        }
        serial_println!("[NVMe] {}: shut down in {} ms", self.name, crate::time::ticks() - start);
    }

    fn admin(&mut self, cmd: [u32; 16]) -> Result<u32, BlockError> {
        let mut c = [cmd];
        Ok(self.run(true, &mut c, ADMIN_TIMEOUT_MS)?[0])
    }

    /// Identify into the first page of the data buffer.
    fn identify(&mut self, cns: u32, nsid: u32) -> Result<&'static [u8], BlockError> {
        let mut c = [0u32; 16];
        c[0] = ADM_IDENTIFY as u32;
        c[1] = nsid;
        c[6] = self.data as u32;
        c[7] = (self.data >> 32) as u32;
        c[10] = cns;
        self.admin(c)?;
        Ok(unsafe { core::slice::from_raw_parts(phys_to_virt(self.data) as *const u8, PAGE) })
    }

    /// I/O command for `bytes` bytes starting at offset `buf_off` in the DMA buffer.
    fn io_cmd(&self, opcode: u8, lba: u64, bytes: usize, buf_off: usize, slot: usize) -> [u32; 16] {
        let mut c = [0u32; 16];
        c[0] = opcode as u32;
        c[1] = self.nsid;
        let addr = self.data + buf_off as u64;
        c[6] = addr as u32;
        c[7] = (addr >> 32) as u32;
        let pages = bytes.div_ceil(PAGE);
        let prp2 = if pages <= 1 {
            0
        } else if pages == 2 {
            addr + PAGE as u64
        } else {
            // PRP list: addresses of pages 2..n of this command.
            let list = self.prp + (slot * PRP_SLOT) as u64;
            for p in 1..pages {
                unsafe { write_volatile((phys_to_virt(list) + (p as u64 - 1) * 8) as *mut u64, addr + (p * PAGE) as u64) };
            }
            list
        };
        c[8] = prp2 as u32;
        c[9] = (prp2 >> 32) as u32;
        c[10] = lba as u32;
        c[11] = (lba >> 32) as u32;
        c[12] = (bytes / self.lba_size - 1) as u32; // number of blocks - 1
        c
    }

    /// Reads/writes whole NVMe blocks through the DMA buffer (up to DATA_BUFFER bytes
    /// at once), commands of max_cmd bytes – all queued at once.
    fn transfer(&mut self, opcode: u8, lba: u64, bytes: usize) -> Result<(), BlockError> {
        debug_assert!(bytes <= DATA_BUFFER && bytes % self.lba_size == 0);
        let mut cmds = Vec::new();
        let mut off = 0;
        while off < bytes {
            let len = (bytes - off).min(self.max_cmd);
            let slot = cmds.len();
            cmds.push(self.io_cmd(opcode, lba + (off / self.lba_size) as u64, len, off, slot));
            off += len;
        }
        self.run(false, &mut cmds, IO_TIMEOUT_MS).map(|_| ())
    }

    fn data_ptr(&self) -> *mut u8 {
        phys_to_virt(self.data) as *mut u8
    }

    /// The disk ready to use.  One that fails on the way – at any step – is stopped if it was started, and
    /// loses its access to memory: nobody looks after it any more.
    fn new(dev: &Device, index: usize) -> Result<Nvme, &'static str> {
        let mut started = None;
        Nvme::start(dev, index, &mut started).inspect_err(|_| {
            if let Some((regs, limit_ms)) = started {
                stop(&format!("nvme{}n1", index), dev.address, regs, limit_ms);
            }
            #[cfg(not(install_mutant = "keepmaster"))]
            dev.set_bus_master(false);
        })
    }

    fn start(dev: &Device, index: usize, started: &mut Option<(u64, u64)>) -> Result<Nvme, &'static str> {
        let Bar::Memory { base, size, .. } = dev.bars[0] else {
            return Err("BAR0 is not a memory BAR");
        };
        if base == 0 {
            return Err("BAR0 not assigned by the firmware");
        }
        dev.enable(true, false); // memory + DMA, no INTx
        let regs = map_mmio(base, size.clamp(0x2000, 0x10000)).ok_or("cannot map NVMe registers")?;

        let cap = r64(regs + REG_CAP);
        let mqes = (cap & 0xFFFF) as u16 + 1;
        let timeout_ms = ((cap >> 24) & 0xFF).max(1) * 500;
        let stride = 4u64 << ((cap >> 32) & 0xF);
        let css_nvm = (cap >> 37) & 1 == 1;
        #[cfg(selftest)]
        let css_nvm = css_nvm && !test::UNKNOWN.load(Ordering::SeqCst);
        let mps_min = (cap >> 48) & 0xF;
        if !css_nvm {
            return Err("controller does not support the NVM command set");
        }
        if mps_min != 0 {
            return Err("controller needs pages larger than 4 KiB");
        }
        let version = r32(regs + REG_VS);

        // 1. Reset: disable the controller and wait until it is no longer ready (what the firmware
        // gave it must not be used any more either).
        *started = Some((regs, timeout_ms));
        let cc = r32(regs + REG_CC);
        if cc & CC_EN != 0 {
            w32(regs + REG_CC, cc & !CC_EN);
        }
        let deadline = crate::time::ticks() + timeout_ms;
        while r32(regs + REG_CSTS) & CSTS_RDY != 0 {
            if crate::time::ticks() > deadline {
                return Err("timeout while disabling the controller");
            }
            crate::time::sleep_ms(1);
        }

        // 2. Admin queues.
        let qsize = QUEUE_ENTRIES.min(mqes);
        let admin = Queue::new(regs, stride, 0, qsize).ok_or("out of memory (admin queues)")?;
        w32(regs + REG_AQA, ((qsize as u32 - 1) << 16) | (qsize as u32 - 1));
        w64(regs + REG_ASQ, admin.sq);
        w64(regs + REG_ACQ, admin.cq);

        // 3. Enable (NVM, 4 KiB pages, 64 B SQE, 16 B CQE).
        w32(regs + REG_CC, CC_IOCQES | CC_IOSQES | CC_EN);
        let deadline = crate::time::ticks() + timeout_ms;
        loop {
            let csts = r32(regs + REG_CSTS);
            if csts & CSTS_CFS != 0 {
                return Err("controller fatal status after enable");
            }
            if csts & CSTS_RDY != 0 {
                break;
            }
            if crate::time::ticks() > deadline {
                return Err("timeout while enabling the controller");
            }
            crate::time::sleep_ms(1);
        }

        let data = dma(DATA_FRAMES).ok_or("out of memory (128 KiB DMA buffer)")?;
        let prp = dma(1).ok_or("out of memory (PRP list)")?;
        let qemu = dev.vendor == QEMU_VENDOR && dev.device == QEMU_DEVICE;
        let mut me = Nvme {
            name: format!("nvme{}n1", index),
            pci: dev.address,
            vendor: dev.vendor,
            device: dev.device,
            regs,
            admin,
            io: None,
            next_cid: 0,
            model: String::new(),
            serial: String::new(),
            firmware: String::new(),
            version,
            nsid: 1,
            lba_size: SECTOR_SIZE,
            lba_count: 0,
            max_cmd: MAX_CMD,
            data,
            prp,
            vector: None,
            irq_kind: "polling",
            write_allowed: qemu,
            allowed: Vec::new(),
            stop_ms: timeout_ms,
            shutdown_ms: SHUTDOWN_MIN_MS,
            off: false,
        };

        // 4. Interrupts: MSI-X, else MSI, else polling.
        if let Some(v) = msi::alloc(on_msi) {
            if dev.enable_msix(0, v).is_ok() {
                me.vector = Some(v);
                me.irq_kind = "MSI-X";
            } else if dev.enable_msi(v).is_ok() {
                me.vector = Some(v);
                me.irq_kind = "MSI";
            }
        }

        // 5. Identify Controller.
        let text = |b: &[u8]| String::from(core::str::from_utf8(b).unwrap_or("?").trim());
        let id = me.identify(1, 0).map_err(|_| "Identify Controller failed")?;
        me.serial = text(&id[4..24]);
        // Tells this machine apart in the random pool (0 bits counted).
        crate::random::mix_identity(&id[4..24]);
        me.model = text(&id[24..64]);
        me.firmware = text(&id[64..72]);
        let mdts = id[77];
        if mdts != 0 {
            me.max_cmd = MAX_CMD.min(PAGE << mdts.min(20));
        }
        let rtd3e_us = u32::from_le_bytes(id[88..92].try_into().unwrap()) as u64;
        me.shutdown_ms = (rtd3e_us / 1000).clamp(SHUTDOWN_MIN_MS, SHUTDOWN_MAX_MS);
        let namespaces = u32::from_le_bytes(id[516..520].try_into().unwrap());

        // 6. First active namespace (active list, CNS 2).
        if namespaces > 0 {
            if let Ok(list) = me.identify(2, 0) {
                let first = u32::from_le_bytes(list[0..4].try_into().unwrap());
                if first != 0 {
                    me.nsid = first;
                }
            }
        }
        let ns = me.identify(0, me.nsid).map_err(|_| "Identify Namespace failed")?;
        let nsze = u64::from_le_bytes(ns[0..8].try_into().unwrap());
        let flbas = (ns[26] & 0xF) as usize;
        let lbaf = &ns[128 + flbas * 4..128 + flbas * 4 + 4];
        let ms = u16::from_le_bytes([lbaf[0], lbaf[1]]);
        let lbads = lbaf[2];
        if nsze == 0 {
            return Err("namespace is empty");
        }
        if ms != 0 {
            return Err("namespace uses metadata (not supported)");
        }
        if !(9..=12).contains(&lbads) {
            return Err("unsupported block size (only 512 B .. 4 KiB)");
        }
        me.lba_size = 1 << lbads;
        me.lba_count = nsze;
        me.max_cmd = me.max_cmd.max(me.lba_size) / me.lba_size * me.lba_size;

        // 7. A single pair of I/O queues (Set Features: Number of Queues – volatile).
        let mut c = [0u32; 16];
        c[0] = ADM_SET_FEATURES as u32;
        c[10] = 0x07;
        c[11] = 0; // 1 SQ + 1 CQ (zero-based values)
        let _ = me.admin(c);

        let io = Queue::new(regs, stride, 1, qsize).ok_or("out of memory (I/O queues)")?;
        let mut c = [0u32; 16];
        c[0] = ADM_CREATE_CQ as u32;
        c[6] = io.cq as u32;
        c[7] = (io.cq >> 32) as u32;
        c[10] = ((qsize as u32 - 1) << 16) | 1;
        // PC = physically contiguous; IEN + vector 0 (MSI-X entry 0 / MSI).
        c[11] = 1 | if me.vector.is_some() { 2 } else { 0 };
        me.admin(c).map_err(|_| "Create I/O Completion Queue failed")?;
        let mut c = [0u32; 16];
        c[0] = ADM_CREATE_SQ as u32;
        c[6] = io.sq as u32;
        c[7] = (io.sq >> 32) as u32;
        c[10] = ((qsize as u32 - 1) << 16) | 1;
        c[11] = (1 << 16) | 1; // CQ 1, physically contiguous
        me.admin(c).map_err(|_| "Create I/O Submission Queue failed")?;
        me.io = Some(io);
        Ok(me)
    }

    fn read_only_now(&self) -> bool {
        !self.write_allowed || FORCE_READ_ONLY.load(Ordering::Relaxed)
    }

    /// The second lock of a write to a locked disk: the whole of [lba, lba + count) in one allowed
    /// range (the first is the partition's own range, block/mod.rs).
    fn range_allowed(&self, lba: u64, count: u64) -> bool {
        #[cfg(install_mutant = "foreignpartition")]
        if !self.allowed.is_empty() {
            return true;
        }
        lba.checked_add(count).is_some_and(|end| self.allowed.iter().any(|&(s, n)| lba >= s && end <= s + n))
    }

    /// Writes – every check is behind.
    fn send_write(&mut self, lba: u64, count: u64, buf: &[u8]) -> Result<(), BlockError> {
        self.working()?;
        let per = (DATA_BUFFER / self.lba_size) as u64;
        let (mut first, mut blocks, mut skip) = self.span(lba, count);
        let mut done = 0;
        while blocks > 0 {
            let n = blocks.min(per);
            let bytes = n as usize * self.lba_size;
            let take = (bytes - skip).min(buf.len() - done);
            // Partially written 4 KiB block: read first (read-modify-write).
            if skip != 0 || take != bytes {
                self.transfer(IO_READ, first, bytes)?;
            }
            unsafe { core::ptr::copy_nonoverlapping(buf[done..].as_ptr(), self.data_ptr().add(skip), take) };
            self.transfer(IO_WRITE, first, bytes)?;
            done += take;
            first += n;
            blocks -= n;
            skip = 0;
        }
        Ok(())
    }

    fn send_flush(&mut self) -> Result<(), BlockError> {
        let mut c = [[0u32; 16]];
        c[0][0] = IO_FLUSH as u32;
        c[0][1] = self.nsid;
        self.run(false, &mut c, IO_TIMEOUT_MS).map(|_| ())
    }

    /// NVMe blocks covering 512 B sectors [lba, lba+count).
    fn span(&self, lba: u64, count: u64) -> (u64, u64, usize) {
        let spb = (self.lba_size / SECTOR_SIZE) as u64;
        let first = lba / spb;
        let last = (lba + count - 1) / spb;
        let skip = ((lba % spb) as usize) * SECTOR_SIZE;
        (first, last - first + 1, skip)
    }
}

impl BlockDevice for Nvme {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> String {
        format!(
            "NVMe {} ({}, fw {}) at PCI {} [{:04x}:{:04x}], NVMe {}.{}, {} MiB, {} B blocks, {}{}",
            self.model,
            self.serial,
            self.firmware,
            self.pci,
            self.vendor,
            self.device,
            self.version >> 16,
            (self.version >> 8) & 0xFF,
            self.lba_count * self.lba_size as u64 / (1024 * 1024),
            self.lba_size,
            self.irq_kind,
            if self.off {
                ", OFF UNTIL THE NEXT START"
            } else if self.read_only_now() {
                ", READ-ONLY (write protection)"
            } else {
                ""
            }
        )
    }

    fn sector_count(&self) -> u64 {
        self.lba_count * (self.lba_size / SECTOR_SIZE) as u64
    }

    fn read_only(&self) -> bool {
        self.read_only_now()
    }

    fn logical_block_size(&self) -> usize {
        self.lba_size
    }

    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), BlockError> {
        self.working()?;
        let count = block::check_range(self.sector_count(), lba, buf.len())?;
        let per = (DATA_BUFFER / self.lba_size) as u64; // NVMe blocks per buffer
        let (mut first, mut blocks, mut skip) = self.span(lba, count);
        let mut out = 0;
        while blocks > 0 {
            let n = blocks.min(per);
            let bytes = n as usize * self.lba_size;
            self.transfer(IO_READ, first, bytes)?;
            let take = (bytes - skip).min(buf.len() - out);
            unsafe { core::ptr::copy_nonoverlapping(self.data_ptr().add(skip), buf[out..].as_mut_ptr(), take) };
            out += take;
            first += n;
            blocks -= n;
            skip = 0;
        }
        Ok(())
    }

    fn write(&mut self, lba: u64, buf: &[u8]) -> Result<(), BlockError> {
        let count = block::check_range(self.sector_count(), lba, buf.len())?;
        // A locked disk (a real SSD) takes nothing here, whatever is granted: its two partitions are
        // written only through `write_range`, which checks the range.
        if self.read_only_now() {
            return Err(BlockError::ReadOnly);
        }
        self.send_write(lba, count, buf)
    }

    fn flush(&mut self) -> Result<(), BlockError> {
        if self.read_only_now() {
            return Ok(());
        }
        self.send_flush()
    }

    fn write_range(&mut self, lba: u64, buf: &[u8], tag: u64) -> Result<(), BlockError> {
        let count = block::check_range(self.sector_count(), lba, buf.len())?;
        // Free writes: the same as `write`.  A locked disk: only inside an allowed range.
        if tag != 0 || FORCE_READ_ONLY.load(Ordering::Relaxed) || !self.write_allowed && !self.range_allowed(lba, count) {
            return Err(BlockError::ReadOnly);
        }
        self.send_write(lba, count, buf)
    }

    fn flush_range(&mut self, tag: u64) -> Result<(), BlockError> {
        if tag != 0 || FORCE_READ_ONLY.load(Ordering::Relaxed) || !self.write_allowed && self.allowed.is_empty() {
            return Err(BlockError::ReadOnly);
        }
        self.send_flush()
    }

    fn control(&mut self, c: Control) -> Result<u64, BlockError> {
        match c {
            Control::Allow { start, len } => {
                // 512 B blocks only: a larger block would be read, changed and written back whole,
                // past the edge of the range.
                if self.write_allowed || self.lba_size != SECTOR_SIZE {
                    return Err(BlockError::Unsupported);
                }
                match start.checked_add(len) {
                    Some(end) if start != 0 && len != 0 && end <= self.sector_count() => {}
                    _ => return Err(BlockError::OutOfRange),
                }
                if !self.allowed.contains(&(start, len)) {
                    if self.allowed.len() >= MAX_ALLOWED {
                        return Err(BlockError::Unsupported);
                    }
                    self.allowed.push((start, len));
                }
                Ok(0)
            }
            Control::Disallow { .. } if self.write_allowed => Err(BlockError::Unsupported),
            Control::Disallow { start, len } => {
                self.allowed.retain(|&r| r != (start, len));
                Ok(0)
            }
            Control::ShutDown => {
                self.shut_down();
                Ok(0)
            }
            #[cfg(selftest)]
            Control::MemorySum => Ok(self.memory_sum()),
            _ => Err(BlockError::Unsupported),
        }
    }
}

/// Number of MSI/MSI-X interrupts from NVMe (tests).
#[allow(dead_code)]
pub fn irq_count() -> u64 {
    IRQS.load(Ordering::Relaxed)
}

/// Number of commands sent and the largest number queued at once (tests).
#[allow(dead_code)]
pub fn stats() -> (u64, u64) {
    (COMMANDS.load(Ordering::Relaxed), MAX_IN_FLIGHT.load(Ordering::Relaxed))
}

#[allow(dead_code)]
pub fn set_force_read_only(on: bool) {
    FORCE_READ_ONLY.store(on, Ordering::Relaxed);
}

/// Looks for NVMe controllers (class 01:08, interface 02), registers disks
/// and their GPT partitions.  Returns the number of disks.
pub fn init() -> usize {
    let mut added = 0;
    for dev in pci::devices() {
        if dev.class != 0x01 || dev.subclass != 0x08 || dev.prog_if != 0x02 {
            continue;
        }
        match Nvme::new(dev, added) {
            Ok(d) => {
                pci::set_kernel_owner(dev.address); // a service cannot claim it
                serial_println!("[NVMe] {}: {}", d.name, d.description());
                if !d.write_allowed {
                    serial_println!(
                        "[NVMe] {}: write protection ON (only its DeSo partitions can be given writes)",
                        d.name
                    );
                }
                match block::register(alloc::boxed::Box::new(d)) {
                    Some(index) => {
                        block::scan_partitions(index);
                        added += 1;
                    }
                    None => serial_println!("[NVMe] disk identities used up - disk not registered"),
                }
            }
            Err(e) => serial_println!("[NVMe] controller at {} [{:04x}:{:04x}]: {}", dev.address, dev.vendor, dev.device, e),
        }
    }
    if added == 0 {
        serial_println!("[NVMe] no NVMe disk");
    }
    added
}

/// INSTALL TEST: a command the driver does not wait for, and what is left in the disk's memory.
#[cfg(selftest)]
pub mod test {
    use super::*;

    /// The commands still to come before the late one, the late one last ('W', 'F', 'R'), one in a
    /// byte, the next one lowest.
    static LATE: AtomicU64 = AtomicU64::new(0);
    /// The controller never says that it stopped.
    pub static STUCK: AtomicBool = AtomicBool::new(false);

    /// A controller whose command set the driver does not know.
    pub static UNKNOWN: AtomicBool = AtomicBool::new(false);

    /// Sets up the first controller again – its disk must be off already – as one the driver does not
    /// know: an error before the controller is started.
    pub fn refused() -> Result<(), &'static str> {
        let dev = pci::devices().iter().find(|d| (d.class, d.subclass) == (0x01, 0x08)).ok_or("no controller")?;
        UNKNOWN.store(true, Ordering::SeqCst);
        let r = Nvme::new(dev, 0).map(|_| ());
        UNKNOWN.store(false, Ordering::SeqCst);
        r
    }

    /// "FW": the first write after the next flush is sent and not waited for.
    pub fn make_late(steps: &str) {
        LATE.store(steps.bytes().rev().fold(0, |all, b| all << 8 | b as u64), Ordering::SeqCst);
    }

    pub(super) fn late(opcode: u8) -> bool {
        let steps = LATE.load(Ordering::SeqCst);
        let op = match opcode {
            IO_WRITE => b'W' as u64,
            IO_FLUSH => b'F' as u64,
            _ => b'R' as u64,
        };
        if steps & 0xFF != op {
            return false;
        }
        LATE.store(steps >> 8, Ordering::SeqCst);
        steps >> 8 == 0
    }

    impl Nvme {
        /// A sum of all the memory the controller knows: data, PRP list, both pairs of queues.
        pub(super) fn memory_sum(&self) -> u64 {
            let queue = |q: &Queue| [(q.sq, (q.size as usize * 64).div_ceil(PAGE)), (q.cq, (q.size as usize * 16).div_ceil(PAGE))];
            let mut all = alloc::vec![(self.data, DATA_FRAMES), (self.prp, 1)];
            all.extend(queue(&self.admin));
            all.extend(self.io.iter().flat_map(queue));
            all.iter().fold(0xcbf2_9ce4_8422_2325, |sum, &(at, frames)| {
                (0..frames * PAGE / 8).fold(sum, |s, i| {
                    let v = unsafe { read_volatile((phys_to_virt(at) + i as u64 * 8) as *const u64) };
                    (s ^ v).wrapping_mul(0x0000_0100_0000_01b3)
                })
            })
        }
    }

    /// Whether an NVMe controller may still reach memory.
    pub fn bus_master() -> bool {
        pci::devices().iter().any(|d| (d.class, d.subclass) == (0x01, 0x08) && d.command() & pci::CMD_BUS_MASTER != 0)
    }
}

// --- TEST (selftest build only, --cfg selftest) ---

#[cfg(selftest)]
macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            serial_println!("[NVME TEST] FAIL: {}", format_args!($($msg)*));
            set_force_read_only(false);
            return;
        }
    };
}

#[cfg(selftest)]
pub fn self_test() {
    use alloc::vec;
    use crate::arch::x86_64::lapic;

    serial_println!("[NVME TEST] Starting ACPI / ECAM / MSI-X / NVMe / GPT tests...");
    crate::selftest::begin();

    // 1. ACPI: RSDP -> XSDT, MCFG with ECAM (QEMU q35: 0xB0000000).
    let tables = crate::acpi::tables();
    check!(!tables.is_empty(), "no ACPI tables (RSDP from DSB missing?)");
    let names: Vec<&str> = tables.iter().map(|t| t.name()).collect();
    check!(names.contains(&"FACP") && names.contains(&"MCFG"), "tables {:?}", names);
    let mcfg = crate::acpi::mcfg();
    check!(mcfg.iter().any(|e| e.segment == 0 && e.base != 0), "MCFG without segment 0: {:?}", mcfg);
    serial_println!("[NVME TEST] 1/9 ACPI: {} tables ({}), MCFG ECAM {:#x} PASS", tables.len(), names.join(" "), mcfg[0].base);

    // 2. ECAM enabled and consistent with the ports; extended config space readable.
    check!(pci::ecam_enabled(), "ECAM not enabled");
    for d in pci::devices() {
        for off in [0u8, 8, 0x2C] {
            let (e, p) = (pci::read32(d.address, off), pci::read32_port(d.address, off));
            check!(e == p, "{} reg {:#x}: ECAM {:#x} != port {:#x}", d.address, off, e, p);
        }
    }
    let nvme_dev = pci::devices().iter().find(|d| d.class == 1 && d.subclass == 8);
    check!(nvme_dev.is_some(), "no NVMe controller on PCI (QEMU needs -device nvme, see test.sh)");
    let nvme_dev = nvme_dev.unwrap();
    check!(pci::read32_ext(nvme_dev.address, 0x100).is_some(), "extended config space (0x100) not readable");
    serial_println!("[NVME TEST] 2/9 ECAM == ports for {} devices, extended config 0x100 readable PASS", pci::devices().len());

    // 3. LAPIC + MSI-X.
    check!(lapic::available(), "local APIC not available");
    check!(lapic::msi_address() & 0xFFF0_0000 == 0xFEE0_0000, "MSI address {:#x}", lapic::msi_address());
    let msix = nvme_dev.find_capability(pci::CAP_MSIX);
    check!(msix.is_some(), "QEMU NVMe without MSI-X capability");
    let ctrl = pci::read16(nvme_dev.address, msix.unwrap() + 2);
    check!(ctrl & (1 << 15) != 0 && ctrl & (1 << 14) == 0, "MSI-X not enabled / masked (ctrl {:#x})", ctrl);
    check!(nvme_dev.command() & pci::CMD_INTX_DISABLE != 0, "INTx still enabled");
    serial_println!("[NVME TEST] 3/9 local APIC id {}, MSI-X enabled, INTx off PASS", lapic::id());

    // 4. NVMe disk registered, QEMU = writes allowed.
    let disk = block::find("nvme0n1");
    check!(disk.is_some(), "nvme0n1 not registered");
    let disk = disk.unwrap();
    let (desc, sectors, ro, bs) =
        block::with_device(disk, |d| (d.description(), d.sector_count(), d.read_only(), d.logical_block_size())).unwrap();
    check!(desc.contains("QEMU"), "model: {}", desc);
    check!(desc.contains("MSI-X"), "not using MSI-X: {}", desc);
    check!(!ro, "QEMU NVMe should be writable");
    check!(sectors >= 64 * 2048 - 1, "capacity {} sectors", sectors);
    serial_println!("[NVME TEST] 4/9 {}: {} PASS", "nvme0n1", desc);

    // 5. Write + verification read (data restored), with interrupts.
    let irq0 = irq_count();
    let lba = sectors - 300;
    let mut original = vec![0u8; 200 * SECTOR_SIZE];
    check!(block::read(disk, lba, &mut original).is_ok(), "read original");
    let pattern: Vec<u8> = (0..200 * SECTOR_SIZE).map(|i| (i * 13 + i / 512) as u8).collect();
    check!(block::write(disk, lba, &pattern).is_ok(), "write pattern");
    check!(block::flush(disk).is_ok(), "flush");
    let mut back = vec![0u8; 200 * SECTOR_SIZE];
    check!(block::read(disk, lba, &mut back).is_ok(), "read back");
    let same = back == pattern;
    check!(block::write(disk, lba, &original).is_ok(), "restore");
    check!(same, "data read back differs");
    // Not block-aligned: 3 sectors from an odd LBA.
    let mut three = [0u8; 3 * SECTOR_SIZE];
    check!(block::read(disk, lba + 1, &mut three).is_ok() && three[..] == original[512..2048], "unaligned read");
    check!(irq_count() > irq0, "no MSI-X interrupt from NVMe");
    serial_println!("[NVME TEST] 5/9 write + flush + read-back of 100 KiB (restored), {} interrupts PASS", irq_count() - irq0);

    // 6. Queue: 256 KiB = commands of max 32 KiB, several queued at once.
    let (c0, _) = stats();
    let mut big = vec![0u8; 512 * SECTOR_SIZE];
    check!(block::read(disk, 0, &mut big).is_ok(), "256 KiB read");
    let (c1, inflight) = stats();
    check!(c1 - c0 >= 8, "256 KiB took {} commands", c1 - c0);
    check!(inflight >= 4, "max {} commands in flight (want >= 4)", inflight);
    serial_println!("[NVME TEST] 6/9 256 KiB read = {} commands, up to {} in the queue at once PASS", c1 - c0, inflight);

    // 7. Write protection (this is how a real SSD behaves).
    set_force_read_only(true);
    check!(block::is_read_only(disk), "force read-only not visible");
    check!(block::write(disk, lba, &pattern[..SECTOR_SIZE]) == Err(BlockError::ReadOnly), "write allowed on read-only");
    check!(block::with_device(disk, |d| d.write(lba, &pattern[..SECTOR_SIZE])).unwrap() == Err(BlockError::ReadOnly), "driver write allowed");
    check!(matches!(crate::fs::fat32::mkfs(disk, "X", false), Err(crate::fs::FsError::ReadOnly)), "mkfs allowed on read-only");
    let mut one = [0u8; SECTOR_SIZE];
    check!(block::read(disk, lba, &mut one).is_ok() && one[..] == original[..SECTOR_SIZE], "read on read-only disk / data changed");
    set_force_read_only(false);
    serial_println!("[NVME TEST] 7/9 write protection: block layer + driver + mkfs refuse, reads work PASS");

    // 8. GPT: EFI System partition -> disk nvme0n1p1 -> FAT32 -> /esp.
    let (first, len) = match crate::block::gpt::write_test_gpt(disk, crate::block::gpt::ESP, "DESO ESP") {
        Ok(v) => v,
        Err(e) => {
            check!(false, "write GPT: {}", e);
            return;
        }
    };
    check!(block::scan_partitions(disk) == 1, "partition not found after writing GPT");
    let part = block::find("nvme0n1p1");
    check!(part.is_some(), "nvme0n1p1 not registered");
    let part = part.unwrap();
    check!(block::partition_kind(part) == Some("EFI System"), "kind {:?}", block::partition_kind(part));
    check!(block::with_device(part, |d| d.sector_count()).unwrap() == len, "partition length");
    check!(crate::fs::fat32::mkfs(part, "DESOESP", true).is_ok(), "mkfs on the partition");
    let mut bs0 = [0u8; SECTOR_SIZE];
    check!(block::read(disk, first, &mut bs0).is_ok() && bs0[510] == 0x55 && bs0[511] == 0xAA, "FAT boot sector not at partition start");
    check!(crate::fs::mount_esp() == Some(part), "/esp not mounted");
    check!(crate::fs::write_file("/esp/hello.txt", b"from DeSo OS\n").is_ok(), "write /esp/hello.txt");
    check!(crate::fs::read_file("/esp/hello.txt").ok().as_deref() == Some(b"from DeSo OS\n".as_slice()), "read /esp/hello.txt");
    serial_println!("[NVME TEST] 8/9 GPT -> nvme0n1p1 (EFI System, {} MiB) -> FAT32 -> /esp PASS", len / 2048);

    // 9. The same partition with write protection: reads, does not write.
    set_force_read_only(true);
    check!(crate::fs::read_file("/esp/hello.txt").is_ok(), "read on read-only /esp");
    check!(
        matches!(crate::fs::write_file("/esp/new.txt", b"x"), Err(crate::fs::FsError::ReadOnly)),
        "write on read-only /esp: {:?}",
        crate::fs::write_file("/esp/new.txt", b"x")
    );
    set_force_read_only(false);
    let _ = crate::fs::unmount("/esp");
    let _ = crate::fs::remove("/esp");
    let _ = bs;
    serial_println!("[NVME TEST] 9/9 read-only partition: files readable, writes refused PASS");

    crate::selftest::pass();
    serial_println!("[NVME TEST] All ACPI / ECAM / MSI-X / NVMe / GPT tests passed");
}
