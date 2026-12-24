#!/usr/bin/env bash
# UPDATE TEST – the A/B start (docs/ARCHITECTURE.md, "A/B start") on a disk made by tools/mkab.py:
#
#   tests/update-test.sh
#   ACCEL=kvm tests/update-test.sh
#   tests/update-test.sh --mutants     the selector that never rejects a trial must be caught
#
# 1. ./build.sh --selftest; build/deso.efi signed with the test key (tests/pkg/test-key.pem –
#    the self-test image trusts it) by tools/desopkg.py sign-efi; an A/B disk image: "DeSo boot"
#    (512 MiB, FAT32 with 4 KiB clusters: the selector build/dssel.efi as BOOTX64.EFI, slots A and B,
#    their signatures, STATE) and "DeSo system".
# 2. QEMU started from that disk again and again (NVMe – the kernel reads partition tables on NVMe and USB disks, not on virtio; the phase "update <step>",
#    kernel/tests/update.rs).  Every start prints "[UPDATE TEST] booted <slot> state <…>"; this
#    script checks the slot started and the state against what the previous starts must have led
#    to.  The sequence:
#      update (A)  confirm (B, init's BOOT_OK)  update (B)  report (A tried, never confirmed)
#      badsig (B – A was rejected)  badback (A stays "being written")  report (B: never A)
#      power S1..S4 – a power loss at each step of desoupdate, each followed by a start that
#      must run the active slot with the other one "being written"
#      power S5 (after BOOT_UPDATE_END), then confirm (the trial starts and is confirmed)
#    then states made here (tools/mkab.py): the newest copy torn – the older one rules; a trial
#    slot that cannot be loaded – the active one runs and the trial is rejected next time; the
#    active slot that cannot be loaded – the other one if it is good; no good slot – recovery
#    (the selector says so and starts nothing); both copies damaged – recovery.
#    --mutants instead: DESO_BOOT_MUTANT=noabfallback – a trial that never confirms must still be
#    rejected at the next start; the mutant starts it again, the sequence must fail.
# Log: logs/test-update.log ("[UPDATE HOST TEST] … PASS" per check).  Ends with the self-test
# build in build/ (as tests/test.sh leaves it).
set -uo pipefail

T="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$T")"
cd "$ROOT"

MUTANTS=0
case "${1:-}" in
  "") ;;
  --mutants) MUTANTS=1 ;;
  *) echo "usage: tests/update-test.sh [--mutants]"; exit 3 ;;
esac
ACCEL="${ACCEL:-tcg}"
case "$ACCEL" in
  kvm) ACCEL_ARGS=(-accel kvm -cpu host) ;;
  tcg) ACCEL_ARGS=(-accel tcg,thread=multi -cpu max) ;;
  *) echo "ACCEL: kvm or tcg (got: $ACCEL)"; exit 3 ;;
esac
OVMF_CODE="/usr/share/OVMF/OVMF_CODE_4M.fd"
[ -f "$OVMF_CODE" ] || OVMF_CODE="/usr/share/OVMF/OVMF_CODE.fd"
[ -f "$OVMF_CODE" ] || { echo "OVMF not found (sudo apt install ovmf)"; exit 3; }
command -v openssl >/dev/null 2>&1 || { echo "openssl not found"; exit 3; }

mkdir -p logs
LOG="$ROOT/logs/test-update.log"
: > "$LOG"
W="$(mktemp -d /tmp/deso-update-test.XXXXXX)"
IMG="$W/ab.img"
QPID=""
cleanup() {
  [ -n "$QPID" ] && kill -9 "$QPID" 2>/dev/null
  rm -rf "$W"
}
trap cleanup EXIT
PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); echo "[UPDATE HOST TEST] $1 PASS" >> "$LOG"; }
bad() { FAIL=$((FAIL + 1)); echo "[UPDATE HOST TEST] FAIL: $1" >> "$LOG"; }

build() {
  if ! env "$@" ./build.sh --selftest > "$W/build.log" 2>&1; then
    tail -n 20 "$W/build.log"
    return 1
  fi
  python3 tools/desopkg.py sign-efi build/deso.efi --key tests/pkg/test-key.pem --keyid deso-test-1 -o "$W/deso.sig" > "$W/sign.log" 2>&1 || { cat "$W/sign.log"; return 1; }
}

fresh_image() {
  rm -f "$IMG"
  python3 tools/mkab.py image "$IMG" --size-mib 600 --selector build/dssel.efi --efi build/deso.efi --sig "$W/deso.sig" > "$W/mkab.log" 2>&1
}

