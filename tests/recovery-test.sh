#!/usr/bin/env bash
# RECOVERY TEST – an installed DeSo OS that does not start any more, or lost files, brought back from the USB
# stick (docs/ARCHITECTURE.md, "Recovery"; docs/GUIDE.md, "When DeSo OS does not start"):
#
#   tests/recovery-test.sh
#   ACCEL=kvm tests/recovery-test.sh
#   tests/recovery-test.sh --mutants     six broken rules must be caught
#
# The disk is installed by desoinstall itself (INSTALL TEST's stick, disk and starts – tests/installlib.sh),
# locked like a real SSD, with a file, a snapshot and a file that only the snapshot still has.  Then it is
# harmed (tests/installdisk.py harm) and repaired from the stick.
#
# 1. desoinstall --repair: STATE, both slots, the selector, the FAT32 damaged → the disk starts again, the
#    files are there; "DeSo system" is byte for byte the same after the repair;
# 2. the versions said before the repair, an older stick, a DeSoFS of a newer format;
# 3. refusals – the disk stays byte for byte the same;
# 4. a power loss at every step of a repair, then a new repair;
# 5. files: a damaged superblock (copied to the stick first, then repaired), a stick without room for a copy, both damaged, a snapshot brought back;
#    other processes at the partition meanwhile, also while a snapshot is made or deleted; no write left
#    given afterwards;
# 6. /esp closed to every program.
# Log: logs/test-recovery.log ("[RECOVERY HOST TEST] … PASS" per check).  Ends with the self-test build in
# build/ (as tests/test.sh leaves it).
set -uo pipefail

T="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$T")"
cd "$ROOT"

MUTANTS=0
case "${1:-}" in
  "") ;;
  --mutants) MUTANTS=1 ;;
  *) echo "usage: tests/recovery-test.sh [--mutants]"; exit 3 ;;
esac
TAG=RECOVERY
if [ "$MUTANTS" = 1 ]; then LOG="$ROOT/logs/test-recovery-mutants.log"; else LOG="$ROOT/logs/test-recovery.log"; fi
# shellcheck source=tests/installlib.sh
. tests/installlib.sh

D="$W/disk.img"
SEED="$W/seed.img"

# An installed disk with its files.
seed() {
  disk make "$SEED"
  STICK_AT="$STICK" DISK_AT="$SEED"
  boot "install install" end || return 1
  STICK_AT=""
  boot "install seed" end
}

if [ "$MUTANTS" = 1 ]; then
  CAUGHT=0
  caught() { CAUGHT=$((CAUGHT + 1)); echo "[RECOVERY HOST TEST] mutant $1: caught - $2" >> "$LOG"; echo "mutant $1: caught - $2"; }
  missed() { echo "[RECOVERY HOST TEST] mutant $1: NOT caught - $2" >> "$LOG"; echo "mutant $1: NOT caught - $2"; }
  fails() { tr -d '\r' < "$Q" | grep -a "^\[INSTALL TEST\] FAIL:" | head -n 1; }
  # by STEP TEXT: this step must fail, and for this reason.
  by() { if ! boot "install $1" end && [[ "$(fails)" == *"$2"* ]]; then caught "$m" "$(fails)"; else missed "$m" "step $1: $(fails)"; fi; }
  for m in repairall grantstays restorenoclaim snapnoclaim espopen binopen; do
    echo "mutant $m: building..."
    if ! build DESO_INSTALL_MUTANT=$m; then missed "$m" "the build failed"; continue; fi
    if ! seed; then missed "$m" "the installation itself failed"; continue; fi
    copy "$SEED" "$D"
    DISK_AT="$D"
    case "$m" in
      repairall)
        disk harm "$D" state
        before="$(disk part "$D" system)"
        STICK_AT="$STICK"
        boot "install repair" end
        if [ "$(disk part "$D" system)" != "$before" ]; then caught "$m" "\"DeSo system\" changed in a repair of the start"; else missed "$m" "\"DeSo system\" is the same"; fi ;;
      grantstays)
        disk harm "$D" sbold
        STICK_AT="$STICK"
        by files "went through" ;;
      restorenoclaim) STICK_AT="$STICK"; by "held restore" "went through" ;;
      snapnoclaim)
        LOCK=0 STICK_AT="$STICK"
        by "held create" "went through"
        LOCK=1 ;;
      espopen) STICK_AT=""; by esp "a program changed /esp" ;;
      binopen)
        disk make "$D" desofs
        STICK_AT="$STICK"
        by live "went through" ;;
    esac
  done
  echo "Building the correct self-test image..."
  ./build.sh --selftest > "$W/build.log" 2>&1 || { tail -n 20 "$W/build.log"; exit 1; }
  echo "[RECOVERY HOST TEST] mutants caught: $CAUGHT/6" >> "$LOG"
  echo "mutants caught: $CAUGHT/6 (logs/test-recovery-mutants.log)"
  [ "$CAUGHT" = 6 ]
  exit
