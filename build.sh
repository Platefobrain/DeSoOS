#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
cd "$ROOT"

# ./build.sh                 -> regular kernel (no self-tests)
# ./build.sh --selftest      -> kernel with self-tests (results on serial)
# ./build.sh --autostress=60 -> 5 s after boot runs a stress test on its own
#                               (60 s) and prints the result, `cpus` and `mem` on
#                               the screen - e.g. a laptop without a working keyboard.
#                               Same thing: DESO_AUTOSTRESS=60 ./make-usb.sh ...
# ./build.sh --autosoak=3600  -> before init runs the soak test (3600 s) on a RAM disk
#                               (real hardware; the computer's disks are not touched),
#                               the result on the screen, then the system starts as usual.
#                               Same thing: DESO_AUTOSOAK=3600 ./make-usb.sh ...
SELFTEST_CFG=()
MODE="normal"
for arg in "$@"; do
  case "$arg" in
    --selftest) SELFTEST_CFG=(--cfg selftest); MODE="selftest" ;;
    --autostress) DESO_AUTOSTRESS=60 ;;
    --autostress=*) DESO_AUTOSTRESS="${arg#--autostress=}" ;;
    --autosoak=*) DESO_AUTOSOAK="${arg#--autosoak=}" ;;
    -h|--help) sed -n '7,16p' "$0"; exit 0 ;;
    *) echo "Unknown option: $arg (use --selftest, --autostress=S or --autosoak=S)"; exit 1 ;;
  esac
done
export DESO_AUTOSTRESS="${DESO_AUTOSTRESS:-0}"
case "$DESO_AUTOSTRESS" in
  ''|*[!0-9]*) echo "--autostress: give a number of seconds (got: $DESO_AUTOSTRESS)"; exit 1 ;;
esac
export DESO_AUTOSOAK="${DESO_AUTOSOAK:-0}"
case "$DESO_AUTOSOAK" in
  ''|*[!0-9]*) echo "--autosoak: give a number of seconds (got: $DESO_AUTOSOAK)"; exit 1 ;;
esac
if [ "$DESO_AUTOSOAK" != 0 ] && [ "$DESO_AUTOSOAK" -lt 60 ]; then
  echo "--autosoak: at least 60 seconds (got: $DESO_AUTOSOAK)"; exit 1
fi
if [ "$DESO_AUTOSOAK" != 0 ] && [ "$DESO_AUTOSTRESS" != 0 ]; then
  echo "--autosoak and --autostress together: choose one"; exit 1
fi
# DESO_PKG_MUTANT (tests/pkg-test.sh --mutants): only with --selftest, only a known name.
if [ -n "${DESO_PKG_MUTANT:-}" ]; then
  case "$DESO_PKG_MUTANT" in
    sig|serial|expires|paths|order|hash|prevhash|prevgc) ;;
    *) echo "DESO_PKG_MUTANT: sig, serial, expires, paths, order, hash, prevhash or prevgc (got: $DESO_PKG_MUTANT)"; exit 1 ;;
  esac
  [ "$MODE" = "selftest" ] || { echo "DESO_PKG_MUTANT only with --selftest"; exit 1; }
fi
# DESO_RELIAB_MUTANT (tests/reliability-mutants.sh): one reliability rule switched off – only
# with --selftest, only a known name; the kernel, desolib and init get it.
RELIAB_CFG=()
if [ -n "${DESO_RELIAB_MUTANT:-}" ]; then
  case "$DESO_RELIAB_MUTANT" in
    nolimit|noservices|nocheck|noheartbeat|stoporder) ;;
    *) echo "DESO_RELIAB_MUTANT: nolimit, noservices, nocheck, noheartbeat or stoporder (got: $DESO_RELIAB_MUTANT)"; exit 1 ;;
  esac
  [ "$MODE" = "selftest" ] || { echo "DESO_RELIAB_MUTANT only with --selftest"; exit 1; }
  RELIAB_CFG=(--cfg "reliab_mutant=\"$DESO_RELIAB_MUTANT\"")
fi
RELIAB_CHECK='cfg(reliab_mutant, values("nolimit", "noservices", "nocheck", "noheartbeat", "stoporder"))'
# DESO_IOMMU_MUTANT (tests/iommu-mutants.sh): one rule of the DMA isolation switched off – only
# with --selftest, only a known name; the kernel gets it.
IOMMU_MUTANT_CFG=()
if [ -n "${DESO_IOMMU_MUTANT:-}" ]; then
  case "$DESO_IOMMU_MUTANT" in
    noattach|noinval|freefirst|noquarantine|nodomaininval|requirefallback|unitsplain|barefault) ;;
    *) echo "DESO_IOMMU_MUTANT: noattach, noinval, freefirst, noquarantine, nodomaininval, requirefallback, unitsplain or barefault (got: $DESO_IOMMU_MUTANT)"; exit 1 ;;
  esac
  [ "$MODE" = "selftest" ] || { echo "DESO_IOMMU_MUTANT only with --selftest"; exit 1; }
  IOMMU_MUTANT_CFG=(--cfg "iommu_mutant=\"$DESO_IOMMU_MUTANT\"")
