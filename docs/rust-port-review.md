# Rust port review handoff

The Rust rewrite through S-052 is complete on local `rust-port`: implementation `3da8d79`, separate
FakeEngine approval-wait fix `dbb9e0a`, followed by the final S-052 documentation commit. The owner requested
one continuous, parallel implementation batch and will arrange Opus 5.5 review. This document does not claim
independent approval. S-053 and later work remains outside this change.

## Review entry points

Read AGENTS.md, SPEC.md, PLAN.md, ADR-0011…0015 and the component READMEs. Compare:

```sh
git diff --stat 4938233..HEAD
git diff 536f78a..HEAD
git show ts-daemon-archive:packages/core/src/action.ts
cargo xtask check
cargo xtask check-commits 4938233..HEAD
```

`4938233..HEAD` covers the full rewrite; `536f78a..HEAD` covers the final batch. The archived TypeScript
reference is protected at `ed40fbc1506ab1c95ff7ba286519c8ca7d764034`, also the untouched `main` tip.
Use `git show ts-daemon-archive:<path>` or create a detached reference worktree outside this repository.
No push, publish, merge, remote changes or system-package installation occurred.

## Step inventory

All 455 expanded archived cases retain their assertions in Rust. Counts reflect actual registered tests,
not input rows: task/action state pairs, entity fixtures, grant refusal rows and defective engines are expanded.
The SIGKILL child helper is listed separately and does not stand in for an archived case.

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
| S-052 | (this) | `crates/gateway runtime_tools; crates/testkit tests` | 12 → 12 + 3 codec/schema | Six strict chum.* tools with owner/isolation/authority/secret tests and integral-number JSON parsing. |

The S-052 row's `(this)` denotes the final documentation commit; implementation is `3da8d79`.
The full test count is **581 tests plus one compile-fail doctest**, with no failures or ignored tests.
The current `xtask` count includes dependency-boundary tests allocated alongside the generator and URL changes.

## Source and assertion mapping

| Archived source/tests | Rust location |
| --- | --- |
| `scripts/lib`, `scripts/test` | `xtask/src`, `xtask/tests` |
| `protocol/src/{ids,time,errors,result,ports,entities,engine}.ts` | `crates/protocol/src`, `crates/protocol/tests` |
| `core/src`, `core/test` | Matching snake_case modules and `*_tests.rs` in `crates/core/src`; task tests in `crates/core/tests` |
| `runtime/src/store`, `runtime/test/store-*.test.ts` | `crates/store/src`, `crates/store/tests` |
| `runtime/src/util` | `crates/util/src` |
| `runtime/src/engine`, contract/fake tests | `crates/engine/src`, `crates/engine/tests` |
| `testkit/src`, `testkit/test/testkit.test.ts` | `crates/testkit/src`, `crates/testkit/tests/testkit.rs` |
| `core/src/tools.ts`, `core/test/tools.test.ts` | `crates/core/src/tools.rs` (13 tests) |
| `runtime/src/gateway/server.ts`, gateway endpoint tests | `crates/gateway/src/server.rs`, `crates/gateway/tests/server.rs`, `crates/testkit/tests/gateway_endpoint.rs` |
| `runtime/src/gateway/pipeline.ts`, all 25 pipeline cases | `crates/gateway/src/pipeline.rs`, `crates/testkit/tests/gateway_pipeline.rs` |
| `runtime/src/gateway/runtime-tools.ts`, all 12 cases | `crates/gateway/src/runtime_tools.rs`, `crates/testkit/tests/runtime_tools.rs` |

Critical retained checks include all 81 task and 81 action transition pairs; six approval-content mutations;
all 14 grant-refusal input rows; 2,400 policy combinations; Paris/New York gaps and overlaps; canonical JS
float/UTF-16 hash vectors; independent-connection lease contention and concurrent gap-free sequences; FTS5
ordering and deletion; immutable skill/artifact tamper detection; append-only audit triggers; a secret scan
of every home byte; a real SIGKILL inside an uncommitted SQLite transaction; four deliberately defective
engine adapters; and real standard MCP paths into both approval and direct-read execution.

## Verification

`cargo xtask check` passed: dependency graph/source purity, generated schema freshness, formatting,
all-target Clippy with `-D warnings`, and the entire offline workspace suite. A fresh post-documentation
run confirms the final tree. Default tests use no credentials or external network; loopback HTTP is real.

