# Progress

Next step: **S-062** (session manager: create, rotate with a handoff note, park, close, archive). The Rust port through S-052 is complete, reviewed (Opus 5.5) and merged into `main`; S-053 followed it.

Commit hashes: each step's commit backfills the hash of the previous step's row, so the latest row reads `(this)` until the next commit.

## Done
| Step | Commit | Date | Note |
| --- | --- | --- | --- |
| S-000 | e895da0 | 2026-11-17 | Repo initialized on `main`; README states extraction scope and D-28 licence status. |
| S-001 | fa9ece8 | 2026-11-17 | Upstream inspected at `openai/codex@d32c2ba6`; layout chosen (see notes). |
| S-002 | d4b0a22 | 2026-11-17 | Root `AGENTS.md` with layout rationale, dependency rules, workflow; `CLAUDE.md` imports it. |
| S-003 | 2a57fa4 | 2026-11-17 | pnpm workspace, TS 7 strict typecheck, Biome lint/format, Vitest; `pnpm check` green. |
| S-004 | 13baa07 | 2026-11-17 | `docs/components.md` index + README outline; no scaffolding helper (not useful for this layout). |
| S-005 | 50d2833 | 2026-11-17 | `packages/protocol` and `packages/core` skeletons; cross-package `.ts` imports verified under Node type stripping. |
| S-006 | d811269 | 2026-11-17 | `pnpm deps` enforces AGENTS.md dependency rules; tests show illegal imports fail. Rust rule 6 activates at S-081. |
| S-007 | 3d8ca74 | 2026-11-17 | GitHub Actions CI (not run: nothing is pushed) + `pnpm check:commits` + local `commit-msg` hook. |
| S-008 | 28ce443 | 2026-11-17 | ADR template + ADR-0001…0009 for D-04–D-07, D-09–D-10, D-33–D-36. |
| S-010 | 8d16c45 | 2026-11-17 | Protocol primitives: branded IDs, `EpochMs`, `TimeZone`, error envelope with `BlockedReason`, `Result`, `Clock`/`IdGen`. |
| S-011 | 8623892 | 2026-11-17 | 18 entity schemas (§5) with valid/invalid fixtures; INV-05 field-name test. |
| S-012 | 6180ee2 | 2026-11-17 | `pnpm gen` writes entity JSON Schema + Markdown to `docs/generated/`; `gen:check` in `pnpm check` fails on stale output. |
| S-013 | 483c578 | 2026-11-17 | Task state machine, 81-pair table test, single-owner rules. Added implicit transitions (see `task.ts` header). |
| S-014 | 9018325 | 2026-11-17 | Cron + trigger evaluation with DST tests (Paris, New York) and redelivery/batch idempotency. Catch-up after downtime defaults to the latest missed occurrence. |
| S-015 | d2203f1 | 2026-11-17 | Lease rules (all-or-nothing acquire, heartbeat, expiry, release) + `Lease` supporting schema; interleaved-contender test. |
| S-016 | 296be2f | 2026-11-17 | Action lifecycle + canonical-JSON payload hash; INV-03 tests for tool/account/destination/payload changes; in_doubt never re-executes. |
| S-017 | 9735125 | 2026-11-17 | Effect classification + §10.2 policy order; one test per row; INV-02 exhaustive enumeration (1,600 combinations). Policy takes the matched grant as input; matching is S-018. |
| S-018 | f65fa5f | 2026-11-17 | Grant matching with 12 refusal reasons; egress grants also require exact destinations (decision); multi-recipient destinations must all be granted. |
| S-019 | 0a17c4a | 2026-11-17 | Memory ceilings (taint → external_claim; user_stated/observed need matching provenance) and supersession planning; labelled phrasing. |
| S-020 | 9f1cb60 | 2026-11-17 | Skill lifecycle, D-14 gate (3 passing fixtures from distinct runs + confirmation + no failed run), §9.2 run rules, INV-10 repinning only with handoff. |
| S-021 | e352144 | 2026-11-17 | Context assembler: stable-first prefix, budgets enforced per section and in total, fingerprint hashes; default estimator is chars/3 until a tokenizer is wired (M3). |
| S-022 | 7d3b615 | 2026-11-17 | Status derivation (parked learning listed, not headline) and usage/budget accounting with a non-overlapping normalisation convention documented on `UsageRecord`. |
| S-023 | c8a8e79 | 2026-11-17 | Port interfaces in `core/src/ports.ts`; engine boundary schemas in `protocol/src/engine.ts` (schema-first; `EngineSession.answerApproval` added for E3). |
| S-024 | bb20c7a | 2026-11-17 | Rules-based routing. Specialist model ids `gpt-6.1-terra`/`gpt-6.1-sol` are placeholders until S-084/S-085 resolve transport ids; an unavailable configured model blocks (no substitution). |
| S-025 | a0ea33f | 2026-11-17 | Cache plan: per-family continuations, explicit boundaries, opaque keys, rotation bounds (40 turns / 60k tokens default, tunable). Phase 1 complete. |
| S-030 | 1bbcad0 | 2026-11-17 | `packages/runtime` with SQLite connection (WAL), migration runner, home initialiser; ADR-0010 (`node:sqlite`). Package entry may re-export subsystems (dependency rule clarified). |
| S-031 | d0c62bd | 2026-11-17 | Migration 0001 (chums, responsibilities, triggers) and repositories; rows = key columns + validated JSON `data`. |
| S-032 | fc82a2e | 2026-11-17 | Migration 0002 (events, tasks, leases); uniqueness enforced by SQLite; leases verified across two connections. |
| S-033 | bc49b9c | 2026-11-17 | Migration 0003: sessions, foreground pointer, messages and client event stream with gap-free per-Chum sequences (two-connection interleaving test). |
| S-034 | 89341db | 2026-11-17 | Migration 0004: memories + FTS5; one active record enforced by a partial unique index; port gained `markUsed`/`history`. |
| S-035 | 9e3b4ca | 2026-11-17 | Migration 0005: skill versions (immutable read-only dirs; status/statusHistory live in the DB, not in the content hash) and content-addressed artifacts; tamper tests. |
| S-036 | b26192f | 2026-11-17 | Migration 0006: actions, grants, alerts, connector installs, audit log (triggers forbid UPDATE/DELETE). |
| S-037 | dc03222 | 2026-11-17 | Secret stores (keychain via `secret-tool`/`security`, encrypted-file fallback) + redaction registry; INV-05 test scans every byte of a home. Real keychain use is not exercised by default checks (needs an unlocked session keyring). |
| S-038 | 82f5eb9 | 2026-11-17 | `recoverOnOpen` with a SIGKILL child-process crash test; idempotent; live leases survive restart. |
| S-039 | e683cd3 | 2026-11-17 | Migration 0007: routes, interned immutable prefix versions, continuation state (`ContinuationState` schema), usage. Restart test; auth token stays in the secret store. Phase 2 complete. |
| S-040 | 1f7f20d | 2026-11-17 | Engine contract suite as plain code (`runEngineContract`), validated turn runner; tests prove each defect class is detected. |
| S-041 | d83458e | 2026-11-17 | `FakeEngine` in `runtime/src/engine/fake.ts`; passes E1–E6 suite. |
| S-042 | a35f6e6 | 2026-11-17 | `packages/testkit`: `FakeClock` (+ `Timers` port in `runtime/src/util/timers.ts`), `SequentialIds`, `tempDir`, `startScenario` (<1 s). Phase 3 complete. |
| S-050 | 09beacf | 2026-11-17 | Gateway on the official MCP SDK 1.32.2 (loopback, per-session bearer, stateless Streamable HTTP). Tool-surface rules in `core/src/tools.ts`: listing = pinned version ∩ currently permitted (revocations immediate), additions need `refreshCapabilities`. `chum.*` tools are not narrowed by a skill's `neededTools` (decision). `mcpToolInvoker` connects the fake engine to the gateway. |
| S-051 | eaa42c6 | 2026-11-17 | `ActionPipeline` (`runtime/src/gateway/pipeline.ts`): classify → policy → outbox (payload stored as an artifact whose hash is the payload hash) → hold/deny/notify/ask; `approve`/`deny`/`reconsider` for the Client API and recovery. Tests in `testkit/test/gateway-pipeline.test.ts` incl. an MCP end-to-end path. ADR-0011. |
| S-052 | ed40fbc | 2026-11-17 | `chum.*` runtime tools (`gateway/runtime-tools.ts`): artifact get/put, ask_user (message + blocker alert), memory propose (label ceilings) / search, task.update (owner only; cannot succeed with unfinished actions; releases leases). Deps hold no secret store or grant/policy repository; INV-04/05 tests enumerate the surface. Pipeline executor now receives the session. |