fi
IOMMU_MUTANT_CHECK='cfg(iommu_mutant, values("noattach", "noinval", "freefirst", "noquarantine", "nodomaininval", "requirefallback", "unitsplain", "barefault"))'
# DESO_GUI_MUTANT (tests/gui-mutants.sh): one rule of the screen or the window service switched
# off – only with --selftest, only a known name; the kernel and windowd get it.
GUI_MUTANT_CFG=()
GUI_MUTANTS="presentshown nosizecheck noconsole keysall noclamp rwmap nograb nolost nohover"
if [ -n "${DESO_GUI_MUTANT:-}" ]; then
  case " $GUI_MUTANTS " in
    *" $DESO_GUI_MUTANT "*) ;;
    *) echo "DESO_GUI_MUTANT: one of $GUI_MUTANTS (got: $DESO_GUI_MUTANT)"; exit 1 ;;
  esac
  [ "$MODE" = "selftest" ] || { echo "DESO_GUI_MUTANT only with --selftest"; exit 1; }
  GUI_MUTANT_CFG=(--cfg "gui_mutant=\"$DESO_GUI_MUTANT\"")
fi
GUI_MUTANT_CHECK='cfg(gui_mutant, values("presentshown", "nosizecheck", "noconsole", "keysall", "noclamp", "rwmap", "nograb", "nolost", "nohover"))'
# DESO_MEM_MUTANT (tests/mem-mutants.sh): one rule of the kernel heap gate switched off – only
# with --selftest, only a known name; the kernel gets it.
MEM_MUTANT_CFG=()
MEM_MUTANTS="noadmit noreserve leakreserve doublerelease ungated smallquota sleepheld bigbounded holdwait nolargepath leaklarge noflush freebeforeflush noguard doublecount flushlocked noalign norollback budgetskip"
if [ -n "${DESO_MEM_MUTANT:-}" ]; then
  case " $MEM_MUTANTS " in
    *" $DESO_MEM_MUTANT "*) ;;
    *) echo "DESO_MEM_MUTANT: one of $MEM_MUTANTS (got: $DESO_MEM_MUTANT)"; exit 1 ;;
  esac
  [ "$MODE" = "selftest" ] || { echo "DESO_MEM_MUTANT only with --selftest"; exit 1; }
  MEM_MUTANT_CFG=(--cfg "mem_mutant=\"$DESO_MEM_MUTANT\"")
fi
MEM_MUTANT_CHECK='cfg(mem_mutant, values("noadmit", "noreserve", "leakreserve", "doublerelease", "ungated", "smallquota", "sleepheld", "bigbounded", "holdwait", "nolargepath", "leaklarge", "noflush", "freebeforeflush", "noguard", "doublecount", "flushlocked", "noalign", "norollback", "budgetskip"))'
# DESO_FS_MUTANT (tests/fs-mutants.sh): one rule of rename / write_atomic / the cleanup of its
# temporary files switched off – only with --selftest, only a known name; the kernel gets it.
FS_MUTANT_CFG=()
FS_MUTANTS="renamenoncommit renametwocommits tmpnoclean tmpcleanall renameatnoright tmponebatch tmpnodepth tmpbatchbytes dropflat nofreeguard ncnodeinval ncnameinval ncwriteinsert checknostop checknoclaim"
if [ -n "${DESO_FS_MUTANT:-}" ]; then
  case " $FS_MUTANTS " in
    *" $DESO_FS_MUTANT "*) ;;
    *) echo "DESO_FS_MUTANT: one of $FS_MUTANTS (got: $DESO_FS_MUTANT)"; exit 1 ;;
  esac
  [ "$MODE" = "selftest" ] || { echo "DESO_FS_MUTANT only with --selftest"; exit 1; }
  FS_MUTANT_CFG=(--cfg "fs_mutant=\"$DESO_FS_MUTANT\"")
fi
FS_MUTANT_CHECK='cfg(fs_mutant, values("renamenoncommit", "renametwocommits", "tmpnoclean", "tmpcleanall", "renameatnoright", "tmponebatch", "tmpnodepth", "tmpbatchbytes", "dropflat", "nofreeguard", "ncnodeinval", "ncnameinval", "ncwriteinsert", "checknostop", "checknoclaim"))'
# DESO_CLOCK_MUTANT (tests/clock-mutants.sh): the old tick rule back – only with --selftest, only
# a known name; the kernel gets it.
CLOCK_MUTANT_CFG=()
CLOCK_MUTANTS="clockfloor"
if [ -n "${DESO_CLOCK_MUTANT:-}" ]; then
  case " $CLOCK_MUTANTS " in
    *" $DESO_CLOCK_MUTANT "*) ;;
    *) echo "DESO_CLOCK_MUTANT: one of $CLOCK_MUTANTS (got: $DESO_CLOCK_MUTANT)"; exit 1 ;;
  esac
  [ "$MODE" = "selftest" ] || { echo "DESO_CLOCK_MUTANT only with --selftest"; exit 1; }
  CLOCK_MUTANT_CFG=(--cfg "clock_mutant=\"$DESO_CLOCK_MUTANT\"")
