#!/bin/bash
# The programs' names – one rule for every place that looks for them (build.sh, tests/test.sh;
# tools/abigen.py keeps the same rule in Python): a program is
# user/{bin,drivers,services,tests}/<name>.rs and becomes /bin/<name>, whatever its folder.  So a
# name may be in one folder only, and those folders hold nothing but <name>.rs files.
#
#   bin       programs for the user (the shell, files, network, sound, packages …)
#   drivers   device drivers in user space (they claim a device: netd, usbd, audiod, edud)
#   services  init and the services it starts that own no device (windowd, timekeeper)
#   tests     test programs and benchmarks run by the kernel self-tests (and echod)
#
# Usage: tools/check-names.sh [USER_DIR]     (default: user)
# Prints "<name> <path>" for every program, sorted by name; on a broken rule it says which on
# stderr and exits 1.
set -u
U="${1:-user}"
fail=0
declare -A seen
for d in bin drivers services tests; do
  if [ ! -d "$U/$d" ]; then
    echo "check-names: $U/$d is missing" >&2
    fail=1
    continue
  fi
  for f in "$U/$d"/* "$U/$d"/.[!.]*; do
    [ -e "$f" ] || [ -L "$f" ] || continue
    case "$f" in
      *.rs) ;;
      *)
        echo "check-names: $f is not a program (only <name>.rs belongs in $U/$d)" >&2
        fail=1
        continue
        ;;
    esac
    if [ ! -f "$f" ] || [ -L "$f" ]; then
      echo "check-names: $f is not a plain file" >&2
      fail=1
      continue
    fi
    n=$(basename "$f" .rs)
    if [ -n "${seen[$n]:-}" ]; then
      echo "check-names: $n is in both ${seen[$n]} and $f - there is only one /bin/$n" >&2
      fail=1
    else
      seen[$n]=$f
    fi
  done
done
[ "$fail" = 0 ] || exit 1
for n in "${!seen[@]}"; do
  echo "$n ${seen[$n]}"
done | LC_ALL=C sort
