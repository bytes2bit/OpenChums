# ADR-0019: Connector event ingestion: emit endpoint, polling and the event router

- Status: Accepted (default, reversible)
- Date: 2026-11-17
- Decision IDs: §6.2, §11.2, §11.4, §15.1, §15.2 · Step: S-056a, S-056

## Context

S-056 feeds connector events into the trigger pipeline (`source → normalize → dedupe → filter → batch →
create task`). SPEC §11.2 says an event source "emits events to the runtime, or declares a `poll` tool the
runtime calls on a schedule", and §11.4 requires event delivery to use "a separate documented OpenChums
interface" rather than a change to MCP. Neither fixes the wire format, how a connector reaches the runtime,
how often polling runs, where the pipeline after normalization lives, or how a task records that its input
is third-party content (ADR-0016 leaves that to S-056, S-061 and S-062). The manifest already declares
`events[]` (type, dedupe key) and `pollTool` (ADR-0017).

## Decision

1. **Wire format.** A connector event is `{type, externalId, payload?}` (camelCase, strict). The type must be
   declared in the manifest. `externalId` is 1 to 512 characters. `payload` is a JSON object of at most
   64 KiB serialized, and it is third-party content. A connector never names a source. Emit requests carry
   `{events: [...]}` with 1 to 100 events in a body of at most 1 MiB. Poll results carry
   `{events: [...], cursor?}` with at most 100 events. `ConnectorEventBatch` and `PollResult` are published
   as generated supporting schemas.
2. **Normalize** (`core`, plain code). The runtime sets the source to the connector id. It reads the event's
   identity at the manifest event's `dedupeKey` (`externalId` or a `payload.` path, as for triggers) and
   stores that as `Event.externalId`. An identity longer than 512 UTF-16 units is replaced by its SHA-256.
   An undeclared type, an oversized payload or a missing dedupe value rejects the event with a
   plain-language reason.
3. **Dedupe, filter, batch, create** (`services::EventRouter`, one store transaction per event).
   - Dedupe: the event is inserted unless `(source, externalId)` exists. A duplicate changes nothing.
   - Filter: every enabled `event` or `file` trigger, of any Chum, that matches source, type and filter
     or path glob.
   - Create: a `queued` task with the trigger's idempotency key (trigger id with dedupe value or batch
     window, §6.2). A matching key that already exists is the same work. A redelivery cannot create a second
     task (INV-08).
   - Batch: an event whose key matches a task that is still `queued` joins it. A task lists at most 100
     events and counts the rest. A batched task records `notBefore`, the end of its window, and the
     coordinator does not start it earlier.
   - Any failure rolls the whole event back, so a redelivery can succeed later.
   - A trigger with `triage: model` is routed like `none` until model triage is implemented. No model is
     called (INV-15).
4. **Untrusted input** (ADR-0016).
   - The router stores each payload as an `application/json` artifact of the task's Chum, with
     `tainted: true`.
   - The task input is `{triggerId, untrusted: true, events: [{eventId, source, type, externalId,
     receivedAt, payload?}], omitted, notBefore?}`.
   - `untrusted: true` in any task input means the task's sessions start tainted (S-061, S-062).
5. **Emit endpoint** (`connector-host`): a loopback HTTP listener, separate from the gateway, serving
   `POST /events`.
   - Each connection of a stdio event source gets a fresh random bearer token. The token is registered for
     redaction, valid only for that connection, and revoked when it stops.
   - The process receives `OPENCHUMS_EVENTS_URL` and `OPENCHUMS_EVENTS_TOKEN`, and configuration keys
     starting with `openchums_` are reserved.
   - The endpoint checks the token in constant time and the `Host` header. It answers:
     - `200 {accepted, duplicates}`;
     - `400` with the reason;
     - `401`, `403`, `405` and `413`.
   - A rejected event rejects the whole request, so the connector can retry it unchanged.
   - A Streamable HTTP connector has no channel for the token. An event source on that transport must
     declare a `pollTool`.
6. **Polling** (`connector-host`).
   - The runtime calls a connected connector's `pollTool` through its standard MCP client when it
     connects and then every poll interval. The default interval is 5 minutes, and the minimum is
     1 minute (§15.2). Polls of one connector never overlap.
   - The first call has no arguments. Later calls pass `{cursor}` when the previous result returned one.
   - The result is read from `structuredContent`, or else from the first text content as JSON.
   - The cursor is kept in memory, so after a restart polling starts again from the beginning and dedupe
     absorbs the repeats.
   - A poll that fails or returns an invalid result is reported in the connector's status and retried at
     the next interval.
   - Polling is runtime bookkeeping, not a model-directed action, so it does not pass through the
     gateway. The poll tool must be a declared `read` tool (ADR-0017).

## Consequences

Event identity and task identity are both decided by plain code from the manifest and the trigger, so
redelivery from an emit retry, a reconnect or a restarted poll yields one task (SC-03). The router runs in
`crates/services`, which S-061 extends with the scheduler; `connector-host` reaches it through the
`EventSink` port in `core`, so the two subsystems stay independent.

Payloads are stored once per Chum as artifacts. The event row also keeps the payload, because filters and
dedupe paths read it. Events are kept indefinitely until retention covers them (§15.4).

A connector that emits faster than the runtime can store is limited only by the request and batch bounds.
A rate budget for events is left for when a real event source needs one. Poll cursors are not durable.
Revisit both when a connector needs them, or when the event interface gains acknowledgements.
