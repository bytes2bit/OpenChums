#!/bin/sh
# Check before the script: every movement in $1 names an item and gives whole quantities of zero or more.
exec awk -F, '
function fail(m) { msg = m; exit 1 }
NR > 1 {
  sub(/\r$/, "")
  if (NF != 4) fail("line " NR " has " NF " fields instead of date,item,in,out")
  if ($2 == "") fail("line " NR " names no item")
  if ($2 == "TOTAL") fail("line " NR " uses TOTAL as an item name, which the report keeps for its totals")
  if ($3 !~ /^[0-9]+$/ || length($3) > 9) fail("line " NR ": \"" $3 "\" is not a whole quantity in")
  if ($4 !~ /^[0-9]+$/ || length($4) > 9) fail("line " NR ": \"" $4 "\" is not a whole quantity out")
}
END { if (msg != "") { print msg; exit 1 } }' "$1" 1>&2
