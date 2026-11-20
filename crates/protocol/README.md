# protocol

Purpose: validated language-neutral protocol primitives and entities (SPEC §4.6, §5).

Public API: `src/lib.rs` exports the validated ID newtypes and `Sha256` (`ids.rs`), `EpochMs`, `DurationMs`,
`TimeZone` and `Locale` (`time.rs`), `ErrorEnvelope`/codes/reasons (`errors.rs`), `Outcome` (`result.rs`), and
the injectable `Clock`, `IdGen` and typed `IdGenExt` ports (`ports.rs`). Constructors and deserialisation
validate boundary values; string primitives and milliseconds implement `JsonSchema` for later entity schemas.

IDs carry their kind's prefix and 6–48 lowercase alphanumeric bodies. Milliseconds retain nonnegative
JavaScript safe-integer bounds while using `i64` storage. `TimeZone` accepts the Intl
named zones and fixed offsets (`+01`, `-0230`, `+01:00`, including Unicode minus), with original
spelling. Named zones use only jiff's bundled IANA data and reject its `Factory` placeholder; system timezone
lookup is disabled. `TimeZone::to_jiff()` converts every validated value for scheduling, including fixed
offsets, without host lookup. `Locale` validates the Unicode locale identifier grammar used by
`Intl.getCanonicalLocales` and preserves the input spelling, including accepted duplicate Unicode extension
attributes/keys. Extlangs, duplicate variants/singletons and malformed extensions are rejected.

`ErrorEnvelope` requires a nonempty message and a blocked reason exactly for `blocked`; optional fields reject
explicit JSON null. It strips unknown fields; entities and supporting records reject unknown fields at every
declared object boundary. Callers must redact messages/details before construction. `Outcome<T, E = ErrorEnvelope>` wraps a
standard Rust `Result` while preserving `{ "ok": true, "value": … }` / `{ "ok": false, "error": … }` JSON.

`entities.rs` exports all eighteen SPEC §5 entity structs, every shared enum/value type, and the persisted
`Lease` and `ContinuationState` supporting records. Struct fields use Rust snake_case names while JSON uses
camelCase names and exact enum strings. `Text<MIN, MAX>` measures string bounds in UTF-16 code
units for valid Unicode strings. Per owner decision D-37 ([ADR-0014](../../docs/adr/0014-reject-malformed-unicode-json.md)),
JSON boundaries reject lone surrogate escapes, malformed surrogate pairs and invalid UTF-8 bytes in values
and keys, including arbitrary nested data, without replacement or silent repair. Valid escaped surrogate
pairs decode and roundtrip losslessly. Standard Rust String/serde_json enforces the decision without a custom UTF-16 layer.
`SafeInteger<MIN>` limits counters and versions to JavaScript's safe-integer range, accepting integer
JSON numbers such as `1.0`. Pattern-bearing strings are validated newtypes. Optional fields reject explicit
null, absent fields remain omitted on serialization, and defaults are materialized during parsing.

Deserialization checks task/session ownership references, blocked reasons, irreversible grant destinations,
connector-install tool namespaces (enabled tools and `toolEffects` keys, ADR-0018),
action alert references, and lease timestamp ordering. `ModelRoute` rejects Astra identifiers case
insensitively; usage and continuation records accept any historical model ID. Public
record fields support pure domain transformations; call that record's `validate()` after changing its own
cross-field relationships, and revalidate changed nested records too. Validated scalar fields cannot be
constructed with invalid contents. Schema metadata retains strict object shapes, defaults, string patterns,
limits, non-null optional values, and the UTF-16 length annotation; cross-field checks remain runtime
validation. `entity_schemas()` and `supporting_schemas()` expose named `RootSchema` maps consumed by S-012
`cargo xtask gen`. That command generates all eighteen entities plus `Lease`, `ContinuationState` and
`ConnectorManifest` in
`docs/generated/entities.schema.json` and `entities.md`; `cargo xtask gen --check` fails on missing or stale
output. The JSON envelope remains `{protocolVersion: 1, entities: {...}}`. Schemas are independently usable
inside that envelope, with references expanded and exact whole-integer bounds. Markdown shows input
requiredness and concrete types. Cross-field refinements remain runtime checks; standard JSON Schema
length validators count Unicode code points rather than the annotated UTF-16 code-unit convention.

