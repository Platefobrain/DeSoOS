#!/usr/bin/env bash
# SVC HOST TEST: the service manager's rules (user/lib/supervise.rs – the same file init
# includes) compiled for this computer with tests/svchost.rs – before QEMU, in seconds.
# 1/11–10/11: delays, the window, the supervision clock, a right answer, the heartbeat, states,
# stop, the end of `init test`, roles and order, requests while stopping.  11/11: broken copies
# must each fail – a part that lets one through no longer checks what it says.
#
#   tests/svchost.sh        (tests/test.sh runs it)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
command -v rustc >/dev/null 2>&1 || { echo "[SVC HOST TEST] FAIL rustc not found"; exit 1; }
OUT="$ROOT/build/svchost"
SRC="$ROOT/user/lib/supervise.rs"
mkdir -p "$OUT"

SUPERVISE="$SRC" rustc --edition=2024 -C overflow-checks=on -o "$OUT/svchost" tests/svchost.rs
ok=1
"$OUT/svchost" || ok=0

# Broken copies, one change each: the change must really be made (a pattern that no longer
# matches would leave the copy correct – a failure of this test, not a pass), and the copy must
# fail at least one part.
caught=0
total=0
broken() {
  local name="$1" from="$2" to="$3"
  total=$((total + 1))
  local mut="$OUT/supervise_$name.rs"
  cp "$SRC" "$mut"
  if ! python3 - "$mut" "$from" "$to" <<'PY'
import sys
p, a, b = sys.argv[1:4]
a = a.replace("\\n", "\n"); b = b.replace("\\n", "\n")
s = open(p).read()
if a not in s:
    sys.exit(1)
open(p, "w").write(s.replace(a, b, 1))
PY
  then
    echo "[SVC HOST TEST] 11/11 broken copy '$name' could not be made: pattern not found in supervise.rs - FAIL"
    ok=0
    return
  fi
  if ! SUPERVISE="$mut" rustc --edition=2024 -C overflow-checks=on -o "$OUT/svchost-$name" tests/svchost.rs 2> "$OUT/$name.build"; then
    echo "[SVC HOST TEST] 11/11 broken copy '$name' does not compile - FAIL"
    ok=0
    return
  fi
  if "$OUT/svchost-$name" > "$OUT/$name.log" 2>&1; then
    echo "[SVC HOST TEST] 11/11 broken copy '$name' passed every check - FAIL"
    ok=0
  else
    caught=$((caught + 1))
  fi
}
broken window30s "pub const FAIL_WINDOW_MS: u64 = 600_000;" "pub const FAIL_WINDOW_MS: u64 = 30_000;"
broken windowcleared "            self.streak = 0;\n        }\n    }" "            self.streak = 0;\n            self.n = 0;\n        }\n    }"
broken windowedge "now.saturating_sub(self.times[0]) < FAIL_WINDOW_MS" "now.saturating_sub(self.times[0]) <= FAIL_WINDOW_MS"
broken nocap "self.now.saturating_add(d.min(HB_STEP_MAX_MS))" "self.now.saturating_add(d)"
broken notinarow "            self.misses = 0;\n            self.answered = true;" "            self.answered = true;"
broken anynumber "parse_gen(num) == Some(qid)" "parse_gen(num).is_some()"
broken handleok "    if handles != 0 {\n        return false;\n    }" ""
broken timefirst "let Some((qid, sent)) = self.in_flight else { return BeatDo::Nothing };" "let Some((qid, sent)) = self.in_flight else { return BeatDo::Nothing };\n        if clock >= sent + self.period() {\n            return self.miss();\n        }"
broken startperiod "self.answered || sent >= self.started + 2 * self.limit" "self.answered || sent > self.started + 2 * self.limit"
broken killfailure "        self.why = why;\n        self.next_start = None;\n        true" "        self.why = why;\n        self.next_start = None;\n        self.fails.record(0);\n        true"
broken killrunning "        self.st = St::Restarting;\n        self.why = why;" "        self.why = why;"
broken startstopping "            St::Stopping => StartAns::Stopping," "            St::Stopping => {\n                self.st = St::Restarting;\n                self.next_start = Some(0);\n                StartAns::Start\n            }"
broken stuckstopped "                self.stuck = true;\n                LifeDo::StopFailed" "                self.stuck = true;\n                self.st = St::Stopped;\n                LifeDo::StopFailed"
broken endonlystopped "            St::Stopping => self.stuck," "            St::Stopping => false,"
broken startnotreversed "    let rev = |j: usize| stop[n - 1 - j];" "    let rev = |j: usize| stop[j];"
broken freshforever "clock.saturating_sub(t) <= 2 * self.period()" "clock >= t"
broken freshmissed "(self.misses == 0 && self.last_ok" "(self.last_ok"
broken freshinherited "        self.last_ok = None;\n" ""
if [ "$caught" = "$total" ]; then
  echo "[SVC HOST TEST] 11/11 broken copies ($total: window 30 s, window cleared by health, window edge <=, no 500 ms cap, misses not in a row, any number, an answer with a handle, time before the answer, start period off by one, a failure written at kill, Running until wait, start while stopping, stuck stop = stopped, the end waits only for stopped, start not reversed, an old answer still fresh, fresh with a miss, the old instance's answer kept) each caught PASS"
else
  ok=0
fi
[ "$ok" = 1 ]
