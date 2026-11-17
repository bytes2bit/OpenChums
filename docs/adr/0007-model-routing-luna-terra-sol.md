# ADR-0007: Configurable Luna base with Terra/Sol escalation; never Astra

- Status: Settled (owner); the Sol specialist is amended by ADR-0026 (GPT-6.2 Sol)
- Date: 2026-11-17
- Decision IDs: D-34 · Step: S-008

## Context
SPEC §7.5, INV-18.

## Decision
Base role: `gpt-luna-6` (configurable within the supported set). Specialists: GPT-6.1 Terra (difficult code/tool
workflows) and GPT-6.1 Sol (difficult analysis/planning/review) — role assignment is a default. The router stays
on base, raises supported effort when useful, escalates when the task needs it, records why, caps escalation and
returns routine work to base. Astra is never selected by any route or fallback. Display names map to transport IDs
by configuration validated against the account, never by guessing.

## Consequences
Routing is rules-based plain code (S-024); the transport ID mapping is validated at setup (S-084/S-085).
