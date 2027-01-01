#!/usr/bin/env bash
# The kernel heap calibration (v0.91 quotas): QEMU with the same devices as tests/soak.sh, the boot
# self-tests skipped (fw_cfg opt/deso/phase = "memcal"); /bin/memcal (user/tests/memcal.rs) makes
# the heavy syscalls one after another on a quiet system, and the kernel's heap measurement prints
# how much heap one call held at once in a clean window ([MEM-CAL] lines; kernel/memory/heapacct.rs).
# A measurement, not a test – tests/test.sh does not run it.
#
#   tests/memcal.sh                    KVM (about 2 minutes)
#   ACCEL=tcg tests/memcal.sh          without KVM (slower; for comparison)
#   tests/memcal.sh --no-build         without ./build.sh --selftest first
#
# Exit codes: 0 = done, 1 = /bin/memcal or the kernel reported a failure, 2 = HANG (no line for
# 5 minutes), 3 = QEMU ended by itself or a host test server could not get its port, 4 = too long.
# The full log: logs/memcal.log; the [MEM-CAL] lines, largest first: logs/memcal-result.txt.
set -uo pipefail

T="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$T")"
cd "$ROOT"

BUILD=1
for arg in "$@"; do
  case "$arg" in
    --no-build) BUILD=0 ;;
    -h|--help) sed -n '2,15p' "$0"; exit 0 ;;
    *) echo "Unknown option: $arg"; exit 4 ;;
  esac
done

SMP="${SMP:-4}"
ACCEL="${ACCEL:-kvm}"
case "$ACCEL" in
  kvm)
    [ -w /dev/kvm ] || { echo "ACCEL=kvm: no access to /dev/kvm (sudo usermod -aG kvm $USER, then log out) - or ACCEL=tcg"; exit 4; }
    ACCEL_ARGS=(-accel kvm,kernel-irqchip=split -cpu host) ;;
  tcg) ACCEL_ARGS=(-accel tcg,thread=multi -cpu max) ;;
  *) echo "ACCEL: tcg or kvm (got: $ACCEL)"; exit 4 ;;
esac
TIMEOUT=900
HANG_S=300

if ! python3 -c 'import socket; s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.bind(("127.0.0.1", 58082))' 2>/dev/null; then
  echo "ERROR: another test or QEMU is already running (host port 58082 is busy)."
  echo "Wait for it to finish, or stop it: pkill qemu-system-x86"
  exit 4
fi

if [ "$BUILD" = 1 ]; then
  ./build.sh --selftest || { echo "ERROR: build failed"; exit 4; }
fi

OVMF_CODE="/usr/share/OVMF/OVMF_CODE_4M.fd"
[ -f "$OVMF_CODE" ] || OVMF_CODE="/usr/share/OVMF/OVMF_CODE.fd"
[ -f "$OVMF_CODE" ] || { echo "OVMF not found (sudo apt install ovmf)"; exit 4; }

# Own disk images (sparse) – tests/test.sh's, the soak's and your disk.img stay untouched.
SOAK_IMG="$ROOT/build-memcal-disk.img"
SOAK_NVME="$ROOT/build-memcal-nvme.img"
SOAK_USB="$ROOT/build-memcal-usb.img"
rm -f "$SOAK_IMG" "$SOAK_NVME" "$SOAK_USB"
truncate -s 512M "$SOAK_IMG"
truncate -s 64M "$SOAK_NVME"
python3 "$T/mkfat32.py" "$SOAK_USB" "$ROOT/build/user/sh" "$ROOT/build/user/usbd" "$ROOT/build/user/cat" || { echo "ERROR: mkfat32.py"; exit 4; }
rm -f "$ROOT/build/NvVars"

mkdir -p "$ROOT/logs"
LOG="$ROOT/logs/memcal.log"
RES="$ROOT/logs/memcal-result.txt"
MON="${TMPDIR:-/tmp}/deso-memcal-monitor-$$.sock"
rm -f "$MON"
: > "$LOG"

