// The signature of an A/B slot file (/EFI/DESO/A.EFI with A.SIG) – one place for both sides that
// check it: the selector before every start (boot/dssel.rs) and desoupdate before it changes
// anything (user/bin/desoupdate.rs).  Made by tools/desopkg.py sign-efi.
//
// The signature file (docs/pkg/FORMAT.md, the form of `index.sig`):
//   SIGNATURE 1
//   alg=p256
//   keyid=<key id>
//   signature=<hex of the DER ECDSA signature>
//   end
// The keys (the form of /etc/desopkg/keys): `DESOPKG-KEYS 1`, 0–16 times
// `key=<key id>|p256|<130 hex>`, `end`.  The whole file is read by the rules of desopkg's reader
// (user/lib/pkgfmt.rs `parse_keys`) before any key of it is used: one wrong line anywhere and no
// key counts.  tests/pkg/pkgfmt-host.rs gives both readers the same files.
// Signed: DOMAIN, "alg=p256\n", "keyid=<key id>\n", then the file – hashed as a stream, so no
// copy of the file is made.  The domain line keeps a package index's signature from passing for a
// slot file, and the other way round.
//
// No allocation, no std; the including program has `mod desocrypto` at its root.

use crate::desocrypto::{Error, ecdsa, sha256};

pub const DOMAIN: &[u8] = b"DESO-EFI-SIGNATURE-V1\n";
/// The largest signature file.
pub const MAX_SIG: usize = 1024;
const POINT: usize = 65;
const MAX_KEYS: usize = 16;
const MAX_LINE: usize = 1024;
/// The longest DER signature on P-256.
const DER_MAX: usize = 72;

/// Half of P-256's order: a signature's s may be at most this, as in a package index – one
/// message, one key, one accepted form of the signature.
const HALF_N: [u8; 32] = [
    0x7f, 0xff, 0xff, 0xff, 0x80, 0x00, 0x00, 0x00, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xde, 0x73, 0x7d, 0x56, 0xd3, 0x8b, 0xcf, 0x42, 0x79, 0xdc, 0xe5, 0x61,
    0x7e, 0x31, 0x92, 0xa8,
];

fn nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

/// Lower-case hex into `out`; the number of bytes, None when it is anything else or too long.
fn unhex(s: &str, out: &mut [u8]) -> Option<usize> {
    let b = s.as_bytes();
    if b.is_empty() || b.len() % 2 != 0 || b.len() / 2 > out.len() {
        return None;
    }
    for (o, p) in out.iter_mut().zip(b.chunks_exact(2)) {
        *o = nibble(p[0])? << 4 | nibble(p[1])?;
    }
    Some(b.len() / 2)
}

/// The key id and the hex signature of a signature file: exactly its five lines.
fn parse(sig: &[u8]) -> Option<(&str, &str)> {
    if sig.len() > MAX_SIG {
        return None;
    }
    let t = core::str::from_utf8(sig).ok()?.strip_prefix("SIGNATURE 1\nalg=p256\nkeyid=")?;
    let (keyid, t) = t.split_once('\n')?;
    let (hex, end) = t.strip_prefix("signature=")?.split_once('\n')?;
    (valid_keyid(keyid) && end == "end\n").then_some((keyid, hex))
}

/// A key id: `[a-z0-9][a-z0-9.-]{0,63}`.
fn valid_keyid(s: &str) -> bool {
    let b = s.as_bytes();
    let alnum = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    !b.is_empty() && b.len() <= 64 && alnum(b[0]) && b.iter().all(|&c| alnum(c) || c == b'-' || c == b'.')
}

/// The keys of a key file, each id with its point: (how many, the keys).  None = the file breaks
/// a rule anywhere, a key that would not be used included.
fn keys_of(file: &[u8]) -> Option<(usize, [(&str, [u8; POINT]); MAX_KEYS])> {
    let t = core::str::from_utf8(file).ok()?;
    if t.bytes().any(|c| (c < 0x20 && c != b'\n') || c == 0x7f) {
        return None;
    }
    // Every line ends with a newline, the last one too.
    let mut lines = t.strip_suffix('\n')?.split('\n');
    if lines.clone().any(|l| l.len() > MAX_LINE) || lines.next() != Some("DESOPKG-KEYS 1") {
        return None;
    }
    let mut keys = [("", [0u8; POINT]); MAX_KEYS];
    let mut n = 0;
    loop {
        let line = lines.next()?;
        if line == "end" {
            return lines.next().is_none().then_some((n, keys));
        }
        let mut f = line.strip_prefix("key=")?.split('|');
        let (id, alg, hex) = (f.next()?, f.next()?, f.next()?);
        if f.next().is_some() || n == MAX_KEYS || !valid_keyid(id) || alg != "p256" || keys[..n].iter().any(|k| k.0 == id) {
            return None;
        }
        let mut p = [0u8; POINT];
        if unhex(hex, &mut p) != Some(POINT) || ecdsa::check_public_key(ecdsa::Curve::P256, &p).is_err() {
            return None;
        }
        keys[n] = (id, p);
        n += 1;
    }
}

/// Does the key file pass every rule?  (The host test compares it with desopkg's reader.)
#[allow(dead_code)]
pub fn check_keys(file: &[u8]) -> Result<(), &'static str> {
    keys_of(file).map(|_| ()).ok_or("bad key file")
}

/// Is s of the DER signature SEQUENCE { INTEGER r, INTEGER s } at most half of the order?
fn low_s(der: &[u8]) -> bool {
    let s = der.get(3).and_then(|&r| der.get(6 + r as usize..));
    s.is_some_and(|s| {
        let s = s.strip_prefix(&[0]).unwrap_or(s);
        s.len() < 32 || (s.len() == 32 && *s <= HALF_N[..])
    })
}

/// Is `sig` a good signature of the slot file `efi` by one of `keys`?  Err = why not.
pub fn verify(efi: &[u8], sig: &[u8], keys: &[u8]) -> Result<(), &'static str> {
    verify_in(DOMAIN, efi, sig, keys)
}

/// The same with another domain line (the host test: a package index's signature).
pub fn verify_in(domain: &[u8], efi: &[u8], sig: &[u8], keys: &[u8]) -> Result<(), &'static str> {
    let (keyid, hex) = parse(sig).ok_or("bad signature file")?;
    let (count, keys) = keys_of(keys).ok_or("bad key file")?;
    let (_, point) = keys[..count].iter().find(|k| k.0 == keyid).ok_or("unknown key")?;
    let mut der = [0u8; DER_MAX];
    let n = unhex(hex, &mut der).ok_or("bad signature file")?;
    let mut h = sha256::Sha256::new();
    for part in [domain, b"alg=p256\nkeyid=", keyid.as_bytes(), b"\n", efi] {
        h.update(part);
    }
    let digest = h.finish().map_err(|_| "too long")?;
    match ecdsa::verify_digest(ecdsa::Curve::P256, point, &digest, &der[..n]) {
        Ok(()) if low_s(&der[..n]) => Ok(()),
        Err(Error::Mismatch) => Err("bad signature"),
        Err(Error::InvalidKey) => Err("bad key"),
        _ => Err("bad signature file"),
    }
}
