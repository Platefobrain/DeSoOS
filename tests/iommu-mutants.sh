#!/usr/bin/env bash
# The rules of the DMA isolation must be caught by their tests when switched off:
#
#   tests/iommu-mutants.sh          (TCG; ACCEL=kvm tests/iommu-mutants.sh – faster)
#
# First a control start (no mutant) – IOMMU TEST alone must PASS, or the mutants prove nothing.
# Then for each mutant (DESO_IOMMU_MUTANT, build.sh) a self-test build and one short QEMU start;
# it must FAIL, and with the expected line:
#   noattach         dev_claim does not switch the entry to the domain   -> IOMMU TEST 5
#   noinval          the stop sends no invalidation (only COMPLETION_WAIT) -> IOMMU TEST 6
#   freefirst        the buffers go back before the domain is blocked    -> IOMMU TEST 5
#   noquarantine     an unconfirmed stop frees everything anyway         -> IOMMU TEST 11
#   nodomaininval    the stop skips INVALIDATE_IOMMU_PAGES of the domain -> IOMMU TEST 6
#   requirefallback  mode require falls back to unprotected DMA          -> IOMMU MODES TEST
#                    (DESO_IOMMU=require, enabling made to fail – case require-failed)
#   unitsplain       the units' lock a plain SpinLock again (taken with and without the BKL)
#                    -> the BKL rule check: "[LOCK] taken with and without the BKL: 'iommu units'"
#                       (the run fails at its end, spin.rs note_bkl_mix)
#   barefault        a logged fault without its address is taken on every QEMU  -> IOMMU TEST 5
# 6 and 2/5 are checked on what the unit is told (the command log): QEMU's IOMMU does not have
# to show stale translations for the missing invalidation to be caught.
# Logs: logs/iommu-mutant-NAME.log (QEMU) and logs/iommu-mutants.out (the builds).
# Ends with a self-test build without a mutant in build/ (as tests/test.sh leaves it).
# Exit code: 0 every mutant caught, 1 one was not caught (or a build / the control failed).
set -uo pipefail

T="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$T")"
cd "$ROOT"
mkdir -p logs
. "$T/iommu/qemu-phase.sh"
OUT=logs/iommu-mutants.out
: > "$OUT"

declare -A WANT=(
  [noattach]="[IOMMU TEST] FAIL: edu's entry is not a paging-mode-4 domain"
  [noinval]="[IOMMU TEST] FAIL: stop of domain"
  [freefirst]="[IOMMU TEST] FAIL: a DMA buffer was freed while its domain still mapped it"
  [noquarantine]="frames quarantined (expected the buffer and the page tables)"
  [nodomaininval]="[IOMMU TEST] FAIL: stop of domain"
  [requirefallback]="[IOMMU MODES TEST] FAIL: mode require without a working IOMMU: dma_alloc must be ERROR_ACCESS_DENIED"
  [unitsplain]="[LOCK] taken with and without the BKL: 'iommu units'"
  [barefault]="[IOMMU TEST] FAIL: the judge of IO_PAGE_FAULT records"
)
MUTANTS="noattach noinval freefirst noquarantine nodomaininval requirefallback unitsplain barefault"

echo "control: self-test build without a mutant, IOMMU TEST alone ($ACCEL)..."
if ! env -u DESO_IOMMU -u DESO_IOMMU_MUTANT ./build.sh --selftest >> "$OUT" 2>&1; then
  tail -n 20 "$OUT"
  echo "FAIL - ./build.sh --selftest without a mutant"
  exit 1
fi
run_phase only logs/iommu-mutant-none.log 1
CODE=$?
if [ "$CODE" != 33 ] || ! grep -aq "^\[IOMMU TEST\] 13/13 .* PASS" logs/iommu-mutant-none.log; then
  grep -a -E "\[IOMMU TEST\]|FAIL|panic|PANIC" logs/iommu-mutant-none.log | head -n 20
  echo "FAIL - the control start without a mutant did not pass (QEMU code $CODE, logs/iommu-mutant-none.log)"
  exit 1
fi
echo "control: IOMMU TEST 13/13 PASS"

FAILED=0
CAUGHT=0
# The progress line (tests/progress.sh) – only for the eyes: missing or broken, the mutants run the same.
if ! . "$T/progress.sh" 2> /dev/null; then
  progress_start() { :; }; progress_stop() { :; }; progress_save() { :; }
fi
progress_init iommu-mutants 2> /dev/null || PROGRESS_ON=0
trap 'declare -F progress_stop > /dev/null && progress_stop' EXIT
PROGRESS_N=$(echo $MUTANTS | wc -w)
PROGRESS_K=0
for m in $MUTANTS; do
  echo "mutant $m: building..."
  PROGRESS_K=$((PROGRESS_K + 1))
  progress_start "mutant $PROGRESS_K/$PROGRESS_N $m" "$m" ""
  if [ "$m" = requirefallback ]; then mode=require; case=require-failed; else mode=auto; case=only; fi
  if ! DESO_IOMMU="$mode" DESO_IOMMU_MUTANT="$m" ./build.sh --selftest >> "$OUT" 2>&1; then
    progress_stop
    tail -n 20 "$OUT"
    echo "FAIL - ./build.sh --selftest with the mutant $m"
    FAILED=1
    continue
  fi
  LOG="logs/iommu-mutant-$m.log"
  run_phase "$case" "$LOG" 1
  CODE=$?
  progress_stop
  line="$(grep -aF -m1 "${WANT[$m]}" "$LOG" | tr -d '\r')"
  if [ "$CODE" != 33 ] && [ -n "$line" ]; then
    echo "mutant $m: caught - $line"
    CAUGHT=$((CAUGHT + 1))
  else
    grep -a -E "FAIL|panic|PANIC" "$LOG" | head -n 5
    echo "FAIL - mutant $m not caught (QEMU code $CODE, no \"${WANT[$m]}\" in $LOG)"
    FAILED=1
  fi
done
echo "self-test build without a mutant..."
if ! env -u DESO_IOMMU -u DESO_IOMMU_MUTANT ./build.sh --selftest >> "$OUT" 2>&1; then
  tail -n 20 "$OUT"
  echo "FAIL - ./build.sh --selftest without a mutant"
  exit 1
fi
if [ "$FAILED" = 0 ] && [ "$CAUGHT" = 8 ]; then
  progress_save
  echo "PASS - 8/8 mutants caught"
  exit 0
fi
echo "FAIL - $CAUGHT/8 mutants caught (logs/iommu-mutant-*.log)"
exit 1