fi
CLOCK_MUTANT_CHECK='cfg(clock_mutant, values("clockfloor"))'
# DESO_INSTALL_MUTANT (tests/install-test.sh --mutants): one rule of the installer switched off –
# only with --selftest, only a known name; the kernel and desoinstall get it.
# foreignpartition – a write to a DeSo partition may go past its end; earlystate – a valid STATE
# is written first; otherdisk – /disk is the first "DeSo system" of any disk; overlap – overlapping
# partitions are not noticed; keepstate – the old STATE stays; noclaim – the partitions are not held.
# The rest belong to tests/recovery-test.sh --mutants: repairall – a repair of the start also formats
# "DeSo system"; grantstays – the writes of a `desofs repair` stay given; restorenoclaim – `desofs
# snapshot restore` does not hold its partition; espopen – every program may write to /esp; binopen –
# /bin is not sealed; snapnoclaim – `desofs snapshot create` / `delete` do not hold an unmounted volume.
# Again tests/install-test.sh: lateio – the disk works on after a command it did not finish in time;
# openhalt – writes go on between the last sync and the end; noshutdown – the disks are not told of it;
# keepmaster – a controller that fails while it is set up keeps its access to memory.
# The start and the end: hpetlegacy – the HPET keeps the PIT's interrupt (and nothing is repaired); notickcheck –
# nobody looks whether the timer ticks; haltone – `halt` stops its own processor only; promptlost – the
# edited line is not drawn again below a kernel message.
INSTALL_MUTANT_CFG=()
INSTALL_MUTANTS="foreignpartition earlystate otherdisk overlap keepstate noclaim repairall grantstays restorenoclaim espopen binopen snapnoclaim lateio openhalt noshutdown keepmaster hpetlegacy notickcheck haltone promptlost"
if [ -n "${DESO_INSTALL_MUTANT:-}" ]; then
  case " $INSTALL_MUTANTS " in
    *" $DESO_INSTALL_MUTANT "*) ;;
    *) echo "DESO_INSTALL_MUTANT: one of $INSTALL_MUTANTS (got: $DESO_INSTALL_MUTANT)"; exit 1 ;;
  esac
  [ "$MODE" = "selftest" ] || { echo "DESO_INSTALL_MUTANT only with --selftest"; exit 1; }
  INSTALL_MUTANT_CFG=(--cfg "install_mutant=\"$DESO_INSTALL_MUTANT\"")
fi
INSTALL_MUTANT_CHECK='cfg(install_mutant, values("foreignpartition", "earlystate", "otherdisk", "overlap", "keepstate", "noclaim", "repairall", "grantstays", "restorenoclaim", "espopen", "binopen", "snapnoclaim", "lateio", "openhalt", "noshutdown", "keepmaster", "hpetlegacy", "notickcheck", "haltone", "promptlost"))'
# DESO_BOOT_MUTANT (tests/update-test.sh --mutants): one rule of the A/B start switched off.
# noabfallback – the selector (boot/dssel.rs) never rejects a trial that did not confirm;
# nobootsig – the selector does not check a slot's signature; hungok – init confirms a start
# without waiting for its services' heartbeat answers; okonce – init asks once, even after an
# error that may pass.
BOOT_MUTANTS="noabfallback nobootsig hungok okonce"
# The firmware's target has no SSE registers: DeSoCrypto's plain code, as in the kernel.
BOOT_RUSTFLAGS="--cfg desocrypto_no_simd"
BOOT_INIT_CFG=()
if [ -n "${DESO_BOOT_MUTANT:-}" ]; then
  case " $BOOT_MUTANTS " in
    *" $DESO_BOOT_MUTANT "*) ;;
    *) echo "DESO_BOOT_MUTANT: one of $BOOT_MUTANTS (got: $DESO_BOOT_MUTANT)"; exit 1 ;;
  esac
  [ "$MODE" = "selftest" ] || { echo "DESO_BOOT_MUTANT only with --selftest"; exit 1; }
  case "$DESO_BOOT_MUTANT" in
    hungok|okonce) BOOT_INIT_CFG=(--cfg "boot_mutant=\"$DESO_BOOT_MUTANT\"") ;;
    *) BOOT_RUSTFLAGS="$BOOT_RUSTFLAGS --cfg boot_mutant=\"$DESO_BOOT_MUTANT\"" ;;
  esac
fi

# DESO_LOCK_MUTANT (tests/lock-mutants.sh): the lock holder watch never says "stopped" – only
# with --selftest.
LOCK_MUTANT_CFG=()
LOCK_MUTANTS="lockstopnever"
if [ -n "${DESO_LOCK_MUTANT:-}" ]; then
  case " $LOCK_MUTANTS " in
    *" $DESO_LOCK_MUTANT "*) ;;
    *) echo "DESO_LOCK_MUTANT: one of $LOCK_MUTANTS (got: $DESO_LOCK_MUTANT)"; exit 1 ;;
  esac
  [ "$MODE" = "selftest" ] || { echo "DESO_LOCK_MUTANT only with --selftest"; exit 1; }
  LOCK_MUTANT_CFG=(--cfg "lock_mutant=\"$DESO_LOCK_MUTANT\"")
