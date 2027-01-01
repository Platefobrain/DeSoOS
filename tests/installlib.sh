# The starts of INSTALL TEST and RECOVERY TEST (tests/install-test.sh, tests/recovery-test.sh – sourced by them): the
# self-test build, the stick, QEMU with a computer's NVMe disk, and the checks after a start.  The
# caller sets ROOT, TAG ("INSTALL" / "RECOVERY": the words of its log lines) and LOG first.

ACCEL="${ACCEL:-tcg}"
case "$ACCEL" in
  kvm) ACCEL_ARGS=(-accel kvm,kernel-irqchip=split -cpu host) ;;
  tcg) ACCEL_ARGS=(-accel tcg,thread=multi -cpu max) ;;
  *) echo "ACCEL: kvm or tcg (got: $ACCEL)"; exit 3 ;;
esac
OVMF_CODE="/usr/share/OVMF/OVMF_CODE_4M.fd"
OVMF_VARS="/usr/share/OVMF/OVMF_VARS_4M.fd"
[ -f "$OVMF_CODE" ] || { OVMF_CODE="/usr/share/OVMF/OVMF_CODE.fd"; OVMF_VARS="/usr/share/OVMF/OVMF_VARS.fd"; }
[ -f "$OVMF_CODE" ] && [ -f "$OVMF_VARS" ] || { echo "OVMF not found (sudo apt install ovmf)"; exit 3; }
command -v openssl >/dev/null 2>&1 || { echo "openssl not found"; exit 3; }

mkdir -p logs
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
ok() { PASS=$((PASS + 1)); echo "[$TAG HOST TEST] $1 PASS" >> "$LOG"; }
bad() { FAIL=$((FAIL + 1)); echo "[$TAG HOST TEST] FAIL: $1" >> "$LOG"; }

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
#   MODE halt     killed when the system says that it is halted
#   MODE silent   the same, 15 s later: not a line may come after that
#   MODE dead     killed when the kernel says that the timer does not tick (60 s at most)
#   MODE late     killed when the keyboard is done, one way or the other (60 s at most)
#   MODE reboot   QEMU ends at the restart
#   MODE shell    killed a while after the shell is there (the normal image)
# FROM=disk: the disk is tried first although the stick is connected.
FROM=stick
# LOCK=1: the disk says it is another maker's – a real SSD for DeSo OS, locked.  0: QEMU's own, open.
LOCK=1
# EXTRA / AFTER: another disk before / after the computer's (the kernel numbers them in this order).
EXTRA=()
AFTER=()
# The namespace of the computer's disk; OTHER_NS – an image that is a second one of the same controller.
NS=1
OTHER_NS=""
# What more the disk says about itself (-device options).
DISK_OPTS=""
# How the trace must end (tests/installdisk.py trace): empty, stopped, shutdown=N or unflushed=N.
END=""
# 0: a start of the normal image, no self-tests.
SELFTEST=1
second_disk() { SECOND=(-drive "file=$1,format=raw,if=none,id=vd1" -device nvme,id=nv1,serial=deso-other,use-intel-id=on -device nvme-ns,bus=nv1,drive=vd1,nsid=7); }

