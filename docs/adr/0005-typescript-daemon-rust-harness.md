# ADR-0005: TypeScript/Node daemon, Rust/Cargo harness and bridge

- Status: Superseded by [ADR-0012](0012-rust-daemon.md) (owner decision: the daemon is Rust)
- Date: 2026-11-17
- Decision IDs: D-10 · Step: S-008

## Context
SPEC §4.6. The retained Codex harness is Rust; the daemon and SDKs are TypeScript.

## Decision
- Daemon, SDKs, connectors: TypeScript on Node 26 LTS, pnpm 12 workspace, strict TypeScript 7 typechecking.
  Node runs `.ts` sources directly through type stripping, so only erasable syntax is used and there is no build
  step in development. Vitest for tests; Biome for lint and format (one tool instead of ESLint + Prettier).
- Harness and headless bridge: Rust/Cargo under `harness/`, toolchain pinned to the upstream
  `rust-toolchain.toml` at the imported commit (1.99.1 at the S-001 inspection).
- Shared schemas in `packages/protocol` define OpenChums data and bridge messages; Rust bindings/validation are
  generated from them at S-081. The harness is not ported to TypeScript.

## Consequences
Root `pnpm check` must include Rust format/lint/build/tests and bridge schema checks once `harness/` exists.
