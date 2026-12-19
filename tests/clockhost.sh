#!/usr/bin/env bash
# CLOCK HOST TEST: the kernel's tick arithmetic and the seqlock of the clock comparison
# (kernel/time/clockseq.rs – the same file the kernel includes) on this computer, before QEMU.
# 1/4–2/4 the arithmetic (a 64-bit and a 32-bit HPET), 3/4 the seqlock under loom (interleavings
# and memory orderings), 4/4 four broken copies of the seqlock, made here from the same
# file, which loom must catch – a copy that passes means the model no longer checks what it says.
# A tests/clockhost project of its own (its own Cargo.lock, like tests/nts-server); the first build
# downloads loom from crates.io.  The QEMU half is LOCK TEST 9/9 (CLOCK TEST).
#
#   tests/clockhost.sh                    (tests/test.sh runs it; loom: at most 3 preemptions)
#   CLOCKHOST_FULL=1 tests/clockhost.sh   (loom: every interleaving, about 10 million executions, minutes)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
command -v cargo >/dev/null 2>&1 || { echo "[CLOCK HOST TEST] FAIL cargo not found"; exit 1; }
SRC="$ROOT/kernel/time/clockseq.rs"
GEN="$ROOT/build/clockhost/gen"
mkdir -p "$GEN"
ok=1

cp "$SRC" "$GEN/real.rs"
# broken NAME FROM TO [all] – a copy with one change; a pattern that no longer matches leaves the
# copy correct, which is a failure of this test, not a pass.
broken() {
  local out="$GEN/broken_$1.rs"
  if ! python3 - "$SRC" "$out" "$2" "$3" "${4:-}" <<'PY'
import sys
src, out, a, b, every = sys.argv[1:6]
s = open(src).read()
if a not in s:
    open(out, "w").write(s)
    sys.exit(1)
open(out, "w").write(s.replace(a, b) if every else s.replace(a, b, 1))
PY
  then
    echo "[CLOCK HOST TEST] 4/4 the broken copy $1 could not be made: '$2' not found in clockseq.rs - FAIL"
    ok=0
  fi
}
broken a "        let s2 = self.seq.load(SeqCst);" "        let s2 = s1;"
broken b "        if s1 & 1 != 0 {" "        if false {"
broken c "SeqCst)" "Relaxed)" all
broken d $'        self.store_fields(&v);\n        self.seq.fetch_add(1, SeqCst);' $'        self.seq.fetch_add(1, SeqCst);\n        self.store_fields(&v);'

if ! CLOCKHOST_GEN="$GEN" cargo build --release --quiet --manifest-path tests/clockhost/Cargo.toml; then
  echo "[CLOCK HOST TEST] FAIL tests/clockhost did not build (needs cargo and, the first time, crates.io)"
  exit 1
fi
tests/clockhost/target/release/clockhost || ok=0
[ "$ok" = 1 ]
