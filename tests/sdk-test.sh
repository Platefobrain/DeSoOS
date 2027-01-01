#!/usr/bin/env bash
# The SDK outside the repository – builds a program from a copy of sdk/ alone and runs it on
# DeSo OS (docs/abi/SDK.md):
#
#   tests/sdk-test.sh
#   ACCEL=kvm tests/sdk-test.sh
#
# 1. A temporary directory gets sdk/ and nothing else; with an empty environment (a new HOME, no
#    CARGO_HOME, PATH only, working directory /) deso-build.sh makes a new program from the
#    template and builds it.  The result: a static ELF, the ABI 1.5 note, no path of the
#    repository or of the temporary directory in the file or in the build log; the refusals
#    (an existing directory, a bad name, no such file, not a .rs file); `new … --window` and the
#    build of the window template (desogui built next to desolib) and of a second program from
#    it; two misuses of desogui that must not build (a window's size written, a canvas in memory
#    outliving its buffer).
# 2. The refusal of a program with an interpreter (PT_INTERP, from a linker script that adds
#    one); the frozen SDK of ABI 1.0 (sdk/compat/abi-1.0 alone) builds programs/compat10.rs with
#    its own deso-build.sh.
# 3. QEMU (the self-test kernel – ./build.sh --selftest first) with a fresh DeSoFS volume on
#    the virtio disk, a network card and the programs in the fw_cfg files opt/deso/sdkprog and
#    opt/deso/compatprog: SDK TEST copies the first to /disk/bin through the shell and runs it
#    by name, then runs compat10 from /disk/bin through the real init; the two window
#    programs (opt/deso/guiprog, opt/deso/guiprog2) run at once under `init testgui` – two
#    windows on the desktop, the second's first frame (logs/test-sdk.log).
# Ends with the self-test build in build/ (as tests/test.sh leaves it).
set -uo pipefail

T="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$T")"
cd "$ROOT"

ACCEL="${ACCEL:-tcg}"
case "$ACCEL" in
  kvm) ACCEL_ARGS=(-accel kvm,kernel-irqchip=split -cpu host) ;;
  tcg) ACCEL_ARGS=(-accel tcg,thread=multi -cpu max) ;;
  *) echo "ACCEL: kvm or tcg (got: $ACCEL)"; exit 3 ;;
esac
OVMF_CODE="/usr/share/OVMF/OVMF_CODE_4M.fd"
[ -f "$OVMF_CODE" ] || OVMF_CODE="/usr/share/OVMF/OVMF_CODE.fd"
[ -f "$OVMF_CODE" ] || { echo "OVMF not found (sudo apt install ovmf)"; exit 3; }

mkdir -p logs
LOG="$ROOT/logs/test-sdk.log"
: > "$LOG"
W="$(mktemp -d /tmp/deso-sdk-test.XXXXXX)"
trap 'rm -rf "$W"' EXIT
PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); echo "[SDK HOST TEST] $1 PASS" >> "$LOG"; }
bad() { FAIL=$((FAIL + 1)); echo "[SDK HOST TEST] FAIL: $1" >> "$LOG"; }

# ------------------------------------------------------------------ 1. outside the repository
cp -r "$ROOT/sdk" "$W/sdk"
rm -rf "$W/sdk/template/build"
mkdir -p "$W/home"
# Only PATH (rustc, objcopy, readelf) and a new HOME; rustup finds its toolchain through
# RUSTUP_HOME, which defaults to ~/.rustup – handed over when it exists.
ENVV=(env -i "PATH=$PATH" "HOME=$W/home")
[ -n "${RUSTUP_HOME:-}" ] && ENVV+=("RUSTUP_HOME=$RUSTUP_HOME")
[ -z "${RUSTUP_HOME:-}" ] && [ -d "$HOME/.rustup" ] && ENVV+=("RUSTUP_HOME=$HOME/.rustup")
[ -n "${RUSTUP_TOOLCHAIN:-}" ] && ENVV+=("RUSTUP_TOOLCHAIN=$RUSTUP_TOOLCHAIN")
run() { (cd / && "${ENVV[@]}" "$@"); }