fi

START=$(date +%s)
echo "Building the self-test kernel and the stick..."
build || { echo "FAIL - build"; exit 1; }
STICK_SUM="$(disk stick "$STICK")"
if seed; then ok "installed, a file, a snapshot"; else bad "the installation to start with"; fi

# repairs WHAT VERSIONS HARM…: the harmed disk starts nothing, is repaired, starts with its files.
repairs() {
  local what="$1" versions="$2" before
  shift 2
  copy "$SEED" "$D"
  disk harm "$D" "$@"
  nothing "$D" "$what"
  before="$(disk part "$D" system)"
  from_stick repair "$D" "$what: repaired" || return 1
  if [[ "$(said repair)" != *"$versions"* ]]; then bad "$what: the versions said: $(said repair)"; fi
  if [ "$(disk part "$D" system)" = "$before" ]; then ok "$what: \"DeSo system\" byte for byte the same"; else bad "$what: \"DeSo system\" changed"; fi
  from_disk kept "$D" "$what: the start after it"
}
V="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"

judge
echo "1. the start repaired"
repairs "both copies of STATE damaged" "slot A $V, slot B $V, no warning" state
repairs "both slots damaged" "slot A unknown, slot B unknown, WARNING unknown" slots
repairs "the selector damaged" "slot A $V, slot B $V, no warning" selector
repairs "the FAT32 boot sectors zeroed" "slot A unknown" bootsector
repairs "the directories damaged" "slot A unknown" dirs
LOCK=0
repairs "an open disk, both copies of STATE damaged" "slot A $V, slot B $V, no warning" state
LOCK=1

echo "2. versions"
repairs "a newer kernel in slot A" "slot A 9.9.9, slot B $V, WARNING older" newer state
repairs "an older kernel in slot A" "slot A 0.1.0, slot B $V, no warning" older state
repairs "slot A with a wrong signature" "slot A unknown, slot B $V, WARNING unknown" sigA state
for w in "sbversion|unknown format version" "sbincompat|unknown incompatible feature" "sbro|unknown read-only-compatible feature"; do
  copy "$SEED" "$D"
  disk harm "$D" state "${w%%|*}"
  STICK_AT="$STICK" DISK_AT=""
  refused tryrepair "$D" "this stick is too old for this disk: .*${w#*|}" "a DeSoFS with an ${w#*|}"
done
# A signed kernel on the stick that is not the one running.
mkdir -p "$W/inst"
disk version build/EFI/BOOT/BOOTX64.EFI "$W/other.efi" 0.0.1
# make-usb.sh signs what it is given; the stick of `build` has the right selector and its signature.
DESO_SIGN_KEY="$KEY" DESO_SIGN_KEYID=deso-test-1 ./make-usb.sh --with-disk --image "$W/other.img" 256 --efi "$W/other.efi" > "$W/stick.log" 2>&1 || bad "make-usb.sh: $(tail -n 1 "$W/stick.log")"
copy "$SEED" "$D"
disk harm "$D" state
STICK_AT="$W/other.img" DISK_AT=""
refused tryrepair "$D" "is not the one running now" "a stick whose kernel is not the one running"
rm -f "$W/other.img" "$W/other.efi"

echo "3. refusals"
STICK_AT="$STICK" DISK_AT=""
copy "$SEED" "$D"
disk harm "$D" state
refused norepair "$D" "not confirmed" "wrong answers"
copy "$SEED" "$D"
disk harm "$D" state foreign
refused tryrepair "$D" "not DeSo OS's: /LETTERS.TXT" "somebody else's file on \"DeSo boot\""
copy "$SEED" "$D"
disk harm "$D" state
disk table "$D" overlap
refused tryrepair "$D" "partitions 4 and 5 overlap" "an unsound partition table"
copy "$SEED" "$D"
printf '[inject-error]\nevent = "read_aio"\nerrno = "5"\nsector = "%s"\n' "$(disk sector boot)" > "$W/error.conf"
DISK_AT="blkdebug:$W/error.conf:$D"
refused tryrepair "$D" "read error" "a read error on \"DeSo boot\""
disk make "$W/second.img" onlysystem
second_disk "$W/second.img"
AFTER=("${SECOND[@]}")
refused tryrepair "$D" "also has a DeSo partition" "a DeSo partition on another disk too"
AFTER=()
rm -f "$W/second.img" "$W/bad.img"
python3 tools/mkusb.py --image "$W/bad.img" --size-mib 256 --efi build/EFI/BOOT/BOOTX64.EFI > "$W/stick.log" 2>&1
STICK_AT="$W/bad.img"
refused tryrepair "$D" "made without the installer" "a stick made without a key"
rm -f "$W/bad.img"

