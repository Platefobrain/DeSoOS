// The version inside a DeSo OS kernel file (DSB with its kernel: BOOTX64.EFI of a stick, A.EFI / B.EFI
// of a "DeSo boot"): a PE section of its own, written by boot/dsb.rs and read by /bin/desoinstall.  It
// lies inside the file, so the file's signature covers it – look only after the signature was found good.
//
//   version=<x.y.z>\nbuild=<seconds since 1970>\n        (zeros up to the section's end)
//
// The version alone does not say that two files are the same: two builds may share it.  The build
// time tells them apart (the same number the kernel has as its build date, kernel/drivers/rtc.rs).

/// The section's name in the PE header (8 bytes).
pub const SECTION: [u8; 8] = *b".dsver\0\0";
/// The section's text is at most this long.
pub const MAX: usize = 64;

/// The version text and the build time in a kernel file; None – not there or not in this form.
pub fn read(efi: &[u8]) -> Option<(&str, u64)> {
    let u32_at = |o: usize| Some(u32::from_le_bytes(efi.get(o..o.checked_add(4)?)?.try_into().ok()?) as usize);
    let u16_at = |o: usize| Some(u16::from_le_bytes(efi.get(o..o.checked_add(2)?)?.try_into().ok()?) as usize);
    if efi.get(..2)? != b"MZ" {
        return None;
    }
    let pe = u32_at(0x3C)?;
    if efi.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let table = pe + 24 + u16_at(pe + 20)?;
    let mut it = (0..u16_at(pe + 6)?).filter_map(|i| {
        let h = table + 40 * i;
        (efi.get(h..h + 8)? == SECTION).then_some(h)
    });
    let (Some(h), None) = (it.next(), it.next()) else { return None };
    let (size, at) = (u32_at(h + 16)?.min(MAX), u32_at(h + 20)?);
    let b = efi.get(at..at.checked_add(size)?)?;
    let b = &b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())];
    let (version, rest) = core::str::from_utf8(b).ok()?.strip_prefix("version=")?.split_once('\n')?;
    let build = rest.strip_prefix("build=")?.strip_suffix('\n')?;
    parts(version)?;
    Some((version, build.parse().ok()?))
}

/// "x.y.z" as numbers to compare.
pub fn parts(version: &str) -> Option<[u32; 3]> {
    let mut it = version.split('.').map(|p| p.parse::<u32>().ok());
    let v = [it.next()??, it.next()??, it.next()??];
    it.next().is_none().then_some(v)
}
