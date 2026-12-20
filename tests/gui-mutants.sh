#!/usr/bin/env bash
# The rules of the screen and the window service must be caught by their tests when switched off:
#
#   tests/gui-mutants.sh            (KVM by default – a full run per mutant, about 45 min)
#   tests/gui-mutants.sh nograb     (only the mutants named)
#   ACCEL=tcg tests/gui-mutants.sh
#
# For each mutant (DESO_GUI_MUTANT, build.sh) a self-test build and a full tests/test.sh run;
# the run must FAIL, with the expected line:
#   presentshown  screen_present copies while the console is shown   -> SCREEN TEST 2 (the pixels:
#                 screentest's earlier presents are already on the screen; the answer still says "hidden")
#   nosizecheck   a buffer smaller than the screen is accepted       -> SCREEN TEST 2 (screentest draw)
#   noconsole     the owner's end does not bring the console back    -> SCREEN TEST 4
#   keysall       windowd gives a key to every window                -> GUI TEST, the events at the end
#   noclamp       windowd's cursor may leave the screen              -> GUI TEST 9
#   rwmap         windowd maps a program's buffer writable           -> GUI TEST (no windows: the
#                 handle has no MAP_WRITE, the kernel refuses – the rule holds twice)
#   nograb        a second button goes where the cursor is            -> GUI TEST 4
#   nolost        a key that did not fit is forgotten (no RELEASED)  -> GUI TEST 11
#   nohover       the close cross does not light up under the cursor -> GUI TEST 12
# Logs: logs/gui-mutant-NAME.log (the QEMU log of the first start) and logs/gui-mutant-NAME.out.
# A mutant not caught (a hang included) also keeps logs/gui-mutant-NAME-FAIL-DATE-TIME.log / .out,
# which the next run does not overwrite.
# Ends with a self-test build without a mutant in build/ (as tests/test.sh leaves it).
# Exit code: 0 every mutant caught, 1 one was not caught (or a build failed).
set -uo pipefail

T="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$T")"
cd "$ROOT"
export ACCEL="${ACCEL:-kvm}"
mkdir -p logs

declare -A WANT=(
  [presentshown]="pixels of the pattern on the screen before the test"
  [nosizecheck]="[SCREEN TEST] FAIL: screentest draw: not drawn"
  [noconsole]="[SCREEN TEST] FAIL: the console did not come back when the owner was killed"
  [keysall]="[GUI TEST] FAIL: buttons / keys only to A"
  [noclamp]="[GUI TEST] FAIL: after -5000, -5000"
  [rwmap]="[GUI TEST] FAIL: guitest: no windows"
  [nograb]="[GUI TEST] FAIL: the right press over B moved the focus"
  [nolost]="[GUI TEST] FAIL: keys ["
  [nohover]="[GUI TEST] FAIL: clock's cross under the cursor"
)
MUTANTS="${*:-presentshown nosizecheck noconsole keysall noclamp rwmap nograb nolost nohover}"
for m in $MUTANTS; do
  [ -n "${WANT[$m]:-}" ] || { echo "unknown mutant: $m (presentshown nosizecheck noconsole keysall noclamp rwmap nograb nolost nohover)"; exit 1; }
done
TOTAL=$(echo $MUTANTS | wc -w)
FAILED=0
CAUGHT=0
# The progress line (tests/progress.sh) – only for the eyes: missing or broken, the mutants run the same.
if ! . "$T/progress.sh" 2> /dev/null; then
  progress_start() { :; }; progress_stop() { :; }; progress_save() { :; }
fi
progress_init gui-mutants 2> /dev/null || PROGRESS_ON=0
trap 'declare -F progress_stop > /dev/null && progress_stop' EXIT
PROGRESS_N=$(echo $MUTANTS | wc -w)
PROGRESS_K=0
for m in $MUTANTS; do
  echo "mutant $m: building..."
  if ! DESO_GUI_MUTANT="$m" ./build.sh --selftest > "logs/gui-mutant-$m.out" 2>&1; then
    tail -n 20 "logs/gui-mutant-$m.out"
    echo "FAIL - ./build.sh --selftest with the mutant $m"
    FAILED=1
    continue
  fi
  echo "mutant $m: running tests/test.sh ($ACCEL)..."
  PROGRESS_K=$((PROGRESS_K + 1))
  progress_start "mutant $PROGRESS_K/$PROGRESS_N $m" "$m" ""
  # A caught mutant is a failing tests/test.sh – its own copy of the logs is not needed.
  NO_PROGRESS=1 DESO_KEEP_FAIL_LOGS=0 tests/test.sh --no-build >> "logs/gui-mutant-$m.out" 2>&1
  CODE=$?
  progress_stop
  cp logs/test.log "logs/gui-mutant-$m.log"
  line="$(grep -aF -m1 "${WANT[$m]}" logs/test.log | tr -d '\r')"
  if [ "$CODE" != 0 ] && [ -n "$line" ]; then
    echo "mutant $m: caught - ${line:0:160}"
    CAUGHT=$((CAUGHT + 1))
  else
    grep -a -E "^\[(SCREEN|GUI) TEST\] FAIL" logs/test.log | head -n 3
    echo "FAIL - mutant $m not caught (tests/test.sh code $CODE, no \"${WANT[$m]}\" in the log)"
    keep="logs/gui-mutant-$m-FAIL-$(date +%Y%m%d-%H%M%S)"
    cp "logs/gui-mutant-$m.log" "$keep.log"
    cp "logs/gui-mutant-$m.out" "$keep.out"
    echo "kept: $keep.log, $keep.out"
    FAILED=1
  fi
done
echo "self-test build without a mutant..."
if ! env -u DESO_GUI_MUTANT ./build.sh --selftest > logs/gui-mutant-none.out 2>&1; then
  tail -n 20 logs/gui-mutant-none.out
  echo "FAIL - ./build.sh --selftest without a mutant"
  exit 1
fi
if [ "$FAILED" = 0 ] && [ "$CAUGHT" = "$TOTAL" ]; then
  progress_save
  echo "PASS - $CAUGHT/$TOTAL mutants caught"
  exit 0
fi
echo "FAIL - $CAUGHT/$TOTAL mutants caught (logs/gui-mutant-*.log)"
exit 1
