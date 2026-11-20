# OpenChums — Implementation Plan

Version 0.5 · 2026-11-17 · Aligned with SPEC v0.5.
For: an autonomous coding agent working in this repository.
Contract: `SPEC.md` (v0.5); its canonical location is recorded in `AGENTS.md` when implementation begins. This plan says **in what order** to build it and **how to work**. The spec says **what** must be true.

This is a documentation-only revision. Repository structure is delegated to the implementing agent under D-36; this revision creates no project scaffold or `AGENTS.md`. Do not start bootstrap, fork extraction or implementation until the owner asks to begin. The future steps below preserve the decided direction: a harness-only Codex source fork, standard MCP, ChatGPT-subscription OpenAI inference, configurable `gpt-luna-6` with Terra/Sol escalation and no Astra, and measured OpenAI-tuned caching. D-04/D-05 are owner decisions, not pending approvals.

Neither document is final. When you find the spec wrong, incomplete or contradicted by reality, §1.5 tells you what to do. Do not build on a spec defect silently.

---

## 1. How to work

### 1.1 The loop

Every session, in this order. During initial bootstrap, before `AGENTS.md` and the progress log exist, start with this plan and the spec, then create those records through S-001/S-002:

1. Read `AGENTS.md`.
2. Read the progress log. It names the next step and anything blocked.
3. Read that step below, the spec sections it cites, and the relevant component documentation.
4. Do the step. Nothing more.
5. Run `cargo xtask check`. It must pass.
6. Update the progress log and commit, together, as one commit.
7. Take the next step, or stop with a clean working tree.

### 1.2 Steps are atomic

- **One step, one commit.** A step is small enough to review in one sitting and leaves the repository green.
- If a step turns out to need groundwork in another component, do the groundwork as its own commit first, give it a sub-ID (`S-041a`), and record it in the progress log.
- If a step is too big, split it the same way. Never merge two steps into one commit.
- Never commit with `cargo xtask check` failing. Never make it pass by weakening, skipping or deleting a test.

### 1.3 Commit format

```
<type>(<scope>): <summary> [S-nnn]

<why, in one or two sentences; spec IDs touched: INV-03, SC-05>
```

`type` is one of `feat`, `fix`, `test`, `docs`, `chore`, `refactor`. `scope` names the component or area being changed. Every commit cites exactly one step ID.

### 1.4 Definition of done, for every step

- The "Done when" condition holds and is checked by an automated test or script, not by inspection.
- Tests that cover an invariant or scenario name it: `it("INV-03: approval is void when the payload changes")`.
- Public surface changes are reflected in the relevant component documentation.
- No new dependency without a one-line justification in the commit body.
- The progress log is updated in the same commit.

### 1.5 When the spec and reality disagree

| Situation | Action |
| --- | --- |
| The spec is silent on a detail | Decide, record a short ADR in the ADR location recorded in `AGENTS.md`, continue. |
| The spec is wrong about something marked `[DEFAULT]` | Write the ADR, edit the spec in the same commit, continue. |
| Reality contradicts an invariant or an `[OWNER]` decision | Stop that step. Record it under **Blocked** in the progress log with evidence. Move to the next step that does not depend on it. |
| A step is marked 🔒 (needs the owner) and no input is available | Implement its stated fallback if it has one. Otherwise record it as blocked and move on. |

### 1.6 Constraints that hold for the whole project

- Default checks never use the network, real credentials or real personal data. Fixtures are synthetic (spec D-22). Explicit live verification is separate, opt-in and uses synthetic inputs with the owner's test account.
- The fake engine is the default in tests. Live inference runs only when `OPENCHUMS_LIVE_ENGINE=1`; a live build uses the extracted harness, never the installed `codex` CLI or upstream App Server.
- Retain only required Codex harness code and dependencies; preserve pinned provenance and upstream licence/notices. Root checks include every Rust workspace (daemon and harness) and their internal IPC contract.
- OpenAI is the initial provider and ChatGPT sign-in the initial authentication method. Discover eligible model IDs, efforts and cache features on that path; never assume API-key behavior or silently fall back to API billing.
- Keep the base continuation reusable across bounded Terra/Sol work. No Astra, cross-model cache-hit assumption, speculative warm-up calls or claim of subscription savings without evidence.
- Use standard MCP/official SDKs. OpenChums connector metadata and helpers must not require a server or protocol fork.
- Time, randomness and IDs are injected (`Clock`, `IdGen`). No `Date.now()` or `Math.random()` in domain code.
- Schema first: add or change the shared schema, then the code that uses it.
- Enforcement is code, never prompt text. If a rule is only stated in instructions to the model, it is not implemented.

---

## 2. Repository structure — chosen by the implementing agent `[OWNER]` (D-36)

There is no prescribed source tree, package list, crate arrangement or documentation directory. The agent that begins implementation chooses the layout after inspecting the pinned Codex harness and its dependencies. It MUST record the actual structure and the reasons for its main choices in root `AGENTS.md` before creating application scaffolding, then keep that map current as implementation proceeds. Routine layout decisions need no further owner approval.

