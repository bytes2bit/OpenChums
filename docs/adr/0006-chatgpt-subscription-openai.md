# ADR-0006: ChatGPT-subscription OpenAI inference first

- Status: Settled (owner)
- Date: 2026-11-17
- Decision IDs: D-33 (D-29 deferred) · Step: S-008

## Context
SPEC §1, §4.7, INV-18.

## Decision
Initial inference uses an eligible ChatGPT subscription through the retained Codex auth and OpenAI transport.
OpenChums owns onboarding, refresh, sign-out and account selection. Auth secrets stay in the runtime secret store
and the trusted transport. Missing entitlement, expired login or exhausted limits produce specific blocked reasons
(`auth_required`, `model_unavailable`, `subscription_limited`) with recovery guidance. No account rotation, no
silent switch to API-key billing or another provider.

## Consequences
Public API documentation informs design but proves nothing about the subscription path; S-085 verifies it live.
