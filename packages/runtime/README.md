# @openchums/runtime

**Purpose.** The `openchumsd` runtime: everything that does I/O. Subsystems are directories with enforced
boundaries (`pnpm deps`); only `src/daemon` (the composition root) wires them together.

| Directory | Component | Status |
| --- | --- | --- |
| `src/store` | SQLite + filesystem persistence, migrations, repositories, secret store, recovery | S-030 → S-039 |
| `src/engine` | `AgentEngine` adapters: event validation, turn runner, E1–E6 contract suite (fake engine from S-041) | S-040 → |
| `src/util` | Shared helpers usable by every subsystem (`redact`, `Timers`, `systemClock`) | as needed |

**Public API.** `src/index.ts` re-exports each subsystem's `index.ts`.
- `store/db.ts` — `openDatabase` (WAL, foreign keys, `transaction` with nesting), `journalMode`.
- `store/migrate.ts` — forward-only `migrate` runner with `schema_migrations`.
- `store/home.ts` — `initHome`, `homeLayout`, `chumLayout`, `initChumDirs` (§4.5 layout, private permissions).
- `store/migrations/` — `MIGRATIONS` (append-only; one file per migration).
- `store/json.ts` — row convention: constraint/query columns plus the full entity in `data`, validated on read.
- `store/repos-chum.ts` — `chumRepository`, `responsibilityRepository`, `triggerRepository`.
- `store/repos-work.ts` — `eventRepository` (unique source+external id), `taskRepository` (unique idempotency
  key, immutable identity), `leaseRepository` (core lease rules inside an IMMEDIATE transaction).
- `store/repos-conversation.ts` — `sessionRepository` (+ foreground pointer), `messageRepository` and `eventStream`
  with per-Chum counters incremented inside the inserting transaction (gap-free).
- `store/repos-memory.ts` — `memoryRepository`: partial unique index (one active record per subject), FTS5 search
  ordered by bm25 then recency/use then id (deterministic), `ftsQuery` sanitiser, real deletion, history.
- `store/repos-content.ts` — `skillStore` (write-once read-only version directories, `skillContentHash` over files +
  immutable meta, status mutable in the DB only, verified reads) and `artifactStore` (content-addressed, verified).
- `store/files.ts` — `safeRelativePath`, atomic writes, verified reads.
- `store/repos-control.ts` — `actionRepository` (immutable tool/payload hash/idempotency key, unique key,
  grant execution counts), `grantRepository`, `alertRepository`, `connectorRepository`, `auditLog` (append-only:
  no update/delete in the API and SQLite triggers refuse both).
- `store/secrets.ts` — `keychainSecretStore` (Secret Service via `secret-tool` / macOS `security`, values over
  stdin), `encryptedFileSecretStore` (AES-256-GCM vault, scrypt key from a start-time passphrase), `keychainAvailable`.
- `store/repos-routing.ts` — `routingRepository` (routes, interned immutable prefix versions, per-family continuation
  state) and `usageRepository` (metric availability preserved).
- `store/recovery.ts` — `recoverOnOpen`: `executing` actions → `in_doubt` (never retried), expired leases released.
- `util/redact.ts` — `registerSecret` / `redact`: every secret the store touches is registered and scrubbed from
  any text before it is logged (INV-05).

- `engine/turn.ts` — `validatedEvents` (schema-checked), `runTurn` (folds a turn; policy answers approvals, default deny).
- `engine/contract.ts` — `runEngineContract(harness)`: E1–E6 checks as data, shared by the fake engine, the Codex
  bridge and `doctor`.
- `engine/fake.ts` — `FakeEngine`: scripted turns (`say`, `call`, `approve`/`onApprove`, `fail`, `usage`, `wait`), tool calls
  through an injected `ToolInvoker` (the gateway's MCP client in the running system), explicit auth/model/effort
  failures, reports only the counters it is configured to report. Passes the contract suite.

**Dependencies.** `@openchums/protocol`, `@openchums/core`, `zod` (schema types in generic helpers), Node built-ins
(`node:sqlite`, `node:fs`, …).

**Invariants/scenarios.** INV-05 (secrets outside SQLite), INV-07 (runtime owns truth), INV-08 (uniqueness in the
database). SC-01–SC-03 at M1.

**Validation.** `pnpm check`. Tests use temporary directories and never touch a real home.
