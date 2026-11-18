# core

Purpose: pure domain rules and port traits (SPEC §4.2); I/O belongs to outer implementations.
The modules cover task/lease ownership, scheduling, action approval, policy and grants, memory and skill
constraints, bounded context, usage/status derivation, model routing and cache planning. All operations run
without runtime effects or ambient time.

Public API: exported from `src/lib.rs`:

- `TASK_TRANSITIONS`, `TERMINAL_TASK_STATES`, `can_transition(from, to)` describe the complete task graph.
- `transition_task(&task, to, TransitionOptions { at, blocked })` returns the updated task and ordered
  `TaskTransitionEffect` cleanup instructions. Terminal or ready entries release leases and ownership;
  cancellation additionally voids pending approvals. The caller performs cleanup. Entering `blocked` requires
  its machine and plain-language reasons; leaving it clears both. Completed outputs are retained.
- `assign_owner(&task, &session_id, at)` claims an unowned nonterminal task or refreshes the same owner.
  `hand_off_owner(&task, &from, &to, at)` moves ownership only from its current owner. The handoff
  checks ownership alone, including same-owner refresh and already-owned terminal tasks.

- `parse_cron(source)` returns an immutable `CronSchedule` with read-only source/field accessors. Five fields
  support names, lists, ranges and JS-compatible numeric steps. Restricted day-of-month/day-of-week use OR;
  otherwise both fields must match, with the textual `*/` restriction rule.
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
  `manual_idempotency_key(scope, request_id)` and `event_idempotency_key(&trigger, &event)` produce stable
  key strings. Unsafe or over-128-UTF-16-unit key parts use lowercase SHA-256. Event keys use a configured
  payload primitive or external ID; batching uses epoch-aligned windows. `batch_window_start(at, duration)`
  returns an `f64`: the epoch-aligned safe integer for positive windows and numeric `NaN` for zero, by design. Event batching calls it only for positive windows and retains exact key formatting.
- `dedupe_value(&trigger, &event)` traverses dotted payload object fields and array indexes/length, including
  the inherited Array prototype length, retaining JavaScript scalar number/boolean formatting. The pinned JSON formatter selects even shortest-decimal
  midpoints; `serde_json`'s `float_roundtrip` feature preserves the parsed numeric value.
- `event_matches_trigger(&trigger, &event)` checks enabled state, source/type and strict scalar filters or
  file source/path. `glob_matches(pattern, path)` implements a minimal glob, including
  `**/` slash consumption, UTF-16 `?` matching and JS dot line-terminator exclusions, without a regex crate.
- Connector events (`events.rs`, ADR-0019): `normalize_connector_event(&manifest, &event, id, now)` checks a
  `ConnectorEvent` against the manifest (declared type, 64 KiB payload, dedupe value), sets the source to the
  connector id and the external id to the value at the manifest's dedupe key (`dedupe_value_at`), hashing
  identities over 512 UTF-16 units. `plan_event_task(&trigger, &event, ref, id, now)` makes the `queued`
  task with the trigger's idempotency key and an `EventTaskInput` (`untrusted: true`, event refs, `notBefore`
  for batches); `join_event_task` adds an event to a still-queued task (100 refs, then `omitted`).
  `task_has_untrusted_input(&task)` tells session code to start tainted (ADR-0016). The `EventSink` port
  (`ingest(&event) -> IngestOutcome`) is the pipeline after normalization.
- Scheduled work (`schedule.rs`, ADR-0022): `plan_fire_task(&trigger, &fire, id, now)` makes the `queued` task
  for one `DueFire` with its trigger-and-occurrence key and a `ScheduledTaskInput { triggerId, fireAt }` (not
  untrusted). `schedule_window(evaluated_until, now)` is the `(cursor, now]` window a tick evaluates (none on
  first sight or when the clock is behind the cursor); `is_scheduled` selects schedule and deadline triggers;
  `SCHEDULER_RESCAN_MS` bounds how long new triggers wait to be seen.
- The turn runner (`turn.rs`): `run_turn(&dyn EngineSession, input)` and `run_turn_with_handlers` validate
  every raw engine event and collect a `TurnResult` (text, tool activity, usage, approval answers, status,
  failure, continuation). It is plain async code over the engine port, so runtime services can drive
  sessions without the engine crate; `openchums-engine` re-exports it.
