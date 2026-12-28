#!/usr/bin/env bash
# INSTALL TEST – desoinstall: DeSo OS from the USB stick onto a computer's NVMe disk
# (docs/ARCHITECTURE.md, "Installing"):
#
#   tests/install-test.sh
#   ACCEL=kvm tests/install-test.sh
#   tests/install-test.sh --mutants     six broken rules must be caught
#
# The stick: make-usb.sh --with-disk --image (the code of a real one) with the self-test kernel, signed
# with the test key.  The disk: tests/installdisk.py – other systems' partitions around "DeSo boot" and
# "DeSo system".  QEMU treats it like a real SSD (`opt/deso/nvmelock`: locked, only the two
# partitions can be given writes).  Each start is one phase "install <step>" (kernel/tests/install.rs).
#
# 1. the installation → a start from the disk alone, without the stick: slot A, /disk there, writes only
#    inside the two partitions → the next start: the file is there → with the stick connected;
# 2. desoupdate on the installed disk, the trial slot confirmed (UPDATE TEST's own steps);
# 3. SHA-256 of everything outside the two partitions, and of the stick: the same after every start;
# 4. every refusal: unsound tables, read errors (QEMU's blkdebug), missing or wrong partitions, foreign
#    files, bad signatures, the target, the answers – the disk stays byte for byte the same;
# 5. a power loss at every step, on a new disk and over an installed system: the whole old system
#    starts, the whole new one, or nothing; then a new installation;
# 6. desoinstall killed, other processes at its partitions, on a locked disk and on an open one;
# 7. an installed system whose table is not sound any more: it runs, nothing is written.
# Log: logs/test-install.log ("[INSTALL HOST TEST] … PASS" per check).  Ends with the self-test
# build in build/ (as tests/test.sh leaves it).
set -uo pipefail

T="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$T")"
cd "$ROOT"

MUTANTS=0
case "${1:-}" in
  "") ;;
  --mutants) MUTANTS=1 ;;
  *) echo "usage: tests/install-test.sh [--mutants]"; exit 3 ;;
esac
ACCEL="${ACCEL:-tcg}"
case "$ACCEL" in
  kvm) ACCEL_ARGS=(-accel kvm -cpu host) ;;
  tcg) ACCEL_ARGS=(-accel tcg,thread=multi -cpu max) ;;
  *) echo "ACCEL: kvm or tcg (got: $ACCEL)"; exit 3 ;;
esac
OVMF_CODE="/usr/share/OVMF/OVMF_CODE_4M.fd"
OVMF_VARS="/usr/share/OVMF/OVMF_VARS_4M.fd"
[ -f "$OVMF_CODE" ] || { OVMF_CODE="/usr/share/OVMF/OVMF_CODE.fd"; OVMF_VARS="/usr/share/OVMF/OVMF_VARS.fd"; }
[ -f "$OVMF_CODE" ] && [ -f "$OVMF_VARS" ] || { echo "OVMF not found (sudo apt install ovmf)"; exit 3; }
command -v openssl >/dev/null 2>&1 || { echo "openssl not found"; exit 3; }

mkdir -p logs
if [ "$MUTANTS" = 1 ]; then LOG="$ROOT/logs/test-install-mutants.log"; else LOG="$ROOT/logs/test-install.log"; fi
: > "$LOG"
W="$(mktemp -d /tmp/deso-install-test.XXXXXX)"
QPID=""
cleanup() {
  [ -n "$QPID" ] && kill -9 "$QPID" 2>/dev/null
  rm -rf "$W"
}
trap cleanup EXIT
PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); echo "[INSTALL HOST TEST] $1 PASS" >> "$LOG"; }
bad() { FAIL=$((FAIL + 1)); echo "[INSTALL HOST TEST] FAIL: $1" >> "$LOG"; }

KEY="$ROOT/tests/pkg/test-key.pem"
STICK="$W/stick.img"
disk() { python3 tests/installdisk.py "$@"; }

