# client-api

Purpose: the Client API (SPEC §12, [ADR-0027](../../docs/adr/0027-client-api-pairing-and-event-stream.md)):
JSON-RPC 2.0 over one WebSocket at `/rpc`, paired-client tokens, and the resumable per-Chum event stream. It
is the only way authority enters the runtime (INV-04). It reaches the rest of the runtime only through `core`
ports and the method table the composition root fills in.

Public API:

- `ChangeFeed::new(stream, clock)`: `publish(chum, kind, data)` appends to the store's gap-free stream, then
  wakes subscriptions; `since`, `latest`, `signal`. Every client-visible change is published here.
- `ClientRegistry::new(ClientRegistryDeps)`: `pair(name, actor)` returns a record and a token shown once (only
  its SHA-256 is stored, INV-05); `authenticate(token)` refuses unknown and revoked tokens alike; `revoke`
  tells open connections to close; every pairing and revocation is audited. `token_hash(token)`.
- `MethodTable`: `add::<M: ClientMethod>(handler)` registers a typed handler; parameters are decoded strictly
  and invalid ones are reported by place, never by value. `Caller` carries the authenticated client id
  (`actor()` for audit entries).
- `ClientApi::start(ClientApiOptions)`: binds the configured address, refuses a foreign `Host` (403) and a
  missing, unknown or revoked bearer token (401) before the upgrade. On a connection: text frames only (1 MiB),
  batches, notifications, concurrent ordinary requests, and `events.subscribe {chumId, afterSeq}`, which
  answers `{chumId, latestSeq}` and then sends every later event exactly once, in order, from the store.
  `client.pair`, `client.list` and `client.revoke` are built in. `stop()` closes connections (1001).

- `work_methods(WorkDeps)` (S-071): `runtime.info/health/pause/usage`, `chum.list/create/configure/pause`,
  `task.list/get/cancel` (cancel releases leases and voids pending approvals through `ActionControl`) and
  `activity.list` (headline and activities derived from runtime state, recent tasks). `RuntimeControl` and
  `ActionControl` are the ports the composition root implements. Every change is audited with the client as actor.

- `conversation_methods(Arc<dyn ConversationControl>)` (S-072): `conversation.send`, `conversation.history`
  and `conversation.resume`, served by the composition root's conversation service (ADR-0028).
- `control_methods(ControlDeps)` (S-073, [ADR-0029](../../docs/adr/0029-approvals-grants-and-alerts-api.md)):
  `action.list/get/approve/deny/resolve` (cards with the stored payload; `resolve` reconciles an `in_doubt` action
  again or takes the user's word, ADR-0033; approval bound to the payload hash the user
  saw; a task with nothing left to decide continues), `grant.list/create/revoke` (the only code that creates
  or changes a grant, INV-04; defaults 90 days, 10 a day, not in tainted sessions) and
  `alert.list/ack/dismiss`. `ActionControl::approve`, `reconcile` and `resolve` are the pipeline's behind the port.
- `library_methods(LibraryDeps)` (S-074, [ADR-0030](../../docs/adr/0030-skills-memory-and-connectors-api.md)):
  `skill.list/inspect/confirm/retire` (confirmation verifies only through the D-14 readiness gate, whose
  evidence arrives through the `SkillEvidence` port) and `memory.search/correct/delete` (a correction goes
  through the `MemoryCorrection` port, which stores it as the user's message). `connector_methods(Arc<dyn
  ConnectorControl>)`: `connector.list/install/configure/enable/disable/remove/update/classify`, acting as the
  calling client; `ClientTrust` has no `builtin`.

Dependencies: `openchums-protocol`, `openchums-core`, `openchums-util`; `tokio`, `axum` (`ws`),
`futures-util`, `serde`, `serde_json`, `serde_path_to_error`, `sha2`, `hex`, `base64`, `rand`, `subtle`.
Never another subsystem crate (AGENTS.md rule 4). Dev: `tokio-tungstenite` (a real WebSocket client),
`regex` (the INV-04 source scan), `openchums-testkit`.

Invariants/scenarios: INV-03 (approval bound to the payload hash), INV-04 (authority only from paired clients; `tests/inv_04.rs`), INV-05 (tokens never stored or logged),
INV-07 (the conversation and its events live in the runtime; any client resumes them); SC-11 at M2.

Validation: `cargo test -p openchums-client-api`.
