# ADR-0012: The daemon is written in Rust (owner decision)

- Status: Settled (owner); supersedes ADR-0005
- Date: 2026-11-17
- Decision IDs: D-10 (now an owner decision), D-36 · Step: S-008 (Rust port)

## Context
D-10 defaulted to a TypeScript/Node daemon beside the Rust harness, and S-003 to S-052 were first built that way.
That code is kept on the local branch `ts-daemon-archive` (`ed40fbc`). The owner chose Rust for the daemon for
three reasons. It puts the daemon and the harness in one language. It allows a later Tauri desktop client, whose
backend is Rust, to ship the daemon natively as a sidecar or embedded library, with no Node runtime to bundle.
And it makes self-hosted deployment a single native binary.

## Decision
- **Language and toolchain.** Everything OpenChums writes is Rust, edition 2024, with the toolchain pinned in
  `rust-toolchain.toml` to 1.99.1, the same as upstream `codex-rs` at the inspected commit. That covers the daemon,
  domain logic, store, gateway, connector host, services, builtin connectors and repository tooling. One Cargo
  workspace sits at the repository root; repository tooling is an `xtask` crate run as `cargo xtask <cmd>`. Node
  and pnpm leave the repository. They come back only when a step needs them, such as a TypeScript connector SDK or
  the Tauri client's web frontend, each in its own directory with its own toolchain.
- **Crates as boundaries.** Logical components become separate crates, created only when a step needs them, so
  Cargo enforces the dependency rules at compile time. `cargo xtask deps` checks the crate graph against an
  allowlist and scans `openchums-core` for I/O, ambient time and randomness.
- **Harness unchanged (D-04).** The reduced Codex fork stays under `harness/` as its own Cargo workspace. This keeps
  upstream pins, lints and the lockfile isolated, makes rebasing easier, and avoids `links` conflicts such as
  `libsqlite3-sys`. The OpenChums headless bridge is a crate in that workspace that depends on
  `openchums-protocol` by path. The daemon runs the bridge as a child process over a versioned IPC contract, which
  gives E5 kill-tolerance, auth isolation and a sandbox boundary. The bridge messages are the shared serde types,
  so no cross-language code generation is needed.
- **MCP (D-05 unchanged).** The gateway server and every MCP client use the official Rust SDK, `rmcp`
  (`modelcontextprotocol/rust-sdk`). The S-055 ADR records the pinned version and the negotiated protocol revision.
- **Formats unchanged.** Stored and wire JSON keep the existing shapes: camelCase fields and the same enum strings,
  as in `docs/generated/entities.schema.json`. The Client API stays JSON-RPC 2.0 over WebSocket (D-07), so clients
  in any language (Tauri, mobile, web, CLI) are unaffected.
- **Embeddable composition root.** The daemon's wiring is a library crate with a thin `openchumsd` binary.

## Consequences
- `AGENTS.md` (layout, rules, commands, conventions), SPEC §4.3, §4.6, §18 and §19, and the commands in PLAN now
  describe the Rust state. `cargo xtask check` replaces `pnpm check`.
- S-003 to S-052 are ported step by step with their tests; `docs/progress.md` tracks the port.
- ADR-0010 (`node:sqlite`) is superseded by ADR-0013 (`rusqlite`). ADR-0011 is language-neutral and still holds.
- Third-party connectors remain ordinary MCP servers in any language (INV-13). The language of an optional
  connector SDK (§11.7) is decided at its step.
