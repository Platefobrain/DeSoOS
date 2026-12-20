#!/usr/bin/env bash
# CLOCK HOST TEST: the kernel's tick arithmetic and the seqlock of the clock comparison
# (kernel/time/clockseq.rs – the same file the kernel includes) on this computer, before QEMU.
# 1/7–2/7 the arithmetic (a 64-bit and a 32-bit HPET), 3/7 the seqlock under loom (interleavings
# and memory orderings), 4/7 four broken copies of the seqlock, made here from the same
# file, which loom must catch – a copy that passes means the model no longer checks what it says;
# 5/7 the record of a CPU's last spin round (kernel/sched/spinrec.rs, SPIN_REC) under loom, 6/7 the
# protocol it replaced (Release / Acquire + Relaxed) – loom must catch that one; 7/7 the disk claim
# (kernel/block/claimseq.rs) under loom and four broken copies of it made here.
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
    echo "[CLOCK HOST TEST] 4/7 the broken copy $1 could not be made: '$2' not found in clockseq.rs - FAIL"
    ok=0
  fi
}
broken a "        let s2 = self.seq.load(SeqCst);" "        let s2 = s1;"
broken b "        if s1 & 1 != 0 {" "        if false {"
broken c "SeqCst)" "Relaxed)" all
broken d $'        self.store_fields(&v);\n        self.seq.fetch_add(1, SeqCst);' $'        self.seq.fetch_add(1, SeqCst);\n        self.store_fields(&v);'

# The SPIN_REC record (kernel/sched/spinrec.rs): the real one, and the protocol it replaced
# (Release / Acquire on the number, Relaxed fields) made from it – loom must catch that one.
SPINSRC="$ROOT/kernel/sched/spinrec.rs"
cp "$SPINSRC" "$GEN/spinrec_real.rs"
if ! python3 - "$SPINSRC" "$GEN/spinrec_old.rs" <<'PY'
import sys
src, out = sys.argv[1:3]
s = open(src).read()
for a, b in [("fetch_add(1, SeqCst); // open", "fetch_add(1, Release); // open"),
             ("fetch_add(1, SeqCst); // close", "fetch_add(1, Release); // close"),
             ("f.store(x, SeqCst)", "f.store(x, Relaxed)"),
             ("let s0 = self.seq.load(SeqCst)", "let s0 = self.seq.load(Acquire)"),
             ("self.f[i].load(SeqCst)", "self.f[i].load(Relaxed)"),
             ("let s1 = self.seq.load(SeqCst)", "let s1 = self.seq.load(Acquire)")]:
    if a not in s:
        open(out, "w").write(open(src).read())
        sys.exit(1)
    s = s.replace(a, b)
open(out, "w").write(s)
PY
then
  echo "[CLOCK HOST TEST] 6/7 the old SPIN_REC protocol could not be made from spinrec.rs - FAIL"
  ok=0
fi

# The disk claim (kernel/block/claimseq.rs) and four broken copies of it.
CLAIMSRC="$ROOT/kernel/block/claimseq.rs"
cp "$CLAIMSRC" "$GEN/claimseq_real.rs"
claimbroken() {
  if ! python3 - "$CLAIMSRC" "$GEN/claimseq_$1.rs" "$2" "$3" <<'PY'
import sys
src, out, a, b = sys.argv[1:5]
s = open(src).read()
if a not in s:
    open(out, "w").write(s)
    sys.exit(1)
open(out, "w").write(s.replace(a, b, 1))
PY
  then
    echo "[CLOCK HOST TEST] 7/7 the broken copy $1 could not be made: '$2' not found in claimseq.rs - FAIL"
    ok=0
  fi
}
claimbroken a $'    let g = lock();\n    if write_allowed(claim, owner) {' $'    let allowed = write_allowed(claim, owner);\n    let g = lock();\n    if allowed {'
claimbroken b $'    mounted.fetch_add(1, SeqCst);\n    if claim.fetch_add(0, SeqCst) != 0 {\n        mounted.fetch_sub(1, SeqCst);\n        return false;\n    }' $'    if claim.fetch_add(0, SeqCst) != 0 {\n        return false;\n    }\n    mounted.fetch_add(1, SeqCst);'
claimbroken c $'    if mounted.fetch_add(0, SeqCst) != 0 {' $'    if false && mounted.fetch_add(0, SeqCst) != 0 {'
claimbroken d $'    c == 0 || (owner != 0 && c == owner)' $'    true || c == 0 || (owner != 0 && c == owner)'

if ! CLOCKHOST_GEN="$GEN" cargo build --release --quiet --manifest-path tests/clockhost/Cargo.toml; then
  echo "[CLOCK HOST TEST] FAIL tests/clockhost did not build (needs cargo and, the first time, crates.io)"
  exit 1
fi
tests/clockhost/target/release/clockhost || ok=0
[ "$ok" = 1 ]
