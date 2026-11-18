# ADR-0042 — Resuming at the subscription reset

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: §15.2, INV-15, INV-18, SC-31

A turn that ends with the provider's usage limit blocks its task as `subscription_limited`. The block now keeps the provider's reset time as `retryAt` (milliseconds, optional, on `BlockedInfo`). A rate limit's delay is counted from the end of the turn and kept the same way; a reset time the provider gave wins over a delay.

On each pass the coordinator treats a `subscription_limited` task whose `retryAt` has passed as startable, like a ready task: it takes its leases and continues in a session. Before that time no pass starts it and no model is called. A limit without reset guidance waits for the user, as before. The runtime never switches account, provider or billing to avoid the wait.

## Consequences

`BlockedInfo` gains an optional field; stored and wire records without it remain valid. Other blocks (sign-in, budgets, unavailable models) still wait for a user action. Resuming sign-in-blocked work after the user signs in again is left to a later step.