# Where a phase may write at all: nowhere, "DeSo boot", "DeSo system" or both.
where() {
  case "$1" in
    "install live"|"install try"|"install noerase"|"install tryrepair"|"install norepair"|"install copy"|"install nodisk") echo none ;;
    "install nofiles"|"install nosnap"|"install sound"|"install unsafe"|normal) echo none ;;
    "install repair"*) echo boot ;;
    "install timer dead") echo firmware ;;
    "install timer late") echo any ;;
    "install timer"*|"install prompt") echo none ;;
    "install files"|"install restore"|"install held "*) echo system ;;
    *) echo both ;;
  esac
}
# QEMU's word for it, not the kernel's: which commands reached the disks in the last start.
witness() { disk trace "$TRACE" "$NS,7" "$1" $END; }
# The judge of those traces first: a blind one would let everything pass.
judge() {
  local seen
  if seen="$(disk trace-test 2>&1)"; then ok "QEMU's trace: $seen"; else bad "QEMU's trace: $seen"; fi
}
boot() {
  local phase="$1" mode="$2" c t=0 off=0 stick=() target=() test=() id="" si=0 di=1 r=1 seen
  N=$((N + 1))
  Q="$W/q-$N.log"
  : > "$Q"
  cp "$OVMF_VARS" "$W/vars.fd"
  [ "$FROM" = stick ] || { si=1; di=0; }
  [ -z "$STICK_AT" ] || stick=(-device qemu-xhci,id=xhci -drive "if=none,id=stick,format=raw,file=$STICK_AT" -device usb-storage,bus=xhci.0,port=1,drive=stick,bootindex=$si)
  [ "$LOCK" = 0 ] || id=",use-intel-id=on"
  target=(-drive "file=$DISK_AT,format=raw,if=none,id=vd0")
  if [ "$NS" = 1 ]; then
    target+=(-device "nvme,serial=deso-target,drive=vd0,bootindex=$di$id$DISK_OPTS")
  else
    target+=(-device "nvme,id=nv0,serial=deso-target$id" -device "nvme-ns,bus=nv0,drive=vd0,nsid=$NS,bootindex=$di")
    target+=(-drive "file=$OTHER_NS,format=raw,if=none,id=vd9" -device "nvme-ns,bus=nv0,drive=vd9,nsid=$((NS + 2))")
  fi
  [ "$SELFTEST" = 0 ] || test=(-fw_cfg name=opt/deso/autotest,string=1 -fw_cfg "name=opt/deso/phase,string=$phase")
  TRACE="$W/trace"
  rm -f "$TRACE"
  qemu-system-x86_64 -machine q35 -m 512M -smp 2 "${ACCEL_ARGS[@]}" -nic none \
    -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE" \
    -drive if=pflash,format=raw,file="$W/vars.fd" \
    "${EXTRA[@]}" \
    "${target[@]}" \
    "${AFTER[@]}" \
    "${stick[@]}" \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    "${test[@]}" \
    -trace pci_nvme_io_cmd -trace pci_nvme_admin_cmd -trace pci_nvme_write -trace "pci_nvme_mmio_st*" -trace "pci_nvme_mmio_shutdown*" -D "$TRACE" \
    -serial stdio -display none -no-reboot < /dev/null > "$Q" 2>&1 &
  QPID=$!
  # A start that says nothing from DeSo OS in the first minute hangs in the firmware or in QEMU: no
  # use to wait for the long limit.  It is a failure like any other, never tried again.
  local limit=600 first=60 alive=0
  case "$mode" in dead|late) limit=60 ;; esac
  while kill -0 "$QPID" 2>/dev/null; do
    if [ "$mode" = power ] && grep -aq "POWER OFF at" "$Q"; then
      kill -9 "$QPID" 2>/dev/null; off=1; break
    fi
    if [ "$mode" = halt ] && grep -aq "System halted. You can switch the computer off" "$Q"; then
      sleep 1; kill -9 "$QPID" 2>/dev/null; off=1; break
    fi
    if [ "$mode" = silent ] && grep -aq "System halted. You can switch the computer off" "$Q"; then
      sleep 15; kill -9 "$QPID" 2>/dev/null
      if [ "$(tr -d '\r' < "$Q" | sed '1,/^System halted/d' | grep -ac .)" = 0 ]; then off=1; else
        echo "[$TAG HOST TEST] after the end: $(tr -d '\r' < "$Q" | sed '1,/^System halted/d' | head -n 1)" >> "$LOG"
      fi
      break
    fi
    if { [ "$mode" = dead ] && grep -aq "Switch the computer off, wait" "$Q"; } || { [ "$mode" = late ] && grep -aq "^\[KBD\] PS/2 keyboard" "$Q"; }; then
      sleep 1; kill -9 "$QPID" 2>/dev/null; off=1; break
    fi
    if [ "$mode" = shell ] && grep -aq "user-space shell (pid" "$Q"; then
      sleep 15; kill -9 "$QPID" 2>/dev/null; off=1; break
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
      echo "[$TAG HOST TEST] start $N ($phase): kernel panic" >> "$LOG"
      break
    fi
    if [ "$alive" = 0 ] && [ "$t" -ge $((first * 5)) ]; then
      if grep -aq "\[DeSo OS\]\|DSSEL:\|\[BOOT\]" "$Q"; then
        alive=1
      else
        kill -9 "$QPID" 2>/dev/null
        echo "[$TAG HOST TEST] start $N ($phase): stopped before DeSo OS - not a line from it in $first s (firmware or QEMU)" >> "$LOG"
        break
      fi
    fi
    if [ "$t" -ge $((limit * 5)) ]; then
      kill -9 "$QPID" 2>/dev/null
      echo "[$TAG HOST TEST] start $N ($phase): no end after $limit s" >> "$LOG"
      break
    fi
    sleep 0.2
    t=$((t + 1))
  done
  wait "$QPID" 2>/dev/null
  c=$?
  QPID=""
  echo "--- start $N: $phase" >> "$LOG"
  tr -d '\r' < "$Q" | grep -a "^\[INSTALL TEST\]\|^\[INSTALL\]\|^\[UPDATE TEST\]\|^DSSEL:\|^\[BOOT\]\|^\[TIME\] .*t\(imer\|he timer\|he PIT\)\|^\[CLOCK\] HPET had\|^\[RESET\]\|^\[FS\] /\|^\[FS\] disk\|^\[NVMe\] nvme0n1: [a-zN]" >> "$LOG"
  if seen="$(witness "$([ "$mode" = nothing ] && echo firmware || where "$phase")")"; then
    echo "[$TAG HOST TEST] QEMU saw: $seen" >> "$LOG"
  else
    bad "start $N ($phase): QEMU saw: $seen"
  fi
  case "$mode" in
    power|nothing|halt|silent|dead|late|shell) [ "$off" = 1 ] && r=0 ;;
    reboot) [ "$c" = 0 ] && grep -aq "Rebooting" "$Q" && r=0 ;;
    end) [ "$c" = 33 ] && r=0 ;;
  esac
  [ $r = 0 ] && return 0
  tr -d '\r' < "$Q" | tail -n 25 >> "$LOG"
  return 1
}

