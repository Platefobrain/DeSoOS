# tests/progress.sh – the progress line of tests/test.sh and the mutant scripts (sourced, not run).
#
# Only for the eyes: it never changes a result, a log or an exit code, and every error of its own
# is ignored – the tests run exactly the same without it.  No line at all when the output is not a
# terminal (a file, a pipe, another script), with TERM=dumb, --verbose (the log scrolls on the
# screen) or NO_PROGRESS=1.
#
#   progress_init NAME          once, at the top: NAME names the estimates file
#   progress_start LABEL PHASE LOG [new]
#                               a line until progress_stop; LOG ("" = none) – its " PASS" lines
#                               written from now on are counted (whole lines only, ending in \n);
#                               "new": LOG is about to be written from its start (counted from 0)
#   progress_stop [CODE [OK]]   ends the line; with CODE (the start's exit code; OK = its passing
#                               code, 33 by default) a line stays: "LABEL: PASS – N PASS lines, S s"
#                               (FAIL / TIMEOUT / "QEMU code N" otherwise); without CODE the line
#                               just goes; safe to call again, or without a start; returns 0
#   progress_save               after a full PASS only: the phases of this run into the estimates
#                               file (logs/progress-NAME-ACCEL-SMPcpu.txt), the others kept;
#                               nothing with NO_PROGRESS=1 (the mutant scripts' inner test.sh runs)
#
# The estimate shown is the phase's tests and seconds from the last full PASS with the same
# script, ACCEL and SMP; without one only the count and the time so far.

PROGRESS_ON=0
PROGRESS_PID=""
PROGRESS_ACTIVE=0
PROGRESS_PHASE=""
PROGRESS_LOG=""
PROGRESS_OFF=0
PROGRESS_T0=0
PROGRESS_LABEL_NOW=""
PROGRESS_FILE=""
declare -A PROGRESS_EST=()
declare -A PROGRESS_DONE=()

progress_init() {
  PROGRESS_ON=0
  if [ -t 1 ] && [ "${NO_PROGRESS:-0}" != 1 ] && [ "${VERBOSE:-0}" != 1 ] \
    && [ -n "${TERM:-}" ] && [ "${TERM:-}" != dumb ]; then
    PROGRESS_ON=1
  fi
  PROGRESS_FILE="${ROOT:-.}/logs/progress-$1-${ACCEL:-tcg}-${SMP:-4}cpu.txt"
  local phase n s
  PROGRESS_EST=()
  if [ -r "$PROGRESS_FILE" ]; then
    while read -r phase n s _; do
      [[ "$phase" =~ ^[a-z0-9-]+$ && "$n" =~ ^[0-9]+$ && "$s" =~ ^[0-9]+$ ]] || continue
      PROGRESS_EST[$phase]="$n $s"
    done < "$PROGRESS_FILE" 2>/dev/null
  fi
  return 0
}

# The " PASS" lines of LOG from byte OFF on: whole lines only (a line still being written counts
# at the next look); a line that began before OFF is not counted.
progress_count() {
  local log="$1" off="$2" chunk first
  [ -n "$log" ] && [ -r "$log" ] || { echo 0; return 0; }
  chunk="$(tail -c +"$((off + 1))" "$log" 2>/dev/null; echo x)"
  chunk="${chunk%x}"
  if [[ "$chunk" != *$'\n'* ]]; then echo 0; return 0; fi
  [[ "$chunk" == *$'\n' ]] || chunk="${chunk%$'\n'*}"$'\n'
  if [ "$off" -gt 0 ]; then
    first="$(tail -c +"$off" "$log" 2>/dev/null | head -c 1)"
    [ "$first" = "" ] || chunk="${chunk#*$'\n'}"   # the byte before OFF is not \n: drop that line's end
  fi
  printf '%s' "$chunk" | grep -ac " PASS" || true
}

progress_loop() {
  local label="$1" log="$2" off="$3" t0="$4" parent="$5" est_n="$6" est_s="$7"
  local cols n el bar fill line suite slp=""
  trap '[ -n "$slp" ] && kill "$slp" 2>/dev/null; exit 0' TERM
  cols=$(tput cols 2>/dev/null) || cols=80
  [[ "$cols" =~ ^[0-9]+$ ]] && [ "$cols" -ge 20 ] || cols=80
  while kill -0 "$parent" 2>/dev/null; do
    el=$(( $(date +%s) - t0 ))
    line="$label"
    if [ -n "$log" ]; then
      n=$(progress_count "$log" "$off")
      [[ "$n" =~ ^[0-9]+$ ]] || n=0
      if [ -n "$est_n" ] && [ "$est_n" -gt 0 ]; then
        fill=$(( n * 30 / est_n )); [ "$fill" -le 30 ] || fill=30
        printf -v bar '%*s' "$fill" ''; bar="${bar// /#}"
        printf -v bar '[%-30s]' "$bar"; bar="${bar// /.}"
        line="$line  $bar  $n/$est_n"
      else
        line="$line  $n PASS"
      fi
      suite="$(tail -c +"$((off + 1))" "$log" 2>/dev/null | grep -ao '^\[[A-Z0-9 /-]* TEST\] Starting' | tail -n 1)"
      suite="${suite#[}"; suite="${suite%% TEST*}"
      [ -n "$suite" ] && line="$line  $suite"
    fi
    if [ -n "$est_s" ]; then
      if [ "$el" -le "$est_s" ]; then line="$line  $el s / ~$est_s s"; else line="$line  $el s (+$((el - est_s)) s over)"; fi
    else
      line="$line  $el s"
    fi
    printf '\r%s\033[K' "${line:0:$((cols - 1))}"
    sleep 1 & slp=$!
    wait "$slp" 2>/dev/null
    slp=""
  done
}

