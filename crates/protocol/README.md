# protocol

Purpose: validated language-neutral protocol primitives and entities (SPEC §4.6, §5).

Public API: `src/lib.rs`; this skeleton is extended by the next port steps.

Dependencies: no workspace crates; only the AGENTS.md pure protocol allowlist.

Invariants: INV-05, INV-18 through validated boundary types.

Validation: `cargo test -p openchums-protocol`, `cargo xtask check` (offline).
