---
name: example-quantity-report
description: Daily quantity report. Totals each item's quantities in and out for one day from the day's goods movements, and lists anomalies.
---

# Daily quantity report

This example skill exercises the reference workflow (SPEC §14.1) with synthetic fixtures and a
deterministic report script.

## What it needs

- `movements`: the day's goods movements, a CSV file with the columns `date,item,in,out`. Each line
  is one movement of one item, with whole quantities received (`in`) and issued (`out`).
- `period`: the day the report covers, one line `YYYY-MM-DD`.

Stage the movements file from the user's input folder if you can read it. Otherwise ask the user to
put it there. Store the day you report on as the `period` input.

## What it produces

- `report.csv`: one line per item with its totals in, out and net (`in - out`), sorted by item, then
  a `TOTAL` line. Every line names the period.
- `anomalies.txt`: one line per item that went out more than came in, or a note that the day had no
  movements, or `No anomalies.`

## How to run it

Run it with `chum.skill.run`. The runtime runs the checks and the script; never compute the totals
yourself (INV-12). The checks run in this order:

1. `columns`: the movements file has the columns `date,item,in,out`.
2. `values`: every movement names an item and gives whole quantities of zero or more.
3. `period`: every movement is dated the report's day.
4. `totals`: after the script, the report's totals reconcile with the movements.

If a check fails, the task stops with the check's reason. Tell the user that reason.

## After it ran

Read the report and the anomalies and show both to the user. Then propose each external action on its
own, and only these: save the report to the user's output folder, create an email draft with the
report, and send that email. Each one waits for the user's approval unless a grant covers it.

Put the report into the save and the draft as `{{artifact:<sha256>}}`, with the report's sha256 from
the run. The runtime puts the report's exact text there, so never retype it.
