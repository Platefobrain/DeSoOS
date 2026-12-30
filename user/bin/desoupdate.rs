// desoupdate <kernel.EFI> <kernel.SIG> – a new kernel into the other A/B slot, tried at the next
// start (docs/ARCHITECTURE.md, "A/B start"; docs/GUIDE.md).
//
// 1. the signature (the package key store /etc/desopkg/keys, the slot file's own domain line –
//    tools/desopkg.py sign-efi, common/slotsig.rs) – nothing is changed without a good one;
// 2. SYSCTL_BOOT_UPDATE_BEGIN: the kernel marks the other slot "being written" (never started
//    until it is finished) and says which; from here on no other process can begin an update
//    until this one ends;
// 3. the file to /esp/EFI/DESO/<slot>.EFI, flushed (sysctl sync), read back piece by piece to its
//    end: the length and the SHA-256 must be the signed file's, a read error is a failure;
// 4. the signature to /esp/EFI/DESO/<slot>.SIG, flushed;
// 5. SYSCTL_BOOT_UPDATE_END: the slot is good and tried at the next start – it must start well
//    (init confirms it), or the start after it goes back to the slot running now.
// A power loss anywhere in 2–4 leaves the slot "being written": never started, the running
// slot stays the active one; desoupdate starts again from the beginning.
//
// Only the shell gives this program the SYSCTL handle (slot 4), and the kernel hears BEGIN and END only
// from the sealed /bin/desoupdate: from BEGIN to END it is the one program that may write to /esp.  Exit codes: 0 done, 1 usage,
// 2 refused (signature, not an A/B start, the state), 4 disk.
#![no_std]
#![no_main]

extern crate alloc;

#[macro_use]
#[allow(unused_imports)]
extern crate desolib;
#[allow(unused_imports)]
use desolib as deso;

#[path = "../../common/desocrypto/mod.rs"]
#[allow(dead_code)]
mod desocrypto;
#[path = "../../common/slotsig.rs"]
mod slotsig;
#[path = "../../common/elf.rs"]
#[allow(dead_code)]
mod elf;
#[path = "../lib/pkgfmt.rs"]
#[allow(dead_code)]
mod pkgfmt;
#[path = "../lib/pkgstate.rs"]
#[allow(dead_code)]
mod pkgstate;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

entry!(main);

const KEYS: &str = "/etc/desopkg/keys";
const SLOT_MAX: usize = 64 * 1024 * 1024;
const DIR: &str = "/esp/EFI/DESO";

struct Fail(i32, String);

fn fail<T>(code: i32, msg: impl Into<String>) -> Result<T, Fail> {
    Err(Fail(code, msg.into()))
}

/// The self-test image only: what /tmp/desoupdate-stop says (UPDATE TEST): a step "S1" … "S5"
/// – there desoupdate says "desoupdate: HANG <step>", writes the step to /tmp/desoupdate-hang (the
/// kernel test sees the file at once – captured output only arrives when the process ends) and
/// waits for ever (tests/update-test.sh kills QEMU then: a power loss at that moment); "badsig" – a byte of the file changed after
/// it was read (the signature must refuse it); "badback" – a byte of the written slot file
/// changed before it is read back (the read-back must refuse it); "backshort" / "backlong" – the
/// written file one byte shorter / longer; "backerr" – the read-back's reads fail; "late" – a write
/// through a handle from before the end of the update, after it (the kernel must refuse it).
#[cfg(selftest)]
fn test_mode() -> String {
    pkgstate::read_file("/tmp/desoupdate-stop", 16).ok().and_then(|b| core::str::from_utf8(&b).ok().map(|s| String::from(s.trim()))).unwrap_or_default()
}
#[cfg(not(selftest))]
fn test_mode() -> String {
    String::new()
}

fn stop_point(at: &str) {
    if test_mode() == at {
        println!("desoupdate: HANG {}", at);
        let _ = write_whole("/tmp/desoupdate-hang", at.as_bytes());
        loop {
            deso::sleep_ms(1000);
        }
    }
}