APP="$W/apps/sdkhello"
if run "$W/sdk/deso-build.sh" new "$APP" > "$W/new.log" 2>&1 && [ -f "$APP/main.rs" ]; then
  ok "new: $APP/main.rs from the template"
else
  bad "new: $(cat "$W/new.log")"
fi
if run "$W/sdk/deso-build.sh" build "$APP/main.rs" > "$W/build.log" 2>&1; then
  ok "build: $(grep -o 'sdkhello ([0-9]* B, DeSo OS ABI [0-9.]*)' "$W/build.log")"
else
  bad "build: $(tail -n 5 "$W/build.log")"
fi
PROG="$APP/build/sdkhello"
if [ -f "$PROG" ] && readelf -h "$PROG" | grep -q EXEC && [ "$(readelf -lW "$PROG" | grep -c INTERP)" = 0 ]; then
  ok "a static ELF (ET_EXEC, no interpreter)"
else
  bad "not a static ELF"
fi
if readelf -nW "$PROG" 2>/dev/null | grep -A1 "^ *DeSo .*0x00000008" | grep -q "description data: 01 00 05 00 00 00 00 00"; then
  ok "the ABI 1.5 note (DeSo, type 1: 1.5, flags 0)"
else
  bad "no ABI 1.5 note: $(readelf -nW "$PROG" 2>&1 | tail -n 3)"
fi
leak=""
for f in "$PROG" "$PROG.full" "$W/build.log"; do
  [ -f "$f" ] || continue
  grep -aq "$ROOT" "$f" && leak="$leak $f:repository"
  grep -aq "$W" "$f" && [ "$f" != "$W/build.log" ] && leak="$leak $f:temporary directory"
done
if [ -z "$leak" ]; then ok "no path of the repository in the program or the log, no build path in the program"; else bad "paths in:$leak"; fi
[ ! -e "$W/home/.cargo" ] && ok "nothing written to HOME (no cargo, no downloads)" || bad "something wrote $W/home/.cargo"

# A program with a window: the window template, desogui built next to desolib.
WAPP="$W/apps/sdkwindow"
WPROG="$WAPP/build/sdkwindow"
if run "$W/sdk/deso-build.sh" new "$WAPP" --window > "$W/neww.log" 2>&1 && grep -q "use desogui::" "$WAPP/main.rs"; then
  ok "new --window: $WAPP/main.rs from the window template"
else
  bad "new --window: $(cat "$W/neww.log")"
fi
if run "$W/sdk/deso-build.sh" build "$WAPP/main.rs" > "$W/buildw.log" 2>&1 \
  && readelf -nW "$WPROG" 2>/dev/null | grep -A1 "^ *DeSo .*0x00000008" | grep -q "description data: 01 00 05 00 00 00 00 00" \
  && grep -aq "(desogui " "$WPROG" && ! grep -aq "$ROOT" "$WPROG" && ! grep -aq "$W" "$WPROG"; then
  ok "build of the window template: $(grep -o 'sdkwindow ([0-9]* B, DeSo OS ABI [0-9.]*)' "$W/buildw.log"), desogui in it, no build path"
else
  bad "build of the window template: $(tail -n 5 "$W/buildw.log")"
fi
# A second, independent program from the same template (SDK TEST runs the two at once).
WPROG2="$W/apps/sdkwindow2/build/sdkwindow2"
if run "$W/sdk/deso-build.sh" new "$W/apps/sdkwindow2" --window > "$W/neww2.log" 2>&1 \
  && run "$W/sdk/deso-build.sh" build "$W/apps/sdkwindow2/main.rs" > "$W/buildw2.log" 2>&1 && [ -f "$WPROG2" ]; then
  ok "a second window program: $(grep -o 'sdkwindow2 ([0-9]* B, DeSo OS ABI [0-9.]*)' "$W/buildw2.log")"
