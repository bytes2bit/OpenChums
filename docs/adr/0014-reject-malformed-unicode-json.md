# ADR-0014: Reject malformed Unicode at JSON boundaries

- Status: Settled (owner)
- Date: 2026-11-17
- Decision IDs: D-37 · Step: S-011

## Context

The Rust port (ADR-0012) preserves the language-neutral entity shapes in SPEC §4.6 and §5. During S-011
review, actual JSON boundary probes found a compatibility difference: the archived TypeScript
`JSON.parse` plus `z.string()` accepts lone escaped UTF-16 surrogates, while Rust `String` and
`serde_json` reject them before entity validation. Preserving that edge would require a custom lossless
UTF-16/JSON representation. The owner explicitly chose rejection when asked about this difference.

## Decision

JSON boundaries reject malformed Unicode, including unpaired UTF-16 surrogate escapes, malformed
surrogate pairs and invalid UTF-8 input bytes. This applies to text values and object keys, including
arbitrary nested JSON data. Do not substitute replacement characters or silently repair malformed input.
Retain the standard Rust string/JSON boundary; do not add a custom lossless UTF-16 layer.

Valid escaped surrogate pairs decode to their Unicode scalar value and survive serialization and
rereading without text loss. Valid-Unicode JSON field shapes, enum spellings, optional/default behavior
and existing UTF-16 code-unit string-length limits remain unchanged.

## Consequences

This is an intentional, owner-approved exception to exact archived string acceptance, not an unresolved
port defect. Previously persisted malformed strings must fail validation rather than be silently
rewritten. Boundary consumers must reject invalid input and surface an appropriate validation error.

S-011 tests exercise actual JSON strings/bytes because `serde_json::Value` cannot represent the rejected
strings. No production behavior change, new dependency, repair path or custom string layer is needed:
the existing Rust boundary already enforces this decision. Changing the rejection policy requires a
new owner decision.