echo "4. power losses in a repair"
for at in K1 K2 K3 K4 P1 P2 K6 K7; do
  copy "$SEED" "$D"
  before="$(disk part "$D" system)"
  power $at "$D" repair || continue
  if [ "$(disk part "$D" system)" != "$before" ]; then bad "power loss at $at of a repair: \"DeSo system\" changed"; continue; fi
  case $at in
    K1|K2|K7) from_disk kept "$D" "a repair of a working disk, power loss at $at: it starts" ;;
    *)
      nothing "$D" "a repair, power loss at $at"
      from_stick repair "$D" "a new repair after $at" && from_disk kept "$D" "its start" ;;
  esac
done

echo "5. files"
# The copy first: it goes to the stick's own /disk, the computer's disk stays byte for byte the same.
for sb in sbnew sbold; do
  copy "$SEED" "$D"
  disk harm "$D" $sb
  STICK_AT="$STICK" DISK_AT=""
  before="$(sum "$STICK")"
  refused copy "$D" "mounted at /desofs read-only" "a file copied to the stick's /disk, the $([ $sb = sbnew ] && echo newer || echo older) superblock damaged"
  if [ "$(sum "$STICK")" != "$before" ]; then ok "the copy is on the stick"; else bad "the stick is the same after a copy to it"; fi
  from_stick files "$D" "the same, then check and repair"
  # Back to the older of two states: the last change, a removed file, is undone.
  from_disk $([ $sb = sbnew ] && echo restored || echo kept) "$D" "the start after it"
done
# A stick made without --with-disk: no /disk, and never the computer's.
copy "$STICK" "$W/plain.img"
disk nosystem "$W/plain.img"
copy "$SEED" "$D"
STICK_AT="$W/plain.img" DISK_AT=""
refused nodisk "$D" "/disk: " "a stick without a \"DeSo system\": the computer's volume does not become /disk"
rm -f "$W/plain.img"
STICK_AT="$STICK"
copy "$SEED" "$D"
disk harm "$D" sbnew sbold
STICK_AT="$STICK" DISK_AT=""
refused nofiles "$D" "desofs repair: " "both superblocks damaged"
copy "$SEED" "$D"
from_stick restore "$D" "a removed file" && from_disk restored "$D" "the start after it"
copy "$SEED" "$D"
disk harm "$D" sbold
from_stick "held repair" "$D" "everybody at the partition during a repair" && from_disk kept "$D" "the start after it"
copy "$SEED" "$D"
from_stick "held restore" "$D" "everybody at the partition during a restore" && from_disk restored "$D" "the start after it"
# Snapshots of a volume that is not mounted, on a disk that may be written; on a locked one not at all.
LOCK=0
for op in create delete; do
  copy "$SEED" "$D"
  from_stick "held $op" "$D" "everybody at the partition while a snapshot is ${op}d" && from_disk kept "$D" "the start after it"
done
LOCK=1
copy "$SEED" "$D"
STICK_AT="$STICK" DISK_AT=""
refused nosnap "$D" "read-only" "a snapshot made or deleted from the stick on a locked disk"

echo "6. /esp"
copy "$SEED" "$D"
from_disk esp "$D" "every way to change /esp from a program"
from_disk kept "$D" "the start after it"

TIME=$(( $(date +%s) - START ))
echo "[RECOVERY HOST TEST] $PASS/$((PASS + FAIL)) checks passed ($ACCEL, $N starts, $TIME s)" >> "$LOG"
if [ "$FAIL" = 0 ]; then
  echo "PASS - RECOVERY TEST $PASS/$PASS ($N starts, $TIME s; logs/test-recovery.log)"
else
  grep -a "\[RECOVERY HOST TEST\] FAIL" "$LOG"
  echo "FAIL - RECOVERY TEST $FAIL of $((PASS + FAIL)) (logs/test-recovery.log)"
  exit 1
fi
