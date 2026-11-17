# testkit

Purpose: deterministic, offline runtime scenarios and cross-crate integration coverage (SPEC §16).

Public API: `FakeClock` implements `Clock` and util's `Timers`. `advance` and `advance_to` run due callbacks in
(timestamp, insertion-order) order with queued continuations between callbacks, including callbacks scheduled
by other timers. Cancellation removes pending work without advancing time. `settle` yields ten times to the
async scheduler. `SequentialIds` counts independently by ID kind and uses the protocol's typed ID validation.
`TempHome` creates a private temporary directory and restores write permissions before cleaning immutable
skill trees.

`Repositories`/`repositories` are re-exported from the store. `start_scenario(ScenarioOptions)` creates a fresh private home, opens SQLite, applies all migrations and
provides repositories, fake clock, sequential IDs and a scripted `FakeEngine`. `Scenario::add_chum` and
`add_chum_with` create validated Chums and private directories. Dropping/closing a scenario releases all owned
resources. No network or credentials are needed; scenario boot is checked to take under one second.

`FakeConnector` (S-058) is a `ConnectorClient` for the external boundary. It records every call on arrival
and answers by `FakeOutcome`: `Succeed`, `Refuse` (error result, no effect), `Lost` (`unavailable` before
the effect) or `LostAfterEffect` (`unavailable` after it, an unknown outcome for INV-08). `set_outcome` sets
the default, `script` queues outcomes for the next calls, `set_reply` replaces the text, `set_result` returns a whole result (such as embedded resources), `set_delay` slows
answers and `pause`/`resume` hold calls in flight. `reconcile` answers from the recorded `effects()`
(`FakeReconcile::Truthful`) or always `unknown`. The shared pipeline fixture in `tests/common` uses it.

Binary `plain-mcp-server` is an ordinary MCP server written only against the official SDK (`rmcp`), with no
OpenChums code, for the §11.4 compatibility tests. It serves stdio by default and Streamable HTTP with
`--http`, which prints its URL and checks `PLAIN_HTTP_TOKEN` as a bearer token. `--legacy` answers
`server/discover` as an unknown method, like a server from before MCP 2026-07-28. Its tools echo, record
notes and the request's idempotency `_meta`, check `PLAIN_API_TOKEN`, list environment variable names,
report the handshake version requested, and crash.

Binary `event-mcp-server` is a stdio event-source connector on the official SDK that uses the ADR-0019 event
interface: on start it posts `EMIT_BODY` to `OPENCHUMS_EVENTS_URL` `EMIT_TIMES` times, logging each response
to `$HOME/emit.log`, and its `poll` tool returns `POLL_EVENTS` with cursor `c<n>`, logging each received
cursor to `$HOME/polls.log`. `EMIT_TOKEN_FILE` saves the token so a test can reuse it after revocation.

`check_schema(schema, value)` checks a value against the JSON Schema subset the protocol publishes (unknown
keywords are errors); the daemon's Client API contract tests hold live traffic to `docs/generated/client-api.schema.json` with it.

Dependencies: protocol/core for types and ports; util for timers; store and engine for scenario composition;
tokio for deterministic scheduler yields (plus `io-std` for the test server); jiff for fixture timestamps;
tempfile for private homes; serde_json for validated fixture construction; `rmcp` and `axum` for the test
server. Gateway, connector-host and services are dev-dependencies for cross-crate tests, and `reqwest` sends
raw requests to the emit endpoint. Other crates may use
testkit only as a dev-dependency; production subsystems remain independent.

Validation: `cargo test -p openchums-testkit --offline` (42 tests): a dedicated S-050 E1 MCP endpoint case, four testkit cases, all 25 archived action
pipeline cases, and all 12 archived runtime-tool cases. The pipeline suite includes a real local MCP round
trip from FakeEngine through rmcp client and gateway into the durable policy pipeline. INV-01/02/03/04/05/08/
09/11/16 assertions cover effect mediation, alerts, hash-bound approval, idempotency, authority/secret isolation,
ownership, taint and per-Chum artifacts. Tests use a connector at the external boundary and real SQLite,
artifacts, gateway, policy and runtime tools. `tests/connector_host.rs` runs the connector install lifecycle
against the real store and filesystem; `tests/connector_mcp.rs` runs the test server through the connector
runtime and the gateway (stdio and Streamable HTTP, handshake fallback, crash recovery).
`tests/connector_events.rs` runs `event-mcp-server` through the connector runtime: an emitted or polled
event delivered twice yields one task, polls follow the injected clock with a one-minute floor and return
the cursor, invalid results record nothing, emit tokens die with their connection, and the endpoint checks
token, method, Host, path, shape and size. `tests/files_connector.rs` validates the packaged Files manifest and checks through the action pipeline
that `files.create` is reversible and grantable while `files.overwrite` is irreversible and needs an
exact-path grant or approval. `tests/connector_trust.rs` covers ADR-0020: updates that add a scope or raise an effect (and any other
update) need a client decision for the exact package, configuration and tools are re-planned, untrusted
connectors need an explicit allow, a package changed on disk is never launched or retried, and a running
connector is updated and restarted. `tests/event_router.rs` runs the services event router over the real store: redelivery and trigger dedupe
keys yield one task, filters and file globs, batch windows, tainted payload artifacts and transaction
rollback.