N=0
# One start on $IMG with the phase "update $1"; its log in $W/q-N.log.  $2 = end (QEMU ends by
# itself: 33 = PASS), power (killed at "POWER OFF at"), recovery (the selector must say
# "recovery" – killed then: the firmware goes on to its next boot option).
boot() {
  local step="$1" mode="$2" c t=0 off=0
  N=$((N + 1))
  Q="$W/q-$N.log"
  : > "$Q" # exists before the first grep below (QEMU starts in the background)
  qemu-system-x86_64 -machine q35 -m 512M -smp 2 "${ACCEL_ARGS[@]}" \
    -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE" \
    -drive file="$IMG",format=raw,if=none,id=vd0 -device nvme,serial=deso-ab,drive=vd0,bootindex=0 \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
    -fw_cfg name=opt/deso/autotest,string=1 \
    -fw_cfg "name=opt/deso/phase,string=update $step" \
    -serial stdio -display none -no-reboot < /dev/null > "$Q" 2>&1 &
  QPID=$!
  local limit=240
  while kill -0 "$QPID" 2>/dev/null; do
    if [ "$mode" = power ] && grep -aq "POWER OFF at" "$Q"; then
      kill -9 "$QPID" 2>/dev/null; off=1; break
    fi
    if grep -aq "DSSEL: recovery" "$Q"; then
      # The firmware would go on to its shell and wait there: a recovery ends the start (expected
      # only in the mode "recovery").
      sleep 1; kill -9 "$QPID" 2>/dev/null
      [ "$mode" = recovery ] && off=1
      break
    fi
    if grep -aq "PANIC" "$Q"; then
      sleep 1; kill -9 "$QPID" 2>/dev/null
      echo "[UPDATE HOST TEST] start $N ($step): kernel panic" >> "$LOG"
      break
    fi
    if [ "$t" -ge $((limit * 2)) ]; then
      kill -9 "$QPID" 2>/dev/null
      echo "[UPDATE HOST TEST] start $N ($step): no end after $limit s" >> "$LOG"
      break
    fi
    sleep 0.5
    t=$((t + 1))
  done
  wait "$QPID" 2>/dev/null
  c=$?
  QPID=""
  tr -d '\r' < "$Q" | grep -a "^\[UPDATE TEST\]\|^DSSEL:\|^\[BOOT\]\|^init: boot ok\|^init: .*confirm" >> "$LOG"
  case "$mode" in
    power|recovery) [ "$off" = 1 ] && return 0 ;;
    end) [ "$c" = 33 ] && return 0 ;;
  esac
  tr -d '\r' < "$Q" | tail -n 25 >> "$LOG"
  return 1
}

# The slot the last start came from and its state lines: first = what it found, last = after it.
booted() { tr -d '\r' < "$Q" | grep -a "^\[UPDATE TEST\] booted" | head -n 1 | awk '{print $4}'; }
state_first() { tr -d '\r' < "$Q" | grep -a "^\[UPDATE TEST\] booted" | head -n 1 | sed 's/.* state //'; }
state_last() { tr -d '\r' < "$Q" | grep -a "^\[UPDATE TEST\] booted" | tail -n 1 | sed 's/.* state //'; }

# step mode slot "state found" "state after" "what this shows"
expect() {
  local step="$1" mode="$2" slot="$3" first="$4" last="$5" what="$6"
  if ! boot "$step" "$mode"; then
    bad "$what: the start ($step) failed"
    return 1
  fi
  local b f l
  b="$(booted)"; f="$(state_first)"; l="$(state_last)"
  if [ "$b" != "$slot" ]; then
    bad "$what: started slot '$b', expected $slot (state $f)"
    return 1
  fi
  if [ -n "$first" ] && [[ "$f" != *"$first"* ]]; then
    bad "$what: state found '$f', expected '$first'"
    return 1
  fi
  if [ -n "$last" ] && [[ "$l" != *"$last"* ]]; then
    bad "$what: state after '$l', expected '$last'"
    return 1
  fi
  ok "$what (slot $b; $l)"
}

recovery() {
  local what="$1"
  if boot report recovery && ! grep -aq "^\[UPDATE TEST\] booted" "$Q"; then
    ok "$what: the selector says recovery and starts nothing"
  else
    bad "$what: no recovery (the log: $(tr -d '\r' < "$Q" | grep -a "DSSEL\|booted" | tail -n 3 | tr '\n' ' '))"
  fi
}

mkab() { python3 tools/mkab.py "$@" >> "$W/mkab.log" 2>&1 || bad "tools/mkab.py $*"; }

