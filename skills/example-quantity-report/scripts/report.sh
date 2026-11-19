#!/bin/sh
# Stand-in for the owner's algorithm (S-105). From the movements ($1) of the day in the period file ($2),
# writes each item's totals in, out and net to the report ($3) and the day's anomalies to $4.
set -eu
LC_ALL=C
export LC_ALL
period=""
IFS= read -r period < "$2" || true
period=${period%"$(printf '\r')"}
{
  printf 'period,item,in,out,net\n'
  awk -F, -v period="$period" '
    NR > 1 { sub(/\r$/, ""); qin[$2] += $3; qout[$2] += $4 }
    END { for (k in qin) printf "%s,%s,%d,%d,%d\n", period, k, qin[k], qout[k], qin[k] - qout[k] }
  ' "$1" | sort
  awk -F, -v period="$period" '
    NR > 1 { sub(/\r$/, ""); tin += $3; tout += $4 }
    END { printf "%s,TOTAL,%d,%d,%d\n", period, tin, tout, tin - tout }
  ' "$1"
} > "$3"
awk -F, -v period="$period" '
  NR > 1 { sub(/\r$/, ""); qin[$2] += $3; qout[$2] += $4 }
  END {
    if (NR <= 1) { printf "No movements were recorded for %s.\n", period; exit }
    for (k in qin) if (qout[k] > qin[k]) printf "%s: %d more out than in (in %d, out %d)\n", k, qout[k] - qin[k], qin[k], qout[k]
  }
' "$1" | sort > "$4"
[ -s "$4" ] || printf 'No anomalies.\n' > "$4"
