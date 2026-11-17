# core

Purpose: pure domain rules and port traits (SPEC §4.2); I/O belongs to outer implementations.

Public API: `src/lib.rs`; this skeleton is extended by the next port steps.

Dependencies: openchums-protocol and the AGENTS.md pure dependency allowlist.

Invariants: INV-02/03/06/08/09/10/11/13/15/17/18 as domain modules land.

Validation: `cargo test -p openchums-core`, `cargo xtask check` (offline).