fi
LOCK_MUTANT_CHECK='cfg(lock_mutant, values("lockstopnever"))'
# DESO_AUDIO_MUTANT (tests/audio-mutants.sh): one rule of the sound service switched off – only
# with --selftest, only a known name; audiod gets it.
AUDIO_MUTANT_CFG=()
AUDIO_MUTANTS="nobdlcheck nostop nowrap rawvolume nocrst nojackmute unsolanswer timeoutempty"
if [ -n "${DESO_AUDIO_MUTANT:-}" ]; then
  case " $AUDIO_MUTANTS " in
    *" $DESO_AUDIO_MUTANT "*) ;;
    *) echo "DESO_AUDIO_MUTANT: one of $AUDIO_MUTANTS (got: $DESO_AUDIO_MUTANT)"; exit 1 ;;
  esac
  [ "$MODE" = "selftest" ] || { echo "DESO_AUDIO_MUTANT only with --selftest"; exit 1; }
  AUDIO_MUTANT_CFG=(--cfg "audio_mutant=\"$DESO_AUDIO_MUTANT\"")
fi
AUDIO_MUTANT_CHECK='cfg(audio_mutant, values("nobdlcheck", "nostop", "nowrap", "rawvolume", "nocrst", "nojackmute", "unsolanswer", "timeoutempty"))'
# The random number generator's trust policy (kernel/random.rs): 0 = the source is still
# mixed into the pool, but its entropy is not counted.  DESO_TRUST_CPU – RDSEED;
# DESO_TRUST_BOOTLOADER – the firmware's RNG (RAW algorithm).  Default 1 (counted).
export DESO_TRUST_CPU="${DESO_TRUST_CPU:-1}"
export DESO_TRUST_BOOTLOADER="${DESO_TRUST_BOOTLOADER:-1}"
case "$DESO_TRUST_CPU$DESO_TRUST_BOOTLOADER" in
  00|01|10|11) ;;
  *) echo "DESO_TRUST_CPU / DESO_TRUST_BOOTLOADER: 0 or 1 (got: $DESO_TRUST_CPU / $DESO_TRUST_BOOTLOADER)"; exit 1 ;;
esac
if [ "$DESO_TRUST_CPU$DESO_TRUST_BOOTLOADER" != 11 ]; then
  echo "Random numbers: RDSEED counted: $DESO_TRUST_CPU, firmware RNG counted: $DESO_TRUST_BOOTLOADER"
fi
# DESO_IOMMU – DMA isolation of the devices of services (kernel/iommu/):
#   auto     (default) use the IOMMU when it works, otherwise run as before and say so
#   require  no working IOMMU = services get no DMA buffers
#   off      the kernel does not touch the IOMMU – diagnostics only
export DESO_IOMMU="${DESO_IOMMU:-auto}"
case "$DESO_IOMMU" in
  auto|require|off) ;;
  *) echo "DESO_IOMMU: auto, require or off (got: $DESO_IOMMU)"; exit 1 ;;
esac
if [ "$DESO_IOMMU" != auto ]; then
  echo "IOMMU mode: $DESO_IOMMU"
fi
# DESO_BUILD_TAG=NAME – the build's own name, shown by `ver` (up to 8 letters / digits;
# tests/make-usb-test.sh tells two builds apart with it).  Unset – no name.
if [ -n "${DESO_BUILD_TAG:-}" ]; then
  case "$DESO_BUILD_TAG" in
    *[!A-Za-z0-9]*) echo "DESO_BUILD_TAG: letters and digits only (got: $DESO_BUILD_TAG)"; exit 1 ;;
  esac
  [ "${#DESO_BUILD_TAG}" -le 8 ] || { echo "DESO_BUILD_TAG: at most 8 characters (got: $DESO_BUILD_TAG)"; exit 1; }
  export DESO_BUILD_TAG
  echo "Build tag: $DESO_BUILD_TAG"
fi
# DESO_STRESS_POOL=P – stress with P processes per CPU (full load);
# unset / 0 = comparison mode (3 per CPU, at most 48 – the default).
export DESO_STRESS_POOL="${DESO_STRESS_POOL:-0}"
case "$DESO_STRESS_POOL" in
  ''|*[!0-9]*) echo "DESO_STRESS_POOL: give a number of processes per CPU (got: $DESO_STRESS_POOL)"; exit 1 ;;
esac
if [ "$DESO_AUTOSTRESS" != 0 ]; then
  if [ "$DESO_STRESS_POOL" != 0 ]; then
    echo "Build: $MODE + stress ${DESO_AUTOSTRESS} s after boot, FULL load (${DESO_STRESS_POOL} processes per CPU)"
  else
    echo "Build: $MODE + automatic stress test ${DESO_AUTOSTRESS} s after boot (comparison mode)"
  fi
elif [ "$DESO_AUTOSOAK" != 0 ]; then
  echo "Build: $MODE + soak test ${DESO_AUTOSOAK} s on a RAM disk before init"
else
  echo "Build: $MODE"