if [ "$MUTANTS" = 1 ]; then
  CAUGHT=0
  if build DESO_BOOT_MUTANT=noabfallback && fresh_image; then
    boot update end
    boot report end
    # A correct selector goes back to A here; the mutant starts the unconfirmed trial B again.
    if boot report end && [ "$(booted)" = A ]; then
      echo "[UPDATE HOST TEST] mutant noabfallback: NOT caught - the start after an unconfirmed trial went back to A" >> "$LOG"
    else
      CAUGHT=1
      echo "[UPDATE HOST TEST] mutant noabfallback: caught - the start after an unconfirmed trial was slot '$(booted)', not A" >> "$LOG"
    fi
  else
    bad "the mutant build or its image"
  fi
  build
  if [ "$CAUGHT" = 1 ] && [ "$FAIL" = 0 ]; then
    echo "PASS - 1/1 mutants caught (logs/test-update.log)"
    exit 0
  fi
  echo "FAIL - the mutant was not caught (logs/test-update.log)"
  exit 1
fi

# ------------------------------------------------------------------ 1. build, sign, image
if ! build; then
  bad "./build.sh --selftest and the signature"
  echo "FAIL - build (logs/test-update.log)"
  exit 1
fi
ok "build/deso.efi signed: $(cat "$W/sign.log")"
if fresh_image; then ok "$(cat "$W/mkab.log")"; else bad "tools/mkab.py image: $(tail -n 3 "$W/mkab.log")"; fi

# ------------------------------------------------------------------ 2. the sequence
G="started 0 A good B good"
expect update end A "generation 1 active A trial - $G" "active A trial B started 0 A good B good" \
  "a fresh disk starts A; desoupdate through the shell writes B: tried at the next start"
expect confirm end B "active A trial B started 1" "active B trial - $G" \
  "B tried once (the selector marked it started); BOOT_OK refused outside init and with a wrong generation; init confirmed it after its services ran"
expect update end B "active B trial - $G" "active B trial A started 0 A good B good" \
  "desoupdate from B writes A"
expect report end A "active B trial A started 1" "" \
  "A tried – this start never confirms it (as a kernel whose services do not come up)"
expect badsig end B "active B trial - started 0 A bad B good" "active B trial - started 0 A bad B good" \
  "the next start went back to B by itself, A bad; a damaged file refused by its signature before anything changed"
expect badback end B "" "A writing B good" \
  "a read-back that differs: A stays being written"
expect report end B "active B trial - started 0 A writing B good" "" \
  "a slot being written is never started"
for s in S1 S2 S3 S4; do
  if boot "power $s" power; then
    expect report end B "active B trial - started 0 A writing B good" "" \
      "a power loss at $s of desoupdate: B runs, A being written (never started)"
  else
    bad "power $s: the start did not reach the stop point"
  fi
done
if boot "power S5" power; then
  expect confirm end A "active B trial A started 1" "active A trial - $G" \
    "a power loss after BOOT_UPDATE_END: A is tried and confirmed"
else
  bad "power S5: the start did not reach the stop point"
fi

# ------------------------------------------------------------------ 3. states made here
mkab damage "$IMG" newest
expect report end B "active B trial - started 0 A bad B good" "" \
  "the newest copy torn (a power loss while BOOT_OK wrote it): the older copy rules - there A is a trial started and never confirmed, so it is rejected and B runs"
mkab set "$IMG" A=good trial=A
mkab damage "$IMG" slotA
expect report end B "active B trial A started 1" "" \
  "a trial slot that cannot be loaded: the active slot B runs"
expect report end B "active B trial - started 0 A bad B good" "" \
  "the next start rejects that trial"
mkab restore "$IMG" A build/deso.efi
mkab set "$IMG" A=good
mkab damage "$IMG" slotB
expect report end A "active B trial - $G" "" \
  "the active slot B cannot be loaded: A (good) runs instead"
mkab set "$IMG" A=bad
recovery "B cannot be loaded and A is bad"
mkab restore "$IMG" B build/deso.efi
mkab damage "$IMG" both
recovery "both copies of STATE damaged (which slot is good is unknown)"
P="$(python3 tools/mkab.py places "$IMG" 2>/dev/null)"
if [ -n "$P" ]; then ok "STATE's two copies at sectors $P: each on a 4 KiB boundary, in different clusters (checked by tools/mkab.py and by the kernel before every write)"; fi

TOTAL=$((PASS + FAIL))
echo "[UPDATE HOST TEST] $PASS/$TOTAL checks passed ($ACCEL)" >> "$LOG"
if [ "$FAIL" = 0 ]; then
  echo "PASS - UPDATE TEST $PASS/$TOTAL (logs/test-update.log)"
  exit 0
fi
echo "FAIL - UPDATE TEST $FAIL of $TOTAL failed (logs/test-update.log)"
grep -a "FAIL" "$LOG" | head -n 10
exit 1
