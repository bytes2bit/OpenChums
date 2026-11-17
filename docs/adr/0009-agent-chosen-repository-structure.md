# ADR-0009: Repository structure chosen by the implementing agent

- Status: Settled (owner) for delegation; Accepted (default) for the chosen layout
- Date: 2026-11-17
- Decision IDs: D-36 · Step: S-008

## Context
SPEC §4.2, PLAN §2. The owner delegated layout to the agent that begins implementation.

## Decision
The layout, its rationale and dependency rules are recorded in root `AGENTS.md` (S-002) and enforced by
`pnpm deps` (S-006): `packages/protocol`, `packages/core` (pure), `packages/runtime` (store, engine, gateway,
connector host, services, daemon as directories with enforced boundaries), `packages/testkit`, `connectors/*`,
and `harness/` for the reduced Rust fork. Packages are created only when a step needs them.

## Consequences
Later steps may refine the layout (e.g. after S-080/S-081 extraction evidence) by updating `AGENTS.md` and the
checker in the same commit; routine changes need no owner approval.