# The self-test image and the stick with it.
build() {
  if ! env "$@" ./build.sh --selftest > "$W/build.log" 2>&1; then
    tail -n 20 "$W/build.log"
    return 1
  fi
  rm -f "$STICK"
  DESO_SIGN_KEY="$KEY" DESO_SIGN_KEYID=deso-test-1 ./make-usb.sh --with-disk --image "$STICK" 256 --efi build/EFI/BOOT/BOOTX64.EFI > "$W/stick.log" 2>&1 || { cat "$W/stick.log"; return 1; }
}

sum() { sha256sum "$1" | cut -d' ' -f1; }
copy() { rm -f "$2"; cp --sparse=always "$1" "$2"; }

N=0
# One start; its log in $Q.  boot PHASE MODE with STICK_AT (an image or empty), DISK_AT (image, or a whole
# -drive file= value) and:
#   MODE end      QEMU ends by itself, 33 = PASS
#   MODE power    killed at "POWER OFF at"
#   MODE nothing  no DeSo OS kernel may start: the selector says "recovery" or the firmware gives up
# FROM=disk: the disk is tried first although the stick is connected.
LOCK=1
# EXTRA / AFTER: another disk before / after the computer's (the kernel numbers them in this order).
FROM=stick
EXTRA=()
AFTER=()
boot() {
  local phase="$1" mode="$2" c t=0 off=0 stick=() lock=() si=0 di=1
  N=$((N + 1))
  Q="$W/q-$N.log"
  : > "$Q"
  cp "$OVMF_VARS" "$W/vars.fd"
  [ "$FROM" = stick ] || { si=1; di=0; }
  [ -z "$STICK_AT" ] || stick=(-device qemu-xhci,id=xhci -drive "if=none,id=stick,format=raw,file=$STICK_AT" -device usb-storage,bus=xhci.0,port=1,drive=stick,bootindex=$si)
  [ "$LOCK" = 0 ] || lock=(-fw_cfg name=opt/deso/nvmelock,string=1)
  qemu-system-x86_64 -machine q35 -m 512M -smp 2 "${ACCEL_ARGS[@]}" -nic none \
    -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE" \
    -drive if=pflash,format=raw,file="$W/vars.fd" \
    "${EXTRA[@]}" \
    -drive "file=$DISK_AT,format=raw,if=none,id=vd0" -device nvme,serial=deso-target,drive=vd0,bootindex=$di \
    "${AFTER[@]}" \
    "${stick[@]}" "${lock[@]}" \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -fw_cfg name=opt/deso/autotest,string=1 \
    -fw_cfg "name=opt/deso/phase,string=$phase" \
    -serial stdio -display none -no-reboot < /dev/null > "$Q" 2>&1 &
  QPID=$!
  local limit=600
  while kill -0 "$QPID" 2>/dev/null; do
    if [ "$mode" = power ] && grep -aq "POWER OFF at" "$Q"; then
      kill -9 "$QPID" 2>/dev/null; off=1; break
    fi
    if [ "$mode" = nothing ]; then
      if grep -aq "^\[BOOT\]\|\[KERNEL\]" "$Q"; then
        sleep 1; kill -9 "$QPID" 2>/dev/null; break
      fi
      if grep -aq "DSSEL: recovery\|No bootable option\|UEFI Interactive Shell\|failed to load Boot.*NVM\|failed to load Boot.*deso-target" "$Q"; then
        sleep 1
        grep -aq "^\[BOOT\]" "$Q" || off=1
        kill -9 "$QPID" 2>/dev/null
        break
      fi
    fi
    if grep -aq "PANIC" "$Q"; then
      sleep 1; kill -9 "$QPID" 2>/dev/null
      echo "[INSTALL HOST TEST] start $N ($phase): kernel panic" >> "$LOG"
      break
    fi
    if [ "$t" -ge $((limit * 5)) ]; then
      kill -9 "$QPID" 2>/dev/null
      echo "[INSTALL HOST TEST] start $N ($phase): no end after $limit s" >> "$LOG"
      break
    fi
    sleep 0.2
    t=$((t + 1))
  done
  wait "$QPID" 2>/dev/null
  c=$?
  QPID=""
  echo "--- start $N: $phase" >> "$LOG"
  tr -d '\r' < "$Q" | grep -a "^\[INSTALL TEST\]\|^\[INSTALL\]\|^\[UPDATE TEST\]\|^DSSEL:\|^\[BOOT\]\|^\[FS\] /\|^\[FS\] disk" >> "$LOG"
  case "$mode" in
    power|nothing) [ "$off" = 1 ] && return 0 ;;
    end) [ "$c" = 33 ] && return 0 ;;
  esac
  tr -d '\r' < "$Q" | tail -n 25 >> "$LOG"
  return 1
}