The agent chooses where source, retained upstream code, bridge code, tests, connectors, skills, generated files and documentation belong; whether components need separate packages and workspaces; and where progress, ADRs and upstream provenance are recorded. Do not pre-create empty packages to match a speculative diagram. Keep one canonical copy of each spec/plan and record their locations in `AGENTS.md`; moving these documents is optional.

Names such as `protocol`, `core`, `store`, `engine-codex` and `connector-host` in the steps below identify logical responsibilities, not mandatory folders, packages or crate names. Map them to actual code locations in `AGENTS.md`. The same applies to script and record names: choose useful locations and document the working commands.

### Boundaries the chosen layout must preserve

- Domain decisions and state machines remain testable without provider/network or persistence I/O. Wire concrete implementations at the runtime composition boundary.
- Shared Rust types define OpenChums data and the validated bridge contract. Business logic does not depend on Rust implementation internals.
- The fork includes only required Codex harness/support code. The bridge cannot depend on excluded upstream CLI/TUI, GUI or App Server surfaces. Preserve upstream provenance, licences and notices at the chosen locations.
- The gateway remains the only model-directed external action path. Connectors and clients can be added without modifying core runtime implementation (INV-01, INV-13).
- Offline tests use the fake engine by default. Checks cover the actual Rust code (daemon and harness workspaces), the bridge contract, generated documentation and meaningful dependency boundaries.

The agent defines concrete import/dependency rules for its chosen structure, documents them in `AGENTS.md` and enforces them at S-006. Architectural responsibilities remain required; they do not imply one package per component.

---

## 3. Steps

Legend: 🔒 needs owner input. **M-n** marks a spec milestone. "Spec" lists the sections to read first.

### Phase 0 — Repository bootstrap

| ID | Step | Done when | Spec |
| --- | --- | --- | --- |
| S-000 | Initialize the OpenChums repository as the destination for the harness-only source fork. Add `.gitignore`, `.editorconfig`, `README.md` stub and a notice that OpenChums-authored licensing awaits D-28. Do not label imported upstream code as unlicensed. | First commit exists on `main`; README states the extraction scope. Upstream source import/provenance happens in S-080/S-081. | §4.3, §18 |
| S-001 | Inspect the upstream harness/dependency shape and choose an initial repository layout under §2. Create the progress log from Appendix B at a chosen location. Keep the reviewed spec/plan canonical; relocation is optional. | Initial structure rationale and documentation/progress locations are ready to record in S-002; no speculative application scaffolding yet. Later extraction findings may refine the layout. | §4.2, D-36 |
| S-002 | Write root `AGENTS.md` using Appendix A's requirements and the agent's S-001 choices, preserving machine/owner rules. | The structure rationale, actual document locations, logical-component mapping and initial dependency rules are recorded; subsequent paths/commands are added as introduced. A fresh agent can locate the contract and next step. | D-36 |
| S-003 | Configure the root Cargo workspace on a pinned Rust toolchain with formatting, Clippy, tests and the root `cargo xtask check` for the chosen layout. Choose the harness location; S-081 activates its build/tests after extraction. | Initial checks pass and the chosen commands/locations are recorded in `AGENTS.md`. Once harness sources exist, root checks cannot silently omit them. | §4.6, D-36 |
| S-004 | Establish component documentation using Appendix C where useful. Add a scaffolding helper only if the chosen structure benefits from it. | Initial component documentation describes actual responsibilities/interfaces; any helper creates code that passes checks. No mandatory package-per-component generator. | §2 |
| S-005 | Create only the initial modules and test support required by the next implementation steps in the chosen structure. Extend the `AGENTS.md` map as each is introduced. | A minimal starting skeleton passes checks; no requirement to pre-create every logical component or match a fixed tree. | §4.2, D-36 |
| S-006 | Enforce the concrete dependency rules recorded in `AGENTS.md`, using checks appropriate to the chosen module/package/crate boundaries; wire them into `cargo xtask check`. | A deliberately illegal dependency fails the check, with a test demonstrating the intended boundary. | §2, INV-13 |
| S-007 | CI workflow running `cargo xtask check` on push, and a commit-message check requiring a step ID. | CI config is present and its commands pass locally. | — |
| S-008 | ADR template and records for D-04–D-07, D-09–D-10 and D-33–D-36. Mark owner decisions as settled; record reversible implementation details separately. | Records cover the fork-only scope, standard MCP, Rust stack (owner decision, ADR-0012), subscription auth, model routing, caching and agent-chosen structure; no obsolete App Server/no-fork recommendation. | §18 |

### Phase 1 — Protocol and domain logic (pure, no I/O)

