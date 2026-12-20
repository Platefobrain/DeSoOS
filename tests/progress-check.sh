#!/bin/bash
# tests/progress-check.sh – checks of the progress line (tests/progress.sh) without QEMU.
# Run by hand (not part of tests/test.sh, not counted in its tests):
#   tests/progress-check.sh
# Each check prints one line PASS or FAIL; exit code 0 = all PASS.
set -uo pipefail
T="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$T")"
W="$(mktemp -d)"
trap 'rm -rf "$W"' EXIT
FAILS=0
ok() { echo "[PROGRESS CHECK] $1 PASS"; }
bad() { echo "[PROGRESS CHECK] $1 FAIL: $2"; FAILS=$((FAILS + 1)); }

# 1. The count: only this phase's lines, only whole ones; two starts on one log each from zero.
(
  ROOT="$W"; mkdir -p "$W/logs"
  . "$T/progress.sh"
  log="$W/logs/a.log"
  printf '[X TEST] 1/2 old PASS\n' > "$log"
  progress_start "x" one "$log"
  printf '[X TEST] 1/2 a PASS\n[X TEST] 2/2 b PA' >> "$log"
  n1=$(progress_count "$log" "$PROGRESS_OFF")
  printf 'SS\n' >> "$log"
  n2=$(progress_count "$log" "$PROGRESS_OFF")
  progress_stop
  progress_start "x" two "$log"
  printf '[Y TEST] 1/1 c PASS\n' >> "$log"
  n3=$(progress_count "$log" "$PROGRESS_OFF")
  progress_stop
  # A phase that starts after a line without its \n: that line's end is not this phase's.
  printf 'old line without its end' > "$log"
  progress_start "x" three "$log"
  printf ' PASS\n[Z TEST] 1/1 d PASS\n' >> "$log"
  n4=$(progress_count "$log" "$PROGRESS_OFF")
  progress_stop
  [ "$n1 $n2 $n3 $n4" = "1 2 1 1" ] && [ "${PROGRESS_DONE[one]%% *}" = 2 ] && [ "${PROGRESS_DONE[two]%% *}" = 1 ]
) && ok "1/5 the count (this phase only, whole lines, two starts on one log)" \
  || bad "1/5 the count" "a phase counted other lines (want 1 2 1 1)"

# 2. progress_stop twice, three times, without a start: no error, code 0.
(
  ROOT="$W"; . "$T/progress.sh"
  progress_stop && progress_stop && progress_start "x" p "" && progress_stop && progress_stop && progress_stop
) && ok "2/5 progress_stop again and without a start" || bad "2/5 progress_stop" "a call returned non-zero"

# 3. The exit code with the line drawing = without it; after SIGINT / SIGTERM nothing left behind.
cat > "$W/run.sh" <<'X'
#!/bin/bash
set -uo pipefail
ROOT="$1"; . "$2/progress.sh"
progress_init check
PROGRESS_ON="$3"
trap 'declare -F progress_stop > /dev/null && progress_stop' EXIT
: > "$ROOT/logs/q.log"
progress_start "x" main "$ROOT/logs/q.log"
echo "$PROGRESS_PID" > "$ROOT/pid"
( for i in 1 2 3; do echo "[Q TEST] $i/3 PASS"; sleep 0.2; done; sleep "$4"; exit "$5" ) >> "$ROOT/logs/q.log"
CODE=$?
progress_stop "$CODE"
[ "$CODE" = 33 ] && exit 0
exit 1
X
chmod +x "$W/run.sh"
codes=""
for on in 0 1; do
  "$W/run.sh" "$W" "$T" "$on" 0 33 > /dev/null 2>&1; c1=$?
  "$W/run.sh" "$W" "$T" "$on" 0 35 > /dev/null 2>&1; c2=$?
  for sig in INT TERM; do
    rm -f "$W/pid"
    python3 - "$W/run.sh" "$W" "$T" "$on" "$sig" <<'P' > "$W/code"
