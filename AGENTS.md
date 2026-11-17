# AGENTS.md — OpenChums

Read this first, every session. Then read [docs/progress.md](docs/progress.md) for the next step and blockers.

## Machine rules (CachyOS / Arch) — preserve verbatim

This machine runs CachyOS (Arch). Installing packages the wrong way breaks it.

- Never run `pacman` with `--config`. Use `/etc/pacman.conf` only.
- Never run `pacman -Sy` on its own. A refresh without `-u` is a partial upgrade.
- Install packages with `sudo pacman -Syu <pkg>`, or ask the user to do it.
- Never add a pacman repo or a config file under `/etc/pacman.d/` without asking first.

## Product in one paragraph

OpenChums is a self-hosted daemon (`openchumsd`) running persistent personal AI assistants called Chums.
The runtime owns all durable state and all enforcement; model sessions are disposable.

Settled owner decisions (do not reopen; see SPEC §18):

- **Harness-only Codex fork** (D-04): extract only the Codex agent loop, transport, ChatGPT auth/refresh, model
  discovery, context primitives, tool dispatch, sandbox/approval hooks and their required dependencies.
  Never bring in the upstream CLI/TUI, GUI, App Server implementation, or require an installed `codex`.
- **Standard MCP** (D-05) with official SDKs. No MCP fork or private dialect. OpenChums metadata sits beside MCP.
- **ChatGPT-subscription OpenAI inference** (D-33). No other providers, no silent API-key billing fallback.
- **Models** (D-34): configurable `gpt-luna-6` base; escalate effort and/or GPT-6.1 Terra / Sol; **never Astra**.
- **Cache-aware context and routing** (D-35): stable versioned prefixes, bounded per-model continuations,
  measured cache behaviour only, no assumed cross-model cache transfer.
- **Structure is the implementing agent's call** (D-36), recorded here and kept current.

## Canonical documents

| What | Where |
| --- | --- |
| Specification (contract) | [SPEC.md](SPEC.md) |
| Implementation plan (order, workflow) | [PLAN.md](PLAN.md) |
| Progress log (next step, blockers) | [docs/progress.md](docs/progress.md) |
| ADRs | [docs/adr/](docs/adr/README.md) (template `0000-template.md`, index in `README.md`) |
| Component index and README outline | [docs/components.md](docs/components.md) |
| Generated schema docs | `docs/generated/` (`pnpm gen`; never edit by hand) |
| Upstream provenance / patch inventory | `docs/upstream/` (from S-080); imported licence/notices beside the code in `harness/` (S-081) |
| Licence | Upstream Apache-2.0 for imported Codex code; OpenChums-authored code unlicensed pending D-28 |

## Repository layout

Only rows marked *present* exist. Extend this table in the same commit that introduces a path.

| Path | Status | Logical components (PLAN names) |
| --- | --- | --- |
| `SPEC.md`, `PLAN.md`, `README.md` | present | contract, plan |
| `docs/` | present | progress log, ADRs, generated docs, upstream provenance |
| `.github/workflows/ci.yml` | present | CI: `pnpm install --frozen-lockfile`, `pnpm check`, commit-message check |
| `.githooks/` | present | local git hooks (`commit-msg`) |
| `scripts/` | present | repo tooling run by Node directly (`scripts/lib` pure logic, `scripts/test` tests) |
| `packages/protocol` | present | `protocol`: primitives, entity schemas, Client API and bridge message schemas |
| `packages/core` | present | `core`: pure domain logic and port interfaces |
| `packages/runtime` | present | `store`, `engine`, `engine-fake`, `gateway`, `connector-host`, scheduler, coordinator, session manager, `runtime` daemon |
| `packages/testkit` | present | `testkit`: fake clock/IDs, temp home, scenario harness, fake connector |
| `connectors/<name>` | planned (S-059) | builtin connectors, each a standalone standard MCP server package |
| `harness/` | planned (S-081) | reduced Codex Rust fork (`engine-codex` upstream side) and the OpenChums headless bridge |

### Why this layout

- **Upstream shape.** `openai/codex` is a 174-crate Cargo workspace (`codex-rs/`, Rust 1.99.1). The
  `codex-core` + `codex-login` closure is 97 crates and already excludes `cli`, `tui`, `exec` and `app-server`;
  it does include the `codex-app-server-protocol` *types* crate (flagged for S-080). The harness therefore
  stays a Cargo workspace of retained crates under one directory (`harness/`), isolated from TypeScript
  tooling, with the OpenChums bridge as one more crate in that workspace. The daemon talks to it only over a
  versioned IPC contract whose schemas live in `packages/protocol`.
- **`protocol` is its own package** because clients, the CLI, the connector SDK and the Rust bridge codegen
  must consume schemas without depending on the runtime.
- **`core` is its own package** so that "domain logic has no I/O" is enforced by the package manager: `core`
  does not declare SQLite, MCP or network dependencies, so it cannot import them.
- **One `runtime` package** holds the subsystems that share one process and lifecycle (store, engine adapters,
  gateway, connector host, services, daemon). Splitting them into packages adds ceremony without stronger
  guarantees; their boundaries are enforced by the dependency checker instead (S-006).
- **Connectors live outside the runtime** as separate packages so adding one changes no core runtime file
  (INV-13). Clients and SDKs get their own packages when their steps arrive.
- **pnpm workspace at the repository root**, with the Cargo workspace in `harness/` driven from root scripts.

### Dependency rules (enforced by `pnpm deps`)