said() { tr -d '\r' < "$Q" | grep -a "^\[INSTALL TEST\] $1: .* PASS" | head -n 1 | sed "s/^\[INSTALL TEST\] $1: //; s/ PASS$//"; }

# from_stick STEP IMG WHAT…: one step from the stick; the rest of the disk and the stick unchanged.
STICK_SUM=""
from_stick() {
  local step="$1" img="$2" what="$3" before
  before="$(disk others "$img")"
  STICK_AT="$STICK" DISK_AT="$img"
  if ! boot "install $step" end; then bad "$what: the start (install $step) failed"; return 1; fi
  if [ "$(disk others "$img")" != "$before" ]; then bad "$what: something outside the two partitions changed"; return 1; fi
  if [ "$(sum "$STICK")" != "$STICK_SUM" ]; then bad "$what: the stick changed"; return 1; fi
  ok "$what ($(said "$step"))"
}

# from_disk STEP IMG WHAT: the disk alone.
from_disk() {
  local step="$1" img="$2" what="$3" before
  before="$(disk others "$img")"
  STICK_AT="" DISK_AT="$img"
  if ! boot "install $step" end; then bad "$what: the start (install $step) failed"; return 1; fi
  if [ "$(disk others "$img")" != "$before" ]; then bad "$what: something outside the two partitions changed"; return 1; fi
  ok "$what ($(said "$step"))"
}

nothing() {
  STICK_AT="" DISK_AT="$1"
  if boot "install again" nothing; then ok "$2: the disk starts nothing"; else bad "$2: something started"; return 1; fi
}

# refused STEP IMG REASON WHAT: the reason said, the whole disk (not only the rest) unchanged.
refused() {
  local step="$1" img="$2" reason="$3" what="$4" before
  before="$(sum "$img")"
  [ -n "${DISK_AT:-}" ] || DISK_AT="$img"
  if ! boot "install $step" end; then bad "refused - $what: the start (install $step) failed"; DISK_AT=""; return 1; fi
  DISK_AT=""
  if ! tr -d '\r' < "$Q" | grep -a "^\[INSTALL TEST\] |" | grep -aq "$reason"; then
    bad "refused - $what: another reason: $(tr -d '\r' < "$Q" | grep -a "^\[INSTALL TEST\] | desoinstall:" | tail -n 1)"
    return 1
  fi
  if [ "$(sum "$img")" != "$before" ]; then bad "refused - $what: the disk changed"; return 1; fi
  ok "refused - $what ($reason)"
}

# power STEP IMG: desoinstall loses its power at STEP; the rest of the disk unchanged.
power() {
  local before
  before="$(disk others "$2")"
  STICK_AT="$STICK" DISK_AT="$2"
  if ! boot "install stop $1" power; then bad "power loss at $1: the step was not reached"; return 1; fi
  if [ "$(disk others "$2")" != "$before" ]; then bad "power loss at $1: something outside the two partitions changed"; return 1; fi
}