import signal, subprocess, sys, time, os
run, w, t, on, sig = sys.argv[1:]
p = subprocess.Popen([run, w, t, on, "5", "33"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                     preexec_fn=lambda: (signal.signal(signal.SIGINT, signal.SIG_DFL), os.setpgrp()))
time.sleep(1.5)
os.killpg(p.pid, getattr(signal, "SIG" + sig))
p.wait()
print(128 + -p.returncode if p.returncode < 0 else p.returncode)
P
    c=$(cat "$W/code")
    left=no
    if [ "$on" = 1 ] && [ -s "$W/pid" ]; then
      pid=$(cat "$W/pid"); for _ in 1 2 3 4 5 6; do kill -0 "$pid" 2>/dev/null || break; sleep 0.5; done
      kill -0 "$pid" 2>/dev/null && left=yes
    fi
    codes="$codes $on:$sig=$c,left=$left"
  done
  codes="$codes $on:pass=$c1 $on:fail=$c2"
done
# The line that stays after a start: with the line on, PASS / FAIL with the count and the time; off, none.
"$W/run.sh" "$W" "$T" 1 0 33 > "$W/stay1.txt" 2>&1
"$W/run.sh" "$W" "$T" 1 0 35 > "$W/stay2.txt" 2>&1
"$W/run.sh" "$W" "$T" 0 0 33 > "$W/stay3.txt" 2>&1
STAY_OK=1
grep -q "x: PASS – 3 PASS lines, [0-9]* s$" "$W/stay1.txt" || STAY_OK=0
grep -q "x: FAIL (code 35) – 3 PASS lines, [0-9]* s$" "$W/stay2.txt" || STAY_OK=0
grep -q "PASS lines" "$W/stay3.txt" && STAY_OK=0

want=" 0:INT=130,left=no 0:TERM=143,left=no 0:pass=0 0:fail=1 1:INT=130,left=no 1:TERM=143,left=no 1:pass=0 1:fail=1"
[ "$codes" = "$want" ] && [ "$STAY_OK" = 1 ] && ok "3/5 exit codes with and without the line (PASS, FAIL, SIGINT 130, SIGTERM 143), nothing left behind, the line that stays" \
  || bad "3/5 exit codes / the line that stays" "got$codes, want$want; the line that stays: $STAY_OK"

# 4. The estimates: only this run's phases change, the others stay; a file that cannot be written
#    changes nothing and costs no exit code.
(
  ROOT="$W"; mkdir -p "$W/logs"
  printf 'main 400 600\nrestart 7 20\nbad line\n' > "$W/logs/progress-est-tcg-4cpu.txt"
  ACCEL=tcg SMP=4; . "$T/progress.sh"; progress_init est
  PROGRESS_DONE[main]="451 650"
  progress_save > /dev/null || exit 1
  [ "$(sort "$W/logs/progress-est-tcg-4cpu.txt")" = "$(printf 'main 451 650\nrestart 7 20')" ] || exit 1
  ls -a "$W/logs" | grep -q '^\.progress-' && exit 1
  SMP=2; progress_init est
  [ -z "${PROGRESS_EST[main]:-}" ] || exit 1          # SMP=2 does not read the SMP=4 file
  PROGRESS_FILE="$W/no-such-folder/progress-est-tcg-2cpu.txt"   # cannot be written (also as root)
  PROGRESS_DONE[main]="1 1"
  out=$(progress_save); rc=$?
  [ "$rc" = 0 ] && [[ "$out" == note:* ]] && [ ! -e "$W/no-such-folder" ]
) && ok "4/5 estimates (other phases kept, SMP=2 / SMP=4 apart, an unwritable folder only a note)" \
  || bad "4/5 estimates" "the file is wrong, a temporary file stayed or a failed save changed something"

# 5. Not a terminal: no line at all (no \r, no escape) in the output; bash -n of the scripts.
"$W/run.sh" "$W" "$T" 0 0 33 > "$W/out.txt" 2>&1
syntax=ok
for f in "$T/progress.sh" "$T/test.sh" "$T"/*-mutants.sh "$0"; do bash -n "$f" || syntax="$f"; done
(
  ROOT="$W"; . "$T/progress.sh"; progress_init check > /dev/null
  [ "$PROGRESS_ON" = 0 ]
) > "$W/on.txt" && ! grep -q $'\r\|\e' "$W/out.txt" && [ "$syntax" = ok ] \
  && ok "5/5 not a terminal: no line; bash -n of progress.sh, test.sh and the mutant scripts" \
  || bad "5/5 not a terminal / syntax" "a line in redirected output, or bash -n failed: $syntax"

[ "$FAILS" = 0 ] && { echo "PASS - 5/5"; exit 0; }
echo "FAIL - $FAILS of 5"
exit 1
