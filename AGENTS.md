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
- **Standard MCP** (D-05) with official SDKs (Rust: `rmcp`). No MCP fork or private dialect. OpenChums metadata
  sits beside MCP.
- **Rust everywhere OpenChums writes code** (D-10, ADR-0012): daemon, domain logic, store, gateway, connector host,
  builtin connectors and tooling, plus the harness and its bridge. Wire/storage JSON formats are unchanged and
  language-neutral; clients (e.g. a later Tauri app) speak the Client API.
- **ChatGPT-subscription OpenAI inference** (D-33). No other providers, no silent API-key billing fallback.
- **Models** (D-34): configurable Luna base (catalog ID `gpt-6-luna`, ADR-0045); medium effort by default, high at most (ADR-0037); escalate to GPT-6.1 Terra / GPT-6.2 Sol when warranted; **never Astra**; no fast or priority speed modes (D-38,
  ADR-0026).
- **Cache-aware context and routing** (D-35): stable versioned prefixes, bounded per-model continuations,
  measured cache behaviour only, no assumed cross-model cache transfer.
- **Structure is the implementing agent's call** (D-36), recorded here and kept current.

## Canonical documents

| What | Where |
| --- | --- |
| Specification (contract) | [SPEC.md](SPEC.md) |
| Implementation plan (order, workflow) | [PLAN.md](PLAN.md) |
| Progress log (next step, blockers, port tracking) | [docs/progress.md](docs/progress.md) |
| ADRs | [docs/adr/](docs/adr/README.md) (template `0000-template.md`, index in `README.md`) |
| Component index and README outline | [docs/components.md](docs/components.md) |
| Generated schema docs | `docs/generated/` (`cargo xtask gen`; never edit by hand) |
| Upstream provenance / patch inventory | `docs/upstream/` (from S-080); imported licence/notices beside the code in `harness/` (S-081) |
| Licence | Upstream Apache-2.0 for imported Codex code; OpenChums-authored code unlicensed pending D-28 |

## Repository layout

Status: *present* exists now; *planned* arrives with the named step.
Extend this table in the same commit that introduces a path.

