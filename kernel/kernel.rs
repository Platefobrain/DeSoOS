#![no_std]
#![no_main]

extern crate alloc;

mod acpi;
mod arch;
mod block;
mod bootab;
mod bootinfo;
mod console;
// ELF parser shared with DSB.
#[path = "../common/elf.rs"]
mod elf;
mod initrd;
mod install;
mod iommu;
#[macro_use]
mod drivers;
mod fs;
mod input;
#[path = "../common/desocrypto/mod.rs"]
pub mod desocrypto;
mod memory;
mod random;
mod sched;
mod screen;
mod guiinput;
#[cfg(selftest)]
mod selftest;
mod shell;
mod time;
#[cfg(selftest)]
mod tests;
mod userspace;

use bootinfo::BootInfo;
use core::arch::{asm, global_asm};
use core::panic::PanicInfo;

// DSB jumps here with a ready stack (RSP = BootInfo.stack_top, with a guard
// page below it) and RDI = BootInfo in the direct map.  The kernel already runs at
// 0xffff_ffff_8000_0000.
global_asm!(r#"
    .section .text.entry
    .global _start
    _start:
        cli
        cld
        xor rbp, rbp
        call kernel_main

1:
        cli
        hlt
        jmp 1b
"#);

#[unsafe(no_mangle)]
pub extern "sysv64" fn kernel_main(
    boot: &BootInfo
) -> ! {
    unsafe {
        clear_bss();
    }

    // CPU number (TSC_AUX = 0 for the BSP) and the Big Kernel Lock – kernel code
    // always holds it while running (sched/bkl.rs).
    arch::x86_64::cpu::init_bsp();
    sched::bkl::acquire_tagged(&sched::bkl::tag::BOOT);

    // Kernel and stack addresses from BootInfo (needed e.g. for the TSS).
    memory::layout::init(boot);
    // The firmware's random bytes: copied and wiped in BootInfo before anything reuses it.
    random::take_boot_seed(boot);

    drivers::serial::init();

    if boot.magic != bootinfo::BOOTINFO_MAGIC {
        serial_println!("[DeSo OS] FATAL: BootInfo magic mismatch - DSB and kernel are from different builds");
        loop {
            unsafe { asm!("cli; hlt") };
        }
    }
    serial_println!(
        "[DeSo OS] Higher-half kernel at {:#x}, stack top {:#x}",
        boot.kernel_virt_base,
        boot.stack_top
    );
    // The A/B start (which slot, which state generation, which partition) – kept for BOOT_OK.
    bootab::init(boot);

    // ./test.sh – after the tests QEMU shuts down with the result.
    #[cfg(selftest)]
    selftest::detect_autotest();

    // GDT/IDT as early as possible – after that every fault gets a readable report.
    arch::x86_64::init();
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        arch::x86_64::self_test();
    }

    // Physical memory (frame allocator).
    memory::init(boot);
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        memory::self_test();
    }

    // Paging.
    memory::paging_init();
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        memory::paging_self_test();
    }

    // Kernel heap.
    memory::heap_init();
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        memory::heap_self_test();
    }
    // Per-CPU block lists – after the self-test (it checks exact counters).
    memory::heap::enable_cpu_caches();
    memory::enable_frame_caches(); // per-CPU frame caches
    // Large blocks (≥ 256 KiB) from their own area – after MM TEST, which checks the heap
    // growing with a 4 MiB block.
    memory::large::enable();

    // IST stacks with guard pages (instead of arrays in .bss).
    arch::x86_64::gdt::move_ist_to_guarded_stacks();

    // On-demand mapping (needs #PF + frame allocator + paging)
    // – always active, the test runs only in the selftest build.
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        memory::demand_self_test();
    }

    // Framebuffer console (from now on logs also go to the screen).
    console::init(boot);

    // ACPI tables (MCFG -> PCIe ECAM) and the Local APIC (MSI interrupts).
    acpi::init(boot.acpi_rsdp);
    arch::x86_64::lapic::init();
    // HPET – interval clock independent of the TSC (watchdog, spinlocks).
    arch::x86_64::clock::init();

    // PIC 8259 (remap) + PIT (IRQ0, 1000 Hz) -> ticks, then sti.
    arch::x86_64::irq::init();
    time::init();
    // Wall-clock reference point (no CMOS port access after this).
    crate::drivers::rtc::init();
    arch::x86_64::interrupts::enable();
    serial_println!("[ARCH] Interrupts enabled");
    // Before anybody waits for a tick.
    time::check_start();
    // The random number generator: waits here until 256 bits of entropy are counted –
    // before any process and any key exists.
    random::init();
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        time::self_test();
    }

    // Scheduler – from now on this code is task 1 ("kernel"), next to
    // the idle task; the PIT tick preempts tasks.
    sched::init();
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        sched::self_test();
    }

    // Ring 3 (FPU/SSE, SMEP, SMAP, SYSCALL); process, FPU and syscall tests.
    userspace::init();
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        tests::self_test();
    }
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        tests::fpu_self_test();
    }

    // PS/2 controller + keyboard (IRQ1) -> input (event queue).
    let keyboard = drivers::keyboard::init();
    #[cfg(selftest)]
    if keyboard && !selftest::skip_boot() {
        drivers::keyboard::self_test();
    }
    // PS/2 mouse (the wheel scrolls the console).
    let mouse = keyboard && drivers::mouse::init();
    #[cfg(selftest)]
    if mouse && !selftest::skip_boot() {
        drivers::mouse::self_test();
    }
    let _ = mouse;
    // The screen for the GUI: the console / GUI switch task (Ctrl+Alt+F1 / F2).
    screen::init();

    // Serial input (typing in a terminal) + shell.  A computer without COM1 (most laptops) is
    // normal, not a fault: only a port that is there and still cannot take input is a warning.
    if !drivers::serial::present() {
        serial_println!("[CON] no serial port (COM1) - typing only on the keyboard");
    } else if !drivers::serial::enable_rx_interrupts() {
        serial_println!("[CON] WARNING: serial input not available");
    }
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        shell::self_test();
    }

    // PCI -> virtio-blk -> block layer, plus NVMe (a real SSD,
    // read-only) and GPT partitions.
    drivers::pci::init();
    // IOMMU: IVRS, unit registers, how each PCI device is seen (detection only).
    iommu::init();
    drivers::virtio_blk::init();
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        drivers::virtio_blk::self_test();
    }
    drivers::nvme::init();

    // VFS – ramfs at "/", disk 0 at "/disk" (DeSoFS or FAT32).
    fs::init();
    // The last known good time from the system volume (/disk/.deso/lkg) – read again here
    // so that "no system volume" is known too; the clock's verdict uses it from now on.
    time::lkg::load();
    serial_println!("[TIME] {}", time::lkg::describe());
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        fs::self_test();
    }
    // ACPI, ECAM, MSI-X, NVMe, GPT (needs the VFS – the /esp partition).
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        drivers::nvme::self_test();
    }
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        iommu::self_test();
    }

    // A device put to sleep and woken, before any service has claimed the network card.
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        drivers::pci::wake_self_test();
    }

    // Syscalls (they need the VFS – file test); ELF programs from /bin.
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        tests::syscall_self_test();
    }
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        tests::elf_self_test();
    }
    // spawn/wait/parent, user-space shell, init.
    #[cfg(selftest)]
    if !selftest::skip_boot() {
        tests::init_self_test();
    }

    // Remaining cores (INIT-SIPI-SIPI); from now on processes run
    // in parallel, the kernel under the Big Kernel Lock.  The suites from here on
    // can be repeated in loop mode (`selftest::suite`); USB, network and stress
    // are skipped then.
    // tests/test.sh, second start: DeSoFS written by the first start must be at /disk.
    #[cfg(selftest)]
    if selftest::restart() {
        fs::desofs::restart::verify();
        let ok = selftest::finish();
        selftest::exit_if_autotest(ok);
    }
    // tests/sdk-test.sh: a program built with the SDK outside the repository, onto /disk/bin.
    #[cfg(selftest)]
    if let Some(name) = selftest::sdk() {
        tests::sdk_test(name);
        let ok = selftest::finish();
        selftest::exit_if_autotest(ok);
    }
    // tests/iommu-modes.sh and tests/iommu-mutants.sh: IOMMU TEST alone, or one mode case.
    #[cfg(selftest)]
    if let Some(case) = selftest::iommu() {
        if !case.is_empty() {
            iommu::phase(case);
        }
        let ok = selftest::finish();
        selftest::exit_if_autotest(ok);
    }
    arch::x86_64::smp::init();
    // tests/audio-mutants.sh: AUDIO TEST alone (every core, as in the full run).
    #[cfg(selftest)]
    if selftest::audio() {
        // usbd registers the boot stick: the usb-disks task frees its disk when usbd ends.
        input::start_repeat_task();
        block::ublk::start_monitor();
        tests::audio_self_test();
        let ok = selftest::finish();
        selftest::exit_if_autotest(ok);
    }
    // tests/mem-mutants.sh: MEM TEST alone, then the heap report.
    #[cfg(selftest)]
    if selftest::mem() {
        memory::large::self_test();
        tests::mem_self_test();
        memory::heapacct::report();
        let ok = selftest::finish();
        selftest::exit_if_autotest(ok);
    }
    // tests/fs-mutants.sh: ABI TEST, DESOFS TEST and FILE TEST alone (every core, as in the
    // full run), then the heap report.
    #[cfg(selftest)]
    if selftest::fs_phase() {
        tests::abi_self_test();
        fs::desofs::test::self_test();
        tests::files_self_test();
        memory::heapacct::report();
        let ok = selftest::finish();
        selftest::exit_if_autotest(ok);
    }
    // tests/clock-mutants.sh: CLOCK TEST alone (every core), then the clocks compared.
    #[cfg(selftest)]
    if selftest::clock_phase() {
        tests::clock_self_test();
        drivers::rtc::clock_report();
        let ok = selftest::finish();
        selftest::exit_if_autotest(ok);
    }
    // tests/pkg-test.sh: desopkg against the test repository (every core: TLS and SHA-256).
    #[cfg(selftest)]
    if let Some(part) = selftest::pkg() {
        tests::pkg_b_test(part);
        let ok = selftest::finish();
        selftest::exit_if_autotest(ok);
    }
    // tests/update-test.sh: one start of the A/B sequence (every core – init's services run).
    #[cfg(selftest)]
    if let Some(step) = selftest::update() {
        input::start_repeat_task();
        block::ublk::start_monitor();
        if !step.is_empty() {
            tests::update_test(step);
        }
        let ok = selftest::finish();
        selftest::exit_if_autotest(ok);
    }
    // tests/install-test.sh: one start of the installation sequence (init, usbd, the stick).
    #[cfg(selftest)]
    if let Some(step) = selftest::install() {
        input::start_repeat_task();
        block::ublk::start_monitor();
        if !step.is_empty() {
            tests::install_test(step);
        }
        let ok = selftest::finish();
        selftest::exit_if_autotest(ok);
    }
    // tests/soak.sh: the long test instead of the self-tests (it needs every core, the
    // keyboard repeat task and the usb-disks task like a normal start).
    // tests/test.sh, third start (no virtio / NVMe): the writable USB stick as /disk.
    #[cfg(selftest)]
    if selftest::usb_restart() {
        input::start_repeat_task();
        block::ublk::start_monitor();
        tests::usb_restart_test();
        let ok = selftest::finish();
        selftest::exit_if_autotest(ok);
    }
    // tests/test.sh and tests/make-usb-test.sh: started from a make-usb.sh --with-disk image.
    #[cfg(selftest)]
    if let Some((part, tag)) = selftest::one_stick() {
        input::start_repeat_task();
        block::ublk::start_monitor();
        tests::one_stick_test(part, tag);
        let ok = selftest::finish();
        selftest::exit_if_autotest(ok);
    }
    // tests/memcal.sh: the heavy syscalls on a quiet system (heap calibration), then the report.
    #[cfg(selftest)]
    if let Some(bad) = selftest::memcal() {
        input::start_repeat_task();
        block::ublk::start_monitor();
        let ok = !bad && tests::memcal_run();
        memory::heapacct::report();
        let ok = selftest::finish() && ok;
        selftest::exit_if_autotest(ok);
    }
    #[cfg(selftest)]
    if let Some((secs, seed, ram)) = selftest::soak() {
        input::start_repeat_task();
        block::ublk::start_monitor();
        let ok = tests::soak_run(secs, seed, ram);
        // Heap measurement of the soak – the [RESULT-MEM] line.
        memory::heapacct::report();
        let ok = selftest::finish() && ok;
        selftest::exit_if_autotest(ok);
    }
    #[cfg(selftest)]
    selftest::suite("smp", tests::smp_self_test);
    // Spinlocks and the SMP stress test.
    #[cfg(selftest)]
    selftest::suite("lock", tests::lock_self_test);
    // TLB shootdown.
    #[cfg(selftest)]
    selftest::suite("tlb", tests::tlb_self_test);
    // Heap and frame allocator without the BKL.
    #[cfg(selftest)]
    selftest::suite("alloc", tests::alloc_self_test);
    // Large blocks: their own area, guard pages, shootdown before the frames go back.
    #[cfg(selftest)]
    selftest::suite("large", memory::large::self_test);
    // Syscalls without the BKL.
    #[cfg(selftest)]
    selftest::suite("nobkl", tests::nobkl_self_test);
    // File objects, pipes, process memory.
    #[cfg(selftest)]
    selftest::suite("files", tests::files_self_test);
    // IPC – handles with rights, channels, shared memory.
    #[cfg(selftest)]
    selftest::suite("ipc", tests::ipc_self_test);
    // The syscall rights table – every right taken away in turn.
    #[cfg(selftest)]
    selftest::suite("rights", tests::rights_self_test);
    // The ABI description (abi/abi.toml) – the kernel and /bin/abiprobe against it.
    #[cfg(selftest)]
    selftest::suite("abi", tests::abi_self_test);
    // The start contract (docs/abi/STARTUP.md) – a desolib program and plain machine code.
    #[cfg(selftest)]
    selftest::suite("startup", tests::startup_self_test);
    // DeSoCrypto – SHA-256, HMAC, HKDF, ChaCha20 in the kernel and in user space.
    #[cfg(selftest)]
    selftest::suite("crypto", tests::crypto_self_test);
    // The random number generator (random.rs) and getrandom.
    #[cfg(selftest)]
    selftest::suite("rng", tests::rng_self_test);
    // DeSoTLS – certificates, the sealed CA store, the clock (syscall 59), certcheck.
    #[cfg(selftest)]
    selftest::suite("certs", tests::certs_self_test);
    // desopkg's formats – the Python tool's vectors judged by pkgfmt.rs, /etc/desopkg.
    #[cfg(selftest)]
    selftest::suite("pkg", tests::pkg_self_test);
    // DeSoFS – read-only check of a volume (format 1, stage 1).
    #[cfg(selftest)]
    selftest::suite("desofs", fs::desofs::test::self_test);
    // User-space services.
    #[cfg(selftest)]
    if !selftest::looping() {
        tests::svc_self_test();
    }
    // USB keyboard autorepeat (kernel task; before the USB self-tests).
    input::start_repeat_task();
    // usb-disks task (mounting USB disks) – from boot, before the self-tests.
    block::ublk::start_monitor();
    // USB – xHCI controller and usbd in user space.
    #[cfg(selftest)]
    if !selftest::looping() {
        tests::usb_self_test();
    }
    // Writing to a USB stick – registrations, the three locks, usbd, hot-plug.
    #[cfg(selftest)]
    if !selftest::looping() {
        tests::usbw_self_test();
    }
    // A USB stick's "DeSo system" partition as /disk – rules D2 / E / D / F.
    #[cfg(selftest)]
    if !selftest::looping() {
        tests::usbdisk_self_test();
    }
    // Network card – netd in user space.
    #[cfg(selftest)]
    if !selftest::looping() {
        tests::net_self_test();
    }
    // Sound – audiod on the HD Audio controller.
    #[cfg(selftest)]
    if !selftest::looping() {
        tests::audio_self_test();
    }
    // The service protocols' versions (docs/abi/SERVICES.md) – init's manager and netd.
    #[cfg(selftest)]
    if !selftest::looping() {
        tests::services_self_test();
    }
    // The screen for the GUI – SCREEN, screen_present, Ctrl+Alt+F1 / F2 (/bin/screentest).
    #[cfg(selftest)]
    selftest::suite("screen", tests::screen_self_test);
    // The window service – windowd with a program, through `init testgui` (/bin/guitest).
    #[cfg(selftest)]
    selftest::suite("gui", tests::gui_self_test);
    // HTTPS – DeSoTLS handshake and records, netget https:// against tests/tls-stub.py.
    #[cfg(selftest)]
    if !selftest::looping() {
        tests::tls_self_test();
    }
    // NTP – user/lib/ntp.rs and /bin/nettime against tests/ntp-stub.py.
    #[cfg(selftest)]
    if !selftest::looping() {
        tests::ntp_self_test();
    }
    // The last known good time – time/lkg.rs, /.deso protected, power loss.
    #[cfg(selftest)]
    if !selftest::looping() {
        tests::time_self_test();
    }
    // The time service – timekeeper against tests/nts-server, SYS_TIME_SET / SYS_TIME_BOUND.
    #[cfg(selftest)]
    if !selftest::looping() {
        tests::nts_self_test();
    }
    #[cfg(selftest)]
    if !selftest::looping() {
        tests::stress_self_test();
    }
    // The kernel heap gate – last of the suites: control C sees the whole run.
    #[cfg(selftest)]
    if !selftest::looping() {
        tests::mem_self_test();
    }

    #[cfg(selftest)]
    {
        // Last: DeSoFS on the test disk for the second start (tests/test.sh).
        if !selftest::looping() {
            fs::desofs::restart::prepare();
        }
        // The clocks compared – [RESULT-CLOCK].
        drivers::rtc::clock_report();
        // Heap measurement of the whole run – the [MEM] lines and [RESULT-MEM].
        memory::heapacct::report();
        serial_println!("[DeSo OS] Self-tests finished");
        selftest::check_loop_name();
        let ok = selftest::finish();
        selftest::exit_if_autotest(ok);
    }
    serial_println!("[DeSo OS] Kernel ready");
    if !keyboard {
        serial_println!("[DeSo OS] No PS/2 keyboard - type in the serial terminal");
    }

    // No serial port (laptop) – status bar in the screen corner
    // (time, keyboard): shows whether the system is alive and what arrives from the 8042.
    if !drivers::serial::present() {
        drivers::keyboard::start_status_bar();
    }

    // Automatic stress test after boot (build with DESO_AUTOSTRESS=s,
    // e.g. on a laptop without a working keyboard) – result on screen.
    userspace::stress::start_auto_from_build();

    // Automatic soak test (build with DESO_AUTOSOAK=s, real hardware): it runs before
    // init on a RAM disk, the result stays on screen, then the system starts as usual.
    userspace::soak::run_auto_from_build();

    // The kernel starts only /bin/init (user space manages the rest)
    // and watches it; without /bin/init or when init keeps crashing – kernel shell.
    userspace::run_init()
}

unsafe fn clear_bss() {
    unsafe extern "C" {
        static mut __bss_start: u8;
        static mut __bss_end: u8;
    }

    let start =
        core::ptr::addr_of_mut!(
            __bss_start
        ) as usize;

    let end =
        core::ptr::addr_of_mut!(
            __bss_end
        ) as usize;

    if end > start {
        unsafe {
            core::ptr::write_bytes(
                start as *mut u8,
                0,
                end - start,
            );
        }
    }
}

#[panic_handler]
fn panic(
    info: &PanicInfo
) -> ! {
    // Stop the other CPUs (IPI) before we start the report.
    arch::x86_64::smp::halt_others();
    screen::panic_takeover();
    serial_println!(
        "[DeSo OS] PANIC: {}",
        info
    );
    #[cfg(selftest)]
    selftest::exit_if_autotest(false);

    loop {
        unsafe {
            asm!("cli; hlt");
        }
    }
}