D="$W/disk.img"
BLANK="$W/blank.img"
OLD="$W/old.img"

if [ "$MUTANTS" = 1 ]; then
  CAUGHT=0
  caught() { CAUGHT=$((CAUGHT + 1)); echo "[INSTALL HOST TEST] mutant $1: caught - $2" >> "$LOG"; echo "mutant $1: caught - $2"; }
  missed() { echo "[INSTALL HOST TEST] mutant $1: NOT caught - $2" >> "$LOG"; echo "mutant $1: NOT caught - $2"; }
  fails() { tr -d '\r' < "$Q" | grep -a "^\[INSTALL TEST\] FAIL:" | head -n 1; }
  for m in foreignpartition earlystate otherdisk overlap keepstate noclaim; do
    echo "mutant $m: building..."
    if ! build DESO_INSTALL_MUTANT=$m; then missed "$m" "the build failed"; continue; fi
    disk make "$D"
    STICK_AT="$STICK" DISK_AT="$D"
    case "$m" in
      foreignpartition)
        boot "install install" end || { missed "$m" "the installation itself failed"; continue; }
        STICK_AT=""
        if ! boot "install first" end && [[ "$(fails)" == *"went through"* ]]; then caught "$m" "$(fails)"; else missed "$m" "no write outside the partitions seen"; fi ;;
      earlystate)
        boot "install stop P2" power || { missed "$m" "P2 not reached"; continue; }
        STICK_AT=""
        # Correct: STATE is still empty, the selector starts nothing.
        if boot "install again" nothing; then missed "$m" "an unfinished installation did not start"; else caught "$m" "an unfinished installation started"; fi ;;
      otherdisk)
        { boot "install install" end && STICK_AT="" && boot "install first" end; } || { missed "$m" "the installation itself failed"; continue; }
        disk make "$W/second.img" onlysystem
        EXTRA=(-drive "file=$W/second.img,format=raw,if=none,id=vd1" -device nvme,serial=deso-other,drive=vd1)
        if ! boot "install other" end && [[ "$(fails)" == *"not on the start's disk"* ]]; then caught "$m" "$(fails)"; else missed "$m" "/disk was the start disk's"; fi
        EXTRA=() ;;
      overlap)
        disk make "$D" overlap
        if ! boot "install try" end && [[ "$(fails)" == *"was not refused"* ]]; then caught "$m" "installed on a disk with overlapping partitions"; else missed "$m" "refused"; fi ;;
      keepstate)
        { boot "install install" end && STICK_AT="$STICK" && boot "install stop K3" power; } || { missed "$m" "the installations failed"; continue; }
        STICK_AT=""
        # Correct: after K3 the old system does not start any more.
        if boot "install again" nothing; then missed "$m" "the old system did not start"; else caught "$m" "the old system started after its state was to be cleared"; fi ;;
      noclaim)
        if ! boot "install busy" end && [[ "$(fails)" == *"went through"* || "$(fails)" == *"mounted"* || "$(fails)" == *"did not end well"* ]]; then caught "$m" "$(fails)"; else missed "$m" "nothing got at the partitions ($(fails))"; fi ;;
    esac
  done
  echo "Building the correct self-test image..."
  ./build.sh --selftest > "$W/build.log" 2>&1 || { tail -n 20 "$W/build.log"; exit 1; }
  echo "[INSTALL HOST TEST] mutants caught: $CAUGHT/6" >> "$LOG"
  echo "mutants caught: $CAUGHT/6 (logs/test-install-mutants.log)"
  [ "$CAUGHT" = 6 ]
  exit
fi

START=$(date +%s)
echo "Building the self-test kernel and the stick..."
build || { echo "FAIL - build"; exit 1; }
STICK_SUM="$(sum "$STICK")"
disk make "$BLANK" || exit 1

