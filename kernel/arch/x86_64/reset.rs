// The restart of the computer.
//
// A warm reset may leave parts of the chipset as they were set: the next system then starts on hardware that
// is not in its power-on state.  Port 0xCF9 (Reset Control Register) knows both kinds:
//   bit 1  a hard reset, bit 2  do it (on its 0 -> 1 change),
//   bit 3  a full reset: the computer goes through the "off" state for a moment (a cold reset).
// 0x06 is thus a warm reset, 0x0E a cold one.  The reset register the firmware names in the ACPI table
// FADT is often the same port with the value 0x06 – on an AMD processor, whose chipset always has the
// port, the cold reset therefore goes first.  Elsewhere the firmware's own word goes first.
// Then the old ways: the keyboard controller, and a triple fault.
//
// Called with interrupts disabled and the other processors stopped (smp::stop_others).

use super::clock::Limit;
use super::port::{inb, outb};
use crate::serial_println;

const PORT: u16 = 0xCF9;
const HARD: u8 = 1 << 1;
const DO_IT: u8 = 1 << 2;
const FULL: u8 = 1 << 3;
/// How long a way may take before the next one is tried.
const WAIT_US: u64 = 500_000;

#[derive(Clone, Copy, PartialEq)]
enum Way {
    Cold,
    Firmware,
    Keyboard,
    Fault,
}

fn is_amd() -> bool {
    #[allow(unused_unsafe)]
    let r = unsafe { core::arch::x86_64::__cpuid(0) };
    (r.ebx, r.edx, r.ecx) == (u32::from_le_bytes(*b"Auth"), u32::from_le_bytes(*b"enti"), u32::from_le_bytes(*b"cAMD"))
}

fn wait(us: u64) {
    let mut limit = Limit::us(us);
    while !limit.over() {}
}

fn cold() {
    serial_println!("[RESET] cold reset (port 0xCF9)");
    unsafe {
        let v = inb(PORT) & !(HARD | DO_IT | FULL);
        outb(PORT, v | HARD | FULL);
        wait(50);
        outb(PORT, v | HARD | FULL | DO_IT);
    }
}

fn firmware() {
    let Some(r) = crate::acpi::reset_register() else {
        serial_println!("[RESET] the firmware names no reset register");
        return;
    };
    serial_println!("[RESET] the firmware's reset register ({} {:#x}, value {:#x})", if r.port { "port" } else { "memory" }, r.address, r.value);
    unsafe {
        if r.port {
            outb(r.address as u16, r.value);
        } else {
            core::ptr::write_volatile(r.address as *mut u8, r.value);
        }
    }
}

/// Restarts the computer, one way after another.
pub fn restart() -> ! {
    let ways = if is_amd() { [Way::Cold, Way::Firmware, Way::Keyboard, Way::Fault] } else { [Way::Firmware, Way::Cold, Way::Keyboard, Way::Fault] };
    // INSTALL TEST: each way once alone.
    #[cfg(selftest)]
    let ways = match crate::selftest::install() {
        Some("reboot cold") => [Way::Cold; 4],
        Some("reboot firmware") => [Way::Firmware; 4],
        Some("reboot keyboard") => [Way::Keyboard; 4],
        Some("reboot fault") => [Way::Fault; 4],
        _ => ways,
    };
    for way in ways {
        match way {
            Way::Cold => cold(),
            Way::Firmware => firmware(),
            Way::Keyboard => {
                serial_println!("[RESET] the keyboard controller");
                crate::drivers::ps2::pulse_reset();
            }
            Way::Fault => {
                serial_println!("[RESET] a triple fault");
                // An empty IDT and an exception.
                unsafe {
                    let null_idt: [u8; 10] = [0; 10];
                    core::arch::asm!("lidt [{}]", "int3", in(reg) &null_idt, options(noreturn));
                }
            }
        }
        wait(WAIT_US);
    }
    serial_println!("[RESET] nothing restarts this computer - switch it off and on");
    loop {
        unsafe { core::arch::asm!("cli", "hlt") };
    }
}