| ID | Step | Done when | Spec |
| --- | --- | --- | --- |
| S-010 | `protocol`: primitives — typed IDs, timestamps, error envelope, `Result`, `Clock` and `IdGen` interfaces. | Unit tests pass. | §4.6 |
| S-011 | `protocol`: entity schemas for every row of the data model. | Each schema has a valid and an invalid fixture test. | §5 |
| S-012 | `protocol`: doc generation (`cargo xtask gen`) from schemas into the generated-documentation location recorded in `AGENTS.md`; check fails if generated output is stale. | Stale output fails `cargo xtask check`. | §4.6 |
| S-013 | `core`: task state machine. | Table-driven tests cover every legal transition and reject every illegal one. | §6.1 |
| S-014 | `core`: trigger evaluation — schedules in the Chum's timezone, dedupe keys, batch windows, idempotency key derivation. | Tests with a fake clock cover daylight-saving changes and redelivery. | §6.2, INV-08 |
| S-015 | `core`: lease manager — acquire, heartbeat, expire, release. | Concurrent acquisition tests pass. | §6.3, INV-09 |
| S-016 | `core`: action state machine and payload hashing. | INV-03 test: any payload change produces a different hash and voids approval. | §10.4, §10.6 |
| S-017 | `core`: effect classification and policy evaluation, including grants, skill status and taint. | One table-driven test per row of the policy order in §10.2; INV-02 test proves no path yields silent external execution. | §10.1–§10.5 |
| S-018 | `core`: grant matching — constraints, expiry, daily limit, `allow_tainted`. | Tests for exact-destination matching and every refusal reason. | §10.3 |
| S-019 | `core`: memory rules — supersession by `subject_key`, epistemic label ceilings. | INV-11 tests pass. | §8 |
| S-020 | `core`: skill lifecycle — status transitions, readiness gate, version pinning. | Tests for D-14 gate and INV-10. | §9.2 |
| S-021 | `core`: context assembler with per-section budgets, stable-first deterministic serialization, prefix versions and a pluggable token estimator. | Packet never exceeds budget; fixed inputs yield identical prefixes; changing task inputs does not rewrite stable sections. | §7.4, §7.6, INV-06, INV-17 |
| S-022 | `core`: status derivation and budget accounting across all model roles/categories, distinguishing local exhaustion from subscription/auth/model blockers. | Headline priority and cross-model budget tests pass; overlapping token fields are not double-counted. | §12.3, §15.2 |
| S-023 | `core`: port interfaces the outer implementations will satisfy (repositories, engine, connector calls, notifier). | Compiles; documented with the relevant component. | §4.2 |
| S-024 | `core`: rules-based model/effort routing with configurable Luna base, Terra/Sol roles, escalation reasons, capability checks and return to base. | Routine and hard-task fixtures select the intended routes; no route or fallback selects Astra or bypasses a budget. | §7.5, INV-18 |
| S-025 | `core`: per-model continuation/cache plan, opaque identifiers, configuration boundaries and rotation rules. | Same-model related turns preserve the prefix; model switches use separate continuations; unsupported effort/cache changes create explicit boundaries. | §7.6, INV-17 |

### Phase 2 — Store

| ID | Step | Done when | Spec |
| --- | --- | --- | --- |
| S-030 | `store`: SQLite connection (WAL), migration runner, home-directory initialiser. Choose the driver and record it in an ADR. | A fresh home is created and migrated in a temp directory. | §4.5 |
| S-031 | Migration 0001 and repositories for Chum, Responsibility, Trigger. | Round-trip tests pass. | §5 |
| S-032 | Repositories for Event (unique on source + external id), Task (unique on idempotency key), leases. | Duplicate inserts are rejected at the database level. | §5, INV-08 |
| S-033 | Repositories for Session and Message with per-Chum sequence numbers; event log for the client stream. | Sequence is gap-free and monotonic under concurrent writes. | §12.2, INV-07 |
| S-034 | Memory repository with full-text search and the one-active-record constraint. | Search is deterministic; the constraint is enforced by the database. | §8.2 |
| S-035 | Skill store (immutable, content-hashed versions on disk) and artifact store (content-addressed) with provenance. | Rewriting an existing version fails; hashes verify on read. | §9.1 |
| S-036 | Repositories for Action, Grant, Alert, ConnectorInstall; append-only audit log. | Audit rows cannot be updated or deleted through the repository. | §5, §10 |
| S-037 | Secret store interface with an OS-keychain implementation and an encrypted-file fallback. | INV-05 test: secrets never appear in the database file or in logs. | §4.5, INV-05 |
| S-038 | Recovery primitives: on open, actions in `executing` become `in_doubt`; expired leases are released. | Crash-simulation test passes. | §10.6 |
| S-039 | Persist model routes, prefix versions, disposable continuation refs and usage/metric availability. Keep auth in the secret store. | Restart preserves routing/accounting without requiring a live provider cache or storing secrets in rows. | §5, §7.6, §15.2 |

### Phase 3 — Engine boundary

| ID | Step | Done when | Spec |
| --- | --- | --- | --- |
| S-040 | `engine`: `AgentEngine`, events and a contract suite for E1–E6, including model/effort selection, capability discovery and optional cache/usage metrics. Define validated bridge messages in `protocol`. | The fake and fork bridge can run the same suite; unavailable metrics are not interpreted as zero. Real OS/auth/cache enforcement has separate live/build checks. | §4.3 |
| S-041 | `engine-fake`: scripted engine driven by a script of turns and tool calls. | Passes the contract suite. | §4.3 |
| S-042 | `testkit`: fake clock, temp home, deterministic IDs, and a scenario harness that boots a whole runtime in-process. | A trivial scenario runs in under a second. | §16 |

