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
// The keys (the form of /etc/desopkg/keys): `DESOPKG-KEYS 1`, `key=<key id>|p256|<130 hex>`, `end`.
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
/// The longest DER signature on P-256.
const DER_MAX: usize = 72;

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
    let id_ok = !keyid.is_empty() && keyid.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-');
    (id_ok && end == "end\n").then_some((keyid, hex))
}

/// The point of the P-256 key `keyid` in a key file.
fn key(keys: &[u8], keyid: &str) -> Option<[u8; POINT]> {
    let t = core::str::from_utf8(keys).ok()?.strip_prefix("DESOPKG-KEYS 1\n")?;
    let hex = t.lines().find_map(|l| l.strip_prefix("key=")?.strip_prefix(keyid)?.strip_prefix("|p256|"))?;
    let mut p = [0u8; POINT];
    (unhex(hex, &mut p) == Some(POINT)).then_some(p)
}

/// Is `sig` a good signature of the slot file `efi` by one of `keys`?  Err = why not.
pub fn verify(efi: &[u8], sig: &[u8], keys: &[u8]) -> Result<(), &'static str> {
    let (keyid, hex) = parse(sig).ok_or("bad signature file")?;
    let point = key(keys, keyid).ok_or("unknown key")?;
    let mut der = [0u8; DER_MAX];
    let n = unhex(hex, &mut der).ok_or("bad signature file")?;
    let mut h = sha256::Sha256::new();
    for part in [DOMAIN, b"alg=p256\nkeyid=", keyid.as_bytes(), b"\n", efi] {
        h.update(part);
    }
    let digest = h.finish().map_err(|_| "too long")?;
    match ecdsa::verify_digest(ecdsa::Curve::P256, &point, &digest, &der[..n]) {
        Ok(()) => Ok(()),
        Err(Error::Mismatch) => Err("bad signature"),
        Err(Error::InvalidKey) => Err("bad key"),
        Err(_) => Err("bad signature file"),
    }
}
