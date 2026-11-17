# ADR-0010: SQLite driver is Node's built-in `node:sqlite`

- Status: Superseded by [ADR-0013](0013-sqlite-driver-rusqlite.md) (Rust port)
- Date: 2026-11-17
- Decision IDs: D-09 · Step: S-030

## Context
The store needs SQLite with WAL, FTS5 (memory search, S-034), transactions and no network. Candidates:
`better-sqlite3` (native addon, needs a build step and a prebuilt binary per Node ABI) and Node's built-in
`node:sqlite` (`DatabaseSync`).

## Decision
Use `node:sqlite`. On the pinned Node 26 LTS it loads without an experimental warning, bundles SQLite 3.54 with
FTS5, and is synchronous like `better-sqlite3`. No native dependency, no install scripts, nothing to rebuild when
Node updates. Connections run `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`;
writes use `BEGIN IMMEDIATE` transactions; tables are `STRICT`.

## Consequences
- Repository ports are synchronous (`core/src/ports.ts`), which keeps multi-step writes inside one transaction.
- If `node:sqlite` regresses or lacks a needed feature, `better-sqlite3` has a near-identical API; the switch is
  confined to `packages/runtime/src/store`.
