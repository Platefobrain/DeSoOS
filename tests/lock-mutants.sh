#!/usr/bin/env bash
# The holder watch of the spinlocks must be caught by LOCK TEST when it can no longer say "stopped":
#
#   tests/lock-mutants.sh            (ACCEL=tcg by default, ACCEL=kvm too)
#
# First a control: tests/test.sh in loop mode, LOCK TEST 3 rounds (LOOP=lock:3), no mutant – it must
# PASS, or the mutant proves nothing.  Then the mutant (DESO_LOCK_MUTANT, build.sh – the kernel gets
# it) with LOOP=lock:1; it must FAIL with a [LOCK TEST] FAIL line:
#   lockstopnever   the watch judges every holder that has not changed as "ran" -> LOCK TEST 7/7 (a
#                   writer with interrupts off / a writer that stopped after working: "last verdict
#                   ran", mode 4 after its 3 s)
# Logs: logs/lock-mutant-NAME.log (a copy of logs/test.log) and logs/lock-mutants.out (tests/test.sh's
# output).  Ends with a self-test build without a mutant in build/ (as tests/test.sh leaves it).
# Exit code: 0 the mutant caught, 1 not caught (or the control failed), 3 setup.
set -uo pipefail

T="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$T")"
cd "$ROOT"
mkdir -p logs
OUT=logs/lock-mutants.out
: > "$OUT"

declare -A WANT=(
  [lockstopnever]="[LOCK TEST] FAIL:"
)
ALL="lockstopnever"
MUTANTS="${*:-$ALL}"
for m in $MUTANTS; do
  [ -n "${WANT[$m]:-}" ] || { echo "unknown mutant: $m ($ALL)"; exit 1; }
done
TOTAL=$(echo $MUTANTS | wc -w)

echo "control: LOCK TEST 3 rounds without a mutant (${ACCEL:-tcg})..."
env -u DESO_LOCK_MUTANT LOOP=lock:3 NO_PROGRESS=1 "$T/test.sh" >> "$OUT" 2>&1
CODE=$?
cp logs/test.log logs/lock-mutant-none.log 2> /dev/null
if [ "$CODE" != 0 ]; then
  grep -a -E "\[LOCK TEST\]|\[RESULT-LOOP\]|FAIL|panic|PANIC" logs/lock-mutant-none.log | head -n 20 | cut -c1-300
  echo "FAIL - the control without a mutant did not pass (tests/test.sh code $CODE, logs/lock-mutant-none.log)"
  exit 1
fi
echo "control: PASS - $(grep -a "^\[RESULT-LOOP\]" logs/lock-mutant-none.log | tr -d '\r' | tail -n 1 | cut -c1-200)"

FAILED=0
CAUGHT=0
for m in $MUTANTS; do
  echo "mutant $m: building and running LOCK TEST..."
  DESO_LOCK_MUTANT="$m" LOOP=lock:1 NO_PROGRESS=1 "$T/test.sh" >> "$OUT" 2>&1
  CODE=$?
  LOG="logs/lock-mutant-$m.log"
  cp logs/test.log "$LOG" 2> /dev/null
  line="$(grep -aF -m1 "${WANT[$m]}" "$LOG" | tr -d '\r' | cut -c1-220)"
  if [ "$CODE" != 0 ] && [ -n "$line" ]; then
    echo "mutant $m: caught - $line"
    CAUGHT=$((CAUGHT + 1))
  else
    grep -a -E "\[LOCK TEST\]|FAIL|panic|PANIC" "$LOG" | head -n 8 | cut -c1-300
    echo "FAIL - mutant $m not caught (tests/test.sh code $CODE, no \"${WANT[$m]}\" in $LOG)"
    FAILED=1
  fi
done
echo "self-test build without a mutant..."
if ! env -u DESO_LOCK_MUTANT ./build.sh --selftest >> "$OUT" 2>&1; then
  tail -n 20 "$OUT"
  echo "FAIL - ./build.sh --selftest without a mutant"
  exit 1
fi
if [ "$FAILED" = 0 ] && [ "$CAUGHT" = "$TOTAL" ]; then
  echo "PASS - $CAUGHT/$TOTAL mutants caught"
  exit 0
fi
echo "FAIL - $CAUGHT/$TOTAL mutants caught (logs/lock-mutant-*.log)"
exit 1