fi

# Spin the idle CPU before `hlt` (faster wake-up).
# DESO_IDLE_POLL_US=N – upper bound of the window in µs (0 = hlt immediately), default 200;
# DESO_IDLE_POLL_ADAPT=1 – the window adapts per CPU on its own (default), 0 – fixed N.
export DESO_IDLE_POLL_US="${DESO_IDLE_POLL_US:-200}"
export DESO_IDLE_POLL_ADAPT="${DESO_IDLE_POLL_ADAPT:-1}"
case "$DESO_IDLE_POLL_US$DESO_IDLE_POLL_ADAPT" in
  ''|*[!0-9]*) echo "DESO_IDLE_POLL_US / DESO_IDLE_POLL_ADAPT: give numbers"; exit 1 ;;
esac
if [ "$DESO_IDLE_POLL_US" != 200 ] || [ "$DESO_IDLE_POLL_ADAPT" != 1 ]; then
  echo "Idle: spin before hlt up to ${DESO_IDLE_POLL_US} us, $([ "$DESO_IDLE_POLL_ADAPT" = 1 ] && echo adaptive || echo fixed)"
fi

# Version from Cargo.toml -> kernel (the 'ver' command, shell banner).
DESO_VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
export DESO_VERSION

command -v rustc >/dev/null 2>&1 || { echo "rustc not found. Install Rust."; exit 1; }
command -v cargo >/dev/null 2>&1 || { echo "cargo not found. Install Rust."; exit 1; }
command -v objcopy >/dev/null 2>&1 || { echo "objcopy not found. Install binutils."; exit 1; }

# Install the target only if it is missing (without network the build still works).
SYSROOT="$(rustc --print sysroot)"
for t in x86_64-unknown-none x86_64-unknown-uefi; do
  [ -d "$SYSROOT/lib/rustlib/$t/lib" ] || rustup target add "$t"
done

mkdir -p build/EFI/BOOT