| Test target | Passed |
| --- | ---: |
| Running unittests src/lib.rs | 246 |
| Running tests/task.rs | 103 |
| Running tests/engine.rs | 13 |
| Running unittests src/lib.rs | 3 |
| Running tests/server.rs | 11 |
| Running unittests src/lib.rs | 35 |
| Running tests/entities.rs | 61 |
| Running tests/content.rs | 7 |
| Running tests/database.rs | 8 |
| Running tests/memory_control.rs | 11 |
| Running tests/recovery.rs | 3 |
| Running tests/repositories.rs | 13 |
| Running tests/routing.rs | 1 |
| Running tests/secrets.rs | 3 |
| Running tests/gateway_endpoint.rs | 1 |
| Running tests/gateway_pipeline.rs | 25 |
| Running tests/runtime_tools.rs | 12 |
| Running tests/testkit.rs | 4 |
| Running unittests src/lib.rs | 2 |
| Running unittests src/lib.rs | 15 |
| Running tests/gen.rs | 4 |
| Doc-tests openchums_protocol | 1 |

Last lines of the completed gate:

```text
   Doc-tests openchums_util

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests xtask

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

All seven migration SQL strings were independently compared byte-for-byte with the archive. No tracked
TypeScript or Node/pnpm toolchain files remain. Protected refs and working-tree cleanliness were verified
at handoff. The final full port log follows; the final docs commit necessarily appears only in live git log.

```text
dbb9e0a fix(engine): unblock approval waits when sessions stop [S-041]
3da8d79 refactor(port): complete remaining Rust implementation [S-052]
536f78a fix(core): preserve zero-window batch NaN behavior [S-014]
ceae2e1 refactor(core): port cron and trigger evaluation to Rust [S-014]
9c0543a refactor(core): port task transitions and ownership to Rust [S-013]
b11742c refactor(xtask): port schema documentation generation to Rust [S-012]
1e22cbd test(protocol): verify owner-approved Unicode rejection [S-011]
1463e22 fix(protocol): preserve exact credential field assertion [S-011]
26e9231 refactor(protocol): port entity schemas to Rust [S-011]
1c9e614 fix(protocol): preserve archived timezone acceptance [S-010]
06ef5ab refactor(protocol): port validated primitives to Rust [S-010]
3a335c5 fix(repo): reject repeated step identifiers in commit subjects [S-007]
7121b15 refactor(repo): port commit checks and CI to Rust [S-007]
5d2f986 refactor(repo): enforce Rust dependency and purity boundaries [S-006]
1f311da refactor(protocol,core): create Rust crate boundaries [S-005]
9f33a76 chore(repo): replace TypeScript tooling with Cargo and xtask [S-003]

