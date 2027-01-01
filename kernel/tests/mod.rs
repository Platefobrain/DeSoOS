// Whole-system kernel tests (self-test builds only, `#[cfg(selftest)] mod tests;` in kernel.rs).
//
// The tests here start programs, use the network, the GUI, packages, USB – they test the system
// as a whole.  A test of one subsystem stays next to its code (fs/desofs/test_*.rs,
// sched/test.rs, LARGE TEST in memory/large.rs, the IOMMU tests in iommu/mod.rs) – see
// kernel/README.md.  The suites are started from kernel.rs and selftest.rs through the
// re-exports below.

#[cfg(selftest)]
mod user;
#[cfg(selftest)]
mod elf;
#[cfg(selftest)]
mod sys;
#[cfg(selftest)]
mod init;
#[cfg(selftest)]
mod smp;
#[cfg(selftest)]
mod lock;
#[cfg(selftest)]
mod tlb;
#[cfg(selftest)]
mod alloc;
#[cfg(selftest)]
mod nobkl;
// File objects, pipes, process memory.
#[cfg(selftest)]
mod files;
#[cfg(selftest)]
mod ipc;
// The syscall rights table.
#[cfg(selftest)]
mod rights;
#[cfg(selftest)]
mod abi;
// The start contract (docs/abi/STARTUP.md) seen from programs.
#[cfg(selftest)]
mod startup;
// The service protocols' versions (docs/abi/SERVICES.md).
#[cfg(selftest)]
mod services;
// DeSoCrypto (common/desocrypto) in the kernel and in user space.
#[cfg(selftest)]
mod crypto;
// The kernel's random number generator (random.rs) and getrandom.
#[cfg(selftest)]
mod rng;
// DeSoTLS (common/desotls): certificates, the CA store, the clock.
#[cfg(selftest)]
mod certs;
// desopkg's formats (user/lib/pkgfmt.rs) against tools/desopkg.py, /etc/desopkg.
#[cfg(selftest)]
mod pkg;
// HTTPS: the DeSoTLS handshake and records, netget https:// (tests/tls-stub.py).
#[cfg(selftest)]
mod tls;
// NTP: user/lib/ntp.rs and /bin/nettime (tests/ntp-stub.py).
#[cfg(selftest)]
mod ntp;
#[cfg(selftest)]
mod time;
// The time service: /bin/timekeeper (tests/nts-server), SYS_TIME_SET, SYS_TIME_BOUND.
#[cfg(selftest)]
mod nts;
// The screen for the GUI: SCREEN, screen_info, screen_present, Ctrl+Alt+F1 / F2.
#[cfg(selftest)]
mod screen;
// The window service: /bin/windowd with /bin/guitest through `init testgui`.
#[cfg(selftest)]
mod gui;
// User-space services (wait_many, devices, service manager).
#[cfg(selftest)]
mod svc;
// USB (xHCI, usbd).
#[cfg(selftest)]
mod usb;
#[cfg(selftest)]
mod usbw;
#[cfg(selftest)]
mod usbdisk;
#[cfg(selftest)]
mod sdk;
// desopkg against tests/repo-stub.py (tests/pkg-test.sh).
#[cfg(selftest)]
mod pkgb;
#[cfg(selftest)]
mod net;
// The sound service: audiod on an HD Audio controller (QEMU's intel-hda).
#[cfg(selftest)]
mod audio;
// The long test (tests/soak.sh): init + /bin/soak instead of the self-tests.
#[cfg(selftest)]
mod soak_run;
// MEM TEST: kernel heap classes, reservations, waits (/bin/memtest2).
#[cfg(selftest)]
mod mem;
// UPDATE TEST: the A/B start (tests/update-test.sh).
#[cfg(selftest)]
mod update;
// INSTALL TEST: desoinstall and the installed system (tests/install-test.sh).
#[cfg(selftest)]
mod install;

#[cfg(selftest)]
pub use user::{fpu_self_test, self_test};
#[cfg(selftest)]
pub use sys::self_test as syscall_self_test;
#[cfg(selftest)]
pub use elf::self_test as elf_self_test;
#[cfg(selftest)]
pub use init::self_test as init_self_test;
#[cfg(selftest)]
pub use files::self_test as files_self_test;
#[cfg(selftest)]
pub use ipc::self_test as ipc_self_test;
#[cfg(selftest)]
pub use rights::self_test as rights_self_test;
#[cfg(selftest)]
pub use abi::self_test as abi_self_test;
#[cfg(selftest)]
pub use startup::self_test as startup_self_test;
#[cfg(selftest)]
pub use services::self_test as services_self_test;
#[cfg(selftest)]
pub use crypto::self_test as crypto_self_test;
#[cfg(selftest)]
pub use rng::self_test as rng_self_test;
#[cfg(selftest)]
pub use certs::self_test as certs_self_test;
#[cfg(selftest)]
pub use pkg::self_test as pkg_self_test;
#[cfg(selftest)]
pub use svc::self_test as svc_self_test;
#[cfg(selftest)]
pub use usb::self_test as usb_self_test;
#[cfg(selftest)]
pub use usbw::self_test as usbw_self_test;
#[cfg(selftest)]
pub use usbdisk::self_test as usbdisk_self_test;
#[cfg(selftest)]
pub use usbdisk::usb_restart as usb_restart_test;
#[cfg(selftest)]
pub use usbdisk::one_stick as one_stick_test;
#[cfg(selftest)]
pub use sdk::sdk as sdk_test;
#[cfg(selftest)]
pub use pkgb::run as pkg_b_test;
#[cfg(selftest)]
pub use net::self_test as net_self_test;
#[cfg(selftest)]
pub use audio::self_test as audio_self_test;
#[cfg(selftest)]
pub use mem::self_test as mem_self_test;
#[cfg(selftest)]
pub use update::run as update_test;
#[cfg(selftest)]
pub use install::{closed as install_closed, halt_cpu as install_halt_cpu, run as install_test};
#[cfg(selftest)]
pub use tls::self_test as tls_self_test;
#[cfg(selftest)]
pub use ntp::self_test as ntp_self_test;
#[cfg(selftest)]
pub use time::self_test as time_self_test;
#[cfg(selftest)]
pub use nts::self_test as nts_self_test;
#[cfg(selftest)]
pub use screen::self_test as screen_self_test;
#[cfg(selftest)]
pub use gui::self_test as gui_self_test;
#[cfg(selftest)]
pub use soak_run::run as soak_run;
#[cfg(selftest)]
pub use soak_run::memcal as memcal_run;
#[cfg(selftest)]
pub use smp::self_test as smp_self_test;
#[cfg(selftest)]
pub use lock::{clock_self_test, self_test as lock_self_test, stress_self_test};
#[cfg(selftest)]
pub use tlb::self_test as tlb_self_test;
#[cfg(selftest)]
pub use alloc::self_test as alloc_self_test;
#[cfg(selftest)]
pub use nobkl::self_test as nobkl_self_test;
