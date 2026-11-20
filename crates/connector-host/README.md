# connector-host

Purpose: install and run connectors (SPEC §11). It validates connector packages and their `connector.json`
manifests, copies packages into the runtime home, applies the install lifecycle (§11.6,
[ADR-0017](../../docs/adr/0017-connector-manifest-and-lifecycle.md)), and runs each connector as a standard
MCP server under supervision (§11.4, [ADR-0018](../../docs/adr/0018-standard-mcp-client-and-supervision.md)).
Event sources emit to a loopback endpoint or are polled, and their events feed the trigger pipeline (§11.2,
[ADR-0019](../../docs/adr/0019-connector-event-ingestion.md)). Trust tiers, hash pinning and update
decisions follow §11.5 ([ADR-0020](../../docs/adr/0020-connector-trust-and-updates.md)).

Public API:

- `validate_manifest(bytes, &PackageIndex, &runtime_version)` checks syntax, `manifestVersion`, shape and
  every rule across fields, package files and the runtime range. `parse_manifest` stops after the shape.
  Problems are `ValidationErrors`: a list of `ValidationError { pointer, message }`, with JSON Pointers into
  the manifest. Shape errors stop at the first; rule errors are all reported. `into_envelope(subject)`
  makes an `invalid_argument` envelope whose `details.errors` lists them all.
- `scan_package(dir)` reads a package into a `PackageIndex` (files with SHA-256, size and executable bit,
  and directories) plus the manifest bytes. Symlinks, special files, non-UTF-8 names, packages over
  10,000 entries or 512 MiB, and manifests over 1 MiB are refused. `PackageIndex::hash` is the package
  hash. `copy_package` stages a read-only copy and renames it into place; `remove_package_dir` deletes
  one.
- `ConnectorHost::new(ConnectorHostDeps)` provides the lifecycle operations. `install` and `validate`
  check the package; `configure` applies a `ConnectorConfiguration`; `enable`, `disable`, `degrade` and
  `recover` move between running states; `remove` takes the install out; `get` and `manifest` read it.
  Each lifecycle operation is synchronous and serialized.
- `auth_secret_ref` and `config_secret_ref` name a connector's two secret store entries.
- Runtime-side configuration (ADR-0018): `ConnectorHost::install_server(ServerSpec)` installs an MCP server
  that has no manifest by writing one that declares no tools; `classify_tool` sets or clears the user's
  effect class for an undeclared tool; `set_auth_token` stores or clears the Streamable HTTP credential;
  `state_dir` is the connector's writable directory.
- `launch_plan(LaunchInputs)` builds a `LaunchPlan`: a stdio command with a cleared environment (`PATH`,
  `HOME`, `TMPDIR`, `LANG` and each configuration value as an upper-cased variable) or a Streamable HTTP URL
  with an optional bearer token. Debug output never shows values. `RESERVED_CONFIG_KEYS` lists the keys
  manifests may not declare.
- `connect(&LaunchPlan, ...)` opens a `Connection` with `rmcp` 3.5.1 in `Auto` lifecycle mode: MCP 2026-07-28
  through `server/discover`, falling back to `initialize` with 2025-11-25. The stdio process is spawned by
  the runtime and driven through the SDK's standard read/write transport. It refuses any revision the SDK
  does not implement, reads every page of `tools/list`, and keeps a redacted standard error tail.
- `ConnectorRuntime::new(ConnectorRuntimeDeps)` supervises connections. `enable`, `disable`, `remove` and
  `classify_tool` combine lifecycle records with the live connection, `start` and `boot` connect, `status`
  reports the negotiated revision, failures, unsupported tool names and standard error. `tools()` lists the
  enabled, served tools as gateway descriptors. `client(namespace)` returns a `ConnectorClient` only while
  connected, which the gateway's executor uses.
- `ConnectorRuntime::notifier(namespace)` calls the enabled `notify.send` tool of the selected live
  notification-role connector with an alert ID and kind. That role's `notify.send` is reserved for
  runtime delivery (ADR-0066).
- `EventIntake::start(EventIntakeDeps { sink, ids, clock })` binds the loopback emit endpoint
  (`POST /events`). `register(manifest)` issues an `EmitCredential` (URL and a fresh bearer token,
  registered for redaction) and `revoke` withdraws it. `ingest(manifest, events)` normalizes every event
  first (any invalid event rejects the batch) and then hands each to the `EventSink`, returning an
  `IntakeSummary { accepted, duplicates }`. The endpoint answers `200 {accepted, duplicates}`, `400` with the
  reason, `401`, `403` (Host), `404`, `405` and `413` (over 1 MiB). With `ConnectorRuntimeDeps.events` set,
  each connection of a stdio event source gets its own credential, passed as `OPENCHUMS_EVENTS_URL` and
  `OPENCHUMS_EVENTS_TOKEN` and revoked when the connection stops, fails or is replaced. A connector naming a
  `pollTool` is polled on connect and then every `poll_interval_ms` (default `DEFAULT_POLL_INTERVAL_MS`,
  5 min, never under `MIN_POLL_INTERVAL_MS`, 1 min, on the injected `Timers`); the cursor of one result is
  passed to the next poll. `ConnectorStatus.polls` and `last_poll_error` report polling.
