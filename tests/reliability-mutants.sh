#!/usr/bin/env bash
# The reliability rules (v0.84, the supervision of v0.92) must be caught by their tests when
# switched off:
#
#   tests/reliability-mutants.sh            (KVM by default – a full run per mutant, about 40 min)
#   ACCEL=tcg tests/reliability-mutants.sh
#
# For each mutant (DESO_RELIAB_MUTANT, build.sh) a self-test build and a full tests/test.sh run;
# the run must FAIL, and in the expected suite:
#   nolimit     desolib waits for init practically without a limit  -> SERVICES TEST
#   noservices  the reset before a new init skips ending the services -> USB DISK TEST 3/4
#   nocheck     the reset skips its final check of what is left      -> USB DISK TEST 3/4
#   noheartbeat init never sends a heartbeat question (a hung service is never found)
#                                                                     -> SVC TEST (6/7)
#   stoporder   init stops its services in table order, not by role  -> SVC TEST (6/7)
# (stoporder is caught only by the order init writes in its log: with DeSoFS committing every
# operation the effect of a wrong order cannot be observed – the same reason as below.)
# (No mutant for the order "unmount, then usbd": usbd ends on its own when init's channels close,
# before the reset starts, so the order cannot be observed – and with DeSoFS committing every
# operation it changes nothing; docs/ARCHITECTURE.md "init ends".)
# Logs: logs/mutant-NAME.log (the QEMU log of the first start) and logs/mutant-NAME.out.
# Ends with a self-test build without a mutant in build/ (as tests/test.sh leaves it).
# Exit code: 0 every mutant caught, 1 one was not caught (or a build failed).
set -uo pipefail

T="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$T")"
cd "$ROOT"
export ACCEL="${ACCEL:-kvm}"
mkdir -p logs

declare -A WANT=(
  [nolimit]="[SERVICES TEST] FAIL"
  [noservices]="[USB DISK TEST] FAIL: 3/4"
  [nocheck]="[USB DISK TEST] FAIL: 3/4"
  [noheartbeat]="[SVC TEST] FAIL"
  [stoporder]="[SVC TEST] FAIL"
)
FAILED=0
# The progress line (tests/progress.sh) – only for the eyes: missing or broken, the mutants run the same.
if ! . "$T/progress.sh" 2> /dev/null; then
  progress_start() { :; }; progress_stop() { :; }; progress_save() { :; }
fi
progress_init reliability-mutants 2> /dev/null || PROGRESS_ON=0
trap 'declare -F progress_stop > /dev/null && progress_stop' EXIT
PROGRESS_N=$(echo nolimit noservices nocheck noheartbeat stoporder | wc -w)
PROGRESS_K=0
for m in nolimit noservices nocheck noheartbeat stoporder; do
  echo "mutant $m: building..."
  if ! DESO_RELIAB_MUTANT="$m" ./build.sh --selftest > "logs/mutant-$m.out" 2>&1; then
    tail -n 20 "logs/mutant-$m.out"
    echo "FAIL - ./build.sh --selftest with the mutant $m"
    FAILED=1
    continue
  fi
  echo "mutant $m: running tests/test.sh ($ACCEL)..."
  PROGRESS_K=$((PROGRESS_K + 1))
  progress_start "mutant $PROGRESS_K/$PROGRESS_N $m" "$m" ""
  NO_PROGRESS=1 DESO_KEEP_FAIL_LOGS=0 tests/test.sh --no-build >> "logs/mutant-$m.out" 2>&1
  CODE=$?
  progress_stop
  cp logs/test.log "logs/mutant-$m.log"
  line="$(grep -F -m1 "${WANT[$m]}" logs/test.log)"
  if [ "$CODE" != 0 ] && [ -n "$line" ]; then
    echo "mutant $m: caught - $line"
  else
    echo "FAIL - mutant $m not caught (tests/test.sh code $CODE, no \"${WANT[$m]}\" in the log)"
    FAILED=1
  fi
done
echo "self-test build without a mutant..."
if ! env -u DESO_RELIAB_MUTANT ./build.sh --selftest > logs/mutant-none.out 2>&1; then
  tail -n 20 logs/mutant-none.out
  echo "FAIL - ./build.sh --selftest without a mutant"
  exit 1
fi
if [ "$FAILED" = 0 ]; then
  progress_save
  echo "PASS - 5/5 mutants caught"
  exit 0
fi
echo "FAIL - see logs/mutant-*.out"
exit 1
