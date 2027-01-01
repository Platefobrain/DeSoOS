# Sourced by tests/iommu-modes.sh and tests/iommu-mutants.sh: one short QEMU start of the
# self-test build in build/ with fw_cfg opt/deso/phase = "iommu CASE" – the kernel runs only
# IOMMU TEST ("only") or one case of IOMMU MODES TEST, then powers QEMU off (33 = PASS).
# The same fixed slots as tests/test.sh: e1000e 00:03.0, edu 00:06.0, xhci 00:07.0 (the boot
# stick), a second edu 00:08.0, a third 00:09.0; amd-iommu first when wanted (it takes the first free slot).

ACCEL="${ACCEL:-tcg}"
SMP="${SMP:-4}"
TIMEOUT="${TIMEOUT:-240}"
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
. "$ROOT/tests/iommu/device.sh"

# tests/test.sh (or QEMU from run-qemu.sh) still running?  It holds host port 58082, and
# this script rebuilds build/ under it.
if ! python3 -c 'import socket; s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.bind(("127.0.0.1", 58082))' 2>/dev/null; then
  echo "ERROR: another test or QEMU is already running (host port 58082 is busy)."
  echo "Wait for it to finish, or stop it: pkill qemu-system-x86"
  exit 3
fi

# run_phase CASE LOG WITH_IOMMU(1/0) – QEMU's exit code (33 PASS, 35 FAIL, 124 time-out).
run_phase() {
  local args=(qemu-system-x86_64 -machine q35 -m 512M -smp "$SMP" "${ACCEL_ARGS[@]}"
    -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE")
  if [ "$3" = 1 ]; then
    args+=(-device "$IOMMU_DEV" "${IOMMU_FW[@]}")
  fi
  args+=(-netdev user,id=net0 -device e1000e,netdev=net0,addr=03
    -device qemu-xhci,id=xhci,addr=07
    -drive if=none,id=usbboot,format=raw,file=fat:"$ROOT/build",readonly=on
    -device usb-storage,bus=xhci.0,port=1,drive=usbboot,bootindex=0
    -device edu,addr=06
    -device edu,addr=08
    -device edu,addr=09
    -device isa-debug-exit,iobase=0xf4,iosize=0x04
    -fw_cfg name=opt/deso/autotest,string=1
    -fw_cfg name=opt/deso/phase,string="iommu $1"
    -serial stdio -display none -no-reboot)
  rm -f "$ROOT/build/NvVars"
  timeout "$TIMEOUT" "${args[@]}" < /dev/null > "$2" 2>&1
}