The table above records the **TypeScript** implementation, kept on the local branch `ts-daemon-archive`
(`ed40fbc`). The owner then made the daemon Rust (ADR-0012), and those steps are being ported; see below.

## Rust port (ADR-0012)

The port was done on the local branch `rust-port`, reviewed, and fast-forwarded into `main` with the owner's approval.
Early port commits cite their original step IDs and retain INV/SC tests. At the owner's request, remaining
S-015…S-052 implementations share batch commit `3da8d79`; the archived approval-wait hang is corrected
separately in `dbb9e0a` (S-041). Every port row is complete. Final documentation is recorded below.

| Step | Port commit | Rust location | Tests (TS → Rust) | Note |
| --- | --- | --- | --- | --- |
| S-008 | 4938233 | `docs/` | — | Owner decision recorded: ADR-0012 (Rust daemon), ADR-0013 (`rusqlite`); SPEC v0.6, PLAN, AGENTS.md, components index. |
| S-003 | 9f33a76 | workspace, `xtask/` | — | Cargo workspace, pinned 1.99.1, offline fmt/Clippy/test gate; TS tooling and node_modules removed; POSIX bootstrap hook. CI switches at S-007. |
| S-004 | folded into crate commits | crate READMEs | — | Protocol/core introduced at S-005; each later crate follows the component outline. |
| S-005 | 1f311da | `crates/protocol`, `crates/core` | — | Dependency-isolated skeletons, crate READMEs; workspace glob activated. |
| S-006 | 5d2f986 | `xtask` deps | 7 → 10 | Cargo metadata checks normal/dev/build and target dependencies; source scanner strips comments/literals and rejects I/O, ambient time, randomness. Pure crates remain pure in dev dependencies. |
| S-007 | 3a335c5 | CI, `xtask` check-commits, hook | 2 → 3 | Archived commit checker ported; hook and CI use Rust, with explicit locked crate fetch before offline checks. Follow-up fix rejects repeated step IDs. |
| S-010 | 1c9e614 | `crates/protocol` | 9 → 26 + 1 doctest | Port 06ef5ab plus timezone parity fix: typed IDs, safe-integer milliseconds, bundled named zones and Intl fixed offsets, Unicode locales, error/result JSON, dyn-compatible Clock/IdGen. |
| S-011 | 1e22cbd | `crates/protocol` | 39 expanded (5 grouped) → 61 | Complete: port 26e9231, exact INV-05 fix 1463e22, and D-37/ADR-0014 owner-approved malformed-Unicode rejection; concrete types for 18 entities and supporting records, strict JSON/defaults/refinements, UTF-16 limits, safe integers and boundary regressions. |
| S-012 | b11742c | `xtask` schema_docs, `docs/generated` | 2 → 4 (+1 dependency boundary) | Schemars-derived independent schemas for 18 entities + Lease/ContinuationState, deterministic JSON/Markdown, exact safe-integer bounds, actual CLI missing/fresh/stale tests, `gen --check` before fmt/Clippy/tests; no new registry dependency. |
| S-013 | 9c0543a | `crates/core` task | 87 expanded (7 grouped) → 103 | All 81 state pairs separately named + six archived cases and 16 cleanup/timestamp/error/ownership regressions; pure transition effects and INV-09 ownership/handoff, archived errors and ordering; no new dependency. |
| S-014 | 536f78a | `crates/core` cron + trigger | 19 → 38 | Bundled DST-compatible cron, full Temporal future range via 400-year cycles, stable schedule/deadline/manual/event keys, dedupe/filter/batch/glob; all archived assertions plus JS UTF-16/number, calendar and branch regressions. `serde_json` float roundtrip preserves numeric dedupe keys. Port `ceae2e1` plus review fix: direct zero-window batch evaluation returns numeric NaN. |
| S-015 | 3da8d79 | `crates/core lease` | 5 → 7 | Atomic acquisition, heartbeat, expiry and insertion-ordered results; interleaved contenders. |
| S-016 | 3da8d79 | `crates/core canonical + action` | 92 expanded (7 grouped) → 104 | All 81 transition pairs and six approval-binding mutations; exact Node canonical/hash vectors. |
| S-017 | 3da8d79 | `crates/core policy` | 9 → 9 | Six ordered rules; all 2,400 actual archived policy combinations retained. |
| S-018 | 3da8d79 | `crates/core grant` | 19 expanded (6 grouped) → 21 | Exact multi-recipient grants and refusal reasons; bundled DST/far-future/signed local-day SQL bounds. |
| S-019 | 3da8d79 | `crates/core memory` | 8 → 8 | Provenance/taint label ceilings, supersession planning and labelled phrasing. |
| S-020 | 3da8d79 | `crates/core skill` | 10 → 10 | D-14 fixture gate, run restrictions and INV-10 explicit handoff. |
| S-021 | 3da8d79 | `crates/core context` | 8 → 10 | Stable prefixes, budgets and hashes; UTF-16 estimator and scalar-safe truncation. |
| S-022 | 3da8d79 | `crates/core status + budget` | 7 → 8 | Status priority, unavailable/provider/estimated counters, budgets and explicit inference blockers. |
| S-023 | 3da8d79 | `crates/core ports; crates/protocol engine` | 4 → 9 (+1 dependency test) | Synchronous repositories and boxed async ports; strict engine types; standard URL parser (ADR-0015). |
| S-024 | 3da8d79 | `crates/core routing` | 11 → 12 | Luna base, Terra/Sol escalation, no Astra, no unavailable-model substitution. |
| S-025 | 3da8d79 | `crates/core cache_plan` | 6 → 6 | Opaque per-family continuations, measured capabilities and bounded rotation. |
| S-030 | 3da8d79 | `crates/store; crates/util` | 5 → 8 | Bundled rusqlite, private home, verbatim SQL, nested transactions and panic-safe restoration. |
| S-031 | 3da8d79 | `crates/store repos_chum` | 4 → 4 | Validated Chum/responsibility/trigger JSON and cursor persistence. |
| S-032 | 3da8d79 | `crates/store repos_work` | 5 → 5 | Event/task dedupe; all-or-nothing leases across independent connections. |
| S-033 | 3da8d79 | `crates/store repos_conversation` | 4 → 4 | Foreground pointers and gap-free message/event streams under concurrent SQLite writers. |
| S-034 | 3da8d79 | `crates/store repos_memory` | 5 → 5 | One active memory, immutable history, FTS5 ordering/sanitizer/use/deletion. |
| S-035 | 3da8d79 | `crates/store files + repos_content` | 6 → 7 | Immutable read-only skill files, verified content hashes and scoped artifact dedupe. |
| S-036 | 3da8d79 | `crates/store repos_control` | 5 → 6 | Actions/grants/alerts/connectors, immutable outbox identity and append-only audit; signed SQL cutoff. |
| S-037 | 3da8d79 | `crates/store secrets; crates/util redaction` | 3 → 3 + 2 util | AES-256-GCM/scrypt vault, stdin-only keychain values, home byte scan and redaction. |
| S-038 | 3da8d79 | `crates/store recovery` | 2 → 2 (+1 child helper) | Real SIGKILL during a transaction, executing→in_doubt, lease expiry and idempotent recovery. |
| S-039 | 3da8d79 | `crates/store repos_routing` | 1 → 1 | Persistent routes/prefix versions/continuations/usage; clean restart and token exclusion. |
| S-040 | 3da8d79 | `crates/engine turn + contract` | 6 expanded (3 grouped) → 7 | Validated runner, reusable E1–E6 checks and four defective-engine cases. |
| S-041 | dbb9e0a | `crates/engine fake` | 4 → 6 | Scripted tools/approval/usage/failure/waits and buffered early approval answers; separate fix unblocks pending approvals on interrupt/close (E5/INV-07). |
| S-042 | 3da8d79 | `crates/testkit; crates/util Timers` | 4 → 4 | Deterministic ordered timers/IDs and private migrated scenario boot under one second. |
| S-050 | 3da8d79 | `crates/gateway server; crates/core tools; crates/engine MCP client` | 11 + 9 → 12 + 13 | Official rmcp 3.5.1; real dotted-name MCP, token/Host/session controls and capability pinning. |
| S-051 | 3da8d79 | `crates/gateway pipeline; crates/testkit tests` | 25 → 25 | ADR-0011 durable payload outbox, policy, grant/approval alerts, one-shot execution and reconsideration. |
| S-052 | 950198b | `crates/gateway runtime_tools; crates/testkit tests` | 12 → 12 + 3 codec/schema | Six strict chum.* tools with owner/isolation/authority/secret tests and integral-number JSON parsing. |