QEMU=(qemu-system-x86_64
  -machine q35 -m 512M -smp "$SMP"
  "${ACCEL_ARGS[@]}"
  -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE"
  -netdev user,id=net0,hostfwd=tcp:127.0.0.1:58082-:8081 -device e1000e,netdev=net0,mac=52:54:00:12:34:56
  -device qemu-xhci,id=xhci,p2=8,p3=8
  -drive if=none,id=usbboot,format=raw,file=fat:"$ROOT/build",readonly=on
  -device usb-storage,bus=xhci.0,port=1,drive=usbboot,bootindex=0
  -device usb-kbd,bus=xhci.0,port=2
  -device usb-hub,bus=xhci.0,port=3,id=hub1
  -device usb-mouse,bus=xhci.0,port=3.1
  -blockdev driver=file,filename="$SOAK_USB",node-name=usbtestf,read-only=on
  -blockdev driver=raw,file=usbtestf,node-name=usbtest,read-only=on
  -device usb-storage,bus=xhci.0,port=3.2,drive=usbtest,id=hubdisk
  -monitor unix:"$MON",server=on,wait=off
  -drive file="$SOAK_IMG",format=raw,if=none,id=vd0
  -device virtio-blk-pci,drive=vd0
  -drive file="$SOAK_NVME",format=raw,if=none,id=nv0
  -device nvme,serial=deso-test,drive=nv0
  -device edu,addr=06
  -device isa-debug-exit,iobase=0xf4,iosize=0x04
  -fw_cfg name=opt/deso/autotest,string=1
  -fw_cfg name=opt/deso/phase,string="memcal"
  -serial stdio -display none -no-reboot)

echo "Heap calibration in QEMU ($ACCEL, $SMP CPU) - log: $LOG"
START=$(date +%s)
# Network servers on the host (as in tests/test.sh): DNS, HTTP (/big, 1 MiB), UDP echo.
# Each creates $STUB_READY/<name> once its port is bound (tests/stubnet.py); QEMU starts
# only after all three have.
STUB_READY=$(mktemp -d)
export STUB_READY
python3 "$T/dns-stub.py" 53530 &
DNS_PID=$!
python3 "$T/http-stub.py" 58080 &
HTTP_PID=$!
python3 "$T/udp-stub.py" 58090 &
UDP_PID=$!
MISSING=""
for _ in $(seq 100); do
  MISSING=""
  for n in dns http udp; do
    [ -e "$STUB_READY/$n" ] || MISSING="$MISSING $n"
  done
  [ -z "$MISSING" ] && break
  sleep 0.1
done
rm -rf "$STUB_READY"
unset STUB_READY
if [ -n "$MISSING" ]; then
  echo "ERROR: host test servers not listening:$MISSING (a port is held by another program)."
  command -v ss > /dev/null && ss -tuanp 2>/dev/null | grep -E '127\.0\.0\.1:(53530|58080|58090)[[:space:]]'
  kill "$DNS_PID" "$HTTP_PID" "$UDP_PID" 2>/dev/null
  wait "$DNS_PID" "$HTTP_PID" "$UDP_PID" 2>/dev/null
  rm -f "$SOAK_IMG" "$SOAK_NVME" "$SOAK_USB" "$MON"
  exit 3
fi

"${QEMU[@]}" < /dev/null > "$LOG" 2>&1 &
QPID=$!

# Watch: QEMU ended / no new line for HANG_S / the whole time ran out.
RESULT=""
LAST_SIZE=0
LAST_CHANGE=$(date +%s)
while kill -0 "$QPID" 2>/dev/null; do
  sleep 5
  NOW=$(date +%s)
  SIZE=$(stat -c %s "$LOG" 2>/dev/null || echo 0)
  if [ "$SIZE" != "$LAST_SIZE" ]; then
    LAST_SIZE=$SIZE
    LAST_CHANGE=$NOW
  fi
  if [ $(( NOW - LAST_CHANGE )) -ge "$HANG_S" ]; then
    RESULT=hang
    break
  fi
  if [ $(( NOW - START )) -ge "$TIMEOUT" ]; then
    RESULT=timeout
    break
  fi
