#!/usr/bin/env bash
# The tick rule of the clock must be caught by CLOCK TEST when the old one comes back:
#
#   tests/clock-mutants.sh            (KVM only – ACCEL=kvm is the default)
#
# First a control start (no mutant) – CLOCK TEST alone must PASS, or the mutant proves nothing.
# Then the mutant (DESO_CLOCK_MUTANT, build.sh – the kernel gets it) in a self-test build and one
# short QEMU start with fw_cfg opt/deso/phase = "clock" (only CLOCK TEST, then [RESULT-CLOCK]); it
# must FAIL with the expected line:
#   clockfloor   the old rule: at least 1 tick per PIT interrupt, a lead of the PIT kept only to
#                −5 ms -> CLOCK TEST FAIL (e after 500 ms with interrupts off on CPU 0 far above 5 ms)
# Caught only on KVM: there the PIT interrupts lost while CPU 0 had interrupts off are delivered
# afterwards, one after another (QEMU's default; ticks pending on a line masked in the I/O APIC are
# dropped instead); TCG does not do that, and the old rule then counts right.
# So no kernel-irqchip=split here, unlike in every other script: with it the PIT is QEMU's, not KVM's.
# Logs: logs/clock-mutant-NAME.log (QEMU) and logs/clock-mutants.out (the builds).  A mutant not
# caught (a time-out included), or a failed control start, also keeps
# logs/clock-mutant-NAME-FAIL-DATE-TIME.log, which the next run does not overwrite.
# Ends with a self-test build without a mutant in build/ (as tests/test.sh leaves it).
# Exit code: 0 the mutant caught, 1 not caught (or a build / the control failed), 3 setup.
set -uo pipefail

T="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$T")"
cd "$ROOT"
mkdir -p logs
OUT=logs/clock-mutants.out
: > "$OUT"

ACCEL="${ACCEL:-kvm}"
SMP="${SMP:-4}"
TIMEOUT="${TIMEOUT:-600}"
case "$ACCEL" in
  kvm)
    [ -w /dev/kvm ] || { echo "ACCEL=kvm: no access to /dev/kvm (sudo usermod -aG kvm $USER, then log out)"; exit 3; }
    ACCEL_ARGS=(-accel kvm -cpu host) ;;
  tcg) echo "ACCEL=tcg: the clockfloor mutant is caught only on KVM (TCG does not deliver lost PIT interrupts later) - run with ACCEL=kvm"; exit 3 ;;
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

# run_clock LOG – one start with only CLOCK TEST; QEMU's exit code (33 PASS, 35 FAIL, 124 time-out).
# The same fixed slots as tests/test.sh (amd-iommu first, e1000e 00:03.0, xhci 00:07.0 with the boot
# stick, edu 00:06.0, HD Audio 00:0a.0).
run_clock() {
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
    -fw_cfg name=opt/deso/phase,string=clock
    -serial stdio -display none -no-reboot)
  rm -f "$ROOT/build/NvVars"
  timeout "$TIMEOUT" "${args[@]}" < /dev/null > "$1" 2>&1
}

declare -A WANT=(
  [clockfloor]="[CLOCK TEST] FAIL:"
)
ALL="clockfloor"
MUTANTS="${*:-$ALL}"
for m in $MUTANTS; do
  [ -n "${WANT[$m]:-}" ] || { echo "unknown mutant: $m ($ALL)"; exit 1; }
done
TOTAL=$(echo $MUTANTS | wc -w)

echo "control: self-test build without a mutant, CLOCK TEST alone ($ACCEL)..."
if ! env -u DESO_CLOCK_MUTANT ./build.sh --selftest >> "$OUT" 2>&1; then
  tail -n 20 "$OUT"
  echo "FAIL - ./build.sh --selftest without a mutant"
  exit 1
fi
run_clock logs/clock-mutant-none.log
CODE=$?
if [ "$CODE" != 33 ] || [ "$(grep -ac "^\[CLOCK TEST\] 1/1 .* PASS" logs/clock-mutant-none.log)" != 1 ]; then
  grep -a -E "\[CLOCK TEST\]|\[RESULT-CLOCK\] (pit_ms|FAIL)|FAIL|panic|PANIC" logs/clock-mutant-none.log | head -n 20 | cut -c1-300
  echo "FAIL - the control start without a mutant did not pass (QEMU code $CODE, logs/clock-mutant-none.log)"
  keep="logs/clock-mutant-none-FAIL-$(date +%Y%m%d-%H%M%S).log"
  cp logs/clock-mutant-none.log "$keep" && echo "kept: $keep"
  exit 1
fi
echo "control: CLOCK TEST 1/1 PASS - $(grep -a "^\[CLOCK TEST\] 1/1" logs/clock-mutant-none.log | tr -d '\r' | cut -c1-200)"

FAILED=0
CAUGHT=0
# The progress line (tests/progress.sh) – only for the eyes: missing or broken, the mutants run the same.
if ! . "$T/progress.sh" 2> /dev/null; then
  progress_start() { :; }; progress_stop() { :; }; progress_save() { :; }
fi
progress_init clock-mutants 2> /dev/null || PROGRESS_ON=0
trap 'declare -F progress_stop > /dev/null && progress_stop' EXIT
PROGRESS_N=$(echo $MUTANTS | wc -w)
PROGRESS_K=0
for m in $MUTANTS; do
  echo "mutant $m: building..."
  PROGRESS_K=$((PROGRESS_K + 1))
  progress_start "mutant $PROGRESS_K/$PROGRESS_N $m" "$m" ""
  if ! DESO_CLOCK_MUTANT="$m" ./build.sh --selftest >> "$OUT" 2>&1; then
    progress_stop
    tail -n 20 "$OUT"
    echo "FAIL - ./build.sh --selftest with the mutant $m"
    FAILED=1
    continue
  fi
  LOG="logs/clock-mutant-$m.log"
  run_clock "$LOG"
  CODE=$?
  progress_stop
  line="$(grep -aF -m1 "${WANT[$m]}" "$LOG" | tr -d '\r' | cut -c1-220)"
  if [ "$CODE" != 33 ] && [ -n "$line" ]; then
    echo "mutant $m: caught - $line"
    CAUGHT=$((CAUGHT + 1))
  else
    grep -a -E "\[CLOCK TEST\]|\[RESULT-CLOCK\] (pit_ms|FAIL)|FAIL|panic|PANIC" "$LOG" | head -n 8 | cut -c1-300
    echo "FAIL - mutant $m not caught (QEMU code $CODE, no \"${WANT[$m]}\" in $LOG)"
    keep="logs/clock-mutant-$m-FAIL-$(date +%Y%m%d-%H%M%S).log"
    cp "$LOG" "$keep" && echo "kept: $keep"
    FAILED=1
  fi
done
echo "self-test build without a mutant..."
if ! env -u DESO_CLOCK_MUTANT ./build.sh --selftest >> "$OUT" 2>&1; then
  tail -n 20 "$OUT"
  echo "FAIL - ./build.sh --selftest without a mutant"
  exit 1
fi
if [ "$FAILED" = 0 ] && [ "$CAUGHT" = "$TOTAL" ]; then
  progress_save
  echo "PASS - $CAUGHT/$TOTAL mutants caught"
  exit 0
fi
echo "FAIL - $CAUGHT/$TOTAL mutants caught (logs/clock-mutant-*.log)"
exit 1