/// A sysctl action; Ok = its text, Err = (code, its text).
fn action(op: u64, arg: u64) -> Result<String, (i64, String)> {
    let Ok((r, w)) = deso::pipe() else { return Err((deso::ERROR_OUT_OF_MEMORY, String::new())) };
    let rc = deso::sysctl(deso::SYSCTL, op, arg, w);
    deso::close(w);
    let mut out = Vec::new();
    let mut buf = [0u8; 512];
    loop {
        let n = deso::read(r, &mut buf);
        if n <= 0 {
            break;
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
    deso::close(r);
    let text = String::from_utf8_lossy(&out).trim_end().into();
    if rc < 0 { Err((rc, text)) } else { Ok(text) }
}

fn write_whole(path: &str, data: &[u8]) -> Result<(), Fail> {
    let fd = deso::open(path, deso::O_WRITE | deso::O_CREATE | deso::O_TRUNC);
    if fd < 0 {
        return fail(4, format!("{}: {}", path, deso::strerror(fd)));
    }
    let mut done = 0;
    while done < data.len() {
        let end = (done + 64 * 1024).min(data.len());
        let n = deso::write(fd as u64, &data[done..end]);
        if n <= 0 {
            deso::close(fd as u64);
            return fail(4, format!("{}: {}", path, deso::strerror(if n < 0 { n } else { deso::ERROR_IO })));
        }
        done += n as usize;
    }
    deso::close(fd as u64);
    Ok(())
}

/// The SHA-256 and the length of a file, read piece by piece to its end.  Any read error is an
/// error, never the end of the file.
fn hash_file(path: &str) -> Result<([u8; 32], u64), i64> {
    let fd = deso::open(path, deso::O_READ);
    if fd < 0 {
        return Err(fd);
    }
    if test_mode() == "backerr" {
        deso::close(fd as u64);
    }
    let mut h = desocrypto::sha256::Sha256::new();
    let mut buf = alloc::vec![0u8; 64 * 1024];
    let mut len = 0u64;
    let end = loop {
        match deso::read(fd as u64, &mut buf) {
            0 => break 0,
            n if n < 0 => break n,
            n => {
                h.update(&buf[..n as usize]);
                len += n as u64;
            }
        }
    };
    deso::close(fd as u64);
    if end < 0 {
        return Err(end);
    }
    h.finish().map(|d| (d, len)).map_err(|_| deso::ERROR_IO)
}

fn sync() -> Result<(), Fail> {
    action(deso::SYSCTL_SYNC, 0).map(|_| ()).or_else(|(rc, t)| fail(4, format!("sync: {} {}", deso::strerror(rc), t)))
}

fn run(efi_path: &str, sig_path: &str) -> Result<(), Fail> {
    // 1. The signature, before anything changes.
    let mut efi = pkgstate::read_file(efi_path, SLOT_MAX).or_else(|e| fail(1, format!("{}: {}", efi_path, deso::strerror(e))))?;
    if test_mode() == "badsig" && efi.len() > 4096 {
        efi[4096] ^= 0x55;
    }
    let sig = pkgstate::read_file(sig_path, slotsig::MAX_SIG).or_else(|e| fail(1, format!("{}: {}", sig_path, deso::strerror(e))))?;
    if !efi.starts_with(b"MZ") {
        return fail(2, format!("{}: not an EFI program", efi_path));
    }
    let keys = pkgstate::read_file(KEYS, 64 * 1024).unwrap_or_default();
    if let Err(r) = slotsig::verify(&efi, &sig, &keys) {
        return fail(2, format!("refused: signature: {} - nothing changed", r));
    }
    let sum = desocrypto::sha256::sha256(&efi);
    println!("desoupdate: {} signed ({} bytes)", efi_path, efi.len());
    if !matches!(deso::handle_info(deso::SYSCTL), Ok((deso::KIND_SYSCTL, _))) {
        return fail(2, "no SYSCTL handle - run it from the shell");
    }
    // 2. The other slot "being written".
    let text = action(deso::SYSCTL_BOOT_UPDATE_BEGIN, 0).or_else(|(rc, t)| fail(2, format!("refused: {} ({})", t, deso::strerror(rc))))?;
    let (slot, n) = match text.strip_prefix("slot ") {
        Some("A") => ("A", 1u64),
        Some("B") => ("B", 2u64),
        _ => return fail(2, format!("the kernel's answer: {:?}", text)),
    };
    println!("desoupdate: slot {} is being written", slot);
    stop_point("S1");
    // 3. The file, flushed, read back.
    let file = format!("{}/{}.EFI", DIR, slot);
    write_whole(&file, &efi)?;
    if test_mode() == "backshort" {
        write_whole(&file, &efi[..efi.len() - 1])?;
    }
    if test_mode() == "backlong" {
        let fd = deso::open(&file, deso::O_WRITE);
        if fd >= 0 {
            deso::seek(fd as u64, efi.len() as i64, deso::SEEK_SET);
            deso::write(fd as u64, b"+");
            deso::close(fd as u64);
        }
    }
    if test_mode() == "badback" {
        let fd = deso::open(&file, deso::O_WRITE);
        if fd >= 0 {
            deso::seek(fd as u64, 4096, deso::SEEK_SET);
            deso::write(fd as u64, &[efi[4096] ^ 0x55]);
            deso::close(fd as u64);
        }
    }
    stop_point("S2");
    sync()?;
    let (back, len) = hash_file(&file).or_else(|e| fail(4, format!("{}: read back: {} - slot {} stays unfinished (never started)", file, deso::strerror(e), slot)))?;
    if len != efi.len() as u64 || back != sum {
        return fail(4, format!("{}: read back differs from the signed file ({} bytes, signed {}) - slot {} stays unfinished (never started)", file, len, efi.len(), slot));
    }
    stop_point("S3");
    // 4. Its signature.
    write_whole(&format!("{}/{}.SIG", DIR, slot), &sig)?;
    sync()?;
    stop_point("S4");
    // 5. Tried at the next start.
    let late = if test_mode() == "late" { deso::open(&file, deso::O_WRITE) } else { -1 };
    let text = action(deso::SYSCTL_BOOT_UPDATE_END, n).or_else(|(rc, t)| fail(2, format!("refused: {} ({})", t, deso::strerror(rc))))?;
    stop_point("S5");
    if late >= 0 {
        println!("late write: {}", if deso::write(late as u64, b"MZ") < 0 { "refused" } else { "WENT THROUGH" });
        deso::close(late as u64);
    }
    println!("desoupdate: {}", text);
    Ok(())
}

fn main(args: deso::Args) -> i32 {
    let (efi, sig) = match (args.get(1), args.get(2), args.get(3)) {
        (Some(e), Some(s), None) => (e, s),
        _ => {
            eprintln!("usage: desoupdate <kernel.EFI> <kernel.SIG>");
            return 1;
        }
    };
    match run(efi, sig) {
        Ok(()) => 0,
        Err(Fail(code, msg)) => {
            eprintln!("desoupdate: {}", msg);
            if code == 4 {
                eprintln!("desoupdate: if the disk stopped answering, it is not known what is on it: restart and do this again");
            }
            code
        }
    }
}
