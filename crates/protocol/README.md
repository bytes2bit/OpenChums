# protocol

Purpose: validated language-neutral protocol primitives and entities (SPEC §4.6, §5).

Public API: `src/lib.rs` exports the validated ID newtypes and `Sha256` (`ids.rs`), `EpochMs`, `DurationMs`,
`TimeZone` and `Locale` (`time.rs`), `ErrorEnvelope`/codes/reasons (`errors.rs`), `Outcome` (`result.rs`), and
the injectable `Clock`, `IdGen` and typed `IdGenExt` ports (`ports.rs`). Constructors and deserialisation
validate boundary values; string primitives and milliseconds implement `JsonSchema` for later entity schemas.

IDs retain the archived prefixes and 6–48 lowercase alphanumeric bodies. Milliseconds retain nonnegative
JavaScript safe-integer bounds while using `i64` storage. `TimeZone` preserves the archived Intl validator's
accepted named zones and fixed offsets (`+01`, `-0230`, `+01:00`, including Unicode minus), with original
spelling. Named zones use only jiff's bundled IANA data and reject its `Factory` placeholder; system timezone
lookup is disabled. `TimeZone::to_jiff()` converts every validated value for scheduling, including fixed
offsets, without host lookup. `Locale` validates the Unicode locale identifier grammar used by
`Intl.getCanonicalLocales` and preserves the input spelling, including accepted duplicate Unicode extension
attributes/keys. Extlangs, duplicate variants/singletons and malformed extensions are rejected.

`ErrorEnvelope` requires a nonempty message and a blocked reason exactly for `blocked`; optional fields reject
explicit JSON null. It preserves the archived primitive's unknown-field stripping (entity strictness arrives
in S-011). Callers must redact messages/details before construction. `Outcome<T, E = ErrorEnvelope>` wraps a
standard Rust `Result` while preserving `{ "ok": true, "value": … }` / `{ "ok": false, "error": … }` JSON.

`Clock` and `IdGen` are `Send + Sync` and dyn-compatible. `IdGen` implementations supply unique bodies for the
requested `IdKind`; `IdGenExt::next::<TaskId>()` validates and brands them even through `dyn IdGen`.

Dependencies: no workspace crates; `serde`/`serde_json` for wire types, `schemars` for boundary schemas,
`thiserror` for validation errors, and `jiff` for bundled IANA validation. Locked `jiff-core` 0.1.4 and
`jiff-tzdb` 0.1.9 preserve the seven-day minimum release age; the newer compatible transitive releases at the
time of S-010 were too recent.

Invariants: INV-05, INV-18 through validated boundary types.

Validation: `cargo test -p openchums-protocol` (26 tests, including all nine archived tests, plus a compile-fail
doctest proving ID kinds cannot be interchanged); `cargo xtask check` (offline once dependencies are fetched).
