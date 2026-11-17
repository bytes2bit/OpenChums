# ADR-0013: SQLite driver is `rusqlite` with bundled SQLite

- Status: Accepted (default, reversible); supersedes ADR-0010
- Date: 2026-11-17
- Decision IDs: D-09 · Step: S-030 (Rust port)

## Context
ADR-0012 moves the daemon to Rust. The store needs SQLite with WAL, FTS5, transactions, `STRICT` tables and no
network. It also needs a synchronous API, because the repository ports and their multi-step atomic writes are
synchronous. Candidates are `rusqlite`, which is synchronous and has a `bundled` feature that compiles SQLite into
the binary, and `sqlx`, which is async and is what upstream Codex uses for its own state.

## Decision
- Use `rusqlite` with the `bundled` feature, so every host runs the same SQLite build independent of the system
  library. FTS5 must be available; a store test proves it.
- Keep the same pragmas: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON` and `busy_timeout=5000`.
- Writes use `BEGIN IMMEDIATE`, and nested `transaction` calls join the outer one. Tables are `STRICT`.
- Migrations 0001 to 0007 carry over verbatim as SQL.
- Rows keep the existing convention: constraint and query columns plus the full entity as JSON in `data`,
  validated whenever it is read.

## Consequences
- Async callers reach the store through `spawn_blocking` or a dedicated store thread, keeping transactions short.
- The harness is a separate Cargo workspace (ADR-0012), so its `sqlx`/`libsqlite3-sys` cannot conflict with ours
  through Cargo's single-`links` rule.
