# Repository tooling

Runs the offline repository gate (PLAN §1, SPEC §4.6). It contains no daemon logic.

Public entry point: `cargo xtask check`, implemented in `src/main.rs`.
It runs formatting, Clippy for all targets and workspace tests, stopping on failure.
`cargo xtask deps` checks Cargo metadata and scans core source before the gate.
Schema checks are added in S-012.

Dependencies: serde_json parses Cargo metadata; regex implements source boundary patterns. Validation: `cargo xtask check`.
