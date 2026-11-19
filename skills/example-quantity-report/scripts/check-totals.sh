#!/bin/sh
# Check after the script: the report ($3) is for the period ($2), each line's net is in minus out, the
# item lines add up to the TOTAL line, and the TOTAL line reconciles with the movements ($1).
period=""
IFS= read -r period < "$2" || true
exec awk -F, -v period="$period" '
function fail(m) { if (msg == "") msg = m; exit 1 }
BEGIN { sub(/\r$/, "", period) }
FILENAME == ARGV[1] {
  if (FNR > 1) { sub(/\r$/, ""); min += $3; mout += $4; items[$2] = 1 }
  next
}
FNR == 1 {
  if ($0 != "period,item,in,out,net") fail("the report does not start with period,item,in,out,net")
  next
}
{
  if (total) fail("the report has a line after its TOTAL line")
  if (NF != 5 || $3 !~ /^[0-9]+$/ || $4 !~ /^[0-9]+$/ || $5 !~ /^-?[0-9]+$/) fail("report line " FNR " has an invalid value")
  if ($1 != period) fail("report line " FNR " is for " $1 ", not " period)
  if ($5 != $3 - $4) fail("report line " FNR ": net " $5 " is not " $3 " - " $4)
  if ($2 == "TOTAL") { total = 1; tin = $3; tout = $4 }
  else {
    if (!($2 in items)) fail("the report lists " $2 ", which has no movements")
    if ($2 in listed) fail("the report lists " $2 " twice")
    listed[$2] = 1; rows++; rin += $3; rout += $4
  }
}
END {
  if (msg == "") {
    count = 0
    for (k in items) count++
    if (!total) msg = "the report has no TOTAL line"
    else if (tin != min || tout != mout) msg = "report total in " tin " and out " tout " does not match the movements (in " min ", out " mout ")"
    else if (rin != tin || rout != tout) msg = "the item lines add up to in " rin " and out " rout ", not the TOTAL line (in " tin ", out " tout ")"
    else if (rows != count) msg = "the report lists " rows " items, but the movements name " count
  }
  if (msg != "") { print msg; exit 1 }
}' "$1" "$3" 1>&2