echo "1. install, start without the stick, update"
copy "$BLANK" "$D"
STICK_AT="$STICK"
from_stick install "$D" "installed on an empty locked disk"
from_disk first "$D" "the first start from the disk alone"
from_disk again "$D" "the next start"
copy "$D" "$OLD"
FROM=disk
from_stick "again stick" "$D" "started from the disk with a DeSo OS stick connected"
FROM=stick
disk make "$W/second.img" onlysystem
EXTRA=(-drive "file=$W/second.img,format=raw,if=none,id=vd1" -device nvme,serial=deso-other,drive=vd1)
from_disk other "$D" "another disk with a \"DeSo system\" connected"
EXTRA=()
# desoupdate on the installed (locked) disk: UPDATE TEST's own steps.
before="$(disk others "$D")"
STICK_AT="" DISK_AT="$D"
if boot "update update" end && boot "update confirm" end && [ "$(disk others "$D")" = "$before" ]; then
  ok "desoupdate on the installed disk: slot B written, started and confirmed"
else
  bad "desoupdate on the installed disk"
fi

echo "2. refusals"
E1="$W/refuse.img"
STICK_AT="$STICK" DISK_AT=""
disk make "$E1" desofs
refused live "$E1" "in use by 1 program" "wrong answers and targets, a partition in use, other programs, sealed programs"
refused nousun "$E1" "DeSoFS: " "usun for USUN, an old DeSoFS on the disk"
disk make "$E1" junk
refused nousun "$E1" "UNRECOGNISED DATA" "usun for USUN, data that is not recognised"
disk make "$E1"
refused nousun "$E1" "nothing found" "usun for USUN, empty partitions"
while IFS='|' read -r what reason text; do
  disk make "$E1" "$what"
  refused try "$E1" "$reason" "$text"
done <<'LIST'
overlap|partitions 4 and 5 overlap|somebody else's partition over the end of "DeSo system"
overlapforeign|partitions 1 and 2 overlap|two foreign partitions over each other
overtable|covers the MBR or a GPT table|a partition on the partition table
badentry|not in the usable range|a partition that ends before it starts
dupguid|used twice|a partition GUID twice
otherbackup|primary and the backup GPT differ|the backup GPT is another one
noboot|no partition with the name "DeSo boot"|no "DeSo boot"
nosystem|no partition with the name "DeSo system"|no "DeSo system"
wrongname|no partition with the name "DeSo boot"|"DeSo boot" written differently
wrongtype|no partition with the name "DeSo boot"|"DeSo boot" of another type
smallboot|has 256 MiB|"DeSo boot" too small
twoboot|more than one "DeSo boot"|two "DeSo boot"
foreignfile|not DeSo OS's: /EFI/OTHER|somebody else's file on "DeSo boot"
LIST
# The firmware repairs a damaged backup header by itself: the disk is read-only for QEMU here.
disk make "$E1" badbackup
DISK_AT="$E1,readonly=on"
refused try "$E1" "backup GPT header: bad checksum" "the backup GPT header damaged"
disk make "$E1"
AFTER=(-drive "file=$W/second.img,format=raw,if=none,id=vd1" -device nvme,serial=deso-other,drive=vd1)
refused try "$E1" "also has a DeSo partition" "a DeSo partition on another disk too"
AFTER=()
# Read errors.
read_error() {
  printf '[inject-error]\nevent = "read_aio"\nerrno = "5"\nsector = "%s"\n' "$(disk sector "$1")" > "$W/error.conf"
  DISK_AT="blkdebug:$W/error.conf:$2"
  refused try "$2" "$3" "a read error in $4"
}
read_error gpt "$E1" "the partition table cannot be read" "the partition table"
disk make "$E1" desofs
read_error system "$E1" "read error" "the old DeSoFS"
copy "$OLD" "$E1"
read_error boot "$E1" "read error" "the FAT32 of an old installation"
# Signatures.
GOOD="$STICK"
disk make "$E1"
for f in KERNEL.SIG DSSEL.EFI; do
  mkdir -p "$W/inst"
  for x in DSSEL.EFI DSSEL.SIG KERNEL.SIG; do python3 - "$GOOD" "$x" "$W/inst/$x" <<'PY'
