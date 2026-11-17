# ADR-0004: SQLite plus filesystem under one home directory

- Status: Accepted (default, reversible until M1)
- Date: 2026-11-17
- Decision IDs: D-09 · Step: S-008

## Context
SPEC §4.5: one directory holds an installation; backup is stop–copy–start.

## Decision
Records in SQLite (WAL mode) at `$OPENCHUMS_HOME/openchums.db`; skills, artifacts and archives on the filesystem
under the same home. Secrets in the OS keychain or an encrypted file, never in SQLite rows (INV-05). The driver
choice is recorded at S-030.

## Consequences
Uniqueness and one-active-record rules are enforced by database constraints, not only by code.
