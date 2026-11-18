# ADR-0044 — Reporting how model discovery ended

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: D-33, D-34, E6, INV-05, INV-18, SC-31 · Step: S-085b

## Context

The first live S-085 run signed in but reported no models. The bridge returned the same empty list whether the catalog read failed or the catalog listed none of the configured IDs, so the run could not establish the account's entitlements. E6 requires auth, entitlement and quota to surface explicitly, and §16 says `doctor` checks subscription entitlements and model mappings.

## Decision

`EngineCapabilities` gains an optional `discovery` object:

- `outcome`: `listed`, `not_attempted` (signed out), `auth_required`, `access_denied`, `subscription_limited`, `rejected` (any other 4xx), `unavailable` (network, redirect or 5xx) or `invalid_catalog`.
- `httpStatus`: the provider's status when it answered with an error.
- `catalog`: the model IDs the catalog listed, at most 64, never Astra.

It carries no provider prose or credentials. Engines that read no catalog omit it, so older frames stay valid. When the configured roles fail validation, the runtime's `models` health check now says why: what the catalog listed, or how the read failed.

## Consequences

A live run or `openchums doctor` shows whether a missing model is a failed read, a refused request or an ID the account's catalog lacks. The catalog list is the account's own model names; it never contains secrets. Revisit if a catalog lists more than 64 models.
