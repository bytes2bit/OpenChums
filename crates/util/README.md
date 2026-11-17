# Util

## Purpose

Runtime utilities kept outside the pure domain: secret redaction, a system clock and injectable timers.

## Public API

`src/lib.rs` exports `register_secret`, `redact`, `clear_registered_secrets`, `SystemClock`, `Timers`,
`TimerHandle` and `SystemTimers`. Secret registration counts UTF-16 units and ignores values shorter than six;
redaction replaces longer registered values first, then API-key, bearer and JWT patterns. The registry is
process-wide and synchronized. System time implements the protocol `Clock`; tests normally inject a fake.

## Dependencies

Only `openchums-protocol`, regex and the standard library; no core or subsystem dependency.

## Invariants and scenarios

INV-05: every credential crossing a secret store is registered, and runtime diagnostics call `redact`.
Timers are injectable so deterministic tests do no ambient sleeping.

## Validation

`cargo test -p openchums-util`; secret-store integration and every-home-byte scans run in
`cargo test -p openchums-store`. `cargo xtask check` is the full gate.
