# ADR-0001: Harness-only source fork of OpenAI Codex

- Status: Settled (owner)
- Date: 2026-11-17
- Decision IDs: D-04 · Step: S-008

## Context
SPEC §1 and §4.3 make a source fork of `openai/codex` the agent foundation. Earlier drafts proposed wrapping the
upstream App Server; the owner rejected that.

## Decision
Fork `openai/codex` at a pinned commit and retain only the harness: agent loop, request/stream handling,
ChatGPT subscription auth and refresh, model capability discovery, context/compaction primitives, tool dispatch,
sandbox and approval hooks, and the crates those paths need. Exclude the upstream CLI/TUI, GUI, App Server
implementation and unrelated features. Never require an installed `codex` executable. An OpenChums-owned headless
Rust bridge connects the harness to the daemon (a separate process; ADR-0012) over a versioned IPC contract (`AgentEngine`, §4.3).
The engine interface exists for tests (fake engine) and integration, not to substitute for the fork.

## Consequences
- S-080 inventories retained/excluded paths with provenance and licences; S-081 imports into `harness/`.
- Initial evidence (S-001): the `codex-core` + `codex-login` closure is 97 of 174 crates and excludes `cli`,
  `tui`, `exec`, `app-server`, but includes the `codex-app-server-protocol` types crate. S-080 decides whether that
  types-only crate is retained or its five call sites in `core` are patched. Retaining *types* is not retaining the
  App Server implementation.
- An extraction that proves impossible blocks integration; there is no App Server fallback.