progress_start() {
  progress_stop
  PROGRESS_PHASE="$2"
  PROGRESS_LOG="$3"
  PROGRESS_OFF=0
  if [ -n "$PROGRESS_LOG" ] && [ "${4:-}" != new ]; then
    PROGRESS_OFF=$(stat -c %s "$PROGRESS_LOG" 2>/dev/null) || PROGRESS_OFF=0
    [[ "$PROGRESS_OFF" =~ ^[0-9]+$ ]] || PROGRESS_OFF=0
  fi
  PROGRESS_T0=$(date +%s)
  PROGRESS_LABEL_NOW="$1"
  PROGRESS_ACTIVE=1
  if [ "$PROGRESS_ON" = 1 ]; then
    local est="${PROGRESS_EST[$PROGRESS_PHASE]:-}" est_n="" est_s=""
    [ -n "$est" ] && { est_n="${est% *}"; est_s="${est#* }"; }
    progress_loop "$1" "$PROGRESS_LOG" "$PROGRESS_OFF" "$PROGRESS_T0" "$$" "$est_n" "$est_s" 2>/dev/null &
    PROGRESS_PID=$!
  fi
  return 0
}

progress_stop() {
  local shown=0 n s word
  if [ -n "$PROGRESS_PID" ]; then
    kill "$PROGRESS_PID" 2>/dev/null
    wait "$PROGRESS_PID" 2>/dev/null
    PROGRESS_PID=""
    printf '\r\033[K'
    shown=1
  fi
  if [ "$PROGRESS_ACTIVE" = 1 ]; then
    PROGRESS_ACTIVE=0
    n=$(progress_count "$PROGRESS_LOG" "$PROGRESS_OFF" 2>/dev/null) || n=0
    s=$(( $(date +%s) - PROGRESS_T0 ))
    [[ "$n" =~ ^[0-9]+$ ]] || n=0
    [[ "$PROGRESS_PHASE" =~ ^[a-z0-9-]+$ ]] && PROGRESS_DONE[$PROGRESS_PHASE]="$n $s"
    # The line that stays (only where the progress line was shown, only with a code).
    if [ "$shown" = 1 ] && [ -n "${1:-}" ]; then
      if [ "$1" = "${2:-33}" ]; then word=PASS
      elif [ "$1" = 124 ]; then word=TIMEOUT
      elif [ "$1" = 35 ] || [ "${2:-33}" != 33 ]; then word="FAIL (code $1)"
      else word="QEMU code $1"; fi
      if [ -n "$PROGRESS_LOG" ]; then
        printf '%s: %s – %s PASS lines, %s s\n' "$PROGRESS_LABEL_NOW" "$word" "$n" "$s"
      else
        printf '%s: %s – %s s\n' "$PROGRESS_LABEL_NOW" "$word" "$s"
      fi
    fi
  fi
  return 0
}

# A subshell: whatever goes wrong here (no mktemp, no room, mv refused) stays here – at most one
# line of warning, never another exit code.
progress_save() {
  [ "${#PROGRESS_DONE[@]}" -gt 0 ] && [ "${NO_PROGRESS:-0}" != 1 ] || return 0
  (
    set +eu
    tmp=""
    trap '[ -n "$tmp" ] && rm -f "$tmp"' EXIT
    dir="$(dirname "$PROGRESS_FILE")"
    tmp="$(mktemp "$dir/.progress-XXXXXX" 2>/dev/null)" || exit 1
    {
      if [ -r "$PROGRESS_FILE" ]; then
        while read -r phase n s _; do
          [[ "$phase" =~ ^[a-z0-9-]+$ && "$n" =~ ^[0-9]+$ && "$s" =~ ^[0-9]+$ ]] || continue
          [ -n "${PROGRESS_DONE[$phase]:-}" ] && continue
          echo "$phase $n $s"
        done < "$PROGRESS_FILE"
      fi
      for phase in "${!PROGRESS_DONE[@]}"; do
        echo "$phase ${PROGRESS_DONE[$phase]}"
      done
    } > "$tmp" || exit 1
    mv -f "$tmp" "$PROGRESS_FILE" || exit 1
    tmp=""
  ) 2>/dev/null || echo "note: the progress estimates were not saved ($PROGRESS_FILE) – only the progress line uses them"
  return 0
}