done

monitor() {
  python3 - "$MON" "$1" <<'EOF' 2>/dev/null
import socket, sys, time
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
s.settimeout(2)
for cmd in sys.argv[2].split(";"):
    s.sendall((cmd + "\n").encode())
    time.sleep(0.5)
out = b""
try:
    while True:
        d = s.recv(65536)
        if not d:
            break
        out += d
except Exception:
    pass
sys.stdout.write(out.decode("latin-1"))
EOF
}

CODE=0
if [ -n "$RESULT" ]; then
  # Stopped by us: the CPU state from the monitor into the log, then QEMU goes.
  {
    echo "=== memcal.sh: $RESULT - QEMU monitor dump ==="
    monitor "info status;info cpus;info registers -a"
  } >> "$LOG"
  kill "$QPID" 2>/dev/null
  sleep 1
  kill -9 "$QPID" 2>/dev/null
  wait "$QPID" 2>/dev/null
  CODE=$?
else
  wait "$QPID"
  CODE=$?
fi
kill "$DNS_PID" "$HTTP_PID" "$UDP_PID" 2>/dev/null
wait "$DNS_PID" "$HTTP_PID" "$UDP_PID" 2>/dev/null
rm -f "$SOAK_IMG" "$SOAK_NVME" "$SOAK_USB" "$MON"
TIME=$(( $(date +%s) - START ))

echo "--- last 30 lines of $LOG ---"
tail -n 30 "$LOG" | tr -d '\r'
echo "--- QEMU exit code $CODE, ${TIME} s ---"
VER=$(grep -a -m1 -o "DeSo OS v[0-9.]*" "$LOG" | head -n1 | sed 's/DeSo OS //')
# The calibration, largest held first (held_max_b is the number for the quotas).
{
  echo "# heap calibration ${VER:-?} accel=$ACCEL cpus=$SMP $(date -u +%Y-%m-%dT%H:%MZ)"
  grep -a "^\[MEM-CAL\]" "$LOG" | tr -d '\r' | sort -t= -k2 -n -r
  # What a call held when its task left the CPU in the middle (blocked / preempted).
  grep -a "^\[MEM-SWITCH\]" "$LOG" | tr -d '\r'
  grep -a "^\[RESULT-MEM\]" "$LOG" | tail -n1 | tr -d '\r'
  grep -a "^\[MEMCAL\]" "$LOG" | tr -d '\r'
} > "$RES"
grep -a "^\[MEM-CAL\]" "$RES" | head -n 25
grep -a "^\[MEM-SWITCH\]" "$RES" || true
grep -a "^\[MEMCAL\] ramdisk" "$RES" || true
grep -a "^\[RESULT-MEM\]" "$RES" | sed "s/\$/ run=memcal accel=$ACCEL cpus=$SMP/" || true
grep -a "^\[MEMCAL\] done" "$RES" || true
echo "All lines: logs/memcal-result.txt"

case "$RESULT" in
  hang) echo "HANG - no new line for ${HANG_S} s (monitor dump in logs/memcal.log)"; exit 2 ;;
  timeout) echo "TIMEOUT - the calibration did not end within ${TIMEOUT} s"; exit 4 ;;
esac
case "$CODE" in
  33) echo "DONE - heap calibration"; exit 0 ;;
  35) echo "FAIL - the calibration did not finish (logs/memcal.log)"
      grep -a -E "\[MEMCAL\]|FAIL|PANIC|\[EXC\]" "$LOG" | head -n 20 | tr -d '\r'
      exit 1 ;;
  *) echo "ERROR - QEMU ended by itself with code $CODE (crash / triple fault / reboot?)"; exit 3 ;;
esac
