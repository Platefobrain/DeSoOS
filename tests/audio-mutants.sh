#!/usr/bin/env bash
# The rules of the sound service must be caught by AUDIO TEST when switched off:
#
#   tests/audio-mutants.sh          (TCG; ACCEL=kvm tests/audio-mutants.sh – faster)
#
# First a control start (no mutant) – AUDIO TEST alone must PASS, or the mutants prove nothing.
# Then for each mutant (DESO_AUDIO_MUTANT, build.sh – only audiod gets it) a self-test build and
# one short QEMU start with fw_cfg opt/deso/phase = "audio" (only AUDIO TEST); it must FAIL, and
# with the expected line:
#   nobdlcheck   bdl_check accepts every list        -> audiod's own BDL check fails at start
#   nostop       the stream runs on when its program goes -> "still runs after its program closed"
#   nowrap       the position does not follow the ring's wrap -> tone's frames / DRAINED missing
#   rawvolume    volume 0-100 sent to the amplifier as it is (above 0 dB) -> "volume 100"
#   nocrst       a controller already out of reset is trusted as it is -> the stream the killed
#                audiod left running is not reported and reset
#   nojackmute   the speakers play with headphones plugged in -> audiod's own jack check fails
#   unsolanswer  a codec's announcement (unsolicited response) is taken for a command's answer
#                -> audiod's own jack check fails
#   timeoutempty a jack read without an answer is taken as "empty" (the speakers would come back
#                with headphones in) -> audiod's own jack check fails
# Logs: logs/audio-mutant-NAME.log (QEMU) and logs/audio-mutants.out (the builds).  A mutant not
# caught (a time-out included), or a failed control start, also keeps
# logs/audio-mutant-NAME-FAIL-DATE-TIME.log, which the next run does not overwrite.
# Ends with a self-test build without a mutant in build/ (as tests/test.sh leaves it).
# Exit code: 0 every mutant caught, 1 one was not caught (or a build / the control failed).
set -uo pipefail

T="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$T")"
cd "$ROOT"
mkdir -p logs
OUT=logs/audio-mutants.out
: > "$OUT"

ACCEL="${ACCEL:-tcg}"
SMP="${SMP:-4}"
TIMEOUT="${TIMEOUT:-300}"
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

# run_audio LOG – one start with only AUDIO TEST; QEMU's exit code (33 PASS, 35 FAIL, 124 time-out).
# The same fixed slots as tests/test.sh (amd-iommu first, e1000e 00:03.0, xhci 00:07.0 with the boot
# stick, edu 00:06.0, HD Audio 00:0a.0).
run_audio() {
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
    -fw_cfg name=opt/deso/phase,string=audio
    -serial stdio -display none -no-reboot)
  rm -f "$ROOT/build/NvVars"
  timeout "$TIMEOUT" "${args[@]}" < /dev/null > "$1" 2>&1
}

declare -A WANT=(
  [nobdlcheck]="BDL check FAILED"
  [nostop]="the stream still runs after its program closed"
  [nowrap]="tone 1000 1000: sh exit"
  [rawvolume]="volume 100: "
  [nocrst]="the restarted audiod did not report (and reset) the stream the killed one left running"
  [nojackmute]="jack check FAILED: route"
  [unsolanswer]="jack check FAILED: RIRB"
  [timeoutempty]="jack check FAILED: jack state"
)
MUTANTS="nobdlcheck nostop nowrap rawvolume nocrst nojackmute unsolanswer timeoutempty"

echo "control: self-test build without a mutant, AUDIO TEST alone ($ACCEL)..."
if ! env -u DESO_AUDIO_MUTANT ./build.sh --selftest >> "$OUT" 2>&1; then
  tail -n 20 "$OUT"
  echo "FAIL - ./build.sh --selftest without a mutant"
  exit 1
fi
run_audio logs/audio-mutant-none.log
CODE=$?
if [ "$CODE" != 33 ] || ! grep -aq "^\[AUDIO TEST\] 2/2 .* PASS" logs/audio-mutant-none.log; then
  grep -a -E "\[AUDIO TEST\]|FAIL|panic|PANIC" logs/audio-mutant-none.log | head -n 20
  echo "FAIL - the control start without a mutant did not pass (QEMU code $CODE, logs/audio-mutant-none.log)"
  keep="logs/audio-mutant-none-FAIL-$(date +%Y%m%d-%H%M%S).log"
  cp logs/audio-mutant-none.log "$keep" && echo "kept: $keep"
  exit 1
fi
echo "control: AUDIO TEST 2/2 PASS"

FAILED=0
CAUGHT=0
# The progress line (tests/progress.sh) – only for the eyes: missing or broken, the mutants run the same.
if ! . "$T/progress.sh" 2> /dev/null; then
  progress_start() { :; }; progress_stop() { :; }; progress_save() { :; }
fi
progress_init audio-mutants 2> /dev/null || PROGRESS_ON=0
trap 'declare -F progress_stop > /dev/null && progress_stop' EXIT
PROGRESS_N=$(echo $MUTANTS | wc -w)
PROGRESS_K=0
for m in $MUTANTS; do
  echo "mutant $m: building..."
  PROGRESS_K=$((PROGRESS_K + 1))
  progress_start "mutant $PROGRESS_K/$PROGRESS_N $m" "$m" ""
  if ! DESO_AUDIO_MUTANT="$m" ./build.sh --selftest >> "$OUT" 2>&1; then
    progress_stop
    tail -n 20 "$OUT"
    echo "FAIL - ./build.sh --selftest with the mutant $m"
    FAILED=1
    continue
  fi
  LOG="logs/audio-mutant-$m.log"
  run_audio "$LOG"
  CODE=$?
  progress_stop
  line="$(grep -aF -m1 "${WANT[$m]}" "$LOG" | tr -d '\r' | cut -c1-200)"
  if [ "$CODE" != 33 ] && grep -aq "^\[AUDIO TEST\] FAIL" "$LOG" && [ -n "$line" ]; then
    echo "mutant $m: caught - $line"
    CAUGHT=$((CAUGHT + 1))
  else
    grep -a -E "FAIL|panic|PANIC" "$LOG" | head -n 5 | cut -c1-300
    echo "FAIL - mutant $m not caught (QEMU code $CODE, no \"${WANT[$m]}\" in $LOG)"
    keep="logs/audio-mutant-$m-FAIL-$(date +%Y%m%d-%H%M%S).log"
    cp "$LOG" "$keep" && echo "kept: $keep"
    FAILED=1
  fi
done
echo "self-test build without a mutant..."
if ! env -u DESO_AUDIO_MUTANT ./build.sh --selftest >> "$OUT" 2>&1; then
  tail -n 20 "$OUT"
  echo "FAIL - ./build.sh --selftest without a mutant"
  exit 1
fi
if [ "$FAILED" = 0 ] && [ "$CAUGHT" = 8 ]; then
  progress_save
  echo "PASS - 8/8 mutants caught"
  exit 0
fi
echo "FAIL - $CAUGHT/8 mutants caught (logs/audio-mutant-*.log)"
exit 1