- Sessions (`session.rs`, ADR-0023): `SESSION_TRANSITIONS` and `transition_session` (stamps `closedAt`);
  `plan_session` starts an `active` record, tainted for untrusted task input or a tainted predecessor;
  `needs_rotation(&session, last_input_tokens, limits)`; `HANDOFF_REQUEST`, `parse_handoff_note` (first JSON
  object, bounded fields) and `fallback_handoff_note(task)`; `session_context_packet(&SessionContext, budgets)`
  builds the start-up packet (ADR-0047): instructions, tool names, identity, `policy_summary(tools)` and the
  skill index in the prefix; task brief with the handoff note, memories and `session_lineage_dialogue` in the
  suffix; `prefix_version_of` gives the `PromptPrefixVersion` to intern. The prefix serialization is pinned by
  `src/snapshots/session_prefix.txt`. The `SessionHost` port opens a session's workspace and gateway endpoint
  (`SessionEnvironment`, with the pinned tools).
- Coordinator rules (`coordinator.rs`, ADR-0024): `task_lease_names` reads the needed leases from the task
  input's `leases`; `may_promote` (queued, Chum not paused, batch window closed via `task_not_before`);
  `is_startable` (ready, or blocked on a lease or `no_engine_block()`); `turn_verdict` maps a finished
  turn to `TurnVerdict` (keep what the session set, succeed with the final message, block on inference
  failures, fail on engine errors, requeue when interrupted) and `apply_verdict` stores it, clearing held
  leases. `CoordinatorLimits` / `DEFAULT_COORDINATOR_LIMITS` (4 running, 2 per Chum), task prompts.
- Connector updates (`connector.rs`, ADR-0020): `connector_update_changes(&old, &new, &tool_effects)` lists
  what an update changes, in a stable order: `ConnectorUpdateChange` scope added, effect raised or lowered,
  output newly trusted, auth method or launch changed (all `escalates()`), and tools added or removed
  (informational). `describe()` gives the plain-language clause; the enum serializes with a `kind` tag for
  decision cards.

Operations borrow the input and return owned results using native Rust `Result<_, ErrorEnvelope>`. Inputs use
validated protocol primitives and boundary-validated entities. Illegal transitions are reported before blocker
option errors; terminal assignment is rejected before ownership conflicts. Task fields and timestamps are
preserved except for the specified update and caller-supplied `at`. Wire and stored task shapes remain owned
by `openchums-protocol`; these functions do not introduce a separate wire format.

Dependencies: openchums-protocol; `serde` for language-neutral payload documents and tool schemas; bundled `jiff` for civil calendar and time zones; `serde_json` for JSON
primitive matching/conversion; `sha2` and `hex` for bounded, separator-safe idempotency key hashing. All follow
the AGENTS.md pure dependency allowlist. No global cron cache or ambient state is required.

Invariants: INV-09 (one owner per task), INV-07 (recovery requeues disposable engine work), INV-15 (plain-code
bookkeeping), INV-08 (stable dedupe/batch/request/schedule keys). Task cancellation implements SPEC §6.1/§10.7.
SC-01 scheduler groundwork uses a fake minute clock through a DST change; runtime scenarios arrive later.

Additional public domain APIs (S-015–S-025):

- `acquire_leases(&table, &AcquireRequest)` returns `AcquireResult::Acquired { table, leases }` or
  `Conflicts(Vec<LeaseConflict>)`. `LeaseTable` keeps insertion order;
  replacement does not reorder entries. `heartbeat_leases`, `release_leases`, `expire_leases`,
  `describe_lease` and `lease_held_block` preserve the injected-clock, immutable lease rules.
- `canonical_json(&Value)`, `sha256_hex(bytes)` and `hash_canonical(&Value)` provide exact stable JSON and
  hashes. Keys sort by UTF-16 units; numbers use JavaScript's shortest representation and exponent cutoffs.
  JSON values exclude undefined, exotic objects and non-finite numbers by construction. `ActionContent`
  becomes `PayloadDocument` with explicit null account/destination fields; `content_of_document` reverses
  that mapping. `payload_hash` binds those bytes to approvals. `transition_action`, `approve_action`,
  `check_approval`, `mark_in_doubt` and `action_idempotency_key` enforce the action lifecycle.
- `classify_effect`, `effect_rank`, `max_effect`, `is_external_effect`, `deny_rule_matches`, `check_scope`
  and `evaluate_policy` implement the ordered six-rule policy. `PolicyDecision` exposes mode, deciding rule,
  alert timing, reason, optional grant ID and taint flag. `match_grant` returns an exact `GrantRefusal`;
  `find_matching_grant` orders candidates by creation time then ID and retains preceding refusals.
  `local_day_start` returns a signed `i64` SQL lower bound, including midnight before epoch zero; it uses
  bundled zones, fixed offsets and Gregorian cycle folding for Temporal's far future.
