#!/usr/bin/env bash
# The rules of rename, write_atomic, the cleanup of its temporary files, the name and node
# cache and `desofs check` in pieces (its stop and the disk claim) must be caught by their tests
# when switched off:
#
#   tests/fs-mutants.sh             (TCG; ACCEL=kvm tests/fs-mutants.sh – faster)
#   tests/fs-mutants.sh tmpnoclean  (only the mutants named)
#
# First a control start (no mutant) – ABI TEST, DESOFS TEST and FILE TEST alone must PASS, or the
# mutants prove nothing.  Then for each mutant (DESO_FS_MUTANT, build.sh – the kernel gets it) a
# self-test build and one QEMU start with fw_cfg opt/deso/phase = "fs" (only those three suites);
# it must FAIL, with the expected line:
#   renamenoncommit   rename changes the tree but is never committed -> DESOFS TEST (rename)
#   renametwocommits  a replace as remove + commit + rename + commit -> DESOFS TEST 15 (a crash
#                     between the two commits: no target at all)
#   tmpnoclean        no cleanup at mount                            -> DESOFS TEST 33 (the temporary
#                     file of a crash image stays)
#   tmpcleanall       the cleanup also takes other names with a dot  -> DESOFS TEST 36 (the
#                     look-alike names counted / removed)
#   renameatnoright   renameat without WRITE on its handles          -> ABI TEST 1/3 (the rights
#                     table differs from abi.toml; renametest would refuse it too)
#   tmponebatch       the whole cleanup in one transaction           -> DESOFS TEST 36 (100 files at
#                     once do not fit – refused, the files stay)
#   tmpnodepth        the walk without its depth limit               -> DESOFS TEST 36 case f (the
#                     temporary file 70 levels down removed, no subtree skipped)
#   tmpbatchbytes     a batch without its limit in bytes             -> DESOFS TEST 36 case j (32
#                     long paths in one batch, over 32 KiB)
#   dropflat          a removed file's tree dropped block by block   -> DESOFS TEST 36 case l (the
#                     memory of removing 8 MiB grows with the file)
#   nofreeguard       freeing without checking the block map         -> DESOFS TEST 36 case l (a
#                     block freed twice counted twice)
#   ncnodeinval       a changed node stays in the name and node cache -> DESOFS TEST 37 (m1: the
#                     audit / every hit against the blocks; m3)
#   ncnameinval       a changed directory keeps its cached names      -> DESOFS TEST 37 (m1: a
#                     removed or renamed name still found in the cache)
#   ncwriteinsert     a writing operation puts entries in too         -> DESOFS TEST 37 (m3: the
#                     aborted change left behind; m1: entries of uncommitted blocks)
#                     With these three the kernel runs DESOFS TEST 37 first (earlier steps break
#                     too and the suite stops at its first failure); an earlier step that also
#                     catches the mutant is shown as "also".
#   checknostop       `desofs check` never asks whether to go on     -> DESOFS TEST 38 (c2: not
#                     stopped at 10 %; Ctrl+C and kill do not stop it either)
#   checknoclaim      a write to a claimed disk is let through        -> DESOFS TEST 38 (c5: a raw
#                     block write during a check)
# RESTART TEST (the cleanup at a real second start) needs the host's test servers – it runs in
# tests/test.sh; the kernel's mount at start (fs::mount_disk) is in DESOFS TEST 36 here.
# Logs: logs/fs-mutant-NAME.log (QEMU) and logs/fs-mutants.out (the builds).  A mutant not caught
# (a time-out included), or a failed control start, also keeps logs/fs-mutant-NAME-FAIL-DATE-TIME.log.
# Ends with a self-test build without a mutant in build/ (as tests/test.sh leaves it).
# Exit code: 0 every mutant caught, 1 one was not caught (or a build / the control failed).
set -uo pipefail

T="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$T")"
cd "$ROOT"
mkdir -p logs
OUT=logs/fs-mutants.out
: > "$OUT"

ACCEL="${ACCEL:-tcg}"
SMP="${SMP:-4}"
TIMEOUT="${TIMEOUT:-900}"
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

# run_fs LOG – one start with only ABI, DESOFS and FILE TEST; QEMU's exit code (33 PASS, 35 FAIL,
# 124 time-out).  The same fixed slots as tests/test.sh for the devices it has.
run_fs() {
  local args=(qemu-system-x86_64 -machine q35 -m 512M -smp "$SMP" "${ACCEL_ARGS[@]}"
    -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE"
    -device "$IOMMU_DEV"
    -netdev user,id=net0 -device e1000e,netdev=net0,addr=03
    -device qemu-xhci,id=xhci,addr=07
    -drive if=none,id=usbboot,format=raw,file=fat:"$ROOT/build",readonly=on
    -device usb-storage,bus=xhci.0,port=1,drive=usbboot,bootindex=0
    -device edu,addr=06
    -device isa-debug-exit,iobase=0xf4,iosize=0x04
    -fw_cfg name=opt/deso/autotest,string=1
    -fw_cfg name=opt/deso/phase,string=fs
    -serial stdio -display none -no-reboot)
  rm -f "$ROOT/build/NvVars"
  timeout "$TIMEOUT" "${args[@]}" < /dev/null > "$1" 2>&1
}

