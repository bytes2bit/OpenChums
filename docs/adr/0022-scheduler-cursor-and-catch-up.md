# ADR-0022: Scheduler cursor, catch-up and wake-ups

- Status: Accepted (default, reversible)
- Date: 2026-11-17
- Decision IDs: §6.2, INV-08, INV-15 · Step: S-061

## Context

§6.2 says a restarted scheduler cannot create duplicate work, and the targets in §2 allow no missed scheduled
run while the host is up. The spec does not say which window a scheduler tick evaluates, what happens to a
trigger the scheduler has never seen, how many occurrences missed during downtime are run, or how often the
scheduler wakes.

The store already keeps a cursor per trigger (`triggers.evaluated_until`). `core::due_fires` already returns
the occurrences in `(last, now]`, and by default keeps only the most recent one. Triggers have no creation
time.

## Decision

1. **Cursor per trigger.**
   - A tick evaluates `(evaluated_until, now]` for every enabled `schedule` and `deadline` trigger.
   - In one transaction per trigger, it creates a `queued` task for each due fire and moves the cursor to
     `now`.
   - The task's idempotency key comes from the trigger and the occurrence (`sched:<trigger>:<fireAt>`,
     `deadline:<trigger>:<at>`). A repeated tick, a crash between writes or a restarted scheduler therefore
     creates nothing new (INV-08).
   - A cursor never moves back. If the clock moves back, nothing is evaluated until it passes the cursor
     again.
2. **First sight starts now.** A trigger with no cursor gets one at the current time and fires nothing.
   Occurrences before the scheduler first saw the trigger are not backfilled, because a trigger has no
   creation time to backfill from.
3. **Catch-up after downtime.** Only the most recent missed occurrence of a schedule runs. A missed deadline
   runs once. A daily report that was down for three days runs once, not three times.
4. **Wake-ups.** The scheduler wakes at its next due occurrence, and at least every 60 seconds
   (`SCHEDULER_RESCAN_MS`). The regular wake picks up new, edited and re-enabled triggers and wall-clock
   changes. A trigger that cannot be evaluated keeps its cursor and is retried on the next wake.
5. **Task shape.**
   - A scheduled task's input is `{triggerId, fireAt}`. It carries no third-party content, so it is not
     marked untrusted.
   - The task takes the trigger's title. A trigger's `skill` is not pinned on the task yet; the coordinator
     resolves it (S-063).
   - Tasks are created for paused Chums too. The coordinator holds them back until the Chum resumes, so
     pausing does not lose work.
   - `triage: model` is routed like `none`, as for events (ADR-0019).
6. **Composition.** `services::Scheduler` runs on the injected `Timers`, so tests drive it with the fake
   clock. The daemon starts it after the connectors boot and stops it first on shutdown.

## Consequences

Re-evaluating a window is always safe, so the cursor only bounds the work a tick does. It is not needed for
correctness. The 60-second rescan costs one indexed query a minute while idle, and no inference (INV-15).

A user who wants every missed occurrence replayed cannot get that yet. `due_fires` takes a catch-up limit,
so a per-trigger setting can be added later without a migration.