else
  bad "a second window program: $(tail -n 5 "$W/neww2.log" "$W/buildw2.log")"
fi

# desogui cannot be misused without `unsafe`: a window's size is not writable (pixels() could
# reach past the buffer) and a canvas in memory cannot outlive its buffer – both must not build.
misuse() { # $1 = name, $2 = the compiler's error code, $3 = what; the program on stdin
  mkdir -p "$W/apps/$1"
  cat > "$W/apps/$1/main.rs"
  if run "$W/sdk/deso-build.sh" build "$W/apps/$1/main.rs" > "$W/$1.log" 2>&1; then
    bad "$3: it was built"
  elif grep -q "error\[$2\]" "$W/$1.log" && [ ! -e "$W/apps/$1/build/$1" ]; then
    ok "$3: refused by the compiler ($2)"
  else
    bad "$3: $(grep -m1 '^error' "$W/$1.log")"
  fi
}
misuse badsize E0616 "writing a window's width" <<'RUST'
#![no_std]
#![no_main]
#[macro_use]
extern crate desolib;
use desogui::Gui;
entry!(main);
fn main(_args: desolib::Args) -> i32 {
    let Ok(mut g) = Gui::connect() else { return 1 };
    let Ok(mut w) = g.create(64, 64, "badsize") else { return 1 };
    w.w = 100000;
    w.pixels()[99999] = 1;
    0
}
RUST
misuse badlife E0597 "a canvas in memory outliving its buffer" <<'RUST'
#![no_std]
#![no_main]
#[macro_use]
extern crate desolib;
use desogui::Canvas;
entry!(main);
fn main(_args: desolib::Args) -> i32 {
    let mut c = {
        let mut px = [0u32; 16];
        let Some(c) = Canvas::in_memory(&mut px, 4, 4) else { return 1 };
        c
    };
    c.fill(0, 0, 4, 4, 1);
    0
}
RUST

# Refusals.
refuse() { # $1 = what, $2... = arguments, the message must contain $MSG
  if run "$W/sdk/deso-build.sh" "${@:2}" > "$W/r.log" 2>&1; then bad "$1 accepted"
  elif grep -q "$MSG" "$W/r.log"; then ok "$1 refused ($(head -n 1 "$W/r.log" | cut -c1-90))"
  else bad "$1: $(cat "$W/r.log")"; fi
}
MSG="exists" refuse "new into an existing directory" new "$APP"
MSG="a program name" refuse "a bad name" new "$W/apps/Bad Name"
MSG="no such file" refuse "a missing file" build "$W/apps/none.rs"
printf 'x\n' > "$W/apps/x.txt"
MSG="not a .rs file" refuse "not a .rs file" build "$W/apps/x.txt"
# A program with an interpreter (PT_INTERP): a copy of the SDK whose linker script adds one.
cp -r "$W/sdk" "$W/sdk-interp"
sed -i '/^PHDRS/{n;s/^{/{\n    interp PT_INTERP FLAGS(4);/}' "$W/sdk-interp/desolib/link.ld"
sed -i 's/^    \.rodata : ALIGN(4096)/    .interp : { BYTE(0x2f) BYTE(0x6c) BYTE(0) } :rodata :interp\n\n&/' "$W/sdk-interp/desolib/link.ld"
if run "$W/sdk-interp/deso-build.sh" build "$APP/main.rs" -o "$W/interp" > "$W/r.log" 2>&1; then bad "a program with PT_INTERP accepted"
elif grep -q "has an interpreter (PT_INTERP)" "$W/r.log" && readelf -lW "$W/interp/sdkhello.full" | grep -q INTERP && [ ! -e "$W/interp/sdkhello" ]; then
  ok "a program with an interpreter refused ($(head -n 1 "$W/r.log" | cut -c1-90))"
