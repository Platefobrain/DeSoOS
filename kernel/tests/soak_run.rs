// The soak start (tests/soak.sh, fw_cfg phase "soak <seconds> <seed> [ram]"): instead of
// the self-tests the kernel runs the soak (`soak.rs`) and counts it as one suite.

/// The heap calibration start (tests/memcal.sh, fw_cfg phase "memcal"): `/bin/memcal` under init,
/// counted as one suite; the numbers are the [MEM-CAL] lines of the report that follows.
pub fn memcal() -> bool {
    crate::serial_println!("[MEMCAL TEST] Starting the heap calibration (/bin/memcal)");
    crate::selftest::begin();
    if !crate::userspace::soak::run_memcal() {
        crate::serial_println!("[MEMCAL TEST] FAIL: /bin/memcal did not end with code 0 (2 = some cases failed, see [MEMCAL] lines; 1 = not started)");
        return false;
    }
    crate::serial_println!("[MEMCAL TEST] /bin/memcal ended with code 0 PASS");
    crate::selftest::pass();
    true
}

pub fn run(secs: u64, seed: u64, ram: bool) -> bool {
    crate::serial_println!("[SOAK TEST] Starting the soak test: {} s, seed {}{}", secs, seed, if ram { ", RAM disk" } else { "" });
    crate::selftest::begin();
    if secs == u64::MAX {
        return false; // bad phase – already reported
    }
    if !crate::userspace::soak::run(secs, seed, ram) {
        crate::serial_println!("[SOAK TEST] FAIL: the soak did not pass");
        return false;
    }
    crate::serial_println!("[SOAK TEST] soak ended with code 0 PASS");
    crate::selftest::pass();
    true
}
