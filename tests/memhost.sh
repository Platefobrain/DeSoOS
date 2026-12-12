#!/usr/bin/env bash
# MEM HOST TEST: the kernel heap measurement's arithmetic (kernel/memory/heapacct_math.rs – the same
# file the kernel includes) compiled for this computer with tests/memhost.rs – before QEMU, in seconds.
# 1/6–5/6: the real file at its edges (5/6 also a model of the heap reservation, every interleaving
# of 3 tasks, the reads of `used` and of the CPU lists as separate steps – memhost.rs says how).  6/6: a broken copy (wrapping additions, an i64 margin, a
# counter that wraps, a LIVE that goes below zero, a row need that does not take the call's) must FAIL in all 5 parts – a part that lets it
# through no longer checks what it says.
# The QEMU half is ALLOC TEST 6/6.
#
#   tests/memhost.sh        (tests/test.sh runs it)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
command -v rustc >/dev/null 2>&1 || { echo "[MEM HOST TEST] FAIL rustc not found"; exit 1; }
OUT="$ROOT/build/memhost"
SRC="$ROOT/kernel/memory/heapacct_math.rs"
mkdir -p "$OUT"

HEAPACCT_MATH="$SRC" rustc --edition=2024 -C overflow-checks=on -C opt-level=1 -o "$OUT/memhost" tests/memhost.rs
ok=1
"$OUT/memhost" || ok=0

# The broken copy: every change must really be made (a pattern that no longer matches would leave
# the copy correct – that is a failure of this test, not a pass).
MUT="$OUT/heapacct_math_broken.rs"
cp "$SRC" "$MUT"
broken=0
mutate() {
  if grep -qF -- "$1" "$MUT"; then
    python3 - "$MUT" "$1" "$2" <<'PY'
import sys
p, a, b = sys.argv[1:4]
s = open(p).read()
open(p, "w").write(s.replace(a, b, 1))
PY
    broken=$((broken + 1))
  else
    echo "[MEM HOST TEST] 6/6 the broken copy could not be made: '$1' not found in heapacct_math.rs - FAIL"
    ok=0
  fi
}
mutate "match a.checked_add(b) {" "match Some(a.wrapping_add(b)) {"
mutate "(heap_max as i128 - peak_live as i128 - reserve as i128) / 1024" "(heap_max.wrapping_sub(peak_live).wrapping_sub(reserve) as i64 / 1024) as i128"
mutate "c.store(c.load(Relaxed).saturating_add(1), Relaxed);" "c.store(c.load(Relaxed).wrapping_add(1), Relaxed);"
mutate "live.checked_sub(size)" "Some(live.wrapping_sub(size))"
mutate "row_need.max(call_need(clean_held, rise))" "row_need.min(call_need(clean_held, rise))"
if [ "$broken" = 5 ]; then
  HEAPACCT_MATH="$MUT" rustc --edition=2024 -C overflow-checks=on -C opt-level=1 -o "$OUT/memhost-broken" tests/memhost.rs
  if "$OUT/memhost-broken" > "$OUT/broken.log" 2>&1; then
    echo "[MEM HOST TEST] 6/6 the broken copy passed every check - FAIL"
    ok=0
  else
    caught=$(grep -c " FAIL$" "$OUT/broken.log" || true)
    if [ "$caught" = 5 ]; then
      echo "[MEM HOST TEST] 6/6 a broken copy (wrapping add, i64 margin, wrapping counter, LIVE below zero, a need that ignores the call) caught by all 5 checks PASS"
    else
      echo "[MEM HOST TEST] 6/6 the broken copy caught by only ${caught} of 5 checks - FAIL"
      grep -a " PASS$" "$OUT/broken.log" || true
      ok=0
    fi
  fi
fi
[ "$ok" = 1 ]