### Phase 4 — Gateway and connector host

| ID | Step | Done when | Spec |
| --- | --- | --- | --- |
| S-050 | `gateway`: standard MCP endpoint on loopback with a session-scoped token; filtered, deterministically ordered schemas pinned to a capability version. | A session sees only its permitted tools; revoked permissions/tokens fail immediately despite an older cached policy summary; new tools require a version update. | §4.4, §7.6 |
| S-051 | `gateway`: action pipeline — classify, evaluate policy, raise alert, wait for approval or proceed, execute with idempotency key, record. | Tests for `ask`, `notify`, `deny` and hold paths. | §10, INV-01, INV-02 |
| S-051a | Revalidate external action authority when the outbox claims execution. | Pauses, changed scope or deny rules, and revoked grants prevent dispatch. Concurrent approval still dispatches once. | §10.2–§10.6, INV-01–INV-04, INV-08 |
| S-052 | `gateway`: runtime tools in the `chum.` namespace. No tool can approve, grant or read a secret. | INV-04 and INV-05 tests enumerate the tool list and assert the absence. | §4.4 |
| S-053 | `gateway`: taint tracking and its effect on grants and memory labels. | SC-07 logic passes at unit level. | §10.5 |
| S-054 | `connector-host`: manifest validation and install lifecycle state machine. | Invalid manifests are rejected with precise errors. | §11.3, §11.6 |
| S-055 | `connector-host`: process supervision, standard MCP client/discovery; unmanifested servers default to `external.irreversible`. Pin a published protocol revision and compatible official SDKs/transports after verification; record negotiation/support in an ADR. | An ordinary official-SDK server with no OpenChums code is callable through the gateway, with runtime-side auth/policy configuration. No MCP fork/private handshake. | §11.4, §10.1 |
| S-056 | `connector-host`: event ingestion — the emit endpoint and scheduled polling — feeding the trigger pipeline. | Duplicate events yield one task. | §11.2, §6.2 |
| S-057 | `connector-host`: trust tiers, hash pinning, and the escalation check on update. | An update that adds a scope or raises an effect class requires a decision. | §11.5 |
| S-058 | `testkit`: fake connector that records calls and can simulate failure, slowness and unknown outcomes. | Used by at least one test in `gateway`. | §16 |
| S-059 | Files connector, at the chosen source location: read from user-granted folders (`read`), stage into the workspace, write out (`external.*`). | Overwrite is classified irreversible; new-file write reversible. | §10.1 |

### Phase 5 — Runtime walking skeleton → **M1**

| ID | Step | Done when | Spec |
| --- | --- | --- | --- |
| S-060 | `runtime`: daemon entry point, config loading, structured logging with redaction, graceful shutdown. | `openchumsd` starts and stops cleanly against a temp home. | §4.2, §15.3 |
| S-061 | Scheduler and event router producing tasks. | Fake-clock test fires a schedule exactly once. | §6.2, INV-15 |
| S-062 | Session manager: create, rotate with handoff note, park, close, archive. | Rotation preserves task progress across engine sessions. | §7, INV-07 |
| S-063 | Coordinator: task execution loop with concurrency limits, leases and budgets. | Two tasks contending for a lease run in sequence. | §6, §15.2 |
| S-064 | Restart recovery wired end to end. | Killing the process mid-task and restarting loses nothing. | §15.1 |
| S-065 | Scenarios SC-01, SC-02, SC-03. | All three pass. **M1.** | §16 |

### Phase 6 — Client API and CLI → **M2**

| ID | Step | Done when | Spec |
| --- | --- | --- | --- |
| S-070 | `client-api`: WebSocket JSON-RPC server, client pairing tokens, resumable per-Chum event stream. | A client reconnecting with a sequence number receives exactly the missed events. | §12.1, §12.2 |
| S-071 | Methods: `runtime.*`, `chum.*`, `task.*`, `activity.*`. | Contract tests against the schemas. | §12.2 |
| S-072 | Methods: `conversation.*` with foreground routing, store-answered status queries, park and resume. | A topic change during learning parks the session and resuming restores it. | §7.3 |
| S-073 | Methods: `action.*`, `grant.*`, alerts. Grants can only originate here. | INV-04 test: no other code path creates a grant. | §10.3 |
| S-074 | Methods: `skill.*`, `memory.*`, `connector.*`. | Contract tests pass. | §12.2 |
| S-075 | `client-sdk`: typed client generated from `protocol`. | Used by the scenario harness. | — |
| S-076 | `cli`: `init`, `start`, `status`, `chat`, `tasks`, `approve`, `grants`, `connectors`, `skills`, `usage`, `doctor`. | Each command has a test against an in-process runtime. | §15.3 |
| S-077 | Scenarios SC-04, SC-05, SC-07, SC-08, SC-09. | Pass. | §16 |
| S-078 | Scenarios SC-06 (fake engine), SC-10, SC-11. | Pass. **M2.** | §16 |

