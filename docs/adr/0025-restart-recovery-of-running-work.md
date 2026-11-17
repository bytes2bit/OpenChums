# ADR-0025: Restart recovery of running work

- Status: Accepted (default, reversible)
- Date: 2026-11-17
- Decision IDs: §15.1, INV-07, INV-08, INV-09 · Step: S-064

## Context

§15.1 says task, action and lease state survive a restart, and that recovery never assumes an interrupted
side effect failed. The store already moves `executing` actions to `in_doubt` and drops expired leases when
it opens.

Nothing says what happens to a task that was `running` when the process died. Its run, its engine session
and its lease heartbeats are gone, but its record still says `running` and still names its owner session.

## Decision

1. **Orphans are found by every pass.** A `running` task with no run in this process lost its run. This
   happens after a restart, or after a run that ended without settling its task. The coordinator recovers
   it before starting new work, and it keeps counting against the concurrency limits.
2. **It continues; it does not start over.**
   - The task stays `running` with its owner session.
   - The next turn goes to that same session. The session manager rebuilds the engine session from the
     store, with the predecessor's handoff note if the session was rotated (ADR-0023). The turn uses the
     continue prompt, which asks the session to check the task's artifacts and actions before repeating
     anything.
   - Actions that were executing are already `in_doubt` and are never re-executed (INV-08).
3. **Leases are taken again.**
   - The task's leases are released and the leases its input lists are acquired anew. A lease it still
     held is simply refreshed, and one it no longer needs is let go.
   - If another task took a lease after it expired, the recovered task waits `blocked` / `lease_held` like
     any other task.
4. **Without an engine,** a recovered task waits with `model_unavailable`, like a new one.
5. **Proof.** The acceptance test kills a real daemon process with SIGKILL in the middle of a turn. It
   starts a second process on the same home and checks the result: one task, finished in the same session,
   with one counted turn and no leases left. The production binary has no engine until M3, so the test runs
   its own test binary as the daemon process, with the fake engine.

## Consequences

The turn that was in flight when the process died is lost. Only its effects survive: committed records,
artifacts, and `in_doubt` actions. The continued turn sees those effects, not the lost turn's reasoning.