import sys
sys.path.insert(0, "tools")
import mkusb
t = mkusb.open_image(sys.argv[1], 0, False)
open(sys.argv[3], "wb").write(mkusb.fat32_read_file(t.read, mkusb.P1_START * 512, "EFI/DESO/" + sys.argv[2]))
PY
  done
  if [ "$f" = KERNEL.SIG ]; then cp "$W/inst/DSSEL.SIG" "$W/inst/KERNEL.SIG"; else printf '+' >> "$W/inst/DSSEL.EFI"; fi
  rm -f "$W/bad.img"
  python3 tools/mkusb.py --image "$W/bad.img" --size-mib 256 --efi build/EFI/BOOT/BOOTX64.EFI --install "$W/inst" > "$W/stick.log" 2>&1 || bad "tools/mkusb.py: $(tail -n 1 "$W/stick.log")"
  STICK_AT="$W/bad.img"
  refused try "$E1" "signature: " "a wrong $f on the stick"
done
rm -f "$W/bad.img"
python3 tools/mkusb.py --image "$W/bad.img" --size-mib 256 --efi build/EFI/BOOT/BOOTX64.EFI > "$W/stick.log" 2>&1
refused try "$E1" "made without the installer" "a stick made without a key"
rm -f "$W/bad.img"

echo "3. power losses"
for at in K1 K3 K4 K5 P1 P2 K6 K7; do
  copy "$BLANK" "$D"
  power $at "$D" || continue
  if [ $at = K7 ]; then from_disk first "$D" "an empty disk, power loss at $at"; else nothing "$D" "an empty disk, power loss at $at"; fi
done
for at in K1 K2 K3 K4 K5 P1 P2 K6 K7; do
  copy "$OLD" "$D"
  power $at "$D" || continue
  case $at in
    K1|K2) from_disk again "$D" "over an installed system, power loss at $at: the old one, whole" ;;
    K7) from_disk gone "$D" "over an installed system, power loss at $at: the new one" ;;
    *) nothing "$D" "over an installed system, power loss at $at" ;;
  esac
  case $at in
    K2|K3|K4|P1|P2) from_stick install "$D" "a new installation after $at" && from_disk gone "$D" "its start" ;;
  esac
done

echo "4. other processes, an unsound table"
copy "$BLANK" "$D"
from_stick busy "$D" "a locked disk: desoinstall killed, then everybody at its partitions" && from_disk first "$D" "its start"
LOCK=0
copy "$OLD" "$D"
from_stick busy "$D" "an open disk: the same" && from_disk gone "$D" "its start"
LOCK=1
copy "$OLD" "$D"
disk table "$D" overlap
before="$(sum "$D")"
STICK_AT="" DISK_AT="$D"
if boot "install unsafe" end && [ "$(sum "$D")" = "$before" ] && grep -aq "NOTHING IS WRITTEN to it - the partition table is not sound: partitions 4 and 5 overlap" "$Q"; then
  ok "an installed system with overlapping partitions: $(said unsafe), the reason in the log"
else
  bad "an installed system with overlapping partitions"
fi

TIME=$(( $(date +%s) - START ))
echo "[INSTALL HOST TEST] $PASS/$((PASS + FAIL)) checks passed ($ACCEL, $N starts, $TIME s)" >> "$LOG"
if [ "$FAIL" = 0 ]; then
  echo "PASS - INSTALL TEST $PASS/$PASS ($N starts, $TIME s; logs/test-install.log)"
else
  grep -a "\[INSTALL HOST TEST\] FAIL" "$LOG"
  echo "FAIL - INSTALL TEST $FAIL of $((PASS + FAIL)) (logs/test-install.log)"
  exit 1
fi
