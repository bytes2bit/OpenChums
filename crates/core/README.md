# core

Purpose: pure domain rules and port traits (SPEC §4.2); I/O belongs to outer implementations.
The task module implements SPEC §6.1 and INV-09; cron and trigger evaluation implement SPEC §6.2,
INV-08 and INV-15. All operations run without runtime effects or ambient time.

Public API: exported from `src/lib.rs`:

- `TASK_TRANSITIONS`, `TERMINAL_TASK_STATES`, `can_transition(from, to)` describe the complete task graph.
- `transition_task(&task, to, TransitionOptions { at, blocked })` returns the updated task and ordered
  `TaskTransitionEffect` cleanup instructions. Terminal or ready entries release leases and ownership;
  cancellation additionally voids pending approvals. The caller performs cleanup. Entering `blocked` requires
  its machine and plain-language reasons; leaving it clears both. Completed outputs are retained.
- `assign_owner(&task, &session_id, at)` claims an unowned nonterminal task or refreshes the same owner.
  `hand_off_owner(&task, &from, &to, at)` moves ownership only from its current owner. The archived handoff
  checks ownership alone, including same-owner refresh and already-owned terminal tasks.

- `parse_cron(source)` returns an immutable `CronSchedule` with read-only source/field accessors. Five fields
  support names, lists, ranges and JS-compatible numeric steps. Restricted day-of-month/day-of-week use OR;
  otherwise both fields must match, retaining the archived textual `*/` restriction rule.
- `fire_times_between(&schedule, &timezone, after, until)` returns sorted unique instants in `(after, until]`;
  `next_fire_time(&schedule, &timezone, after)` scans exactly `366 * 8` local days, beginning the previous day.
  Both return `Result` and use `TimeZone::to_jiff()` with bundled data, including fixed offsets. Compatible DST
  resolution shifts gaps forward and chooses the first overlap occurrence. Calendar evaluation preserves
  Temporal's full nonnegative instant range: future Gregorian dates and POSIX time-zone rules repeat every
  400 years, so dates beyond Jiff's range are evaluated in years 8000–8399 with an exact cycle offset. Actual
  Temporal date/instant overflows return an error; equal or reversed intervals return empty immediately.
- `due_fires(&trigger, &timezone, last, now, max_catch_up)` returns `DueFire { fire_at, idempotency_key }` values.
  `None` catches up the latest missed occurrence; `Some(n)` keeps the latest `max(1, n)` schedule occurrences.
  Deadlines fire at `at - leadMs`, keyed by the original deadline. `next_wake(&trigger, &timezone, after)`
  returns the next schedule/deadline occurrence. Disabled and non-time triggers have no due fire or wake.
- `schedule_idempotency_key(&trigger_id, at)`, `deadline_idempotency_key(&trigger_id, at)`,
  `manual_idempotency_key(scope, request_id)` and `event_idempotency_key(&trigger, &event)` retain the archived
  key strings. Unsafe or over-128-UTF-16-unit key parts use lowercase SHA-256. Event keys use a configured
  payload primitive or external ID; batching uses epoch-aligned windows. `batch_window_start(at, duration)`
  returns an `f64`: the epoch-aligned safe integer for positive windows and numeric `NaN` for zero, preserving
  the archived arithmetic. Event batching calls it only for positive windows and retains exact key formatting.
- `dedupe_value(&trigger, &event)` traverses dotted payload object fields and array indexes/length, including
  the inherited Array prototype length, retaining JavaScript scalar number/boolean formatting. The pinned JSON formatter selects even shortest-decimal
  midpoints; `serde_json`'s `float_roundtrip` feature preserves the parsed numeric value.
- `event_matches_trigger(&trigger, &event)` checks enabled state, source/type and strict scalar filters or
  file source/path. `glob_matches(pattern, path)` directly implements the archived minimal glob, including
  `**/` slash consumption, UTF-16 `?` matching and JS dot line-terminator exclusions, without a regex crate.

Operations borrow the input and return owned results using native Rust `Result<_, ErrorEnvelope>`. Inputs use
validated protocol primitives and boundary-validated entities. Illegal transitions are reported before blocker
option errors; terminal assignment is rejected before ownership conflicts. Task fields and timestamps are
preserved except for the specified update and caller-supplied `at`. Wire and stored task shapes remain owned
by `openchums-protocol`; these functions do not introduce a separate wire format.

Dependencies: openchums-protocol; bundled `jiff` for civil calendar and time zones; `serde_json` for JSON
primitive matching/conversion; `sha2` and `hex` for bounded, separator-safe idempotency key hashing. All follow
the AGENTS.md pure dependency allowlist. No global cron cache or ambient state is required.

Invariants: INV-09 (one owner per task), INV-07 (recovery requeues disposable engine work), INV-15 (plain-code
bookkeeping), INV-08 (stable dedupe/batch/request/schedule keys). Task cancellation implements SPEC §6.1/§10.7.
SC-01 scheduler groundwork uses a fake minute clock through a DST change; runtime scenarios arrive later.

Validation: `cargo test -p openchums-core`, `cargo xtask check` (offline). The task suite carries all 87 expanded
archived cases (81 separately named state pairs and six other cases), plus 16 cleanup, timestamp, error, and
ownership regression tests: 103 task tests. The 38 cron/trigger tests retain all 19 archived cases and every
assertion, plus parser, calendar-range, scalar, hash, interval and trigger-branch regressions: 141 core tests
total. Committed Node26 reference fixtures pin JS/Temporal behavior; Node is used only to compute reference
values, never as repository tooling.