- Trust and updates (ADR-0020): `enable_with(id, EnableOptions { allow_untrusted }, actor)` refuses an
  `untrusted` connector unless a client actor allows it, auditing `allowUntrusted`. `plan_update(id, source)`
  returns an `UpdatePlan` (versions, hashes, `ConnectorUpdateChange` list); `update(id, source, decision,
  change, actor)` applies it to a stopped connector only with an `UpdateDecision { package_hash }` from a
  client for exactly the new package, otherwise `UpdatePlan::decision_needed()` refuses with the changes in
  the message and `details`. The update re-plans configuration (new values via `change`), keeps enabled
  tools still declared, drops classifications of newly declared tools, records `connector.update` with both
  hashes and deletes the old files. `ConnectorRuntime::enable_with` and `update` do the same for live
  connectors: the decision is checked before stopping, and the connector is started again afterwards.
  Launch re-verifies the pinned package hash; a mismatch marks the connector `degraded` without retries.
- `ConnectorRuntime::shutdown()` stops every connection, cancels retries and polls and revokes emit tokens
  without changing install records, so the next `boot` starts enabled connectors again.

Behaviour:

- Install validates the source and refuses a connector that already has a live install. It copies the
  package to `<packages>/<id>/<version>/` and records the install as `installed`. It then rechecks the
  copy against the recorded hash and manifest and moves to `validated`. Nothing is recorded or copied
  when the manifest is invalid. Reinstalling after removal reuses the removed record.
- Configuration merges into the stored values; `null` clears a value, and an omitted secret keeps its
  stored value. Defaults fill unset fields. Non-secret values go to `ConnectorInstall.config`. Secret
  values go to one secret store entry and are registered for redaction. Errors name keys, never values.
  Enabled tools must be declared in the manifest; install enables none.
- Removal first disables a running connector. It then deletes the `auth` and `config` secret entries,
  records `removed` and revokes every grant in the connector's namespace in one transaction, and deletes
  the package files. Each transition and each revoked grant is audited, with refs only.

Supervision: a failed start or an unexpected exit marks the connector `degraded` and retries after 1 s,
doubling to at most 5 min (injected `Timers`); a successful start recovers it. A call to a tool the manifest
declares with `idempotencyKey` carries the action's key in request `_meta` as `openchums/idempotencyKey`. A
JSON-RPC error becomes an error result; a transport failure or the 60 s call timeout is `unavailable`, so
external actions become `in_doubt`. A declared external tool can also report an uncertain write in result
`_meta` with `openchums/outcomeUnknown: true`. For a write declared `reconcile`, the runtime calls its
reserved `reconcile.<tool>` with the original idempotency key. The user decides if the check is unavailable
or inconclusive (ADR-0068).

Dependencies: protocol/core/util only. The protocol crate shares manifest rules with the authoring SDK.
The host provides its scanned package index and runtime version to the validator. `serde`/`serde_json`
handle JSON, and `sha2`/`hex` hash package files. `tokio`, `rmcp` 3.5.1 (official SDK, client) and `reqwest` (its HTTP
client) run connections. `axum` serves the emit endpoint; `base64`, `rand` and `subtle` make and compare its
tokens, as in the gateway. `tempfile` is a test dependency.

Invariants: INV-04 installing creates no grant and enables no tool, removal revokes grants, only the
user classifies undeclared tools, enables an untrusted connector or decides an update; INV-05 manifests carry no credentials, secret configuration stays out of
records and errors, the stored values are registered for redaction, and a connector process sees only its
own configuration, and emit tokens live only in memory for one connection; INV-08 a call whose outcome is
unknown is never retried, and a redelivered event yields one task; INV-13 connectors are data to
this crate, never code it links.

Validation: `cargo test -p openchums-connector-host` covers the validator, package scanning and launch
plans. `crates/testkit/tests/connector_host.rs` runs the lifecycle against the real store, an encrypted secret
vault and the filesystem; `crates/testkit/tests/connector_mcp.rs` runs testkit's `plain-mcp-server` through
the runtime and the gateway; `crates/testkit/tests/connector_events.rs` runs `event-mcp-server` through the
emit endpoint, polling and the event router; `crates/testkit/tests/connector_trust.rs` covers trust tiers,
tampered packages and update decisions. `cargo xtask check` runs the full offline gate.