### Phase 7 — Extracted Codex harness, subscription and routing → **M3**

Source inspection/extraction feasibility may run earlier as a bounded spike, but do not enable live agent execution before M2 enforcement exists. S-080 must establish viable source/auth/model boundaries before dependent production integration; no fallback to wrapping the upstream application.

| ID | Step | Done when | Spec |
| --- | --- | --- | --- |
| S-080 | Source spike in a temporary upstream checkout: choose/pin a commit; inventory the agent loop, auth/refresh, model transport, tool dispatch, sandbox/approval, context and required crates. Verify extraction from CLI/TUI/GUI/App Server, trusted transport versus worker isolation, and exposed model/effort/cache/usage capabilities. No production implementation. | ADR + upstream provenance inventory name retained/excluded paths, dependency reasons, source licences/notices and evidence for E1–E6. Unknown subscription behavior is explicitly pending S-085. An impossible boundary blocks integration; no App Server substitute. D-27 records OS limitations and the E2 fallback. | §4.3, §4.7, §7.6 |
| S-081 | Import the reduced harness source fork at the location chosen by the agent, preserving ancestry/provenance, licence and notices; add a headless Rust bridge and appropriate Cargo arrangement/toolchain. Record exclusions and local patches/update procedure in the upstream provenance record. Refine the structure if extraction evidence warrants it and update `AGENTS.md`. | Independent build and dependency audit prove no upstream CLI/TUI, GUI, App Server or installed `codex` is needed; SC-27 passes. Root checks include Rust formatting, lint/build/tests and bridge schema checks. | D-04, D-10, D-36, SC-27 |
| S-082 | `engine-codex`: manage the OpenChums bridge, isolated configuration/state, validated IPC, session/turn mapping, streaming, interrupt/recovery and full available usage fields. | Offline contract/transcript tests pass; restart rebuilds from runtime state, with provider refs/cache optional. | §4.3, E4–E6 |
| S-083 | Adapt harness tool dispatch, sandbox workers and approval hooks to the single session gateway. Keep OpenAI transport/auth outside worker sandboxes; disable unrelated upstream built-ins/defaults. | Actual OS tests refuse worker network/credential access and out-of-workspace writes while controlled transport still functions; gateway approvals cannot be bypassed. | E1–E3, INV-01, INV-05 |
| S-084 | Wire retained ChatGPT sign-in/refresh/sign-out, capability discovery and configured model/effort mappings into the runtime; integrate S-024/S-025 routing, per-model continuations and usage reporting. Apply the medium default and high ceiling in ADR-0037. | E1–E6 offline contract suite and SC-28/SC-31 pass using sanitized/synthetic transport fixtures. Missing entitlements, efforts, metrics and quota resets are represented accurately; no API billing fallback. | §4.7, §7.5–§7.6, INV-18 |
| S-085 🔒 | Opt-in live verification with the owner's eligible ChatGPT test account: sign-in/refresh, resolved Luna/Terra/Sol IDs/efforts, quota/error behavior where observable, usage/cache field support and SC-06 sandbox attempts, using synthetic inputs. Fallback: keep live checks skipped and record the missing evidence. | Live auth/inference and sandbox checks pass; an evidence record lists verified features, unavailable metrics and unsupported controls. Required model/effort access is verified or M3 remains blocked. **M3 only with required live evidence.** | D-27, D-33–D-35, SC-06, SC-28, SC-31 |

### Phase 8 — Memory, bounded context and OpenAI-tuned caching → **M4**

| ID | Step | Done when | Spec |
| --- | --- | --- | --- |
| S-090 | Assemble stable-first context for every session kind with prefix versions, bounded continuation growth and explicit rotation boundaries. | Snapshots and serialization checks prove a changing task suffix does not rewrite the pinned prefix; rotation keeps durable state. | §7.4–§7.6 |
| S-091 | Memory proposal, validation, supersession and retrieval in the live loop. | A fact stated in one session is retrieved in a later, unrelated one. | §8 |
| S-092 | Meter all model/effort routes and categories, input/output, cache-read/write, reasoning and subscription quota fields where exposed; show raw versus estimated/unavailable metrics in `openchums usage`. | Cold/warm routine runs and total specialist usage can be compared without double-counting; API-price estimates never appear as actual subscription savings. | §15.2 |
| S-093 | Maintenance sessions on their own budget; retention job. | Maintenance usage is reported separately; old transcripts are deleted on schedule. | §8.2, §15.4 |
| S-094 | Multi-Chum isolation across memory, skills, workspace and grants. | SC-24 passes. | INV-16 |
| S-095 | Scenarios SC-12 and SC-13, with a generator for synthetic history. | Pass; history-size independence is verified separately from provider cache state. | INV-06, INV-11 |
| S-096 | Implement only cache controls verified on the subscription path: stable opaque cache/accounting identifiers and, where accepted, breakpoints/retention and appended effort updates. Retain append-only related history per model; record invalidation boundaries. | Offline SC-29/SC-30 prove stable prefixes, bounded delegation/return and correct behavior with cold/evicted/unsupported caches. No speculative warming or dependence on cache hits for correctness. | §7.6, INV-17 |
| S-097 🔒 | Opt-in synthetic subscription replay: cold/warm same-model calls, changed suffix/prefix/tool versions, supported effort changes, Terra/Sol delegation and return to base, then rotation. Compare task correctness, latency, available cache/usage and quota observations with the baseline. Fallback: record live replay pending; no savings claim. | SC-29/SC-30 live results and capability limits are recorded. Where cache counters exist, demonstrate reuse for eligible unchanged same-model prefixes; investigate unexplained misses. With unavailable counters, record cache reuse/quota savings as unverified, not zero. **M4 requires replay evidence plus S-090–S-096.** | §7.6, §15.2 |

