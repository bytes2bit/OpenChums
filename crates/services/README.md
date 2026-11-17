# services

Purpose: the runtime services that turn triggers into tasks and drive them (SPEC §4.2, §6), as plain code
over the `core` ports (INV-15). It holds no I/O of its own: storage, engines and connectors arrive through
ports wired by the composition root.

Public API:

- `EventRouter::new(EventRouterDeps)` implements the `EventSink` port: the dedupe, filter, batch and create
  stages of the trigger pipeline for normalized connector events (§6.2,
  [ADR-0019](../../docs/adr/0019-connector-event-ingestion.md)). In one transaction per event it records the
  event unless `(source, externalId)` exists, then, for each enabled matching `event` or `file` trigger of
  any Chum, stores the payload as a tainted `application/json` artifact of that Chum and creates a `queued`
  task with the trigger's idempotency key, or adds the event to that key's still-queued task.
  `IngestOutcome` reports duplicates, created and joined tasks. Any failure rolls the event back.

The scheduler (S-061), session manager (S-062) and coordinator (S-063) arrive later.

Dependencies: `openchums-protocol`, `openchums-core`, `serde_json`. Never another subsystem crate (AGENTS.md
rule 4); tests that need the real store live in `crates/testkit/tests/`.

Invariants/scenarios: INV-08 (one task per event and key), INV-15 (no model call), §10.5 / ADR-0016
(event payloads are tainted, event tasks untrusted); SC-03 at M1.

Validation: `cargo test -p openchums-testkit --test event_router`.
