#!/bin/sh
# Check before the script: the movements file ($1) starts with the columns date,item,in,out.
exec awk '
NR == 1 {
  sub(/\r$/, "")
  if ($0 != "date,item,in,out") msg = "the movements file must start with the columns date,item,in,out, not \"" $0 "\""
  exit
}
END {
  if (NR == 0) msg = "the movements file is empty"
  if (msg != "") { print msg; exit 1 }
}' "$1" 1>&2