else bad "PT_INTERP: $(cat "$W/r.log")"; fi

# ------------------------------------------------------------------ the frozen SDK of ABI 1.0
# sdk/compat/abi-1.0 alone (tools/abigen.py guards it with sdk/compat/abi-1.0.lock), built with
# its own deso-build.sh; SDK TEST 2/3 runs the program on this system.
cp -r "$ROOT/sdk/compat/abi-1.0" "$W/compat"
rm -rf "$W/compat/programs/build"
COMPAT="$W/compat/programs/build/compat10"
if run bash "$W/compat/deso-build.sh" build "$W/compat/programs/compat10.rs" > "$W/compat.log" 2>&1 \
  && readelf -nW "$COMPAT" 2>/dev/null | grep -A1 "^ *DeSo .*0x00000008" | grep -q "description data: 01 00 00 00 00 00 00 00" \
  && ! grep -aq "$ROOT" "$COMPAT"; then
  ok "the frozen SDK of ABI 1.0 builds compat10 ($(stat -c %s "$COMPAT") B, ABI 1.0 note)"
else
  bad "the frozen SDK of ABI 1.0: $(tail -n 5 "$W/compat.log")"
fi

# ------------------------------------------------------------------ 3. on DeSo OS
if ! ./build.sh --selftest > "$W/selftest.log" 2>&1; then
  tail -n 20 "$W/selftest.log"
  bad "./build.sh --selftest"
elif ! python3 tools/mkdesofs.py "$W/disk.img" --blocks 16384 > "$W/fmt.log" 2>&1; then
  bad "tools/mkdesofs.py: $(cat "$W/fmt.log")"
elif [ ! -f "$PROG" ] || [ ! -f "$COMPAT" ] || [ ! -f "$WPROG" ] || [ ! -f "$WPROG2" ]; then
  bad "no program to run"
else
  timeout 600 qemu-system-x86_64 -machine q35 -m 512M -smp 2 "${ACCEL_ARGS[@]}" \
    -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE" \
    -device qemu-xhci,id=xhci \
    -drive if=none,id=usbboot,format=raw,file=fat:"$ROOT/build",readonly=on \
    -device usb-storage,bus=xhci.0,port=1,drive=usbboot,bootindex=0 \
    -drive file="$W/disk.img",format=raw,if=none,id=vd0 -device virtio-blk-pci,drive=vd0 \
    -netdev user,id=net0 -device e1000e,netdev=net0,mac=52:54:00:12:34:56 \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -fw_cfg name=opt/deso/autotest,string=1 \
    -fw_cfg "name=opt/deso/phase,string=sdk sdkhello" \
    -fw_cfg "name=opt/deso/sdkprog,file=$PROG" \
    -fw_cfg "name=opt/deso/compatprog,file=$COMPAT" \
    -fw_cfg "name=opt/deso/guiprog,file=$WPROG" \
    -fw_cfg "name=opt/deso/guiprog2,file=$WPROG2" \
    -serial stdio -display none -no-reboot < /dev/null > "$W/qemu.log" 2>&1
  c=$?
  tr -d '\r' < "$W/qemu.log" | grep -a "^\[SDK TEST\]" >> "$LOG"
  if [ "$c" = 33 ]; then ok "on DeSo OS ($ACCEL): copied to /disk/bin by the shell, run by name; compat10 of the frozen SDK runs; two window programs at once"
  else bad "on DeSo OS: QEMU code $c"; tr -d '\r' < "$W/qemu.log" | tail -n 15 >> "$LOG"; fi
fi

cat "$LOG"
if [ "$FAIL" = 0 ]; then
  echo "PASS - $PASS checks (logs/test-sdk.log)"
  exit 0
fi
echo "FAIL - $FAIL of $((PASS + FAIL)) checks failed (logs/test-sdk.log)"
exit 1
