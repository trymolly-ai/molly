#!/usr/bin/env bash
# Turns what `scripts/dev.sh full` printed into a short page for a GitHub run: how many tests passed,
# and each failure with what it said. Bash 3 and any awk, as macOS and Git Bash have them.
#
#   scripts/test-summary.sh <log> <name of the system>
set -euo pipefail
[ $# -eq 2 ] || { sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//;p;}' "$0" >&2; exit 64; }
[ -f "$1" ] || { echo "### $2"; echo; echo "The tests didn't start."; exit 0; }

sed -e $'s/\x1b\\[[0-9;]*m//g' -e $'s/\r$//' "$1" | awk -v system_name="$2" '
  /^test result: / { ran = 1; passed += $4; failed += $6; ignored += $8 }
  /^test result: / { said = "" }
  # What a failed test printed, up to the list of names after them all.
  /^---- .* stdout ----$/ { said = $2; if (!(said in out)) order[++count] = said; out[said] = out[said] ""; next }
  /^failures:$/ { said = ""; next }
  said != "" && lines[said] < 40 { out[said] = out[said] $0 "\n"; lines[said]++ }
  !ran && (/^warning/ || /^error/) { building = 1 }
  building && !ran && shown < 60 { trouble = trouble $0 "\n"; shown++ }
  END {
    print "### " system_name "\n"
    if (!ran) {
      print "Molly did not build cleanly, so no test ran.\n"
      if (trouble != "") print "````text\n" trouble "````"
      exit
    }
    printf "%d passed, %d failed, %d left out (they need real agents or a person).\n", passed, failed, ignored
    for (i = 1; i <= count; i++)
      printf "\n<details open><summary><code>%s</code></summary>\n\n````text\n%s````\n</details>\n", order[i], out[order[i]]
  }'
