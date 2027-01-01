#!/usr/bin/env bash
# The rules of the kernel heap gate must be caught by MEM TEST when switched off:
#
#   tests/mem-mutants.sh            (TCG; ACCEL=kvm tests/mem-mutants.sh – faster)
#   tests/mem-mutants.sh holdwait   (only the mutants named)
#
# First a control start (no mutant) – MEM TEST alone must PASS, or the mutants prove nothing.
# Then for each mutant (DESO_MEM_MUTANT, build.sh – the kernel gets it) a self-test build and one
# short QEMU start with fw_cfg opt/deso/phase = "mem" (only MEM TEST); it must FAIL, with the
# expected line:
#   noadmit        the gate lets every call through            -> MEM TEST 2/6 (gated calls not refused)
#   noreserve      the check forgets what is already promised  -> MEM TEST 4/6 (a grant above the line)
#   leakreserve    a killed call's ticket is never given back  -> MEM TEST 5/6 (still promised)
#   doublerelease  a killed call's ticket is given back twice  -> MEM TEST 5/6 (underflow)
#   ungated        the kernel treats write as `none`           -> MEM TEST 2/6 (write not refused)
#   smallquota     the kernel's quota of write is 16 KiB       -> MEM TEST 3/6 (control C: over quota)
#   sleepheld      wait holds 4 KiB while it sleeps            -> MEM TEST 3/6 (bounded off the CPU)
#   bigbounded     the kernel's quota of close is 1 MiB        -> MEM TEST 3/6 (the table's bounded sum)
#   holdwait       a waiting call keeps its ticket             -> MEM TEST 5/6 (promised while 1000 wait)
# and the large-block area (memory/large.rs; LARGE TEST runs first in the same start):
#   nolargepath      large blocks still from the heap            -> LARGE TEST 1/11 (8 MiB not from the area)
#   leaklarge        frames not handed back                      -> LARGE TEST 2/11 (frames not back)
#   noflush          no shootdown when a block is freed          -> LARGE TEST 4/11 (no shootdown answered)
#   freebeforeflush  frames back before the shootdown            -> LARGE TEST 4/11 (frames before the shootdown)
#   noguard          no guard pages                              -> LARGE TEST 3/11 (guard pages)
#   doublecount      a free counts the budget off twice          -> LARGE TEST 2/11 (the budget not back)
#   flushlocked      the shootdown with the area lock held       -> LARGE TEST 4/11 (with the area lock held)
#   noalign          alignment above 4 KiB ignored               -> LARGE TEST 8/11 (align 2097152)
#   norollback       a failed mapping not rolled back            -> LARGE TEST 6/11 (not rolled back)
#   budgetskip       the area's blocks outside the one budget    -> MEM TEST 6/6 (budget ≠ heap + large)
# Logs: logs/mem-mutant-NAME.log (QEMU) and logs/mem-mutants.out (the builds).  A mutant not caught
# (a time-out included), or a failed control start, also keeps logs/mem-mutant-NAME-FAIL-DATE-TIME.log,
# which the next run does not overwrite.
# Ends with a self-test build without a mutant in build/ (as tests/test.sh leaves it).
# Exit code: 0 every mutant caught, 1 one was not caught (or a build / the control failed).
set -uo pipefail

T="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$T")"
cd "$ROOT"
mkdir -p logs
OUT=logs/mem-mutants.out
: > "$OUT"

ACCEL="${ACCEL:-tcg}"
SMP="${SMP:-4}"
TIMEOUT="${TIMEOUT:-600}"
case "$ACCEL" in
  kvm)
    [ -w /dev/kvm ] || { echo "ACCEL=kvm: no access to /dev/kvm (sudo usermod -aG kvm $USER, then log out)"; exit 3; }
    ACCEL_ARGS=(-accel kvm,kernel-irqchip=split -cpu host) ;;
  tcg) ACCEL_ARGS=(-accel tcg,thread=multi -cpu max) ;;
  *) echo "ACCEL: tcg or kvm (got: $ACCEL)"; exit 3 ;;
