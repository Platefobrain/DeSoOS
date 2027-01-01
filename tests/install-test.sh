#!/usr/bin/env bash
# INSTALL TEST – desoinstall: DeSo OS from the USB stick onto a computer's NVMe disk
# (docs/ARCHITECTURE.md, "Installing"):
#
#   tests/install-test.sh
#   ACCEL=kvm tests/install-test.sh
#   tests/install-test.sh --mutants     ten broken rules must be caught
#
# The stick: make-usb.sh --with-disk --image (the code of a real one) with the self-test kernel, signed
# with the test key.  The disk: tests/installdisk.py – other systems' partitions around "DeSo boot" and
# "DeSo system".  QEMU says it is another maker's (`use-intel-id`), so for DeSo OS it is a real SSD:
# locked, only the two partitions can be given writes.  Each start is one phase "install <step>"
# (kernel/tests/install.rs).  After every start QEMU's own trace is read (tests/installdisk.py trace): which
# commands reached the disk, and that every write lies inside the partitions this step may write.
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
# 7. an installed system whose table is not sound any more: it runs, nothing is written;
# 8. a disk that does not answer in time: off until the next start, the files old or new, never mixed;
# 9. `halt` and `reboot`: files closed, everything written, the disks told – also with writers that go on;
# 10. two namespaces, 4096 B blocks, the normal image: nothing written where it must not be.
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
TAG=INSTALL
if [ "$MUTANTS" = 1 ]; then LOG="$ROOT/logs/test-install-mutants.log"; else LOG="$ROOT/logs/test-install.log"; fi
# shellcheck source=tests/installlib.sh
. tests/installlib.sh

D="$W/disk.img"
BLANK="$W/blank.img"
OLD="$W/old.img"

if [ "$MUTANTS" = 1 ]; then
  CAUGHT=0
  caught() { CAUGHT=$((CAUGHT + 1)); echo "[INSTALL HOST TEST] mutant $1: caught - $2" >> "$LOG"; echo "mutant $1: caught - $2"; }
  missed() { echo "[INSTALL HOST TEST] mutant $1: NOT caught - $2" >> "$LOG"; echo "mutant $1: NOT caught - $2"; }
  fails() { tr -d '\r' < "$Q" | grep -a "^\[INSTALL TEST\] FAIL:" | head -n 1; }
  for m in foreignpartition earlystate otherdisk overlap keepstate noclaim lateio openhalt noshutdown keepmaster haltone hpetlegacy notickcheck promptlost; do
    echo "mutant $m: building..."
    if ! build DESO_INSTALL_MUTANT=$m; then missed "$m" "the build failed"; continue; fi
    disk make "$D"
    STICK_AT="$STICK" DISK_AT="$D"
    case "$m" in
      foreignpartition)
        boot "install install" end || { missed "$m" "the installation itself failed"; continue; }
        STICK_AT=""
        if ! boot "install first" end && [[ "$(fails)" == *"went through"* ]] && ! witness both > "$W/seen"; then caught "$m" "$(fails); QEMU saw: $(cat "$W/seen")"; else missed "$m" "no write outside the partitions seen"; fi ;;
      lateio|openhalt|noshutdown|keepmaster|haltone)
        { boot "install install" end && STICK_AT="" && boot "install first" end; } || { missed "$m" "the installation itself failed"; continue; }
        case "$m" in
          lateio) if ! boot "install late data" end && [[ "$(fails)" == *"works on after a command"* ]]; then caught "$m" "$(fails)"; else missed "$m" "the disk was off"; fi ;;
          keepmaster) if ! boot "install late read" end && [[ "$(fails)" == *"keeps its access to memory"* ]]; then caught "$m" "$(fails)"; else missed "$m" "its access to memory was taken away"; fi ;;
          openhalt) boot "install busyhalt" halt; if [[ "$(fails)" == *"went through after the last sync"* ]]; then caught "$m" "$(fails)"; else missed "$m" "no write after the last sync"; fi ;;
          haltone) if boot "install halt" silent; then missed "$m" "silence after the end"; else caught "$m" "$(grep -a "after the end:" "$LOG" | tail -n 1 | sed 's/.*after the end: //')"; fi ;;
          noshutdown)
            boot "install halt" halt
            END=shutdown=1
            if witness both > "$W/seen"; then missed "$m" "the disk was told"; else caught "$m" "$(cat "$W/seen")"; fi
            END="" ;;
        esac ;;
      hpetlegacy) if boot "install timer legacy" end; then missed "$m" "the timer ticks"; else caught "$m" "$(tr -d '\r' < "$Q" | grep -a "timer does not tick" | head -n 1)"; fi ;;
      notickcheck) if boot "install timer dead" dead; then missed "$m" "it was said"; else caught "$m" "a timer that does not tick: not a word"; fi ;;
      promptlost) if ! boot "install prompt" end && [[ "$(fails)" == *"while it waits"* ]]; then caught "$m" "$(fails)"; else missed "$m" "the edited line was there"; fi ;;
      earlystate)
        boot "install stop P2" power || { missed "$m" "P2 not reached"; continue; }
        STICK_AT=""
        # Correct: STATE is still empty, the selector starts nothing.
        if boot "install again" nothing; then missed "$m" "an unfinished installation did not start"; else caught "$m" "an unfinished installation started"; fi ;;
      otherdisk)
        { boot "install install" end && STICK_AT="" && boot "install first" end; } || { missed "$m" "the installation itself failed"; continue; }
        disk make "$W/second.img" onlysystem
        second_disk "$W/second.img"
        EXTRA=("${SECOND[@]}")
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
  echo "[INSTALL HOST TEST] mutants caught: $CAUGHT/14" >> "$LOG"
  echo "mutants caught: $CAUGHT/14 (logs/test-install-mutants.log)"
  [ "$CAUGHT" = 14 ]
  exit
