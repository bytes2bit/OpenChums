# ADR-0024: Coordinator execution loop, leases and turn outcomes

- Status: Accepted (default, reversible)
- Date: 2026-11-17
- Decision IDs: §6.1, §6.3, §15.2, INV-09, INV-15 · Step: S-063

## Context

§6.3 says a task acquires leases before acting, heartbeats while holding them, and waits `blocked` with
`lease_held` when a lease is taken. A task record's `leases` field lists the leases it holds: it is cleared
whenever a task leaves `running` for `ready` or a terminal state. Nothing says which leases a task *needs*.

§15.2 asks for concurrency limits but gives no defaults. Nothing says what a finished engine turn means for
its task when the session did not report an outcome, or how often the coordinator looks for work.

## Decision

1. **Needed leases.** A task lists the resources it needs in its input under `leases` (for example
   `["sap:main", "report:march"]`). Whoever creates the task sets it: a client, or later a skill. Invalid
   names block the task with `missing_input`.
2. **Leases are held only while running.**
   - The coordinator acquires all of a task's leases in one transaction and moves the task to `running`,
     or acquires none.
   - If any lease is held, the task waits `blocked` / `lease_held` with the holder's title.
   - A running task's leases are heartbeated every third of their time-to-live. They are released whenever
     the task leaves `running`, for any state, so a task waiting for a person never starves another.
   - A task reacquires its leases when it resumes.
3. **The loop.**
   - Each pass expires stale leases and moves `queued` tasks to `ready`, unless their Chum is paused or
     their batch window is still open.
   - It then starts `ready` tasks, oldest first, within the limits. It also retries tasks blocked on a
     lease or on the missing engine.
   - Passes run when the coordinator starts, every 5 seconds, after every finished run and whenever the
     scheduler creates tasks.
   - The limits are 4 running tasks in all and 2 per Chum `[DEFAULT]`.
   - Other blocks (auth, subscription limits, budgets, an unavailable model) are not retried by the pass.
     They wait for the user or a reset.
4. **A run.**
   - Each run is one engine turn in the task's session: the active owner session, or a fresh `task` session
     that becomes the owner. In Codex, one turn is the whole agent loop.
   - The first turn asks the session to carry out the task and report through `chum.task.update`. A resumed
     task gets a continue prompt instead.
   - After the turn, a task the session moved itself (succeeded, failed, waiting) keeps that state.
   - A task still `running` after a completed turn succeeds, with the session's final message as its
     outcome summary.
   - An interrupted turn requeues the task to `ready`.
   - A failed turn blocks the task for subscription or auth failures (the existing inference-failure
     mapping). Any other failure fails the task with the engine's message.
   - A session no longer owning its task is closed.
5. **Budgets.**
   - Before a start, the task's budget is checked against the turns of its sessions, the tokens of its
     usage records and the time since it was created.
   - A spent budget blocks it with `budget_exhausted`.
   - Every turn's usage is recorded per model as an `execution` usage record, with the task and its
     trigger.
6. **No engine.** Without an engine, startable tasks wait with `model_unavailable` and a plain message. They
   are not touched again until an engine exists.
7. **Runtime.** The coordinator lives in `services` and has no async runtime of its own. The composition
   root passes a spawner for runs, and timers for heartbeats and rescans.

## Consequences

- Two tasks needing the same resource run in sequence. The second says plainly what it is waiting for.
- A session that ends a turn without reporting is taken at its word. A task that needs several turns must
  move itself to a waiting state or report through its tool.
- Retrying tasks blocked by subscription limits at their reset time is left for S-084, which owns
  subscription handling.
- Resuming `waiting_input` and `waiting_approval` tasks after the user answers comes with the Client API
  (S-072, S-073).