declare -A WANT=(
  [renamenoncommit]="[DESOFS TEST] FAIL: rename"
  [renametwocommits]="[DESOFS TEST] FAIL: power loss at every write"
  [tmpnoclean]="[DESOFS TEST] FAIL: write_atomic: power loss at every write"
  [tmpcleanall]="[DESOFS TEST] FAIL: temporary files: cleanup in batches"
  [renameatnoright]="[ABI TEST] FAIL: the rights table differs"
  [tmponebatch]="[DESOFS TEST] FAIL: temporary files: cleanup in batches"
  [tmpnodepth]="[DESOFS TEST] FAIL: temporary files: cleanup in batches: f depth"
  [tmpbatchbytes]="[DESOFS TEST] FAIL: temporary files: cleanup in batches: j batch bytes"
  [dropflat]="[DESOFS TEST] FAIL: temporary files: cleanup in batches: l unlink memory"
  [nofreeguard]="[DESOFS TEST] FAIL: temporary files: cleanup in batches: l double free"
  [ncnodeinval]="[DESOFS TEST] FAIL: name and node cache:"
  [ncnameinval]="[DESOFS TEST] FAIL: name and node cache:"
  [ncwriteinsert]="[DESOFS TEST] FAIL: name and node cache:"
  [checknostop]="[DESOFS TEST] FAIL: check in pieces: c2:"
  [checknoclaim]="[DESOFS TEST] FAIL: check in pieces: c5:"
)
ALL="renamenoncommit renametwocommits tmpnoclean tmpcleanall renameatnoright tmponebatch tmpnodepth tmpbatchbytes dropflat nofreeguard ncnodeinval ncnameinval ncwriteinsert checknostop checknoclaim"
MUTANTS="${*:-$ALL}"
for m in $MUTANTS; do
  [ -n "${WANT[$m]:-}" ] || { echo "unknown mutant: $m ($ALL)"; exit 1; }
done
TOTAL=$(echo $MUTANTS | wc -w)

echo "control: self-test build without a mutant, ABI + DESOFS + FILE TEST alone ($ACCEL)..."
if ! env -u DESO_FS_MUTANT ./build.sh --selftest >> "$OUT" 2>&1; then
  tail -n 20 "$OUT"
  echo "FAIL - ./build.sh --selftest without a mutant"
  exit 1
fi
run_fs logs/fs-mutant-none.log
CODE=$?
if [ "$CODE" != 33 ] || ! grep -aq "^\[ABI TEST\] 3/3 .* PASS" logs/fs-mutant-none.log \
  || ! grep -aq "^\[DESOFS TEST\] 38/38 .* PASS" logs/fs-mutant-none.log \
  || ! grep -aq "^\[FILE TEST\] 11/11 .* PASS" logs/fs-mutant-none.log; then
  grep -a -E "\[(ABI|DESOFS|FILE) TEST\] FAIL|FAIL|panic|PANIC" logs/fs-mutant-none.log | head -n 20 | cut -c1-300
  echo "FAIL - the control start without a mutant did not pass (QEMU code $CODE, logs/fs-mutant-none.log)"
  keep="logs/fs-mutant-none-FAIL-$(date +%Y%m%d-%H%M%S).log"
  cp logs/fs-mutant-none.log "$keep" && echo "kept: $keep"
  exit 1
fi
echo "control: ABI TEST 3/3, DESOFS TEST 38/38 and FILE TEST 11/11 PASS"

FAILED=0
CAUGHT=0
# The progress line (tests/progress.sh) – only for the eyes: missing or broken, the mutants run the same.
if ! . "$T/progress.sh" 2> /dev/null; then
  progress_start() { :; }; progress_stop() { :; }; progress_save() { :; }
fi
progress_init fs-mutants 2> /dev/null || PROGRESS_ON=0
trap 'declare -F progress_stop > /dev/null && progress_stop' EXIT
PROGRESS_N=$(echo $MUTANTS | wc -w)
PROGRESS_K=0
for m in $MUTANTS; do
  echo "mutant $m: building..."
  PROGRESS_K=$((PROGRESS_K + 1))
  progress_start "mutant $PROGRESS_K/$PROGRESS_N $m" "$m" ""
  if ! DESO_FS_MUTANT="$m" ./build.sh --selftest >> "$OUT" 2>&1; then
    progress_stop
    tail -n 20 "$OUT"
    echo "FAIL - ./build.sh --selftest with the mutant $m"
    FAILED=1
    continue
  fi
  LOG="logs/fs-mutant-$m.log"
  run_fs "$LOG"
  CODE=$?
  progress_stop
  line="$(grep -aF -m1 "${WANT[$m]}" "$LOG" | tr -d '\r' | cut -c1-220)"
  if [ "$CODE" != 33 ] && [ -n "$line" ]; then
    echo "mutant $m: caught - $line"
    other="$(grep -a "^\[DESOFS TEST\] FAIL:" "$LOG" | grep -avF "${WANT[$m]}" | head -n 1 | tr -d '\r' | cut -c1-220)"
    [ -n "$other" ] && echo "mutant $m: also - $other"
    CAUGHT=$((CAUGHT + 1))
  else
    grep -a -E "\[(ABI|DESOFS|FILE) TEST\]|FAIL|panic|PANIC" "$LOG" | head -n 8 | cut -c1-300
    echo "FAIL - mutant $m not caught (QEMU code $CODE, no \"${WANT[$m]}\" in $LOG)"
    keep="logs/fs-mutant-$m-FAIL-$(date +%Y%m%d-%H%M%S).log"
    cp "$LOG" "$keep" && echo "kept: $keep"
    FAILED=1
  fi
done
echo "self-test build without a mutant..."
if ! env -u DESO_FS_MUTANT ./build.sh --selftest >> "$OUT" 2>&1; then
  tail -n 20 "$OUT"
  echo "FAIL - ./build.sh --selftest without a mutant"
  exit 1
fi
if [ "$FAILED" = 0 ] && [ "$CAUGHT" = "$TOTAL" ]; then
  progress_save
  echo "PASS - $CAUGHT/$TOTAL mutants caught"
  exit 0
fi
echo "FAIL - $CAUGHT/$TOTAL mutants caught (logs/fs-mutant-*.log)"
exit 1