### Phase 9 — Skills and the reference workflow → **M5**

| ID | Step | Done when | Spec |
| --- | --- | --- | --- |
| S-100 | Skill runner: execute skill scripts in the task workspace with declared inputs and outputs, run checks, record provenance. | A failing check stops the task with a plain-language reason. | §9.1, INV-12 |
| S-101 | `skills/example-quantity-report`: a complete example skill with a deterministic transformation script and three synthetic fixture cases. | Its checks pass on all fixtures. | §14.1 |
| S-102 | Wire the attended flow: the user asks for the report in `openchums chat`; the Chum checks inputs, runs the skill, presents the result, proposes each external action separately. | End-to-end test with the fake engine. | §14.1 |
| S-103 | Morning briefing task, with forecasts and observations labelled. | Briefing test asserts the labels. | §14.2 |
| S-104 | Scenarios SC-14 and SC-15 using the synthetic report fixtures. | Both pass. | §16 |
| S-105 | Record M5 acceptance using the synthetic example. | The attended CLI test and SC-14/SC-15 pass. The progress log records the tested platform and any pending native verification. | D-21, §16, ADR-0057 |
| S-105a | Reopen M5: make both live subscription report cases mandatory alongside the offline gate. | PLAN, SPEC §16/§17, ADR-0057 and the progress log require both live cases. | §16, §17, ADR-0057 |
| S-102a | The bridge passes a tool result's content and structured result to the model. | A Responses request after `chum.artifact.get` carries the fixture text and its metadata. | §4.4, ADR-0038 |
| S-102b | An attended task carries the user's own words from the turn that started it. | The task brief has the exact path, date and recipient when the Chum's summary omits them; a later message stays out. | §14.1, ADR-0055 |
| S-102c | An approved action's connector result reaches the task that resumes. | The resumed task can send the draft it created, by the connector's ID, after a further approval and across a restart. | §10.6, ADR-0011 |
| S-102d–S-102h | Fix the further blockers the live runs found: waiting for approvals (d, e), loading the pinned skill (f), asking for approval by calling the tool (g), decisions made while a turn runs (h). | Each has an offline regression; see the progress log. | §6.1, §7.4, §10.4, ADR-0047, ADR-0055, ADR-0058, ADR-0059 |
| S-102i | A skill-pinned task proposes no external action before its skill has run. | The gateway refuses the call and records nothing; the attended CLI test still passes after a real run. | §14.1, INV-12, ADR-0055 |
| S-102j | Actions take artifacts by reference. | A `{{artifact:<sha256>}}` argument reaches the card, the payload hash and the connector as the artifact's exact text; an unknown or binary artifact refuses the call. | §10.4, §10.5, INV-03, INV-12, ADR-0060 |
| S-102k | The user reads how a task from the conversation ended. | A failed task's reason, or a finished task's summary, is one runtime note in shared history, in the task's session. | §14.1, INV-15, ADR-0055 |
| S-102l | A turn's message keeps what the model said before each tool call. | One `message` per turn holds every sample's text, in order. | §7.3, ADR-0038 |
| S-102m | A conversation leaves a skill's work to the task it starts. | `session-instructions/4` and the `chum.task.start` reply say so. | §7.4, §14.1, ADR-0047 |
| S-102n | Limit a task's MCP tools to its pinned skill and current permissions. | Discovery and dispatch enforce `neededTools`, runtime tools remain available, and missing required tools block the task before its turn. | §4.4, §7.6, §9.6, INV-04, INV-10 |
| S-105b | The opt-in live acceptance runner `crates/cli/tests/live_m5.rs`. | Inert without `OPENCHUMS_LIVE_ENGINE=1`. It checks every card's payload before approving it and writes credential-free evidence. | §16, ADR-0057 |
| S-105c | Run the live acceptance on the ChatGPT subscription at a clean revision and record the evidence. | The valid request presents the report and passes three separate approvals. The wrong period fails at the period check with no publication. `cargo xtask check` passes on the same revision. | §14.1, §16, ADR-0057 |
| S-105d | The live runner can compare another base model. | `OPENCHUMS_LIVE_MODEL` marks the run as a diagnostic, not the acceptance; each case records its elapsed time. | §16, ADR-0057 |
| S-105e | Rerun both live cases on the revision with S-102i to S-102m and record them, with the owner's Sol comparison. | Luna passes both cases where `cargo xtask check` passes; the Sol run is recorded as a diagnostic. | §14.1, §16, ADR-0057 |
| S-105f | Repair native Windows M5 offline verification. | The gate exits cleanly and the staged report worker runs directly under PSEC. | §14.1, §16, INV-12, ADR-0040 |
| S-105g | Port the opt-in live runner to native Windows with the shared report worker fixture. | The native checklist covers the same cases under PSEC. | §14.1, §16, ADR-0057 |
| S-105h | Record native Windows M5 acceptance. | The Windows offline checklist and both Luna live cases pass at one clean revision. | §14.1, §16, §17, ADR-0057 |