```

## Dependency pins and SDK decision

| Workspace dependency | Exact version |
| --- | --- |
| `serde` | `1.0.229` |
| `schemars` | `0.8.22` |
| `thiserror` | `2.0.17` |
| `jiff` | `0.2.41` |
| `serde_json` | `1.0.154` |
| `regex` | `1.12.3` |
| `sha2` | `0.10.9` |
| `hex` | `0.4.3` |
| `rusqlite` | `0.41.1` |
| `tokio` | `1.54.1` |
| `rmcp` | `3.5.1` |
| `axum` | `0.8.9` |
| `base64` | `0.22.1` |
| `rand` | `0.9.5` |
| `subtle` | `2.6.1` |
| `aes-gcm` | `0.11.1` |
| `scrypt` | `0.12.0` |
| `tempfile` | `3.23.0` |
| `tower` | `0.5.3` |
| `reqwest` | `0.13.2` |
| `url` | `2.5.8` |

`rmcp` 3.5.1 is the published version matching the pinned upstream manifest at Codex
`d32c2ba608b18f82c92cb266ab51060d4059212c` (SDK revision
`98a54789b80110ad210495c4ad845c89e1980471`). Server code explicitly selects stateless mode
(`legacy_session_mode(false)`) and JSON responses (`json_response(true)`), with standard SDK SSE fallback.
Real SDK tests accept dotted names, list/call tools, verify auth/Host isolation and execute the FakeEngine
end-to-end. S-055 still writes the formal MCP ADR. `rusqlite` uses bundled SQLite per ADR-0013.

Every one of 214 locked registry packages was checked against local registry publication timestamps and
checksums, using the conservative 2026-11-10 UTC cutoff. Too-recent transitives were downgraded to eligible
`bumpalo` 3.20.3, `cc` 1.11.1, `errno` 0.3.14, `mio` 1.2.4, `rand` 0.10.3 and `uuid` 1.29.2. Existing
`jiff-core` 0.1.4 / `jiff-tzdb` 0.1.9 pins remain. No dependency or toolchain upgrade is required to run checks.

## Deviations and corrections

- **Workflow:** at the owner's explicit request, remaining steps use one integrated implementation commit,
  focused parallel component checks and a final workspace gate rather than separate implementation/reviewer
  cycles. Batched assertion ports were verified together; a one-test-at-a-time TDD history is not claimed.
  No reviewer agents were dispatched in this batch. Detailed local worker reports remain in ignored
  `.superpowers/sdd/rewrite/batch-{core,store,engine}-report.md`.
- **Owner-approved Unicode policy:** D-37/ADR-0014 rejects malformed JSON Unicode (`1e22cbd`) rather than
  maintaining JavaScript's unpaired surrogates. Valid-Unicode bounds still count UTF-16 units. Context and
  generated-title truncation keeps scalar boundaries; when the archived slice split a surrogate pair, Rust
  can retain one fewer code unit. There is no replacement or custom lossless UTF-16 layer.
- **Vault encoding:** version-1 JSON now carries base64 salt/nonce/authenticated ciphertext, encrypting the
  whole entry map with AES-256-GCM/scrypt. This differs from the unused TS vault as explicitly allowed in
  the rewrite brief (`3da8d79`). Keychain values remain stdin-only. No installed data is migrated.
- **Pure URL dependency:** ADR-0015 permits `url` in protocol to preserve existing WHATWG validation rather
  than retain a hand-written recognizer. The original endpoint string is preserved. Core's allowlist stays
  unchanged (`3da8d79`).
- **Native API representation:** validated newtypes, native Result/enums/borrowed IDs and boxed async ports
  replace TS interfaces. Undefined, non-finite and exotic JS values have no Rust JSON-value representation;
  optional absence/null distinctions remain enforced. SQLite/MCP/file errors use redacted or content-free
  Rust diagnostics; success/failure modes and public JSON shapes remain unchanged (`3da8d79`).
- **Archived FakeEngine bug fixed separately:** a stream already waiting for an approval answer previously
  hung after interrupt/close. The port retains that behavior in `3da8d79`; a new regression first timed out,
  then passes after `dbb9e0a`, proving interrupted completion and zero gated connector calls for both paths.
- **Earlier corrections:** `3a335c5` rejects repeated subject step IDs; `1c9e614` preserves Intl fixed offsets
  and timezone acceptance; `1463e22` restores the exact lowercase credential-field exemption; `536f78a`
  preserves zero-window numeric NaN. S-014's `ceae2e1` also enables existing serde_json float-roundtrip support
  to prevent JS number/dedupe drift. All remain covered.
- **Compatibility corrections during this batch:** insertion-ordered lease sweep/error lists, signed
  pre-epoch local-midnight SQL cutoffs, canonical tool equality for 1 versus 1.0, and integral argument-limit
  spellings preserve TS behavior (`3da8d79`). The latter canonical-equality and argument-codec regressions
  were observed failing before their fixes. No SQL migration or stored/wire entity format changed.

## Remaining scope and review focus

Nothing in the requested S-003…S-052 port remains intentionally unported or blocked. This is not M1 or a
finished launchable daemon: composition, connectors, taint tracking, services, the harness and live account
verification belong to later steps. Linux/POSIX behavior is exercised; macOS keychain argv behavior is ported
with an injected runner and has not been live tested. No actual model, entitlement, sandbox or cache-hit
claim is made. Specialist transport model IDs remain the archived placeholders until S-084/S-085.

Retained archived limitation: the context total-budget pass shrinks only changing sections; a caller who
sets a custom total below all stable-section budgets may exceed it. Defaults satisfy existing guarantees.
Finite calendar/number oracle vectors are regression evidence, not exhaustive proof over every possible input.

For Opus review, prioritize approval hash/outbox binding and current authority, at-most-once/in_doubt paths,
SQL transaction nesting and sequence atomicity, file immutability/path checks, credential redaction, URL and
Unicode validation, numeric canonicalization, time-zone range boundaries and full archived assertion parity.
Report concrete gaps against source and the spec; keep S-053+ feature requests separate.
