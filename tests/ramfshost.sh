#!/usr/bin/env bash
# RAMFS HOST TEST: ramfs file data (kernel/fs/ramfs_data.rs – chunks with holes, the same file
# ramfs.rs includes) compiled for this computer with tests/ramfshost.rs – before QEMU, in seconds.
# 1/4–3/4: the real file against a plain Vec model (chunk edges, 20000 random operations with a
# fixed seed, storage).  4/4: three broken copies must each fail – stale bytes coming back after
# a truncate, a hole read without zeros, a grow that fills the gap with zeros (storage) – a part
# that lets one through no longer checks what it says.
#
#   tests/ramfshost.sh        (tests/test.sh runs it)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
command -v rustc >/dev/null 2>&1 || { echo "[RAMFS HOST TEST] FAIL rustc not found"; exit 1; }
OUT="$ROOT/build/ramfshost"
SRC="$ROOT/kernel/fs/ramfs_data.rs"
mkdir -p "$OUT"

RAMFS_DATA="$SRC" rustc --edition=2024 -C overflow-checks=on -C opt-level=2 -o "$OUT/ramfshost" tests/ramfshost.rs
ok=1
"$OUT/ramfshost" || ok=0

# Broken copies, one change each: the change must really be made (a pattern that no longer
# matches would leave the copy correct – a failure of this test, not a pass), and the copy must
# fail at least one part.
caught=0
broken() {
  local name="$1" from="$2" to="$3"
  local mut="$OUT/ramfs_data_$name.rs"
  cp "$SRC" "$mut"
  if ! grep -qF -- "$from" "$mut"; then
    echo "[RAMFS HOST TEST] 4/4 broken copy '$name' could not be made: pattern not found in ramfs_data.rs - FAIL"
    ok=0
    return
  fi
  python3 - "$mut" "$from" "$to" <<'PY'
import sys
p, a, b = sys.argv[1:4]
s = open(p).read()
open(p, "w").write(s.replace(a, b, 1))
PY
  RAMFS_DATA="$mut" rustc --edition=2024 -C overflow-checks=on -C opt-level=2 -o "$OUT/ramfshost-$name" tests/ramfshost.rs
  if "$OUT/ramfshost-$name" > "$OUT/$name.log" 2>&1; then
    echo "[RAMFS HOST TEST] 4/4 broken copy '$name' passed every check - FAIL"
    ok=0
  else
    caught=$((caught + 1))
  fi
}
broken stale "last.truncate(new_len - (keep - 1) * CHUNK);" "let _ = last;"
broken nozero "buf[done + stored..done + k].fill(0);" ""
broken fill "self.chunks.resize_with(n, alloc::vec::Vec::new);" "self.chunks.resize_with(n, || alloc::vec![0u8; CHUNK]);"
if [ "$caught" = 3 ]; then
  echo "[RAMFS HOST TEST] 4/4 broken copies (stale bytes after a truncate, a hole read without zeros, a grow that fills the gap) each caught PASS"
else
  ok=0
fi
[ "$ok" = 1 ]