Commit-check correction (S-007): the archived checker counted distinct IDs, allowing the same step twice. A separate fix counts occurrences and preserves ASCII digit matching.

Review fix (S-051, `9f53878`): on a multi-threaded runtime, concurrent `approve`/`reconsider` calls could
each read an action and each execute it (four racing approvals made four connector calls; the
single-threaded archive could not interleave there). `ActionRepository::update` now takes the expected
prior state and fails with `Conflict` unless the stored action is still in it (checked in one write
transaction; the action graph is acyclic). A caller that loses the race reports the current action
instead of acting. Four new INV-08 tests (one store, three multi-threaded pipeline races) fail without the check.

## Done after the port
| Step | Commit | Date | Note |
| --- | --- | --- | --- |
| S-053a | 73d14a9 | 2026-11-17 | Taint groundwork (ADR-0016): `ArtifactProvenance.tainted` (required; first writer's provenance stands on dedupe), `OutputTrust` + optional `ToolDescriptor.outputTrust` (undeclared = untrusted, part of tool identity), `SessionRepository::mark_tainted` (atomic) and sticky `update`. SPEC §5, §10.5, §11.3, §11.5 edited. |
| S-053 | 5696b3e | 2026-11-17 | `TaintTracker` in `gateway`. Every result reaches the session through `deliver`, which marks undeclared/untrusted connector output (error text included) in the store first and withholds the content if that fails. Approval results reach a waiting call with their origin. `chum.artifact.get` marks readers of tainted artifacts. Grants, cards and memory ceilings read the stored taint; `PipelineControl::session_tainted` removed. Seven tests in `testkit/tests/taint.rs` (SC-07 at unit level), each mechanism checked by mutation. |

| S-054a | 3526b26 | 2026-11-17 | Connector groundwork (ADR-0017): `ConnectorManifest` and validated `SemVer`/`VersionRange`/name types in `protocol`, published as a supporting schema; `ConnectorInstall.config` (non-secret values, required); connector lifecycle table and removal effects in `core`; `GrantRepository::revoke_namespace`; secret references may contain `_`. SPEC §5, §11.3, §11.6 edited. |
| S-054 | cf1e94a | 2026-11-17 | `crates/connector-host`: `validate_manifest` reports pointer-located errors (first shape error, then every rule across fields, package files and the runtime range); `scan_package`/`copy_package` hash and install read-only packages; `ConnectorHost` applies install, validate, configure, enable, disable, degrade, recover and remove, each in a transaction and audited. Secret configuration is one secret store entry. Removal disables, deletes credentials, then records `removed` and revokes grants in one transaction, then deletes files. 12 validator tests, 6 lifecycle tests in `testkit/tests/connector_host.rs` (INV-05 byte scan); key mechanisms checked by mutation. |
| S-055a | 8909b8b | 2026-11-17 | MCP groundwork (ADR-0018): MCP 2026-07-28 verified as current and pinned with handshake fallback, `rmcp` 3.5.1 client in `Auto` mode, stdio over a runtime-spawned process, cleared launch environment with configuration as environment variables. `ConnectorInstall.toolEffects` (user classifications) and a namespace rule for enabled and classified tools. SPEC §5, §10.1, §11.4 edited. |
| S-055 | c406639 | 2026-11-17 | Standard MCP client and supervision in `connector-host` (ADR-0018): `connect` (rmcp 3.5.1 `Auto`, 2026-07-28 with handshake fallback, runtime-spawned stdio and Streamable HTTP), `launch_plan` (cleared environment, configuration as variables, bearer from the stored credential), `ConnectorRuntime` (enable/disable/remove/boot, degrade and backoff restart, gateway `tools()` and `client()`), runtime-side configuration (`install_server`, `classify_tool`, `set_auth_token`). testkit's `plain-mcp-server` uses only the official SDK; `tests/connector_mcp.rs` calls it through the real gateway endpoint: unclassified tools wait for approval as `external.irreversible`, output taints, only its own secret reaches its environment. Mechanisms checked by mutation. |
| S-056a | ddafc5b | 2026-11-17 | Event groundwork (ADR-0019): `ConnectorEvent`, `ConnectorEventBatch` and `PollResult` in `protocol` (published schemas); `normalize_connector_event`, `plan_event_task`, `join_event_task`, `EventTaskInput` (`untrusted: true`, `notBefore`) and the `EventSink` port in `core`; new `crates/services` with `EventRouter` (dedupe, filter, batch, create in one transaction; payloads as tainted artifacts). SPEC §5, §6.2, §11.2 edited. 8 router tests in `testkit/tests/event_router.rs`. |
| S-056 | 10ea3e6 | 2026-11-17 | Event intake in `connector-host` (ADR-0019): `EventIntake` loopback emit endpoint (`POST /events`, per-connection bearer token, Host check, 1 MiB, whole-batch validation), credentials passed to stdio event sources as `OPENCHUMS_EVENTS_URL`/`_TOKEN` and revoked with the connection; `pollTool` polling on connect and every interval (5 min default, 1 min floor) with in-memory cursor; `openchums_` config keys reserved, HTTP event sources must poll. `testkit` `event-mcp-server` and `tests/connector_events.rs` (7): emitted and polled redelivery yield one task. Mechanisms checked by mutation. |
| S-057a | f8addd5 | 2026-11-17 | Trust groundwork (ADR-0020): `core::connector_update_changes` lists scope added, effect raised/lowered, output newly trusted, auth/launch changed, tools added/removed, with `escalates()` and `describe()`. SPEC §11.5 edited. Five core tests. |
| S-057 | 6d8aa89 | 2026-11-17 | Trust and updates in `connector-host` (ADR-0020): `enable_with` refuses `untrusted` without a client's `allow_untrusted` (audited); `plan_update`/`update` need an `UpdateDecision` bound to the new package hash from a client, refusing otherwise with the change list in message and details; configuration/tools/classifications re-planned; `ConnectorRuntime::update` checks the decision before stopping and restarts; a launch whose package no longer matches its hash is degraded without retry. `tests/connector_trust.rs` (6); 11 mechanisms checked by mutation. |
| S-058 | a291c4c | 2026-11-17 | `testkit::FakeConnector`: records calls on arrival; `FakeOutcome` succeed/refuse/lost/lost-after-effect, scripted outcomes, reply text, delay, pause/resume; truthful or unknown `reconcile` from recorded effects. Replaces the test-only recording connector in `tests/common`. Used by `crates/gateway/tests/fake_connector.rs` (5 tests; testkit is a gateway dev-dependency). Mechanisms checked by mutation. |
| S-059a | a0452d2 | 2026-11-17 | Staging groundwork (ADR-0021): the gateway stores every embedded resource blob in a connector result as an artifact of the session's Chum (tainted if the output is untrusted or the session is), replaces it with a reference and lists it in `structuredContent.staged`; an unstorable blob withholds the result. `FakeConnector::set_result`. SPEC §7.4 edited. Three gateway tests. |
| S-059 | 42ec7d5 | 2026-11-17 | `connectors/files` (`openchums-connector-files`, official SDK only, ADR-0021): `list`/`read`/`stage` (`read`, untrusted output; stage returns an embedded resource the gateway stages), `create` (`external.reversible`, exclusive hard-link, never overwrites) and `overwrite` (`external.irreversible`, atomic rename, regular files only); paths absolute, no `.`/`..`, inside granted `FOLDERS` after symlink resolution. Package manifest in `connectors/files/package/`. 8 connector tests (filesystem, manifest, real MCP stdio) + 2 in `testkit/tests/files_connector.rs` through the pipeline. Mechanisms checked by mutation. |
| S-060a | 9631c0d | 2026-11-17 | Daemon groundwork: the `Repositories` bundle and `repositories()` move from testkit into `store` (testkit re-exports them); `ConnectorRuntime::shutdown()` stops connections, polls, retries and emit tokens without touching records. One new connector-host test, checked by mutation. |
| S-060 | fdd7ebb | 2026-11-17 | `crates/daemon` (`openchumsd`): strict `config.toml` (`toml` 0.9.12), redacted JSON-line logging, home lock, migrate + recover on open, secret store selection, connector host/runtime/event intake/pipeline/gateway composition, builtin `files` install, graceful SIGTERM/SIGINT shutdown. `tests/openchumsd.rs` (5) starts and stops the binary against temp homes. Mutation: home lock, log value redaction, strict config, builtin install and config-before-store each fail a named test; the passphrase redaction registration survived and is covered by a test added in S-061. |
| S-061 | (this) | 2026-11-17 | `services::Scheduler` (ADR-0022): a cursor per schedule/deadline trigger, moved in the same transaction as the `queued` tasks of `(cursor, now]`; first sight starts now; only the latest missed occurrence after downtime; wakes at the next fire and every 60 s; `core::plan_fire_task` keys tasks by trigger and occurrence. The daemon starts it after the connectors boot, logs `scheduler.tasks_created`, and stops it first. `testkit/tests/scheduler.rs` (8, incl. `inv_15_inv_08_fake_clock_fires_a_schedule_exactly_once`), `daemon/tests/daemon.rs` (2, incl. the S-060 passphrase redaction), 3 core tests. 11 mechanisms checked by mutation. SPEC §6.2 edited. |

## Blocked
| Step | Since | Reason and evidence | Unblocked by |
| --- | --- | --- | --- |

## Decisions made along the way
| ADR | Step | One-line summary |
| --- | --- | --- |
| 0001–0009 | S-008 | Records of settled owner decisions and retained defaults (see `docs/adr/README.md`). |
| 0010 | S-030 | SQLite driver is the built-in `node:sqlite` (no native addon). |
| 0011 | S-051 | Gateway pipeline: outbox payload artifact, non-blocking approval, external actions need a task. |
| 0012 | S-008 | Owner decision: the daemon and all OpenChums code are Rust; harness stays a separate workspace. Supersedes 0005. |
| 0013 | S-030 | SQLite driver is `rusqlite` (bundled). Supersedes 0010. |
| 0014 | S-011 | D-37 (owner): reject malformed Unicode at JSON boundaries without replacement/repair; closes the lone-surrogate compatibility question as an approved exception. |
| 0015 | S-023 | Permit pure `url` parsing in protocol for archived WHATWG engine-endpoint validation; core's allowlist remains unchanged. |
| 0016 | S-053a | Taint tracking: connector output untrusted unless declared, recorded before delivery, sticky, carried by artifacts. |
| 0017 | S-054a | Connector manifest format (camelCase JSON, published schema, pointer-located errors) and install lifecycle (transitions, configuration storage, removal order). |
| 0018 | S-055a | MCP 2026-07-28 pinned with handshake fallback, `rmcp` 3.5.1, launch environment, supervision backoff, runtime-side configuration of unmanifested servers. |
| 0019 | S-056a | Connector events: loopback emit endpoint with per-connection token, polled `read` tool with cursor, manifest dedupe key as identity, one-transaction router, tainted payload artifacts, untrusted event tasks. |
| 0020 | S-057a | Trust tiers: launch rechecks the pinned hash; enabling `untrusted` needs an explicit user flag; every update needs a decision bound to the new package hash, listing escalations (lowered effects included). |
| 0021 | S-059a | Files connector: `create` (exclusive, reversible) and `overwrite` (atomic, irreversible); granted folders after symlink resolution; gateway stages embedded resource blobs as Chum artifacts with taint. |
| 0022 | S-061 | Scheduler: cursor per trigger moved with its tasks in one transaction; no backfill on first sight; only the latest missed occurrence after downtime; wake at the next fire and every 60 s. |

## Notes for the next session
- **Rust port complete through S-052; S-053 (taint), S-054 (connector manifests and lifecycle), S-055 (standard MCP client, supervision), S-056 (event ingestion), S-057 (trust, updates), S-058 (fake connector), S-059 (files connector), S-060 (daemon) and S-061 (scheduler) done. Next: S-062**, then S-063…S-065 for M1.
- Scheduler (ADR-0022) obligations: S-063 holds back tasks of paused Chums (the scheduler and event router still create them) and resolves a trigger's `skill` into the task's pin; scheduled task input is `ScheduledTaskInput{triggerId, fireAt}`.
- Trust (ADR-0020) and files (ADR-0021) obligations: S-060 installs shipped connectors (`connectors/files/package`) as `builtin` with its own executable directory in the connectors' `PATH`; S-074's Client API accepts only `pinned` or `untrusted` from clients and passes `allow_untrusted` and `UpdateDecision` through from the user.
- Event ingestion (ADR-0019) obligations: S-060 starts `EventIntake` with a `services::EventRouter` sink and passes it as `ConnectorRuntimeDeps.events`; S-061/S-062 start sessions of tasks whose input has `untrusted: true` (`task_has_untrusted_input`) tainted; S-063 does not start a batched task before `EventTaskInput.not_before`. Model triage (`triage: model`) is routed like `none` until implemented. No daemon composition root, connector host, harness or client has been implemented early.
- Connector host (ADR-0017, ADR-0018) obligations for later steps (S-056 and S-057 done): S-060 composes `ConnectorHost` with `home.connectors` and the daemon version, re-validates `installed` records at boot, and composes `ConnectorRuntime` (the daemon's `PATH`, system timers) whose `tools()` feeds the gateway's permitted list and whose `client()` is the pipeline executor; Client API connector methods go through `ConnectorRuntime` so enabling starts the connection. Still open from ADR-0018: MCP tool names that are not lowercase identifiers, `list_changed`, a reconcile interface (M7), SIGTERM before kill.
- Owner requested completion in one efficient run with parallel implementation and external Opus 5.5 review afterward. `3da8d79` groups the remaining implementation steps; `dbb9e0a` separately fixes FakeEngine interrupt/close while waiting for approval. This replaces individual step commits and repeated reviewer rounds for this batch only. The owner confirmed this batching and the D-37 decision at review (2026-11-17).
- Final `cargo xtask check`: **585 tests + 1 compile-fail doctest** (581 at the port, +4 from the S-051 review fix), no failures/ignored tests; dependencies, generated schemas, format and all-target Clippy pass offline. `cargo xtask check-commits 4938233..HEAD` passes. All 455 expanded archived cases are mapped to retained Rust assertions; the seven SQL bodies are unchanged. The port table above maps each step to its commit, Rust location and test counts; exact dependency pins are in `Cargo.toml`, and deviations are listed under the compatibility notes below.
- Key pins: `rusqlite` **0.41.1** with bundled SQLite/FTS5 (ADR-0013); `rmcp` **3.5.1**, the published version matching upstream `d32c2ba608b18f82c92cb266ab51060d4059212c` / rmcp revision `98a54789b80110ad210495c4ad845c89e1980471`; `tokio` **1.54.1**, `axum` **0.8.9**, `reqwest` **0.13.2**, `url` **2.5.8**. SDK source and loopback tests verify `legacy_session_mode(false)`, `json_response(true)`, dotted names and standard streamable HTTP. The formal MCP ADR remains S-055. Every one of 214 locked registry releases satisfies the seven-day cutoff, including transitive pins.
- CI installs the toolchain with the runner's own rustup (`rustup toolchain install` reads the channel and components from `rust-toolchain.toml`), so the version has one source and no third-party toolchain action is used.
- Repo ports are synchronous `Result` APIs; nested database transactions join the outer transaction through a scoped thread-local connection, with rollback and connection restoration on errors/panic. Async engine/connector/notifier ports use boxed futures. Testkit may compose subsystem crates; production subsystems remain independent. Its integration tests exercise the real store and gateway with a recording external connector.
- `ActionPipeline` exposes `handle`, `approve`, `deny`, `reconsider`; executor selection receives namespace and session. Outbox artifacts hash to the approval payload hash. `in_doubt` actions never re-execute. Action writes are compare-and-set on the prior state, so racing callers execute an action at most once. `RuntimeToolsDeps` exposes no secret/grant/policy repository. Session taint is tracked in the store (ADR-0016): the pipeline marks before delivering untrusted output, and `TaintTracker` is shared with the runtime tools. Later steps must apply the rules recorded there: sessions created for untrusted input start tainted (S-056/S-061/S-062), rotated sessions inherit taint (S-062), ingested untrusted payload artifacts are tainted (S-056), output trust comes from manifests and its escalation needs a user decision (S-054/S-057), and the `chum` namespace stays reserved for runtime tools (S-054).
- `local_day_start` returns a signed SQL cutoff (midnight can precede epoch zero); stored/wire `EpochMs` remains nonnegative. Bundled zones and exact Gregorian cycles retain far-future calendar behavior. `TimeZone::to_jiff()` also accepts fixed offsets. Canonical JSON uses UTF-16 key ordering and JS number formatting; `serde_json` enables `float_roundtrip`. The reusable finite-number formatter is `trigger::js_number_string`.
- Compatibility notes: D-37 malformed-Unicode rejection remains approved; truncation keeps valid Unicode scalars and can retain one fewer UTF-16 unit at a split surrogate boundary. Vault format changed as expressly allowed by the rewrite brief; values remain AES-256-GCM/scrypt encrypted. Native typed APIs cannot carry JS undefined/exotic/non-finite values. Transport/file errors use content-free/redacted Rust diagnostics. The archived custom context-total limitation (only changing sections shrink) remains; defaults pass. No live model, entitlement, cache-hit or OS sandbox claim is made.
- Config specialist IDs `gpt-6.1-terra`/`gpt-6.1-sol` remain archived placeholders until S-084/S-085 resolve transport IDs; unavailable configured models block rather than substitute. Live inference remains opt-in and is absent from the default gate. Never Astra or API-key billing fallback.
- TypeScript behavioral reference remains on protected local `ts-daemon-archive` at `ed40fbc1506ab1c95ff7ba286519c8ca7d764034`; its detached reference worktree was removed after verification. `main` stays at that same commit. Nothing was pushed, published, merged or installed at system level.