The user's real report is an optional deployment through learning or skill import (M6), with authorized connectors as needed. Use of employer data remains subject to D-22.

**M5 live gate** (S-105a). Linux M5 passes only when `cargo xtask check` and both live subscription cases pass on the same revision. Each case starts from an ordinary user request in `openchums chat` or its Client API path. It uses `gpt-6-luna` at medium effort, the real release bridge, bubblewrap, the synthetic `item-overdrawn` fixture, a temporary output folder and simulated mail. The valid case (`2026-11-17`) presents the report and anomaly before any approval. It also needs three separate approval cards (save, draft and send), each effect once, and a send that names the connector-issued draft ID. The wrong-period case (`2026-11-18`) fails at the period check, shows the date mismatch, leaves only input artifacts and creates no actions. A guided retry helps diagnosis but does not count. The live run is opt-in (`OPENCHUMS_LIVE_ENGINE=1`) and never part of `cargo xtask check`. Native Windows M5 keeps its own checklist.

### Phase 10 — Learning and concurrent work → **M6**

| ID | Step | Done when | Spec |
| --- | --- | --- | --- |
| S-110 | Learning session kind and entry rules: explicit entry, offered entry, never silent. | Tests for D-15. | §9.3 |
| S-111 | Draft skill workspace: the learning session writes instructions, scripts, checks and fixtures as a draft version. | A draft is visible through `skill.*` and cannot run outside its session. | §9.4 |
| S-112 | Correction scoping. | Tests for each row of §9.5. | D-16 |
| S-113 | Publish flow: checks on fixtures, `provisional`, readiness gate, user confirmation, `verified`; attended-only rule for provisional. | Tests for D-14. | §9.2 |
| S-114 | Scenarios SC-16 to SC-20. | Pass. **M6.** | §16 |

### Phase 11 — Connector SDK and real connectors → **M7**

| ID | Step | Done when | Spec |
| --- | --- | --- | --- |
| S-120 | `connector-sdk`: optional `defineConnector` helpers, manifest generation and validator over standard MCP/official SDKs. Keep policy/packaging/event metadata separate from the MCP wire contract. | Files connector uses the helpers without behavior change; an ordinary MCP server still works without this SDK. | §11.4, §11.7 |
| S-121 | Dev runner against a fake runtime, connector template, and a walkthrough document. | Following the walkthrough from scratch produces a working connector. | §11.7 |
| S-122 | SC-21 as a CI check: adding the walkthrough connector changes no core runtime implementation file, using the boundaries mapped in `AGENTS.md`. | Pass, independent of directory names. | INV-13 |
| S-123 | Notification connector for one channel chosen by ADR. | Alerts and approval requests are delivered; delivery failure does not lose the alert. | §11.2 |
| S-124 | Calendar connector, read-only. | Contract tests against recorded responses. | §14.2 |
| S-125 🔒 | Mail connector: read, create draft, send, reconcile. Provider per D-26. Fallback: build against recorded responses for the more likely provider and record the assumption. | Reconcile finds a sent message by idempotency header. | §10.6 |
| S-126 | Scenarios SC-22, SC-23 and SC-32, including an official-SDK server without OpenChums source dependencies. | Pass; standard discovery/calls and runtime-side policy work without a private MCP dialect. **M7.** | §16 |

### Phase 12 — Devices, SAP, rich clients → **M8** (gated)

Do not start this phase's implementation steps until their gate is recorded as resolved in the progress log.

| ID | Step | Gate | Spec |
| --- | --- | --- | --- |
| S-130 | Device agent: outbound connection, pairing, device-role tools through the gateway; SC-25. | None | §13 |
| S-131 🔒 | SAP feasibility spike; result as an ADR choosing one of the four options in §14.3 or declaring SAP out of scope. | D-23 | §14.3 |
| S-132 | SAP connector as chosen by S-131. Plan its steps then, in this file. | S-131 | §14.3 |
| S-133 🔒 | Reconcile the spec with the original attachment and settle visual identity. | D-30, D-31 | §12.4 |
| S-134 | Rich clients (mobile, desktop). Plan their steps then, in this file; SC-26. | S-133 | §12 |

---

## 4. Traceability

