# Components

Index of OpenChums logical components (SPEC §4.2, PLAN §2) and where they live. Each workspace package has a
`README.md` following the outline at the end of this file; this index points to them and covers components that
share a package. Paths are recorded in [AGENTS.md](../AGENTS.md); keep both in sync.

| Component | Location | Responsibility | Uses a model? | Key IDs |
| --- | --- | --- | --- | --- |
| protocol | `packages/protocol` | Primitives (IDs, time, errors, `Result`, `Clock`, `IdGen`), entity schemas, Client API and bridge message schemas, schema doc generation | No | §5, §4.6 |
| core | `packages/core` | Pure domain logic: task/action state machines, triggers, leases, policy and grants, memory and skill rules, context assembly, status, budgets, model routing, cache plans, port interfaces | No | INV-02/03/06/08/09/10/11/17/18 |
| store | `packages/runtime/src/store` | SQLite (WAL) + filesystem persistence, migrations, repositories, secret store, recovery primitives | No | §4.5, INV-05, INV-07 |
| engine | `packages/runtime/src/engine` | `AgentEngine` adapters, the E1–E6 contract suite, the scripted fake engine | Fake: no | §4.3 |
| gateway | `packages/runtime/src/gateway` | Per-session loopback MCP endpoint, tool filtering, action pipeline, `chum.*` tools, taint | No | INV-01–05 |
| connector-host | `packages/runtime/src/connectors` | Manifests, install lifecycle, process supervision, MCP client, event ingestion, trust tiers | No | §11, INV-13 |
| scheduler, coordinator, session manager | `packages/runtime/src/services` | Triggers → tasks; task execution loop with leases and budgets; session lifecycle | No (INV-15) | §6, §7 |
| runtime (daemon) | `packages/runtime/src/daemon` | `openchumsd` entry point, config, logging, supervisor, composition root, restart recovery | No | §4.2, §15 |
| testkit | `packages/testkit` | Fake clock and IDs, temp homes, scenario harness, fake connector | No | §16 |
| connectors | `connectors/<name>` | Builtin connectors, each an ordinary standard MCP server | No | §11, D-05 |
| engine-codex (harness) | `harness/` (S-081) | Reduced Codex Rust fork and headless OpenChums bridge | Yes (OpenAI) | D-04, E1–E6 |

Rows whose location does not exist yet are introduced by the plan step that first needs them; nothing is
pre-created.

## Component README outline (PLAN Appendix C)

- **Purpose** — responsibility and boundaries.
- **Public API** — exported interfaces/entry points at their actual locations.
- **Dependencies** — permitted dependencies, matching the rules in `AGENTS.md`.
- **Invariants/scenarios** — relevant `INV-nn` / `SC-nn` IDs.
- **Validation** — working commands and any prerequisites.