fi

START=$(date +%s)
echo "Building the self-test kernel and the stick..."
build || { echo "FAIL - build"; exit 1; }
STICK_SUM="$(disk stick "$STICK")"
disk make "$BLANK" || exit 1

judge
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
second_disk "$W/second.img"
EXTRA=("${SECOND[@]}")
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
refused live "$E1" "in use by 1 program" "wrong answers and targets, a partition in use, other programs, the sealed /bin"
refused noerase "$E1" "DeSoFS: " "erase for ERASE, an old DeSoFS on the disk"
disk make "$E1" junk
refused noerase "$E1" "UNRECOGNISED DATA" "erase for ERASE, data that is not recognised"
disk make "$E1"
refused noerase "$E1" "nothing found at the start and end" "erase for ERASE, empty partitions"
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
copy "$OLD" "$E1"
disk harm "$E1" dirs
refused try "$E1" "cannot be ruled out - 'desoinstall --repair'" "damaged directories on \"DeSo boot\""
disk make "$E1" junk
from_stick oldcopy "$E1" "the copy of the old boot sector that stays"
# The firmware repairs a damaged backup header by itself: the disk is read-only for QEMU here.
disk make "$E1" badbackup
DISK_AT="$E1,readonly=on"
refused try "$E1" "backup GPT header: bad checksum" "the backup GPT header damaged"
disk make "$E1"
AFTER=("${SECOND[@]}")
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

echo "5. a disk that does not answer, the end of the system"
for kind in data flush sb flush2 read stuck; do
  copy "$OLD" "$D"
  END=stopped
  from_disk "late $kind" "$D" "no answer to a command ($kind)"
  END=""
  from_disk after "$D" "the start after it" && from_stick sound "$D" "its volume"
done
# down STEP MODE NSHUT WHAT [unflushed]: the system ends by itself, the disks are told, the file is there afterwards.
down() {
  copy "$OLD" "$D"
  STICK_AT="" DISK_AT="$D" END="${5:-shutdown}=$3"
  if ! boot "install $1" "$2"; then bad "$4"; END=""; return 1; fi
  END=""
  if ! grep -aq "^/bad: NOT EVERYTHING WAS WRITTEN" "$Q" || ! grep -aq "the file system after the failing one: written" "$Q"; then
    bad "$4: a file system that cannot be written kept the next one from being written"
    return 1
  fi
  ok "$4: everything written, then $3 disk(s) told, no command after that"
}
down halt silent 1 "halt (on the CPU with the clock), 15 s of silence" && from_disk after "$D" "the start after halt"
down reboot reboot 1 "reboot" && from_disk after "$D" "the start after reboot"
AFTER=("${SECOND[@]}")
down "halt 1" silent 2 "halt with two disks (on the other CPU), 15 s of silence"
AFTER=()
# Each way to restart, alone: QEMU ends by itself (-no-reboot), and no second way was needed.
for way in cold firmware keyboard fault; do
  if down "reboot $way" reboot 1 "reboot, only the way \"$way\""; then
    [ "$(tr -d '\r' < "$Q" | grep -ac "^\[RESET\]")" = 1 ] || bad "reboot, only the way \"$way\": tried more than once"
  fi