esac
OVMF_CODE="/usr/share/OVMF/OVMF_CODE_4M.fd"
[ -f "$OVMF_CODE" ] || OVMF_CODE="/usr/share/OVMF/OVMF_CODE.fd"
[ -f "$OVMF_CODE" ] || { echo "OVMF not found (sudo apt install ovmf)"; exit 3; }
. "$T/iommu/device.sh"

# tests/test.sh (or QEMU from run-qemu.sh) still running?  It holds host port 58082, and this
# script rebuilds build/ under it.
if ! python3 -c 'import socket; s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.bind(("127.0.0.1", 58082))' 2>/dev/null; then
  echo "ERROR: another test or QEMU is already running (host port 58082 is busy)."
  echo "Wait for it to finish, or stop it: pkill qemu-system-x86"
  exit 3
fi

# run_mem LOG – one start with only MEM TEST; QEMU's exit code (33 PASS, 35 FAIL, 124 time-out).
# The same fixed slots as tests/test.sh (amd-iommu first, e1000e 00:03.0, xhci 00:07.0 with the boot
# stick, edu 00:06.0, HD Audio 00:0a.0).
run_mem() {
  local args=(qemu-system-x86_64 -machine q35 -m 512M -smp "$SMP" "${ACCEL_ARGS[@]}"
    -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE"
    -device "$IOMMU_DEV"
    -netdev user,id=net0 -device e1000e,netdev=net0,addr=03
    -device qemu-xhci,id=xhci,addr=07
    -drive if=none,id=usbboot,format=raw,file=fat:"$ROOT/build",readonly=on
    -device usb-storage,bus=xhci.0,port=1,drive=usbboot,bootindex=0
    -device edu,addr=06
    -audiodev none,id=snd0
    -device intel-hda,addr=0a,msi=on -device hda-output,audiodev=snd0
    -device isa-debug-exit,iobase=0xf4,iosize=0x04
    -fw_cfg name=opt/deso/autotest,string=1
    -fw_cfg name=opt/deso/phase,string=mem
    -serial stdio -display none -no-reboot)
  rm -f "$ROOT/build/NvVars"
  timeout "$TIMEOUT" "${args[@]}" < /dev/null > "$1" 2>&1
}

declare -A WANT=(
  [noadmit]="[MEM TEST] FAIL: gated calls at the full heap"
  [noreserve]="[MEM TEST] FAIL: many writers at the gate: a grant put"
  [leakreserve]="were killed"
  [doublerelease]="was given back twice"
  [ungated]="[MEM TEST] FAIL: gated calls at the full heap: gated calls not refused"
  [smallquota]="[MEM] over quota: SYS_write"
  [sleepheld]="[MEM] bounded held off the CPU: SYS_wait"
  [bigbounded]="[MEM TEST] FAIL: bounded calls at the full heap, the table, control C: the heap table"
  [holdwait]="promised while"
  [nolargepath]="[LARGE TEST] FAIL: 1/11 8 MiB: at"
  [leaklarge]="[LARGE TEST] FAIL: 2/11 frames not back"
  [noflush]="answered no shootdown when it was freed"
  [freebeforeflush]="[LARGE TEST] FAIL: 4/11 frames handed back before the shootdown: "
  [noguard]="[LARGE TEST] FAIL: 3/11 guard pages"
  [doublecount]="[LARGE TEST] FAIL: 2/11 the budget not back"
  [flushlocked]="shootdowns with the area lock held: 1"
  [noalign]="align 2097152: at"
  [norollback]="[LARGE TEST] FAIL: 6/11 not rolled back"
  [budgetskip]="all blocks held: budget "
)
ALL="noadmit noreserve leakreserve doublerelease ungated smallquota sleepheld bigbounded holdwait nolargepath leaklarge noflush freebeforeflush noguard doublecount flushlocked noalign norollback budgetskip"
MUTANTS="${*:-$ALL}"
for m in $MUTANTS; do
  [ -n "${WANT[$m]:-}" ] || { echo "unknown mutant: $m ($ALL)"; exit 1; }
done
TOTAL=$(echo $MUTANTS | wc -w)

