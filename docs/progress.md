# Progress

Next step: **S-015 Rust port** lease rules (ADR-0012; see “Rust port” below), then remaining S-016…S-052 ports and S-053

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

Work happens on the local branch `rust-port`; `main` stays at `ed40fbc` until the owner reviews and merges.
Each port commit cites the original step ID (`refactor(<scope>): port … to Rust [S-nnn]`), carries over that
step's tests with the same INV/SC IDs, and fills its row here. Rows read `pending` until ported.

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
| S-014 | (this) | `crates/core` cron + trigger | 19 → 38 | Bundled DST-compatible cron, full Temporal future range via 400-year cycles, stable schedule/deadline/manual/event keys, dedupe/filter/batch/glob; all archived assertions plus JS UTF-16/number, calendar and branch regressions. `serde_json` float roundtrip preserves numeric dedupe keys. Port `ceae2e1` plus review fix: direct zero-window batch evaluation returns numeric NaN. |
| S-015 | pending | `crates/core` | 5 → | |
| S-016 | pending | `crates/core` | 7 → | |
| S-017 | pending | `crates/core` | 9 → | |
| S-018 | pending | `crates/core` | 6 → | |
| S-019 | pending | `crates/core` | 8 → | |
| S-020 | pending | `crates/core` | 10 → | |
| S-021 | pending | `crates/core` | 8 → | |
| S-022 | pending | `crates/core` | 7 → | |
| S-023 | pending | `crates/core`, `crates/protocol` | 4 → | port traits + engine boundary types |
| S-024 | pending | `crates/core` | 11 → | |
| S-025 | pending | `crates/core` | 6 → | |
| S-030 | pending | `crates/store`, `crates/util` | 5 → | ADR-0013 |
| S-031 | pending | `crates/store` | 4 → | |
| S-032 | pending | `crates/store` | 5 → | |
| S-033 | pending | `crates/store` | 4 → | |
| S-034 | pending | `crates/store` | 5 → | |
| S-035 | pending | `crates/store` | 6 → | |
| S-036 | pending | `crates/store` | 5 → | |
| S-037 | pending | `crates/store`, `crates/util` | 3 → | |
| S-038 | pending | `crates/store` | 2 → | |
| S-039 | pending | `crates/store` | 1 → | |
| S-040 | pending | `crates/engine` | 3 → | |
| S-041 | pending | `crates/engine` | 4 → | |
| S-042 | pending | `crates/testkit` | 4 → | |
| S-050 | pending | `crates/gateway`, `crates/core` | 11 + 9 → | tool surfaces in core |
| S-051 | pending | `crates/gateway` | 25 → | |
| S-052 | pending | `crates/gateway` | 12 → | |

Commit-check correction (S-007): the archived checker counted distinct IDs, allowing the same step twice. A separate fix counts occurrences and preserves ASCII digit matching.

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