1. `protocol` depends only on its schema library. No other workspace package.
2. `core` depends only on `protocol`. No Node I/O built-ins (`node:fs`, `node:net`, `node:sqlite`,
   `node:child_process`, `node:http`, …); `node:crypto` is allowed for hashing only. No `Date.now()` /
   `Math.random()` — time and IDs come through `Clock` / `IdGen`.
3. Inside `runtime/src`, each subsystem directory imports only `protocol`, `core`, `runtime/src/util`, its own
   files and its declared third-party libraries. Only the composition root (`runtime/src/daemon`) wires
   subsystems together; the package entry `runtime/src/index.ts` may re-export them.
4. `connectors/*` never import `runtime` or `core`; they are ordinary MCP servers.
5. Nothing imports `testkit` except tests. Scenario tests live in `packages/testkit/test/` so `runtime` never
   depends on `testkit` (no workspace cycle).
6. Rust (from S-081): the bridge crate may depend on retained harness crates; no retained crate may depend on an
   excluded upstream surface (CLI/TUI, GUI, App Server implementation).

## Commands

Only commands listed here work. Add one in the same commit that makes it work.

Toolchain: Node 26 LTS (`.node-version`), pnpm 12.19 (`packageManager` in `package.json`; on this machine
pnpm lives at `~/.local/bin/pnpm` — put `~/.local/bin` on `PATH`). Rust/Cargo arrives with the harness (S-081).

| Command | Does |
| --- | --- |
| `pnpm install` | Install workspace dependencies (releases younger than 7 days are refused; see `pnpm-workspace.yaml`). |
| `pnpm check` | The gate for every commit: `deps` → `gen:check` → `typecheck` → `lint` → `test`. Offline. |
| `pnpm deps` | `node scripts/check-deps.ts`: enforces the dependency rules above (rules live in `scripts/lib/deps.ts`, tests in `scripts/test/`). |
| `pnpm gen` | Regenerate `docs/generated/` (entity JSON Schema + Markdown) from `packages/protocol`. Commit the output. |
| `pnpm gen:check` | Fails if generated files are stale (part of `pnpm check`). |
| `pnpm typecheck` | `tsc -p tsconfig.json` (TypeScript 7, no emit) over every package, connector and script. |
| `pnpm lint` | `biome check .` — lint + formatting check for TS/JSON (Markdown is not formatted by tooling). |
| `pnpm format` | `biome check --write .` — apply formatting and safe fixes. |
| `pnpm check:commits [<range>]` | Validates commit messages (PLAN §1.3) over a git range (default: all of `HEAD`). |
| `git config core.hooksPath .githooks` | Enables the local `commit-msg` hook that runs the same check (already set in this clone). |
| `pnpm test` | `vitest run` over `packages/*/test`, `connectors/*/test`, `scripts/test`. |

Default checks are offline: no network, no credentials, fake engine. Live verification is opt-in only
(`OPENCHUMS_LIVE_ENGINE=1`, from M3) and never runs inside `pnpm check`.

## Session workflow (PLAN §1)

1. Read this file, then `docs/progress.md`; read the next step in PLAN §3 and the spec sections it cites.
2. Do that one step only. Groundwork gets its own sub-ID (`S-041a`) and commit.
3. `pnpm check` must pass. Never weaken, skip or delete a test to make it pass.
4. Update `docs/progress.md` (and this file if paths/commands/boundaries changed) in the same commit.
5. Commit: `<type>(<scope>): <summary> [S-nnn]`, body with the why and spec IDs, one step ID per commit.
   New dependencies get a one-line justification in the commit body.
6. Never push or publish (D-28 blocks any public push).

Spec gaps: decide, write an ADR, continue. A wrong `[DEFAULT]`: ADR + spec edit in the same commit.
A contradicted invariant or `[OWNER]` decision, or a 🔒 step without owner input and without a fallback:
record under **Blocked** in the progress log with evidence and move to independent work.

## Invariants to keep in your head (SPEC §3)

- INV-01 every external effect goes through the gateway; INV-02 external writes always alert;
  INV-03 approval binds to a payload hash; INV-04 authority only from the user via the Client API.
- INV-05 credentials never reach model context, workspaces, SQLite rows, logs or archives.
- INV-07 the runtime owns truth; engine threads are disposable. INV-08 at-most-once effects, idempotency keys,
  `in_doubt` is reconciled, never blindly retried. INV-09 one owner per task; leases for shared resources.
- INV-13 adding a connector/client changes no core runtime file. INV-15 no model call for bookkeeping.
- INV-17 cache-aware prefixes/continuations, never relied on for correctness or authority.
  INV-18 subscription-first OpenAI, Luna base, Terra/Sol escalation, never Astra, no silent provider switch.
- Tests covering an invariant or scenario name it: `it("INV-03: …")`, `it("SC-01: …")`.

## Code conventions

- TypeScript is run directly by Node's type stripping; there is no build step for development. Therefore only
  erasable syntax is allowed (`erasableSyntaxOnly`: no `enum`, no parameter properties, no namespaces), and
  relative imports use the `.ts` extension. Type-only imports use `import type` (`verbatimModuleSyntax`).
- ESM everywhere (`"type": "module"`). Strict TypeScript with `noUncheckedIndexedAccess`.
- Workspace packages export their `src/index.ts` through `package.json` `exports`; import other packages only
  through that entry point, never by relative path into another package.
- Tests live in `<package>/test/**/*.test.ts` and use Vitest. Invariant/scenario tests carry the ID in the name.
- Biome owns formatting; run `pnpm format` before committing. Markdown is hand-formatted.