echo "control: self-test build without a mutant, MEM TEST alone ($ACCEL)..."
if ! env -u DESO_MEM_MUTANT ./build.sh --selftest >> "$OUT" 2>&1; then
  tail -n 20 "$OUT"
  echo "FAIL - ./build.sh --selftest without a mutant"
  exit 1
fi
run_mem logs/mem-mutant-none.log
CODE=$?
if [ "$CODE" != 33 ] || [ "$(grep -ac "^\[MEM TEST\] [0-9]/6 .* PASS" logs/mem-mutant-none.log)" != 6 ] || [ "$(grep -ac "^\[LARGE TEST\] [0-9]*/11 .* PASS" logs/mem-mutant-none.log)" != 11 ]; then
  grep -a -E "\[(MEM|LARGE) TEST\]|\[MEM\] (over|none|bounded|kernel task|interrupts|a gated)|FAIL|panic|PANIC" logs/mem-mutant-none.log | head -n 20 | cut -c1-300
  echo "FAIL - the control start without a mutant did not pass (QEMU code $CODE, logs/mem-mutant-none.log)"
  keep="logs/mem-mutant-none-FAIL-$(date +%Y%m%d-%H%M%S).log"
  cp logs/mem-mutant-none.log "$keep" && echo "kept: $keep"
  exit 1
fi
echo "control: LARGE TEST 11/11 and MEM TEST 6/6 PASS"

FAILED=0
CAUGHT=0
# The progress line (tests/progress.sh) – only for the eyes: missing or broken, the mutants run the same.
if ! . "$T/progress.sh" 2> /dev/null; then
  progress_start() { :; }; progress_stop() { :; }; progress_save() { :; }
fi
progress_init mem-mutants 2> /dev/null || PROGRESS_ON=0
trap 'declare -F progress_stop > /dev/null && progress_stop' EXIT
PROGRESS_N=$(echo $MUTANTS | wc -w)
PROGRESS_K=0
for m in $MUTANTS; do
  echo "mutant $m: building..."
  PROGRESS_K=$((PROGRESS_K + 1))
  progress_start "mutant $PROGRESS_K/$PROGRESS_N $m" "$m" ""
  if ! DESO_MEM_MUTANT="$m" ./build.sh --selftest >> "$OUT" 2>&1; then
    progress_stop
    tail -n 20 "$OUT"
    echo "FAIL - ./build.sh --selftest with the mutant $m"
    FAILED=1
    continue
  fi
  LOG="logs/mem-mutant-$m.log"
  run_mem "$LOG"
  CODE=$?
  progress_stop
  line="$(grep -aF -m1 "${WANT[$m]}" "$LOG" | tr -d '\r' | cut -c1-220)"
  if [ "$CODE" != 33 ] && grep -aEq "^\[(MEM|LARGE) TEST\] FAIL" "$LOG" && [ -n "$line" ]; then
    echo "mutant $m: caught - $line"
    CAUGHT=$((CAUGHT + 1))
  else
    grep -a -E "\[(MEM|LARGE) TEST\]|FAIL|panic|PANIC" "$LOG" | head -n 8 | cut -c1-300
    echo "FAIL - mutant $m not caught (QEMU code $CODE, no \"${WANT[$m]}\" in $LOG)"
    keep="logs/mem-mutant-$m-FAIL-$(date +%Y%m%d-%H%M%S).log"
    cp "$LOG" "$keep" && echo "kept: $keep"
    FAILED=1
  fi
done
echo "self-test build without a mutant..."
if ! env -u DESO_MEM_MUTANT ./build.sh --selftest >> "$OUT" 2>&1; then
  tail -n 20 "$OUT"
  echo "FAIL - ./build.sh --selftest without a mutant"
  exit 1
fi
if [ "$FAILED" = 0 ] && [ "$CAUGHT" = "$TOTAL" ]; then
  progress_save
  echo "PASS - $CAUGHT/$TOTAL mutants caught"
  exit 0
fi
echo "FAIL - $CAUGHT/$TOTAL mutants caught (logs/mem-mutant-*.log)"
exit 1