said() { tr -d '\r' < "$Q" | grep -a "^\[INSTALL TEST\] $1: .* PASS" | head -n 1 | sed "s/^\[INSTALL TEST\] $1: //; s/ PASS$//"; }

# from_stick STEP IMG WHAT…: one step from the stick; the rest of the disk unchanged, and the stick but for
# its "DeSo system" (/disk of a system started from it).
STICK_SUM=""
from_stick() {
  local step="$1" img="$2" what="$3" before
  before="$(disk others "$img")"
  STICK_AT="$STICK" DISK_AT="$img"
  if ! boot "install $step" end; then bad "$what: the start (install $step) failed"; return 1; fi
  if [ "$(disk others "$img")" != "$before" ]; then bad "$what: something outside the two partitions changed"; return 1; fi
  if [ "$(disk stick "$STICK")" != "$STICK_SUM" ]; then bad "$what: the stick changed"; return 1; fi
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
# (No `grep -q` at the end of a pipe: it stops reading, and with pipefail that is a failure now and then.)
refused() {
  local step="$1" img="$2" reason="$3" what="$4" before
  before="$(sum "$img")"
  [ -n "${DISK_AT:-}" ] || DISK_AT="$img"
  if ! boot "install $step" end; then bad "refused - $what: the start (install $step) failed"; DISK_AT=""; return 1; fi
  DISK_AT=""
  if ! tr -d '\r' < "$Q" | grep -a "^\[INSTALL TEST\] |" | grep -a "$reason" > /dev/null; then
    bad "refused - $what: another reason: $(tr -d '\r' < "$Q" | grep -a "^\[INSTALL TEST\] | desoinstall:" | tail -n 1)"
    return 1
  fi
  if [ "$(sum "$img")" != "$before" ]; then bad "refused - $what: the disk changed"; return 1; fi
  ok "refused - $what ($reason)"
}

# power STEP IMG [repair]: desoinstall (--repair) loses its power at STEP; the rest of the disk unchanged.
power() {
  local before
  before="$(disk others "$2")"
  STICK_AT="$STICK" DISK_AT="$2"
  if ! boot "install ${3:+repair }stop $1" power; then bad "power loss at $1: the step was not reached"; return 1; fi
  if [ "$(disk others "$2")" != "$before" ]; then bad "power loss at $1: something outside the two partitions changed"; return 1; fi
}