done
if down busyhalt halt 1 "halt while others write" unflushed; then
  closed="$(tr -d '\r' < "$Q" | grep -a "^\[INSTALL TEST\] closed: saved .* PASS")"
  if [ -n "$closed" ] && from_disk counted "$D" "the files of the writers"; then
    if python3 - "$closed" "$(said counted)" <<'PY'
import re, sys
told, there = ([int(n) for n in re.findall(r"\d+", t.split("saved")[1].split("]")[0])][:4] for t in sys.argv[1:])
sys.exit(not (len(told) == 4 and all(a <= b <= a + 1 for a, b in zip(told, there))))
PY
    then ok "every write reported as saved before the end is there ($(said counted))"; else bad "saved before the end: $closed, there: $(said counted)"; fi
    from_stick sound "$D" "their volume"
  else
    bad "halt while others write: $(tr -d '\r' < "$Q" | grep -a "closed:" | head -n 1)"
  fi
fi

echo "6. the timer, the edited line"
copy "$BLANK" "$D"
STICK_AT="$STICK" DISK_AT="$D"
heard() { tr -d '\r' < "$Q" | grep -a "$1" | head -n 1; }
if boot "install timer legacy" end && [ -n "$(heard "^\[CLOCK\] HPET had taken .* given back")" ]; then ok "the HPET had the PIT's interrupt: $(said "timer legacy")"; else bad "the HPET had the PIT's interrupt"; fi
if boot "install timer pit" end && [ -n "$(heard "^\[TIME\] timer repaired: the PIT programmed again")" ]; then ok "a PIT that stands still: repaired, $(said "timer pit")"; else bad "a PIT that stands still"; fi
if boot "install timer dead" dead && [ -n "$(heard "^\[TIME\]   HPET config")" ]; then ok "a timer that never ticks: $(heard "does not tick" | sed 's/^\[TIME\] //')"; else bad "a timer that never ticks"; fi
if boot "install timer late" late; then ok "a timer that stops later: the keyboard does not wait for it"; else bad "a timer that stops later"; fi
if boot "install prompt" end; then ok "$(said prompt)"; else bad "the edited line and the kernel's messages"; fi

echo "7. namespaces, blocks, the normal image"
copy "$BLANK" "$D"
copy "$OLD" "$W/ns.img"
NS=3 OTHER_NS="$W/ns.img"
before="$(sum "$OTHER_NS")"
# The other namespace holds an installed system too; it is never looked at.
from_stick install "$D" "namespace 3 of a disk with two" && from_disk first "$D" "its start"
if [ "$(sum "$OTHER_NS")" = "$before" ]; then ok "the other namespace byte for byte the same"; else bad "the other namespace changed"; fi
NS=1 OTHER_NS=""
rm -f "$W/ns.img"
DISK_OPTS=",logical_block_size=4096,physical_block_size=4096"
disk make "$E1"
STICK_AT="$STICK" DISK_AT=""
refused try "$E1" "only 512 B" "a disk with blocks of 4096 B"
DISK_OPTS=""
if ./build.sh > "$W/build.log" 2>&1 && rm -f "$W/normal.img" && DESO_SIGN_KEY="$KEY" DESO_SIGN_KEYID=deso-test-1 ./make-usb.sh --with-disk --image "$W/normal.img" 256 --efi build/EFI/BOOT/BOOTX64.EFI > "$W/stick.log" 2>&1; then
  copy "$OLD" "$D"
  before="$(sum "$D")"
  STICK_AT="$W/normal.img" DISK_AT="$D" SELFTEST=0
  if boot normal shell && [ "$(sum "$D")" = "$before" ]; then ok "the normal image from a stick next to an installed disk: not one write"; else bad "the normal image from a stick"; fi
  SELFTEST=1
else
  bad "the normal image: $(tail -n 1 "$W/build.log")"
fi
rm -f "$W/normal.img"
echo "Building the self-test image again..."
./build.sh --selftest > "$W/build.log" 2>&1 || bad "the self-test build"

TIME=$(( $(date +%s) - START ))
echo "[INSTALL HOST TEST] $PASS/$((PASS + FAIL)) checks passed ($ACCEL, $N starts, $TIME s)" >> "$LOG"
if [ "$FAIL" = 0 ]; then
  echo "PASS - INSTALL TEST $PASS/$PASS ($N starts, $TIME s; logs/test-install.log)"
else
  grep -a "\[INSTALL HOST TEST\] FAIL" "$LOG"
  echo "FAIL - INSTALL TEST $FAIL of $((PASS + FAIL)) (logs/test-install.log)"
  exit 1
fi