# User programs (ring 3) -> build/user/<name>: user/bin (programs), user/drivers, user/services,
# user/tests – the folder is for people only, every program becomes /bin/<name>, so a name may be
# in one folder only (tools/check-names.sh says which programs there are and stops on a broken rule).
# Static ELFs (ET_EXEC) at 0x400000 (sdk/desolib/link.ld), without symbols, each with the
# ABI note of the library it was built with (desolib – sdk/desolib, one crate for all).
# build/user/initrd.rs (list of name + bytes) includes them in the kernel image;
# at boot they are loaded into /bin (kernel/initrd.rs).
mkdir -p build/user
rm -f build/user/*
# The program library first: build/user/libdesolib.rlib (one code-generation unit, so the ABI
# note travels in the same object as _start).
rustc \
  --edition=2024 \
  --target x86_64-unknown-none \
  --crate-type rlib \
  --crate-name desolib \
  -C panic=abort \
  -C relocation-model=static \
  -C opt-level=2 \
  -C codegen-units=1 \
  --check-cfg 'cfg(feature, values("unstable"))' \
  --check-cfg "$RELIAB_CHECK" \
  "${RELIAB_CFG[@]}" \
  -o build/user/libdesolib.rlib \
  sdk/desolib/src/lib.rs || { echo "ERROR: sdk/desolib does not build"; exit 1; }
# The window library (sdk/desogui, on top of desolib): build/user/libdesogui.rlib – every
# program gets it (`use desogui::…` in the GUI programs; the others leave it out of the file).
rustc \
  --edition=2024 \
  --target x86_64-unknown-none \
  --crate-type rlib \
  --crate-name desogui \
  -C panic=abort \
  -C relocation-model=static \
  -C opt-level=2 \
  --extern desolib=build/user/libdesolib.rlib \
  -o build/user/libdesogui.rlib \
  sdk/desogui/src/lib.rs || { echo "ERROR: sdk/desogui does not build"; exit 1; }
INITRD=build/user/initrd.rs.tmp
echo "// generated by build.sh - programs built into the kernel (/bin)" > "$INITRD"
echo "pub static FILES: &[(&str, &[u8])] = &[" >> "$INITRD"
PROGRAMS=$(bash tools/check-names.sh user) || { echo "ERROR: user/ breaks the program-name rule (tools/check-names.sh)"; exit 1; }
mapfile -t PROGRAM_LIST <<< "$PROGRAMS"
for entry in "${PROGRAM_LIST[@]}"; do
  name=${entry%% *}
  src=${entry#* }
  # Test-only library code (e.g. DeSoCrypto's assume_length) exists only in the
  # program that tests it – not in ordinary programs.
  EXTRA_CFG=()
  [ "$name" = cryptotest ] && EXTRA_CFG=(--cfg desocrypto_test)
  # DeSoTLS's test hooks (RFC 8448's own ClientHello, its 1024-bit key) – only in tlstest.
  [ "$name" = tlstest ] && EXTRA_CFG=(--cfg desotls_test)
  # The time service's test list (tests/nts-server, the test CAs) – only in the self-test
  # image; the normal timekeeper has the built-in list alone and takes no argument.
  [ "$name" = timekeeper ] && [ "$MODE" = "selftest" ] && EXTRA_CFG=(--cfg selftest)
  # usbd's test flags (the third write lock off, a failed WRITE / FLUSH, a late FLUSH
  # reply) – only in the self-test image; the normal usbd refuses them.
  [ "$name" = usbd ] && [ "$MODE" = "selftest" ] && EXTRA_CFG=(--cfg selftest)
  # netd's test hook (`testport N` – the local port of the next TCP connection) – only in
  # the self-test image.
  [ "$name" = netd ] && [ "$MODE" = "selftest" ] && EXTRA_CFG=(--cfg selftest)
  # desopkg: the test CA, the self-test time, crash points – only in the self-test image.
  # DESO_PKG_MUTANT=X (tests/pkg-test.sh --mutants only): one of desopkg's checks switched off,
  # so PKG TEST can show it catches that – never in a normal image.
  if [ "$name" = desopkg ] && [ "$MODE" = "selftest" ]; then
    EXTRA_CFG=(--cfg selftest)
    [ -n "${DESO_PKG_MUTANT:-}" ] && EXTRA_CFG+=(--cfg "pkg_mutant=\"$DESO_PKG_MUTANT\"")
  fi
  # init's panic on request (INIT RESTART TEST: /tmp/init-panic) – only in the self-test image;
  # DESO_RELIAB_MUTANT noheartbeat / stoporder and DESO_BOOT_MUTANT hungok / okonce switch off one of init's
  # rules.
  [ "$name" = init ] && [ "$MODE" = "selftest" ] && EXTRA_CFG=(--cfg selftest "${RELIAB_CFG[@]}" "${BOOT_INIT_CFG[@]}")
  # The shell's pause before starting a package program (PKG TEST: a gc between the lookup and
  # exec) – only in the self-test image.
  [ "$name" = sh ] && [ "$MODE" = "selftest" ] && EXTRA_CFG=(--cfg selftest)
  # desoupdate's stop points (UPDATE TEST: /tmp/desoupdate-stop – a power loss at a step) – only
  # in the self-test image.
  [ "$name" = desoupdate ] && [ "$MODE" = "selftest" ] && EXTRA_CFG=(--cfg selftest)
  # desoinstall's (INSTALL TEST: /tmp/desoinstall-stop) – the same; DESO_INSTALL_MUTANT earlystate.
  [ "$name" = desoinstall ] && [ "$MODE" = "selftest" ] && EXTRA_CFG=(--cfg selftest "${INSTALL_MUTANT_CFG[@]}")
  # DESO_GUI_MUTANT (tests/gui-mutants.sh only): one of windowd's rules switched off.
  [ "$name" = windowd ] && EXTRA_CFG=("${GUI_MUTANT_CFG[@]}")
  # DESO_AUDIO_MUTANT (tests/audio-mutants.sh only): one of audiod's rules switched off.
  [ "$name" = audiod ] && EXTRA_CFG=("${AUDIO_MUTANT_CFG[@]}")
  rustc \
    --edition=2024 \
    --target x86_64-unknown-none \
    -C panic=abort \
    -C relocation-model=static \
    -C opt-level=2 \
    -C link-arg=-Tsdk/desolib/link.ld \
    --extern desolib=build/user/libdesolib.rlib \
    --extern desogui=build/user/libdesogui.rlib \
    -L dependency=build/user \
    --check-cfg 'cfg(selftest, desocrypto_test, desotls_test, desocrypto_no_simd)' \
    --check-cfg 'cfg(pkg_mutant, values("sig", "serial", "expires", "paths", "order", "hash", "prevhash", "prevgc"))' \
    --check-cfg 'cfg(boot_mutant, values("hungok", "okonce"))' \
    --check-cfg "$GUI_MUTANT_CHECK" \
    --check-cfg "$AUDIO_MUTANT_CHECK" \
    --check-cfg "$RELIAB_CHECK" \
    --check-cfg "$INSTALL_MUTANT_CHECK" \
    "${EXTRA_CFG[@]}" \
    -o "build/user/$name.full" \
    "$src"
  if ! readelf -h "build/user/$name.full" | grep -q "EXEC"; then
    echo "ERROR: build/user/$name.full is not a static ELF (ET_EXEC) - the kernel will not run it."
    exit 1
  fi
  if ! readelf -nW "build/user/$name.full" | grep -q "DeSo .*0x00000008"; then
    echo "ERROR: build/user/$name.full has no DeSo OS ABI note (sdk/desolib/link.ld)."
    exit 1
  fi
  objcopy --strip-all "build/user/$name.full" "build/user/$name"
  echo "    (\"$name\", include_bytes!(\"$ROOT/build/user/$name\"))," >> "$INITRD"
  echo "$src -> build/user/$name ($(stat -c %s "build/user/$name") B)"
done
echo "];" >> "$INITRD"
# Service manifests (user/etc/services/*.svc) -> /etc/services at boot: what init
# gives each service (device, grants, file access).
echo "pub static ETC_SERVICES: &[(&str, &[u8])] = &[" >> "$INITRD"
for svc in user/etc/services/*.svc; do
  [ -e "$svc" ] || continue
  echo "    (\"$(basename "$svc")\", include_bytes!(\"$ROOT/$svc\"))," >> "$INITRD"
done
echo "];" >> "$INITRD"
# The trusted CA store (user/etc/certs/roots – user/etc/certs/gen-roots.py from Mozilla's root
# store) -> /etc/certs/roots at boot, sealed (no process can change it).
[ -f user/etc/certs/roots ] || { echo "user/etc/certs/roots missing (user/etc/certs/gen-roots.py)."; exit 1; }
echo "pub static ETC_CERTS_ROOTS: &[u8] = include_bytes!(\"$ROOT/user/etc/certs/roots\");" >> "$INITRD"
# desopkg: /etc/desopkg/keys (the public keys an index must be signed with) and
# /etc/desopkg/repo (url, repo, channel, arch) -> /etc/desopkg at boot, sealed.  The self-test
# image trusts only the test key (tests/pkg/test-key.pem – a test key, never for real packages);
# a normal image the keys in user/etc/desopkg/keys (DecodeSoft's public key – until
# then empty, and desopkg refuses every index).
# The self-test image also gets the test repository (tests/repo-stub.py at tls.deso:58480,
# user/etc/desopkg/repo.test) and its CA as /etc/desopkg/ca (tests/tls/ca.pem) – desopkg built
# with --cfg selftest reads that instead of /etc/certs/roots; a normal image has neither.
DESOPKG_KEYS=user/etc/desopkg/keys
DESOPKG_REPO=user/etc/desopkg/repo
if [ "$MODE" = "selftest" ]; then
  DESOPKG_KEYS=user/etc/desopkg/keys.test
  DESOPKG_REPO=user/etc/desopkg/repo.test
fi
for f in "$DESOPKG_KEYS" "$DESOPKG_REPO"; do
  [ -f "$f" ] || { echo "$f missing (docs/pkg/FORMAT.md)."; exit 1; }
done
echo "pub static ETC_DESOPKG: &[(&str, &[u8])] = &[" >> "$INITRD"
echo "    (\"keys\", include_bytes!(\"$ROOT/$DESOPKG_KEYS\"))," >> "$INITRD"
echo "    (\"repo\", include_bytes!(\"$ROOT/$DESOPKG_REPO\"))," >> "$INITRD"
[ "$MODE" = "selftest" ] && echo "    (\"ca\", include_bytes!(\"$ROOT/tests/tls/ca.pem\"))," >> "$INITRD"
echo "];" >> "$INITRD"
# DeSoFS reference image (tests/mkdesofs.py – an independent implementation of the
# format) for DESOFS TEST; only in the self-test build.
if [ "$MODE" = "selftest" ]; then
  command -v python3 >/dev/null 2>&1 || { echo "python3 not found (needed for the self-test build: tests/mkdesofs.py)."; exit 1; }
  python3 tests/mkdesofs.py build/user/desofs-ref.img
  python3 tests/mkdesofs.py --format 64 build/user/desofs-fmt.img
  echo "#[allow(dead_code)]" >> "$INITRD"
  echo "pub static DESOFS_REF: &[u8] = include_bytes!(\"$ROOT/build/user/desofs-ref.img\");" >> "$INITRD"
  echo "#[allow(dead_code)]" >> "$INITRD"
  echo "pub static DESOFS_FMT: &[u8] = include_bytes!(\"$ROOT/build/user/desofs-fmt.img\");" >> "$INITRD"
  # PKG FORMAT TEST: tools/desopkg.py makes the vectors – packages, indexes, signatures
  # (the test key, through openssl), generations, every rule broken on its own – and judges each
  # one itself; /bin/pkgtest (user/lib/pkgfmt.rs) must judge them the same way.  --bin: the
  # programs just built, i.e. this image's /bin (the reserved names).
  command -v openssl >/dev/null 2>&1 || { echo "openssl not found (needed for the self-test build: tools/desopkg.py)."; exit 1; }
  python3 tools/desopkg.py vectors -o build/user/pkgvec.bin --bin build/user
  echo "#[allow(dead_code)]" >> "$INITRD"
  echo "pub static PKG_VECTORS: &[u8] = include_bytes!(\"$ROOT/build/user/pkgvec.bin\");" >> "$INITRD"
else
  echo "#[allow(dead_code)]" >> "$INITRD"
  echo "pub static DESOFS_REF: &[u8] = &[];" >> "$INITRD"
  echo "#[allow(dead_code)]" >> "$INITRD"
  echo "pub static DESOFS_FMT: &[u8] = &[];" >> "$INITRD"
  echo "#[allow(dead_code)]" >> "$INITRD"
  echo "pub static PKG_VECTORS: &[u8] = &[];" >> "$INITRD"
fi
mv "$INITRD" build/user/initrd.rs

# The build date – the lower bound of a plausible clock (kernel/drivers/rtc.rs: the RTC may
# not be earlier than this minus 24 h).  SOURCE_DATE_EPOCH when someone sets it on purpose (as
# Linux distributions do for reproducible builds), otherwise the time of this build (as Android:
# the most recent date possible – the strongest floor).  No git: the date never depends on a
# repository or on where the sources came from.
if [ -n "${SOURCE_DATE_EPOCH:-}" ]; then
  case "$SOURCE_DATE_EPOCH" in *[!0-9]*) echo "SOURCE_DATE_EPOCH is not a number of seconds."; exit 1 ;; esac
  DESO_BUILD_EPOCH="$SOURCE_DATE_EPOCH"; DESO_BUILD_EPOCH_SOURCE="SOURCE_DATE_EPOCH"
else
  DESO_BUILD_EPOCH="$(date +%s)"; DESO_BUILD_EPOCH_SOURCE="build time"
fi
export DESO_BUILD_EPOCH DESO_BUILD_EPOCH_SOURCE
echo "Build date: $(date -u -d "@$DESO_BUILD_EPOCH" '+%Y-%m-%d %H:%M:%S UTC') (from $DESO_BUILD_EPOCH_SOURCE)"

# The kernel: --cfg desocrypto_no_simd – no AES-NI / PCLMULQDQ code in it at all (its own
# code runs with CR0.TS = 1 and never saves XMM for itself; kernel/arch/x86_64/fpu.rs).
rustc \
  --edition=2024 \
  --target x86_64-unknown-none \
  -C panic=abort \
  -C relocation-model=static \
  -C code-model=kernel \
  -C opt-level=2 \
  -C overflow-checks=on \
  -C link-arg=-Tkernel/linker.ld \
  --check-cfg 'cfg(selftest, desocrypto_test, desotls_test, desocrypto_no_simd)' \
  --check-cfg "$RELIAB_CHECK" \
  --check-cfg "$IOMMU_MUTANT_CHECK" \
  --check-cfg "$GUI_MUTANT_CHECK" \
  --check-cfg "$MEM_MUTANT_CHECK" \
  --check-cfg "$FS_MUTANT_CHECK" \
  --check-cfg "$CLOCK_MUTANT_CHECK" \
  --check-cfg "$INSTALL_MUTANT_CHECK" \
  --check-cfg "$LOCK_MUTANT_CHECK" \
  --cfg desocrypto_no_simd \
  "${SELFTEST_CFG[@]}" \
  "${RELIAB_CFG[@]}" \
  "${IOMMU_MUTANT_CFG[@]}" \
  "${GUI_MUTANT_CFG[@]}" \
  "${MEM_MUTANT_CFG[@]}" \
  "${FS_MUTANT_CFG[@]}" \
  "${CLOCK_MUTANT_CFG[@]}" \
  "${INSTALL_MUTANT_CFG[@]}" \
  "${LOCK_MUTANT_CFG[@]}" \
  -o build/kernel.elf \
  kernel/kernel.rs

# DSB loads the ELF (PT_LOAD segments) at 0xffffffff80000000 - there is no longer
# a flat kernel.bin, a 512 KiB limit or a fixed stack (DSB allocates it).
# kernel.elf keeps its symbols (gdb, addr2line), DSB gets a stripped copy.
command -v readelf >/dev/null 2>&1 || { echo "readelf not found. Install binutils."; exit 1; }
if ! readelf -h build/kernel.elf | grep -q "EXEC"; then
  echo "ERROR: build/kernel.elf is not a static executable (ET_EXEC) - DSB will not load it."
  exit 1
fi
ENTRY=$(readelf -h build/kernel.elf | awk '/Entry point/ {print $4}')
if [ "$ENTRY" != "0xffffffff80000000" ]; then
  echo "ERROR: kernel entry point is $ENTRY, expected 0xffffffff80000000 (kernel/linker.ld)."
  exit 1
fi
objcopy --strip-all build/kernel.elf build/kernel.boot.elf
rm -f build/kernel.bin
KERNEL_START=$((16#$(nm build/kernel.elf | awk '$3 == "__kernel_start" {print $1}')))
KERNEL_END=$((16#$(nm build/kernel.elf | awk '$3 == "__kernel_end" {print $1}')))
echo "kernel.elf: entry $ENTRY, in-memory image $(( (KERNEL_END - KERNEL_START) / 1024 )) KiB (incl. .bss)"

# DSB (the loader with the kernel) and DSSEL (the A/B selector, without a kernel – for a
# "DeSo boot" partition: /EFI/BOOT/BOOTX64.EFI there, DSB as /EFI/DESO/A.EFI and B.EFI).
# The selector checks a slot's signature with the same public keys desopkg trusts (build.rs).
cp "$DESOPKG_KEYS" build/boot-keys
RUSTFLAGS="$BOOT_RUSTFLAGS" cargo build --release --target x86_64-unknown-uefi

cp target/x86_64-unknown-uefi/release/dsb.efi build/deso.efi
cp build/deso.efi build/EFI/BOOT/BOOTX64.EFI
cp target/x86_64-unknown-uefi/release/dssel.efi build/dssel.efi

echo
echo "Done ($MODE):"
ls -lh build/kernel.elf build/kernel.boot.elf build/deso.efi build/EFI/BOOT/BOOTX64.EFI build/dssel.efi
