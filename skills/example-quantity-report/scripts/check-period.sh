#!/bin/sh
# Check before the script: the period file ($2) names one day, and every movement in $1 is dated that day.
period=""
IFS= read -r period < "$2" || true
exec awk -F, -v period="$period" '
function fail(m) { msg = m; exit 1 }
BEGIN {
  sub(/\r$/, "", period)
  if (period !~ /^[0-9][0-9][0-9][0-9]-[0-1][0-9]-[0-3][0-9]$/) fail("the period must be one day as YYYY-MM-DD, not \"" period "\"")
}
NR > 1 {
  sub(/\r$/, "")
  if ($1 != period) fail("line " NR " is dated " $1 ", but the report is for " period)
}
END { if (msg != "") { print msg; exit 1 } }' "$1" 1>&2