| Milestone | Steps | Scenarios |
| --- | --- | --- |
| M1 | S-000 – S-065 | SC-01, SC-02, SC-03 |
| M2 | S-070 – S-078 | SC-04 – SC-11 |
| M3 | S-080 – S-085; routing/cache primitives S-024/S-025 | SC-27, SC-28, SC-31; SC-06 and auth/model access live |
| M4 | S-090 – S-097 | SC-12, SC-13, SC-24, SC-29, SC-30; cache replay live |
| M5 | S-100 – S-105 | SC-14, SC-15 and the attended CLI test, using synthetic data |
| M6 | S-110 – S-114 | SC-16 – SC-20 |
| M7 | S-120 – S-126 | SC-21 – SC-23, SC-32 |
| M8 | S-130 – S-134 | SC-25, SC-26 |

Offline memory/context/accounting work in Phase 8 can proceed against the fake engine while Phase 7 is blocked. S-096's provider-specific integration and S-097's live replay require the capability/auth evidence from S-080–S-085; they are not independent of the real harness. Phases 9–11 can proceed once their cited dependencies exist. Record reordering in the progress log; a skipped live gate is never a completed milestone.

### Owner inputs needed, in the order they start to block

| Needed for | Input | Decision |
| --- | --- | --- |
| Before first public push | Distribution/licence choice for OpenChums-authored code; preserve upstream licence/notices from extraction onward | D-28 |
| S-080, S-085, S-097 | Reference deployment OS; owner signs in to an eligible ChatGPT test account through the protected auth flow for live harness/cache checks | D-27, D-33–D-35 |
| S-125 | Gmail or Outlook, and account type | D-26 |
| S-131 | SAP environment details | D-23 |
| S-133 | The original attachment `Dots Remake (chamchoma).md` | D-30, D-31 |

An optional real company workflow needs the user's procedure or examples and employer clearance for the data and inference option (D-22).

---

## Appendix A — What the implementing agent records in `AGENTS.md`

Create/update root `AGENTS.md` during S-002, after choosing the initial layout at S-001 and before application scaffolding. Write it from the actual choices; this plan supplies no prefilled folder tree. Preserve existing machine/owner instructions.

It MUST contain:

- A short product summary and the settled owner decisions: harness-only Codex fork, standard MCP, ChatGPT/OpenAI subscription access, configurable Luna with Terra/Sol escalation, no Astra, and cache-aware bounded contexts.
- The actual repository map: source entry points, retained upstream harness/support code, bridge, domain logic, persistence, gateway, connectors/SDKs, clients, tests and fixtures. Include only locations that exist or are being introduced in the current step; extend the map as code lands.
- The reasoning behind the chosen layout and concrete dependency rules that implement §2. State which logical components share a package or module and where enforced boundaries live.
- Canonical locations of the specification, plan, progress log, ADRs, upstream provenance/patch inventory, generated code/docs and licence/notices. Keep links accurate if anything moves.
- Working install, build, check, generation and test commands for the chosen Rust arrangement, including how offline/default checks differ from opt-in live verification. Never claim an unimplemented command works.
- The session workflow, step/commit convention, progress and blocker recording, and rules for handling defaults versus owner decisions (§1).
- The key invariants (§3 of the spec), especially gateway enforcement, credentials, durable state, connector independence, per-model cache boundaries and subscription/model restrictions.
- Code conventions appropriate to the actual modules/crates, public interfaces and generated-file rules. Do not impose a crate naming pattern or entry-point path before choosing the layout.

Keep `AGENTS.md` current in the same change as a new path, command or boundary. Later agents read it to discover the structure; this plan must not become a competing fixed directory map. Additional agent-specific instruction files are optional.

### Machine package management rules to preserve

This machine runs CachyOS (Arch). Never run `pacman` with `--config`; use only `/etc/pacman.conf`. Never run `pacman -Sy` alone. Install with `sudo pacman -Syu <pkg>` or ask the user to do it. Ask before adding a pacman repository or a config file under `/etc/pacman.d/`.

---

## Appendix B — Progress log template

Create at S-001 in the location chosen by the implementing agent and recorded in `AGENTS.md` at S-002. This is the agent's memory between sessions; keep it short and factual.

```markdown
# Progress

Next step: S-002

## Done
| Step | Commit | Date | Note |
| --- | --- | --- | --- |
| S-000 | <hash> | <date> | |
| S-001 | <hash> | <date> | |

## Blocked
| Step | Since | Reason and evidence | Unblocked by |
| --- | --- | --- | --- |

## Decisions made along the way
| ADR | Step | One-line summary |
| --- | --- | --- |

## Notes for the next session
-
```

---

## Appendix C — Component documentation outline

Use where a component has enough responsibility or public surface to need its own documentation. The implementing agent chooses filenames and locations; a separate package or README for every logical component is not required.

- **Purpose:** responsibility and boundaries.
- **Public API:** exported interfaces/entry points at their actual locations.
- **Dependencies:** permitted dependencies, matching the rules recorded in `AGENTS.md`.
- **Invariants/scenarios:** relevant `INV-nn` / `SC-nn` IDs.
- **Validation:** working commands and any prerequisites for that component.