## Notes for the next session
- **Resume with the Rust port** (table above), then S-053 (taint tracking) → S-059 and Phase 5 (S-060 → S-065) to reach **M1**.
- Next Rust port step: **S-015** lease rules in `crates/core`; read PLAN S-015, SPEC §6.3/INV-09, and the archived source/tests first. S-014 is complete: 38 cron/trigger tests preserve all 19 archived cases/assertions plus bundled DST, exact eight-year lookahead, full Temporal future range, JS scalar/glob/hash and scheduling boundary regressions. S-015 and every later Rust step remain unported. S-013's 103 task tests, S-012 schema freshness checks and D-37/ADR-0014 Unicode constraints remain intact.
- Current Rust APIs: protocol primitives/entities/schema exports, repository checks, core task graph/transition/ownership and cron/trigger functions (see `crates/core/README.md`). Core now has 141 tests; the full workspace has 246 tests plus one doctest. Default checks remain offline. `TimeZone::to_jiff()` uses bundled data and accepts fixed offsets. Cron folds far-future Gregorian/POSIX time-zone cycles into 8000–8399 to preserve Temporal's range and retains actual Temporal-limit errors. Schedule/deadline evaluation returns `Result`; cron parsing is stateless. `batch_window_start` returns `f64`, retaining a numeric NaN for zero windows; positive windows and event keys remain exact through the safe-integer boundary. `serde_json` enables `float_roundtrip` to prevent numeric payload dedupe drift. New `jiff`/`serde_json` core dependencies reuse workspace pins; `sha2` 0.10.9 and `hex` 0.4.3 plus all 9 new transitive lock entries satisfy the seven-day release-age rule. Existing `jiff-core` 0.1.4 and `jiff-tzdb` 0.1.9 pins remain unchanged.
- The finite-JSON-number helper `pub(crate) fn js_number_string(f64) -> String` in `crates/core/src/trigger.rs` is reusable by later pure core formatting (S-016 remains unimplemented). It uses the pinned JSON shortest-decimal formatter plus JS exponent cutoffs/signs, with six exact midpoint regressions and a separate 19,990-value Node oracle comparison.
- TypeScript reference: `git show ts-daemon-archive:<path>`, or a read-only worktree of that branch outside this repo.
- Archived TypeScript MCP reference only (S-050, `packages/runtime` on `ts-daemon-archive`; Rust gateway/SDK integration is not ported yet): `@modelcontextprotocol/sdk` resolves to 1.32.2 under the 7-day release-age rule (upstream Codex pins 1.32.0). Its `LATEST_PROTOCOL_VERSION` is `2025-11-25`; `SUPPORTED_PROTOCOL_VERSIONS` adds 2025-06-18, 2025-03-26, 2024-11-05, 2024-10-07. Server side: `dist/esm/server/{index,mcp,streamableHttp}.js`. Plan: gateway = one loopback `node:http` server routing `/mcp/<sessionId>` with a constant-time bearer check, low-level `Server` + stateless `StreamableHTTPServerTransport` per request; tools sorted by name and pinned to a capability version (revocations apply immediately; additions need a version bump). Record the pinned revision/SDK in the S-055 ADR.
- Archived TypeScript design hooks (reference only; the APIs listed in this bullet are not implemented in Rust yet): `FakeEngine` takes a `ToolInvoker` (wire it to an MCP client of the session gateway at S-050); policy (`evaluatePolicy`), grant matching, action lifecycle and `payloadHash` are in `core`; repositories for actions/grants/alerts/audit exist; `recoverOnOpen` exists for S-064; `Timers` port + `FakeClock` exist for the scheduler (S-061).
- Archived scenario tests (SC-01…SC-03) live in `packages/testkit/test/` on `ts-daemon-archive`; the Rust port will use `crates/testkit/tests/` when its step lands. The Rust testkit and daemon are not implemented yet.
- No current blocker. Later owner-gated items (D-22, D-27, D-28, S-085, S-097, S-105, …) are beyond M1.
- Upstream inspection (S-001, shallow clone of `openai/codex` HEAD `d32c2ba608b18f82c92cb266ab51060d4059212c`, 2026-11-17): `codex-rs/` is a 174-crate Cargo workspace pinned to Rust 1.99.1; licence Apache-2.0 with a `NOTICE` file. The normal-dependency closure of `codex-core` + `codex-login` is 97 crates. It excludes `cli`, `tui`, `exec`, `app-server` and `app-server-client`, but **includes `codex-app-server-protocol`** (types only; `core` uses `TurnStatus`, `ThreadHistoryBuilder`, `ServerNotification`, `build_turns_from_rollout_items`, `ThreadArchivedNotification` in 5 files). S-080 must decide whether to retain that types crate or patch the 5 call sites; it is not the App Server implementation.
- Data-model details decided in S-011 (spec silent): model roles are `base`/`specialist_code`/`specialist_analysis` mapped by config to families `luna`/`terra`/`sol` (no Astra family; Astra-looking model IDs rejected); effort is an open slug validated against account capabilities (upstream has none…ultra/persistent/custom); `Metric` is provider/estimated/unavailable; message content is inline text or an artifact ref; skills are per Chum (`SkillVersion.chumId`).
- Current layout: Cargo workspace with protocol entities, core task rules, and xtask; further crates appear only in their port steps. The pnpm `packages/` layout is archived TypeScript history only. The reduced Rust harness workspace arrives under `harness/` at S-081; rationale is in `AGENTS.md`.
- Current repository toolchain: pinned Rust 1.99.1 via rustup, with rustfmt/Clippy. The Node/pnpm toolchain described in archived TypeScript work is not part of this Rust workspace.
