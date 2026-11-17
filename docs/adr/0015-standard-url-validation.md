# ADR-0015: Standard URL parsing at the engine boundary

- Status: Accepted (default, reversible)
- Date: 2026-11-17
- Decision IDs: D-36 · Step: S-023 (Rust port)

## Context

The archived `SessionSpec.gateway.url` uses Zod's URL validation, which delegates to the WHATWG URL parser.
A hand-written absolute-URL recognizer rejected valid inputs such as `http:example.com` and `x:`, while
accepting malformed authorities. Preserving that existing boundary requires URL parsing rather than a
scheme-prefix check. Endpoint strings remain unchanged after validation.

## Decision

Allow the pure `url` crate in `openchums-protocol` and use `Url::parse` for validation. Pin 2.5.8, already
required by the official MCP SDK's dependency closure. Disable default features on the direct dependency.
Update the dependency gate to permit it in protocol alone; core's existing allowlist is unchanged.

## Consequences

This extends the protocol dependency allowlist without adding I/O, runtime, MCP or HTTP dependencies to
protocol. Wire fields and storage formats stay the same. Regression tests cover opaque schemes, WHATWG
HTTP normalization acceptance, surrounding ASCII whitespace and malformed authorities. The validator
retains the caller's original string; actual MCP transport policy remains the gateway's responsibility.
