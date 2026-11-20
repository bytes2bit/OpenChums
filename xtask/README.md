# Repository tooling

Runs the offline repository gate (PLAN §1, SPEC §4.6). It contains no daemon logic.

Public entry point: `cargo xtask check`, implemented in `src/main.rs`.
It checks dependency boundaries, generated documentation freshness, formatting, Clippy for all targets,
and workspace tests in that order, stopping on failure.
`cargo xtask deps` checks Cargo metadata and scans core source.
`cargo xtask gen` renders JSON Schema and Markdown for the eighteen protocol entities plus `Lease` and
`ContinuationState` to `docs/generated/`. Never edit those files by hand. `gen --check` reports missing or
stale files without changing them; `gen [--check] --root <directory>` selects another output root.
`src/schema_docs.rs` exposes the pure renderer and generation/check functions. Schemas are derived through
the public protocol API, expanded into independent schemas inside the versioned envelope, and ordered
deterministically. Whole safe-integer limits are emitted as exact JSON integers. Markdown describes
required input fields and defaults stay optional. Cross-field refinements remain runtime validation;
UTF-16 length annotations retain the wire convention, which standard JSON Schema length checks cannot
fully enforce.
`cargo xtask check-commits [<range>]` validates subjects (default all of HEAD);
`--file <msg>` validates a commit-message file for the local hook.

The [connector walkthrough](../connectors/walkthrough/README.md) shows how to use
`cargo xtask connector-dev`. The full gate runs `cargo xtask check-connector-boundary` for SC-21. It copies the tracked
working tree to a temporary directory, adds a renamed connector from the walkthrough, builds and
exercises it over stdio, then checks that only the connector package and shared `Cargo.lock` differ.
The check covers every runtime source path discovered in the copy, including relocated components.

Dependencies: `openchums-protocol` supplies public schemars schemas (the tooling-only workspace
exception); serde_json renders schemas and parses Cargo metadata; regex implements source boundary
patterns. The dev runner uses `rmcp` and `tokio` for standard MCP and `tempfile` for an isolated
working directory. Tooling may depend on protocol but no subsystem. No new registry dependency is introduced.
Validation: `cargo test -p xtask` covers boundary rules, commit messages, schema contracts and actual
generator CLI missing/fresh/stale/regeneration behavior; `cargo xtask check` runs the full offline gate.
