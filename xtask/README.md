# Repository tooling

Runs the offline repository gate (PLAN §1, SPEC §4.6). It contains no daemon logic.

Public entry point: `cargo xtask check`, implemented in `src/main.rs`.
It runs formatting, Clippy for all targets and workspace tests, stopping on failure.
Dependency and schema checks are added in S-006 and S-012.

Dependencies: Rust standard library only. Validation: `cargo xtask check`.