| Path | Status | Logical components (PLAN names) |
| --- | --- | --- |
| `SPEC.md`, `PLAN.md`, `README.md` | present | contract, plan |
| `docs/upstream/` | present | pinned extraction inventory, source evidence and Cargo dependency graph |
| `docs/` | present | progress log, ADRs, generated docs, upstream provenance |
| `docs/evidence/` | present | credential-free Linux and Windows live records, plus Windows host capability measurements |
| `docs/design/` | present | client design proposal for S-133/S-134: concept screens, Chum builder, visual system and Client API gaps (not decided; D-31 stays open) |
| `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `.cargo/config.toml`, `rustfmt.toml` | present | root workspace (`crates/*`, `connectors/*`, `xtask`), pinned toolchain (1.99.1), `cargo xtask` alias |
| `xtask/` | present | repository tooling: `check`, `deps`, `gen`, `check-commits`, `connector-dev`, `check-connector-boundary` |
| `.github/workflows/ci.yml` | present | CI: `cargo xtask check` and the commit-message check |
| `.githooks/` | present | local `commit-msg` hook (`cargo xtask check-commits --file`) |
| `crates/protocol` (`openchums-protocol`) | present | `protocol`: primitives, entity types, engine bridge messages, JSON Schema |
| `crates/core` (`openchums-core`) | present | `core`: pure domain logic, port traits and the turn runner over the engine port |
| `crates/util` (`openchums-util`) | present | redaction registry, `Timers`, system clock and owner-private filesystem permissions |
| `crates/store` (`openchums-store`) | present | `store`: SQLite + files, migrations, repositories, secret stores, recovery |
| `crates/engine` (`openchums-engine`) | present | `engine`, `engine-fake`, `engine-codex`: E1–E6 contract suite, fake engine, gateway MCP client, `BridgeEngine` running the bridge process (ADR-0039) (re-exports the turn runner, which lives in `core`) |
| `crates/gateway` (`openchums-gateway`) | present | `gateway`: session MCP endpoint, tool surfaces, action pipeline, `chum.*` tools, taint tracking |
| `crates/testkit` (`openchums-testkit`) | present | `testkit`: fake clock/IDs, temp home, scenario harness, `generate_history` (synthetic unrelated history, SC-12), `check_schema` (published JSON Schema subset checker), `bridge` (builds the synthetic bridge, scripted loopback Responses server), test binaries (`plain-mcp-server`, `event-mcp-server`, `env-probe`), and the shared native report worker and standalone official-SDK MCP server fixtures in `fixtures/`; cross-crate and scenario tests in `tests/` |
| `crates/connector-host` (`openchums-connector-host`) | present | `connector-host`: package validation using the shared manifest rules in `protocol`, install lifecycle, standard MCP client, supervision, event intake and polling, trust tiers and updates |
| `crates/connector-sdk` (`openchums-connector-sdk`) | present | optional `connector-sdk`: author, generate and validate OpenChums package manifests for standard MCP servers (S-120) |
| `crates/services` (`openchums-services`) | present | event router (S-056a), scheduler (S-061), session manager with model routing at start (S-062, ADR-0043), coordinator (S-063), conversations (S-072) with first-contact briefings (S-103, ADR-0056) and learning entry (S-110, ADR-0061), worker gate over the `core` policy table (S-100a, ADR-0052), skill runner with fixture runs (S-100, S-101a, ADR-0053, ADR-0054), task starter for attended skill tasks (S-102, ADR-0055) |
| `crates/client-api` (`openchums-client-api`) | present | `client-api`: WebSocket JSON-RPC server, client pairing tokens, change feed and resumable per-Chum event stream, method table |
| `crates/client-sdk` (`openchums-client-sdk`) | present | typed Client API client over the protocol's method table (`call::<M>`, typed events); used by the CLI and the scenario harness |
| `crates/cli` (`openchums-cli`, bin `openchums`) | present | `cli`: `init` (local pairing), `start` (foreground runtime), `signin`/`signout` (ChatGPT device sign-in), and Client API commands through the SDK |
| `crates/daemon` (`openchums-daemon`, bin `openchumsd`) | present | `runtime`: composition root (library) + thin binary, config, logging, supervisor |
| `connectors/files` (`openchums-connector-files`, bin of the same name) | present | builtin Files connector: a standalone standard MCP server crate (`rmcp`) with its manifest in `package/` and SDK-based manifest generation in `examples/manifest.rs` |
| `skills/example-quantity-report` | present | the reference workflow's example skill (§14.1): `SKILL.md`, `skill.meta.json` with its run spec, POSIX `sh`/`awk` scripts and three synthetic fixture cases; tests load it with `testkit::load_skill_package` |
| `connectors/calendar` | present | builtin read-only Google Calendar connector for a local date (S-124) |
| `connectors/mail` | present | builtin Gmail mail connector and send reconciliation, using the recorded-response fallback for D-26 (S-125) |
| `connectors/ntfy` | present | builtin notification connector for authenticated ntfy topics over stdio MCP (S-123) |
| `connectors/walkthrough` | present | copyable standard MCP connector with a read tool, bundled skill and event source (S-121) |
| `connectors/<name>` | planned (M7) | further builtin connectors, each a standalone standard MCP server crate |
| `harness/bridge` (`openchums-bridge`) | present (S-081) | private stdio child over shared bounded IPC; library `serve` with the headless turn loop (ADR-0038): Responses sampling, the session gateway's MCP tools as the only functions (`rmcp` client), interrupt; `worker` runs the approved `builtin.exec` and the runtime's skill steps (`run_worker`, ADR-0053) under bubblewrap on Linux or the pinned native PSEC runner on capable Windows hosts (ADR-0040); `auth` holds ChatGPT credentials from the runtime or device sign-in, refreshes them and lists configured models from the catalog (ADR-0041) |
| `harness/`, `harness/codex-api` | present (S-081b) | separate checked Cargo workspace and lockfile, upstream licence/notices and reduced transport modules (subscription model discovery and the Responses request/stream path over native TLS, quota and Responses event parsing); feature `loopback` exists only for tests |

### Why this layout

- **Upstream shape.** `openai/codex` is a 174-crate Cargo workspace (`codex-rs/`, Rust 1.99.1). The
  `codex-core` + `codex-login` closure is 97 crates. It excludes `cli`, `tui`, `exec` and `app-server` but includes
  the `codex-app-server-protocol` *types* crate (flagged for S-080). ADR-0034 selects a module-level extraction for Windows (primary) and Linux. The harness stays a **separate** Cargo
  workspace under `harness/`, which keeps upstream pins, lints and the lockfile isolated (easier rebases, no
  `links` conflicts such as `libsqlite3-sys`). The bridge crate there depends on `openchums-protocol` by path.
  The daemon runs the bridge as a child process over a versioned IPC contract using those shared types.
- **Crates are the component boundaries.** Rust crates enforce dependency
  direction at compile time at no extra cost, so each logical component is its own crate. Crates are created
  only when a step needs them.
- **`protocol` stays dependency-light** so the CLI, connectors, the bridge and future clients can use the types
  without pulling in the runtime.
- **`core` has no I/O.** It declares no async runtime, SQLite, MCP, HTTP or process crates, so it cannot use them;
  `cargo xtask deps` also scans its source for I/O, ambient time and randomness.
- **Connectors live outside the daemon** as separate crates (ordinary MCP servers), so adding one changes no core
  runtime file (INV-13).
- **The composition root is a library** (`openchums-daemon`) with a thin `openchumsd` binary, so a later Tauri
  client can run the daemon as a sidecar or embed it.

### Dependency rules (enforced by `cargo xtask deps`)

1. `openchums-protocol` depends on no workspace crate. Third-party: `serde`, `serde_json`,
   `serde_path_to_error`, `schemars`, `thiserror`, `jiff`, `url` only. Connector manifest shape errors use
   `serde_path_to_error` for JSON Pointers. Endpoint validation uses the pure WHATWG parser in `url`.
2. `openchums-core` depends only on `openchums-protocol` plus pure crates (`serde`, `serde_json`, `sha2`, `hex`,
   `jiff`, `thiserror`). No async runtime, SQLite, MCP, HTTP or process crates. Its source may not use `std::fs`,
   `std::net`, `std::process`, `std::env`, `std::thread`, `SystemTime::now`, `Instant::now`,
   `jiff::Timestamp::now`, `Zoned::now` or randomness — time and IDs come through `Clock` / `IdGen`; `sha2` is
   for hashing only.
3. `openchums-util` depends only on `openchums-protocol` (plus small pure crates such as `regex` and the Windows-only `windows-permissions` safe ACL bindings).
4. Subsystem crates (`store`, `engine`, `gateway`, `connector-host`, `services`, `client-api`) depend only on `protocol`,
   `core`, `util` and their declared third-party crates — never on each other. They cooperate through the port
   traits in `core`. Only `openchums-daemon` (the composition root) depends on several subsystem crates.
5. `connectors/*`, `openchums-connector-sdk` and `openchums-client-sdk` never depend on `openchums-core` or any
   subsystem/daemon crate, even as dev-dependencies. Connectors are ordinary MCP servers and can opt into
   `openchums-connector-sdk` for package metadata. The connector SDK depends only on `openchums-protocol`
   and `serde_json`. Clients speak the wire formats in `openchums-protocol`.
6. `openchums-cli` depends only on `openchums-protocol`, `openchums-client-sdk` and the daemon library (for local
   `init` and `start`); its tests may compose anything.
7. `openchums-testkit` appears only under `[dev-dependencies]`. Scenario tests that need the composed daemon live in
   `crates/daemon/tests/` (testkit cannot depend on the composition root). Other cross-crate and scenario tests live in
   `crates/testkit/tests/`.
8. Every OpenChums crate starts with `#![forbid(unsafe_code)]`.
9. Repository tooling (`xtask`) may depend on `openchums-protocol` to generate schema documentation, but
   never on core, subsystem or daemon crates.
10. Harness (from S-081b, audited by `xtask/src/harness.rs`): the bridge crate may depend on retained harness crates and `openchums-protocol`; no
   retained crate may depend on an excluded upstream surface (CLI/TUI, GUI, App Server implementation). The root
   workspace never depends on harness crates; it reaches the bridge over IPC only.

## Commands

Only commands listed here work. Add one in the same commit that makes it work.

Toolchain: Rust 1.99.1 via rustup (pinned in `rust-toolchain.toml`, with `clippy` and `rustfmt`; already
installed on this machine). The repository has no Node or pnpm.

| Command | Status | Does |
| --- | --- | --- |
| `cargo xtask check` | present | The gate for every commit: `deps` → `gen --check` → `fmt --check` → `clippy --workspace --all-targets --all-features -D warnings` → build → `test --workspace`. Formatting, lint, build and tests run in both workspaces, followed by SC-21. Offline once dependencies are fetched. |
| `cargo xtask source-spike <upstream-checkout>` | present | Reproduce the pinned S-080 source and dependency audit offline. |
| `cargo xtask deps` | present | Enforces the dependency rules above (crate graph via `cargo metadata` + `core` source scan); its own tests show illegal dependencies fail. |
| `cargo xtask gen [--root <directory>]` | present | Regenerates `docs/generated/` (entities, Client API and `engine-bridge.schema.json`) from `openchums-protocol`. Commit the output. |
| `cargo xtask gen --check` | present | Fails if generated files are stale (part of `check`). |
| `cargo xtask check-commits [<range>]` | present | Validates commit messages (PLAN §1.3) over a git range (default: all of `HEAD`). |
| `git config core.hooksPath .githooks` | present | Enables the local `commit-msg` hook (already set in this clone). |
| `cargo check --locked --offline --manifest-path harness/Cargo.toml --workspace --all-targets --target x86_64-pc-windows-msvc` | present | Type-check the harness including its tests against the Windows standard library. Native enforcement needs a Windows test host. |
| `cargo test --no-run --locked --offline --manifest-path harness/Cargo.toml --workspace --target x86_64-pc-windows-msvc` | present | Link the Windows bridge and harness test executables from Linux with the Microsoft SDK and CRT. On the reference Linux host, first source `~/.local/share/openchums-cross/msvc-env.sh` in the build shell. |
| `cargo run --locked --manifest-path harness/Cargo.toml -p openchums-bridge -- --stdio [--refresh-first]` | present | Start the bridge on private stdio pipes. `--refresh-first` refreshes the runtime's credentials once before first use (the live check). |
| `cargo build --offline --manifest-path harness/Cargo.toml -p openchums-bridge --features synthetic --target-dir harness/target/synthetic` | present | The test-only bridge. `--synthetic-responses <loopback address>` starts signed in with synthetic tokens; `--synthetic-account <loopback address>` starts signed out; both send model, catalog and sign-in requests to that loopback server. Root tests build it on demand; no release build enables the feature. |
| `cargo test --locked --manifest-path harness/Cargo.toml` | present | Independent harness tests. On Linux the worker tests need bubblewrap (`/usr/bin/bwrap`) and unprivileged user namespaces; they fail without them. |
| `cargo xtask check-connector-boundary` | present | SC-21: exercise a copy of the walkthrough in a temporary checkout and verify it only adds its connector package and updates `Cargo.lock`. Runs in `check`. |
| `cargo xtask connector-dev <package-dir> <executable> <tool> <arguments-json> [config-json]` | present | Validate a local stdio connector package, discover and call its tools, and exercise its declared poll source. Use synthetic local configuration. |
| `cargo build -p <connector-package>` | present | Build a workspace connector binary for local testing. |
| `cargo fmt` | present | Applies formatting (`rustfmt.toml`). |
| `cargo test -p <crate>` | present | One crate's tests. |
| `cargo run -p openchums-connector-files --example manifest` | present | Generate validated Files package metadata as `connector.json` on stdout. |
| `cargo test --locked --offline -p openchums-daemon --test scenarios_m5` | present | SC-14 and SC-15 with synthetic data over the real bridge and platform worker sandbox (bubblewrap on Linux, PSEC on Windows). |
| `cargo test --locked --offline -p openchums-daemon --test scenarios_m7` | present | SC-22 and SC-23 with a standalone MCP process and the composed daemon. |
| `cargo test --locked --offline -p openchums-daemon --test learning` | present | M6 learning and concurrency tests, including SC-16 through SC-20 with synthetic data through the Client API and gateway. |
| `cargo run -p openchums-cli -- [--home DIR] <command>` | present | The `openchums` CLI (`help` lists commands): `init` pairs it locally, `start` runs the runtime in the foreground, the rest call the Client API. |
| `openchums skills check\|publish\|confirm NAME VERSION` and `openchums skills attest NAME VERSION CASE SOURCE` | present | Check published fixtures, publish the current lesson draft, attest real-run fixture evidence, and explicitly confirm verification. |
| `OPENCHUMS_LIVE_ENGINE=1 OPENCHUMS_LIVE_HOME=… OPENCHUMS_LIVE_BRIDGE=… cargo test -p openchums-testkit --test live_engine -- --nocapture` | present | S-085 opt-in live check against the owner's signed-in home (file secret store; `OPENCHUMS_SECRETS_PASSPHRASE` only if the home has one; runtime stopped): one forced token refresh, models, efforts, usage fields and the worker boundary judged by the worker's own output; writes an evidence record without credentials. Does nothing unless opted in; never part of `check`. |
| `OPENCHUMS_LIVE_ENGINE=1 OPENCHUMS_LIVE_HOME=… OPENCHUMS_LIVE_BRIDGE=… cargo test -p openchums-testkit --test live_replay -- --nocapture` | present | S-097 opt-in cache replay on the owner's signed-in home (runtime stopped): cold/warm turns with and without a cache key, changed suffix, effort, Terra/Sol delegation and return, rotation-like successor, changed prefix and tool surface; records correctness, latency, token and cached-token counters, served model and quota in `target/s-097-evidence.json` (no credentials). Inert unless opted in; never part of `check`. |
| `OPENCHUMS_LIVE_ENGINE=1 OPENCHUMS_LIVE_HOME=… cargo test --locked --offline -p openchums-cli --test live_m5 -- --nocapture` | present | M5 live acceptance (ADR-0057) on Linux (bubblewrap) and Windows (native report worker under PSEC). Uses the owner's signed-in home (runtime stopped, release bridge from the home's `config.toml`, `OPENCHUMS_SECRETS_PASSPHRASE` only if the home has one). It sends two ordinary `openchums chat` requests: the valid `item-overdrawn` report with three checked approvals, and the wrong period, which must fail at the period check. Files and mail are simulated in a temporary folder. It writes `target/m5-live-evidence.json` (or `OPENCHUMS_LIVE_EVIDENCE`) without credentials, and daemon logs to `target/m5-live-daemon.log`. `OPENCHUMS_LIVE_MODEL` names another base model, which the home's `[models] base` must also name, for a diagnostic comparison; only `gpt-6-luna` counts as the acceptance. Inert unless opted in; never part of `check`. |

Default checks are offline: no network, no credentials, fake engine. Live verification is opt-in only
(`OPENCHUMS_LIVE_ENGINE=1`, from M3) and never runs inside `cargo xtask check`.

## Session workflow (PLAN §1)

1. Read this file, then `docs/progress.md`; read the next step in PLAN §3 and the spec sections it cites.
2. Do that one step only. Groundwork gets its own sub-ID (`S-041a`) and commit.
3. `cargo xtask check` must pass. Never weaken, skip or delete a test to make it pass.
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
  INV-18 subscription-first OpenAI, Luna base, Terra/Sol escalation, never Astra, no speed modes, no silent
  provider switch.
- Tests covering an invariant or scenario carry the ID in the name: `fn inv_03_…()`, `fn sc_01_…()`.

## Code conventions

- Edition 2024. `#![forbid(unsafe_code)]` in every crate. Clippy clean under `-D warnings`; `rustfmt` owns
  formatting (`max_width = 110`). Markdown is hand-formatted.
- Each crate exposes its API from `lib.rs`; other crates use only that public API.
- **JSON shapes are fixed by the entity schemas** (`docs/generated/entities.schema.json`): serde
  `rename_all = "camelCase"`, enum strings exactly as specified (`external.reversible`, `waiting_approval`, …),
  `deny_unknown_fields` on every entity (strict). Changing a stored or wire shape is a spec change.
- JSON boundaries reject malformed Unicode (unpaired surrogate escapes, malformed pairs, invalid UTF-8),
  including nested values and keys, without replacement or silent repair (D-37, ADR-0014). Keep valid-Unicode
  UTF-16 code-unit length accounting; no custom lossless UTF-16 layer.
- Validate at boundaries. IDs are newtypes with validated constructors (`<prefix>_<6–48 lowercase alnum>`);
  `EpochMs(i64)`; entities are validated after deserialisation (store reads, bridge, Client API).
- Errors: `thiserror` in libraries; `ErrorEnvelope` carries plain-language messages and never secrets or payload
  content. Every log line and error passes through the redaction registry (INV-05).
- Async: `tokio`. Async port traits are dyn-compatible (`async-trait` or boxed futures); repository ports stay
  synchronous (ADR-0013).
- Tests: unit tests in `#[cfg(test)] mod tests`, integration tests in `tests/`.
- Where code comments or test names say *archived*, they mean the behaviour of the project's first
  (TypeScript) implementation, kept for wire and storage compatibility. That code lives only on the branch
  `ts-daemon-archive` as a reference; nothing depends on it, and new code needs no such wording.
- Dependencies: justify each new crate in one line of the commit body. Prefer the versions the pinned upstream
  `codex-rs` uses for crates we share (`tokio`, `rmcp`, `serde`, `schemars`, `axum`, …), so the bridge and the
  daemon agree. Only take releases at least 7 days old.