- Housekeeping rules (`housekeeping.rs`, ADR-0050): `plan_consolidation`, `last_consolidation`,
  `is_maintenance_task`, `session_kind_for_task`, `usage_category_for_task`, `maintenance_budget`,
  `maintenance_route_policy`, `transcript_expired`, `TRANSCRIPT_RETENTION_MS`, `CONSOLIDATION_THRESHOLD`.
- Cache plan for sessions (ADR-0051): `plan_session_turn(state, request, Fresh)`, `BoundaryKind::Rebuild`,
  `BoundaryKind::recorded`, `continuation_state`, `cache_plan_from`.
- Retrieval (ADR-0048): `memory_query(task, handoff, pending)`, `memory_in_scope` and `select_memories` (in
  scope, active, at most `MEMORY_RETRIEVAL_LIMIT`).
- `apply_label_ceiling`, `plan_memory_write` and `phrase_with_label` retain provenance/taint ceilings,
  immutable supersession and explicitly labelled speech. `readiness`, `transition_skill`, `may_run`,
  `select_version` and `repin_task` enforce fixture evidence, attended/learning restrictions and handoffs.
- `assemble_context(&ContextInputs, ContextBudgets, &dyn TokenEstimator)` returns a `ContextPacket` with
  bounded sections, stable prefix fingerprints, changing suffix and fixed/assembled token counts. The
  `APPROX_TOKEN_ESTIMATOR` counts UTF-16 units / 3 rounded up. Truncation preserves valid Unicode scalars
  under D-37. Total-budget shrinkage targets dialogue, memory and task sections only;
  callers should not configure a total below their stable-section budgets.
- `derive_status` (or `derive_status_with_title`) lists activities and derives the headline while retaining
  parked learning sessions. `normalize_provider_usage` (cache parts inside input, ADR-0049), `sum_usage`, `usage_groups`, `latest_quota`, `filter_usage`, `check_task_budget`
  and `block_for_inference_failure` distinguish unavailable/estimated metrics and explicit blockers.
- `RoutingConfig::default`, `validate_routing_config` and `choose_route` implement Luna/base, Terra/code and
  Sol/analysis routing, effort fallback and escalation limits with no provider switch or Astra selection.
- `new_cache_plan`, `cache_key_for`, `plan_turn`, `record_turn` and `rotation_due` keep each family separate,
  use opaque keys, record explicit boundaries and bound continuations. `CachePlanState::continuation(family)`
  looks up the family's retained state.

- `CONNECTOR_TRANSITIONS`, `can_transition_connector` and `transition_connector` implement the connector
  install lifecycle (§11.6, ADR-0017). A running connector is disabled before reconfiguration or removal;
  removal returns `RevokeCredentials`, `RevokeGrants` and `DeletePackage` effects, in that order.

All error-returning operations use native `Result<_, ErrorEnvelope>`. The core owns no clocks, IDs or I/O.
Repository/engine/connector port traits and tool-surface APIs are also re-exported from `lib.rs`.

Validation: `cargo test -p openchums-core --offline`, `cargo clippy -p openchums-core --all-targets --offline --
-D warnings`, and `cargo xtask deps`. The S-015–S-022/S-024/S-025 modules carry 195 tests: 7 lease, 104 canonical/action (81 independently named state pairs), 9 policy (including
2,400 combinations), 21 grant, 8 memory, 10 skill, 10 context, 8 status/budget, 12 routing and 6 cache-plan.
The existing task integration suite carries 103 tests and cron/trigger carry 38. Some test vectors were computed once with Node
and are pinned in the tests; Node is not repository tooling.

Subsystem ports (S-023): `ports.rs` exposes synchronous, object-safe repository traits and `Transactor` through
`PortResult<T> = Result<T, ErrorEnvelope>`. A transactor callback joins an existing outer transaction. Engine,
connector and notifier ports use standard-library `BoxFuture` without introducing an async runtime into core.
`EngineEventStream` transports raw JSON so the runtime validates events emitted by every adapter; engine
sessions support buffered approval answers, interruption and close. All ports are `Send + Sync` (streams are
`Send`). Native helper structs cover repository filters, task insertion, stream events and artifact metadata
without changing stored entities. `UsageRepositoryFilter` is distinct from the domain budget's `UsageFilter`.

Tool capabilities (S-050): `permitted_tools`, `pin_surface`, `visible_tools`, `diff_surface` and `next_surface`
keep schemas sorted and additions pinned while applying revocations immediately. `listed_schema` matches
the context fingerprint projection. `action_content_of` binds the configured account, declared destination
arguments and full payload. Descriptor equality uses canonical JSON (including integral number spellings).
Thirteen tool-surface tests cover listing, pinning and revocation plus destination and canonical-equality checks.
