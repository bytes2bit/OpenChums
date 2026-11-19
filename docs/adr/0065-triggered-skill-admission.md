# ADR-0065: Triggered skill admission and task continuation

- Status: Accepted (default, reversible)
- Date: 2026-11-19
- Decision IDs: SPEC §6.2, §9.2, INV-09, INV-10 · Step: S-114

## Context

Scheduled and event-triggered tasks previously carried the trigger ID without
a skill pin. Eligible tasks start independently of whichever conversation or
lesson has the foreground.

## Decision

The coordinator resolves a trigger's skill when the task is admitted, in the
transaction that starts or blocks it. It selects the latest provisional or
verified release by version. Drafts do not replace a release. An existing pin
continues to identify its exact version. Recovery uses the same checks.

An unattended task needs a verified release. For a provisional or missing
release, the coordinator records a blocked task and an alert asking for
verification before it starts a session. The occurrence stays blocked.
Subsequent occurrences see any release the user verified in the meantime.

A one-time correction to a task waiting for input is durable immediately. Its
continuation starts after the current turn releases ownership of execution.
Queued and ready task transitions use current records inside their writes so
they preserve corrections made at the same time.

## Consequences

An established version keeps running while its revision is a draft. As soon as
a newer provisional version is released, fresh unattended tasks wait for its
verification. An in-flight task uses its earlier pin through completion.
