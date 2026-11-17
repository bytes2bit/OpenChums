# ADR-0009: Repository structure chosen by the implementing agent

- Status: Settled (owner) for delegation; Accepted (default) for the chosen layout
- Date: 2026-11-17
- Decision IDs: D-36 · Step: S-008

## Context
SPEC §4.2, PLAN §2. The owner delegated layout to the agent that begins implementation.

## Decision
The layout, its rationale and dependency rules are recorded in root `AGENTS.md` and enforced by
`cargo xtask deps` (S-006). Since ADR-0012 it is one root Cargo workspace whose crates are the logical components:
`openchums-protocol`, `openchums-core` (pure), `openchums-util`, `openchums-store`, `openchums-engine`,
`openchums-gateway`, `openchums-testkit`, with later crates for the connector host, services and the daemon. It also
holds `xtask` for repository tooling, `connectors/*`, and `harness/` as a separate Cargo workspace for the reduced
Codex fork. Crates are created only when a step needs them. The first, TypeScript layout is on branch
`ts-daemon-archive`.

## Consequences
Later steps may refine the layout (e.g. after S-080/S-081 extraction evidence) by updating `AGENTS.md` and the
checker in the same commit; routine changes need no owner approval.
