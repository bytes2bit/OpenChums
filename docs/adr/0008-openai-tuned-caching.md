# ADR-0008: OpenAI-tuned caching with bounded per-model continuations

- Status: Settled (owner)
- Date: 2026-11-17
- Decision IDs: D-35 · Step: S-008

## Context
SPEC §7.6, INV-17, G6.

## Decision
Stable, versioned, deterministically serialized prefixes (instructions, ordered tool schemas) precede changing
content; per-model bounded continuations survive specialist work; effort changes use appended updates only when
supported, otherwise an explicit recorded boundary; only provider cache controls verified on the subscription path
are used. Caching never replaces durable state, validation, approvals or permissions. Savings are claimed only from
measured subscription behaviour; missing counters are "unavailable", never zero.

## Consequences
Context assembly (S-021) and cache plans (S-025) are pure, testable code; live replay (S-097) is required for M4.
