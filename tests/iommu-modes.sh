#!/usr/bin/env bash
# The DESO_IOMMU modes that tests/test.sh (always mode auto with an IOMMU) never sees:
#
#   tests/iommu-modes.sh            (TCG; ACCEL=kvm tests/iommu-modes.sh – faster)
#
# Two self-test builds, three short QEMU starts, each running only IOMMU MODES TEST:
#   require-absent  DESO_IOMMU=require, QEMU without amd-iommu      -> "DMA denied"
#   require-failed  DESO_IOMMU=require, amd-iommu, enabling made to fail at startup (test hook)
#                                                                   -> "failed", "DMA denied"
#   off             DESO_IOMMU=off, amd-iommu present but never touched -> "DMA unprotected"
# In every case edu (00:06.0) is claimed without a domain: mode require must refuse its DMA
# buffer (ERROR_ACCESS_DENIED – never the unprotected path), mode off must give a working one;
# /bin/dmatest runs through the syscalls and the device comes back.
# Logs: logs/iommu-mode-CASE.log (QEMU) and logs/iommu-modes.out (the builds).
# Ends with a self-test build in mode auto in build/ (as tests/test.sh leaves it).
# Exit code: 0 all three PASS, 1 a case failed (or a build failed), 3 QEMU / OVMF missing.
set -uo pipefail

T="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$T")"
cd "$ROOT"
mkdir -p logs
. "$T/iommu/qemu-phase.sh"
OUT=logs/iommu-modes.out
: > "$OUT"

declare -A LINE=(
  [require-absent]="[IOMMU] absent - DMA of services is NOT isolated (mode require)"
  [require-failed]="switched off again, DMA of services is NOT isolated (mode require)"
  [off]="[IOMMU] disabled by build (DESO_IOMMU=off) - DMA of services is NOT isolated"
)
FAILED=0
PASSED=0
for build in require off; do
  echo "self-test build with DESO_IOMMU=$build..."
  if ! DESO_IOMMU="$build" ./build.sh --selftest >> "$OUT" 2>&1; then
    tail -n 20 "$OUT"
    echo "FAIL - DESO_IOMMU=$build ./build.sh --selftest"
    FAILED=1
    continue
  fi
  if [ "$build" = require ]; then cases="require-absent require-failed"; else cases="off"; fi
  for c in $cases; do
    with=1
    [ "$c" = require-absent ] && with=0
    echo "case $c ($ACCEL, amd-iommu: $([ $with = 1 ] && echo yes || echo no))..."
    LOG="logs/iommu-mode-$c.log"
    run_phase "$c" "$LOG" "$with"
    CODE=$?
    if [ "$CODE" = 33 ] && grep -aqF "${LINE[$c]}" "$LOG" && grep -aq "^\[IOMMU MODES TEST\] 3/3 .* PASS" "$LOG"; then
      echo "case $c: PASS"
      PASSED=$((PASSED + 1))
    else
      grep -a -E "\[IOMMU( MODES TEST)?\]|FAIL|panic|PANIC" "$LOG" | head -n 20
      [ "$CODE" = 124 ] && echo "(time-out after ${TIMEOUT} s)"
      echo "FAIL - case $c (QEMU code $CODE, log $LOG)"
      FAILED=1
    fi
  done
done
echo "self-test build in mode auto..."
if ! env -u DESO_IOMMU ./build.sh --selftest >> "$OUT" 2>&1; then
  tail -n 20 "$OUT"
  echo "FAIL - ./build.sh --selftest (mode auto)"
  exit 1
fi
if [ "$FAILED" = 0 ] && [ "$PASSED" = 3 ]; then
  echo "PASS - 3/3 IOMMU modes (require without an IOMMU, require after a failed enabling, off)"
  exit 0
fi
echo "FAIL - $PASSED/3 IOMMU modes passed (logs/iommu-mode-*.log)"
exit 1
