# Components

Index of OpenChums logical components (SPEC §4.2, PLAN §2) and where they live. Each crate has a `README.md`
following the outline at the end of this file. Paths and their status (present / port / planned) are recorded
in [AGENTS.md](../AGENTS.md); keep both in sync.

| Component | Location | Responsibility | Uses a model? | Key IDs |
| --- | --- | --- | --- | --- |
| protocol | `crates/protocol` | Primitives (IDs, time, errors, `Clock`, `IdGen`), entity types, Client API and bridge message types, JSON Schema for generated docs | No | §5, §4.6 |
| core | `crates/core` | Pure domain logic: task/action state machines, triggers, leases, policy and grants, memory and skill rules, context assembly, status, budgets, model routing, cache plans, tool surfaces, port traits | No | INV-02/03/06/08/09/10/11/17/18 |
| util | `crates/util` | Redaction registry, `Timers`, system clock | No | INV-05 |
| store | `crates/store` | SQLite (WAL, `rusqlite`) + filesystem persistence, migrations, repositories, secret stores, recovery primitives | No | §4.5, INV-05, INV-07 |
| engine | `crates/engine` | `AgentEngine` adapters, the E1–E6 contract suite, the scripted fake engine, the gateway MCP client and `BridgeEngine`, the Codex bridge client (ADR-0039) | Fake: no | §4.3 |
| gateway | `crates/gateway` | Per-session loopback MCP endpoint (`rmcp`), tool surfaces, action pipeline, `chum.*` tools, session taint tracking (ADR-0016) | No | INV-01–05 |
| connector-host | `crates/connector-host` | Manifest validation with shared rules from `protocol`, packages and install lifecycle (ADR-0017); standard MCP client, launch environment and supervision, runtime-side configuration (ADR-0018); event emit endpoint and polling (ADR-0019); trust tiers, hash pinning and update decisions (ADR-0020) | No | §11, INV-04, INV-05, INV-08, INV-13 |
| connector-sdk | `crates/connector-sdk` | Optional authoring, generation and validation helpers for package metadata alongside standard MCP | No | §11.4, §11.7, INV-13 |
| services: event router, scheduler, coordinator, session manager, conversations | `crates/services` | Connector events → tasks (ADR-0019); schedules and deadlines → tasks (ADR-0022); session lifecycle with rotation and handoff (ADR-0023); task execution loop with leases, limits and budgets (ADR-0024); conversation routing, learning entry, parked lessons and answers to waiting tasks (ADR-0028, ADR-0061) | Runs session turns and bounded ambiguous teaching classification through the engine port | §6, §7, INV-08, INV-15 |
| client-api | `crates/client-api` | The Client API (ADR-0027): WebSocket JSON-RPC endpoint, paired-client tokens, the per-Chum change feed and resumable event stream, the typed method table | No | §12, INV-04, INV-05, INV-07 |
| client-sdk | `crates/client-sdk` | Typed Client API client over the protocol's method table: typed calls and errors, typed stream events | No | §12, INV-13 |
| cli | `crates/cli` | `openchums`: local `init` pairing and foreground `start`; status, chat, tasks, approvals, grants, connectors, skills, usage and doctor over the Client API | No | §12, §15.3, INV-03, INV-04 |
| runtime (daemon) | `crates/daemon` | `openchumsd` (thin binary over a library): config, logging, supervisor, composition root, restart recovery; M1 and M2 acceptance scenarios in `tests/scenarios.rs` and `tests/scenarios_m2.rs` | No | §4.2, §15, §16 |
| testkit | `crates/testkit` | Fake clock and IDs, temp homes, scenario harness; `FakeConnector` (records calls; refusal, lost calls, slowness), `plain-mcp-server` (official SDK only) and `event-mcp-server` (event source); the standalone registry-only MCP server fixture for SC-22 and SC-32; cross-crate and scenario tests | No | §16 |
| repository tooling | `xtask/` | `check`, `deps`, `gen`, `check-commits`, `connector-dev`, `check-connector-boundary` | No | PLAN §1 |
| connectors | `connectors/files` (S-059); more in M7 | Builtin connectors, each an ordinary standard MCP server crate; Files reads, stages, creates and overwrites inside granted folders (ADR-0021) | No | §10.1, §11, D-05, INV-13 |
| calendar connector | `connectors/calendar` | Read overlapping events for a local calendar date with the Google Calendar API | No | §14.2, INV-11 |
| mail connector | `connectors/mail` | Read Gmail, create drafts, send approved snapshots and reconcile uncertain sends | No | §10.6, INV-03, INV-08 |
| notification connector | `connectors/ntfy` | Publish references to committed alerts and approval requests to an authenticated ntfy topic | No | §11.2, INV-04 |
| connector template | `connectors/walkthrough` | Standard stdio MCP read tool, bundled skill and polled event source, exercised by the dev runner | No | §11.7 |
| Codex harness and headless bridge | `harness/codex-api`, `harness/bridge` | Authenticated subscription turn loop, catalog discovery, usage and cache telemetry, gateway tools and approved workers confined by Linux bubblewrap or native Windows PSEC. The daemon connects over private stdio. | Yes, through the ChatGPT subscription | D-04, E1–E6 |

Rows whose location does not exist yet are introduced by the plan step that first needs them; nothing is
pre-created.

## Component README outline (PLAN Appendix C)

- **Purpose** — responsibility and boundaries.
- **Public API** — exported interfaces/entry points at their actual locations.
- **Dependencies** — permitted dependencies, matching the rules in `AGENTS.md`.
- **Invariants/scenarios** — relevant `INV-nn` / `SC-nn` IDs.
- **Validation** — working commands and any prerequisites.
