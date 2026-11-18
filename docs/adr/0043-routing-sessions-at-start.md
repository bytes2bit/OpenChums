# ADR-0043 — Routing each session at start

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: D-34, D-35, INV-09, INV-15, INV-17, INV-18, SC-28, SC-30, SC-31

A session no longer starts on a fixed base model. The session manager asks the router (§7.5, ADR-0037) with the account's models, from the engine's capabilities and reused for five minutes, and records the choice as a `ModelRoute`: role, family, model, effort, reason, detail and the task's budget. The router sees the task's route policy, its earlier routes (previous role, escalations so far, specialist calls left against `budget.specialistCalls`) and its declared need. Until skills declare needs (M5), a task declares one in its input as `need`: `hard_code` or `hard_analysis`; anything else is routine. Conversation sessions route as routine work against their own earlier routes.

A route the account cannot serve, or one outside the effort policy, ends the session start with a `blocked` error before any inference. The coordinator then blocks the task with that reason and message instead of putting it back to `ready`, so no pass retries it and no other model is substituted. The same applies to any blocked error from starting or running a turn, such as a signed-out bridge.

The bridge keeps one continuation per model within a session. A turn on a specialist starts that model's own history from the session prefix; the base model's history is unchanged by it and continues when work returns to the base.

## Consequences

Escalation inside a running task (validation failures, user requests) and the specialist brief and its return as a bounded result arrive with skills and the context work of M4–M5; the router and the bridge's per-model continuations already support them. `ContinuationState` records and cache identifiers per model remain S-096 work.
