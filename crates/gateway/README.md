# gateway

Purpose: one session-scoped, authenticated standard MCP endpoint per engine session, sharing a loopback
HTTP listener. The runtime checks every tool call against current permissions, policy and the durable outbox.

Public API: `Gateway::start`, `open_session`, `close_session`, `surface`, `refresh_capabilities`, `stop`;
`ActionPipeline::{handle,approve,deny,reconsider}`; `runtime_tools` and `runtime_tool_client`;
`TaintTracker::{is_tainted,mark}`. `GatewayOptions` injects the current permitted tools and dispatcher.
`PipelineControl` supplies current pause, scope and skill state. The executor receives both namespace
and calling session.

Dependencies: protocol/core/util ports only; `rmcp` 3.5.1 (official SDK), `axum`, `tower`, `tokio`,
`serde`/`serde_json`/`schemars`; `rand`, `base64`, `sha2`, `subtle` for random capabilities, encoding,
SHA-256 digests and constant-time checks. `reqwest` and `openchums-testkit` are test dependencies. No subsystem dependency.

Invariants: INV-01 every external effect is dispatched here; INV-02 writes alert before or at execution;
INV-03 approvals bind to verified content-addressed payload documents; INV-04 runtime tools cannot grant
or approve authority; INV-05 credentials stay outside tool context and tokens are registered for redaction;
INV-08 an interrupted execution becomes `in_doubt` and is never blindly retried; INV-09 only the task's
owner can update it; INV-16 tools act on the caller's Chum.

Taint (§10.5, ADR-0016): every tool result reaches the session through one delivery point, including a
result that arrives after an approval while the call waits. Output from a tool that does not declare
`outputTrust: trusted` (connector error text included) marks the session tainted in the store before it is
returned; if the mark fails, the content is withheld. `chum.artifact.get` marks the reader when it returns
a tainted artifact's content. Artifacts and outbox payloads written by a tainted session are tainted. An
unknown session counts as tainted. The first mark of each session is audited as `session.taint`.

Staging (§7.4, [ADR-0021](../../docs/adr/0021-files-connector-and-staging.md)): at the same delivery point,
each embedded resource `blob` in a connector result is stored as an artifact of the session's Chum, tainted
when the output is untrusted or the session is, with the session's task in its provenance. The block is
replaced by a text reference and `structuredContent.staged` lists `{uri, artifact, mediaType, size}`. A blob
that cannot be stored withholds the result.

Reconciliation (§10.6, INV-08, [ADR-0033](../../docs/adr/0033-reconciling-in-doubt-actions.md)): `reconcile(id)` asks an
`in_doubt` action's connector by idempotency key (`succeeded` → succeeded, `not_found` → failed, anything else
leaves it `in_doubt` with one open `action_in_doubt` alert), `reconcile_in_doubt()` does every one, and
`resolve(id, happened, client)` records the user's answer. None of them calls the tool. While an action is
`in_doubt`, `handle` refuses an external call with the same payload hash, recording and running nothing.

Redaction (INV-05, S-077b): last at that delivery point, `redact_result` replaces every registered secret and
credential-shaped string (`sk-…`, `Bearer …`, JWTs) in the result's text and structured content with
`[REDACTED]`, so a tool that echoes a credential cannot hand it to the session.

The official SDK is configured with `legacy_session_mode(false)` and `json_response(true)`, verified
against its source and real loopback tests. JSON responses may fall back to standard SSE when the SDK
requires it. Dotted names such as `files.read` are exercised through the SDK. Unknown sessions and bad
tokens share the same 401 challenge; other paths return 404, other methods 405, and foreign Host headers
403. Only token digests remain in the session table. Additions require a pinned capability version;
revocations take effect on the next list or call.

Validation: `cargo test -p openchums-gateway`; `tests/fake_connector.rs` drives the action pipeline
against testkit's `FakeConnector` (one call per action with its idempotency key, refusal, calls lost before
or after their effect stay `in_doubt`, a held call stays `executing`, scripted outcomes). Testkit is a
dev-dependency only. Cross-crate pipeline, runtime-tool and fake-engine/MCP checks live in
`crates/testkit/tests`; `cargo xtask check` runs the complete offline gate. No model,
external connector, account credentials or network outside loopback is needed.