`Clock` and `IdGen` are `Send + Sync` and dyn-compatible. `IdGen` implementations supply unique bodies for the
requested `IdKind`; `IdGenExt::next::<TaskId>()` validates and brands them even through `dyn IdGen`.

Dependencies include `serde`/`serde_json` for wire types, `serde_path_to_error` for manifest shape error
locations, `schemars` for boundary schemas, `thiserror` for validation errors, `jiff` for bundled IANA
validation and the pure `url` WHATWG parser for endpoint validation. Locked `jiff-core` 0.1.4 and
`jiff-tzdb` 0.1.9 preserve the seven-day minimum release age; the newer compatible transitive releases at the
time of S-010 were too recent.

Invariants: INV-05, INV-18 through validated boundary types.

Validation: `cargo test -p openchums-protocol` (96 tests plus a compile-fail doctest proving ID kinds cannot be
interchanged). The 61 entity tests cover valid and invalid fixtures for every entity and add strictness, null/default, pattern, integer, UTF-16,
schema metadata, supporting-record regressions, and the exact lowercase-ASCII usage-counter exemption in
the INV-05 field assertion. Six actual JSON boundary cases characterize the owner-approved Unicode policy. `cargo xtask check` is offline once dependencies are
fetched.

Engine boundary (S-023): `engine.rs` exports protocol version 1, `EngineCapabilities`, `SessionSpec`,
`TurnInput`, `EngineEvent`, `ModelSelection`, `RawUsage`, `InferenceFailureMessage` and supporting enums.
Every declared object is strict, optional fields reject explicit null, counters and protocol versions retain
safe-integer bounds, models admit only Luna/Terra/Sol families, and bounded strings use UTF-16 limits. The
boundary types derive `JsonSchema` for the later harness bridge; the entity-only generated schema envelope is
unchanged. An engine may report an unentitled arbitrary model ID in an explicit failure; conformance checks
separately reject Astra identifiers in advertised capabilities. Nine boundary tests exercise every event/failure discriminant, nested strictness, nulls, non-null optional schema metadata and malformed counters. `url` validates gateway
URLs with the WHATWG parser while preserving the original stored spelling (ADR-0015).

`manifest.rs` defines the connector package manifest, `connector.json` (SPEC §11.3,
[ADR-0017](../../docs/adr/0017-connector-manifest-and-lifecycle.md)): `ConnectorManifest` and its launch, tool,
event, auth, config-field and skill records, the role/transport/auth/config-type enums, and validated
`SemVer`, `VersionRange`, `ConnectorToolName`, `EventTypeName` and `ConfigKey`. `SemVer::precedence` follows
Semantic Versioning 2.0.0. `VersionRange::admits` compares by precedence and, as Cargo and npm do, admits a
pre-release only when a comparator names a pre-release of the same version. `ConnectorToolName::qualified`
prefixes the connector id. The `manifest_validation` module checks cross-field rules and locates issues by
JSON Pointer. The connector host and authoring SDK share that module. Package checks use a caller-supplied
file lookup and runtime version.

`events.rs` defines the event interface of event-source connectors (SPEC §11.2,
[ADR-0019](../../docs/adr/0019-connector-event-ingestion.md)): `ConnectorEvent` (`type`, `externalId`,
optional object `payload`), `ConnectorEventBatch` (an emit request, 1–100 events) and `PollResult` (up to
100 events and an optional cursor), all strict and published as supporting schemas, plus the size limits and
the `OPENCHUMS_EVENTS_URL` / `OPENCHUMS_EVENTS_TOKEN` variable names.

The private headless bridge uses `BridgeFrame<BridgeCommand>` and `BridgeFrame<BridgeReply>`.
Read its four-byte network-order header and call `bridge_body_length` before allocating the body.
`BridgeFrame::decode` checks length, version and typed contents. `encode` emits a whole frame.
Replies echo request IDs, and streamed events also carry their turn ID.
[ADR-0035](../../docs/adr/0035-headless-bridge-framing.md) defines termination and cancellation.
