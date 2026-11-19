# services

Purpose: the runtime services that turn triggers into tasks and drive them (SPEC §4.2, §6), as plain code
over the `core` ports (INV-15). It holds no I/O of its own: storage, engines and connectors arrive through
ports wired by the composition root.

Public API:

- `EventRouter::new(EventRouterDeps)` implements the `EventSink` port: the dedupe, filter, batch and create
  stages of the trigger pipeline for normalized connector events (§6.2,
  [ADR-0019](../../docs/adr/0019-connector-event-ingestion.md)). In one transaction per event it records the
  event unless `(source, externalId)` exists, then, for each enabled matching `event` or `file` trigger of
  any Chum, stores the payload as a tainted `application/json` artifact of that Chum and creates a `queued`
  task with the trigger's idempotency key, or adds the event to that key's still-queued task.
  `IngestOutcome` reports duplicates, created and joined tasks. Any failure rolls the event back.

- `Scheduler::new(SchedulerDeps)` is the source and create stages for `schedule` and `deadline` triggers
  (§6.2, [ADR-0022](../../docs/adr/0022-scheduler-cursor-and-catch-up.md)). `tick()` evaluates each enabled
  trigger's window `(evaluated_until, now]` in the Chum's time zone and, in one transaction per trigger,
  creates a `queued` task per due fire (key `sched:`/`deadline:` + trigger + occurrence) and moves the
  cursor. A trigger seen for the first time starts now; after downtime only the latest missed occurrence
  fires. `start()` ticks and re-arms on the injected `Timers` at the next fire or within
  `SCHEDULER_RESCAN_MS`; `stop()` cancels the timer. `TickReport` lists created tasks, failed triggers
  (cursor unchanged, retried) and the next fire; an optional observer receives every report.

- `SessionManager::new(SessionManagerDeps)` runs sessions (§7,
  [ADR-0023](../../docs/adr/0023-session-lifecycle-and-rotation.md)) over the `AgentEngine` and `SessionHost`
  ports. `create(NewSession)` starts the engine session, then stores the record and the task owner in one
  transaction. `send(id, text, handlers)` runs a turn (the start-up context, read from the store at that moment, goes
  ahead of the first with the memories retrieved for it, which are marked used; ADR-0047, ADR-0048), counts
  it and rotates at the continuation limit, returning `SessionTurn { result, rotated_to }`. `rotate(id)` gets
  a handoff note (or writes one from the task), starts the successor and switches records, task owner,
  foreground pointer and taint in one transaction. `park`, `resume`, `close` (releases task and foreground)
  and `archive` follow the session state moves; `ensure_live` rebuilds an active session's engine session
  from the store with its lineage's dialogue (INV-07); every start records the session's prefix version; `shutdown` stops every engine session and keeps the records.

- `Coordinator::new(CoordinatorDeps)` is the task execution loop (§6,
  [ADR-0024](../../docs/adr/0024-coordinator-execution-loop.md)). `tick()` expires leases, promotes queued
  tasks (not for paused Chums or open batch windows) and starts ready tasks oldest first within
  `CoordinatorLimits` once every lease listed in the task input is acquired, otherwise blocking them
  (`lease_held`, `budget_exhausted`, `missing_input`, or `model_unavailable` without an engine). Each run
  is spawned on the injected `Spawner`: one turn in the task's session, leases heartbeated on the injected
  `Timers`, usage recorded, the verdict applied and leases released, then another pass. `start()` passes now
  and every 5 s; `stop()` stops starting tasks. Every pass also recovers `running` tasks with no run in this
  process (ADR-0025): their input's leases are re-taken and they continue in their own session. `CoordinatorEvent`s go to an optional observer. While `runtime_paused` reports true, no task is promoted or started. A task resumed after `waiting_input` gets the user's unanswered messages in its session (`pending_user_messages`) with the continue prompt; the session's reply, or a delivery marker, is stored after them so nothing is delivered twice, and a turn that leaves the task in `waiting_input` stores its question as a Chum message. A turn that ends while the task has actions `proposed` or `awaiting_approval` leaves it in `waiting_approval` (`task_turn_verdict`), never `succeeded`; every pass resumes a `waiting_approval` task once nothing is left to decide (ADR-0033), and a task that already proposed actions continues rather than starts over; a resumed turn is told what became of its decided actions (`decided_actions_note`, at most 20), with each executed action's kept connector result, read after the session records its taint (ADR-0058).

- `Conversations::new(ConversationDeps)` routes the user's messages (§7.3,
  ADR-0028 and ADR-0061) by the rules in `core::classify_message`.
  `send(client, params)` stores the message and returns its route: `answered` (status questions, pauses and
  lesson choices, from the store with no model call), `parked` (a topic change or pause parks the learning
  session in the foreground and moves the foreground to the conversation session, one transaction), `resumed`
  (a resume request matching one parked lesson brings it back), `task` (an answer to a `waiting_input` task
  moves it to `running` and wakes the coordinator) or `session` (the foreground session, including a new
  learning session when requested or accepted). Ambiguous teaching cues can get one isolated base-model
  sample. Only the runtime writes an offer, and only the user's reply can accept it.
  Each session runs one turn at a time over its unanswered messages; the reply is stored as a message and
  the turn's usage recorded (`learning` for lessons). `resume`, `history` and `status` (lessons titled by
  the original teaching message). `SessionManager::detach` stops a parked session's engine session; the next turn
  rebuilds it from the store. `turn_usage_records` normalizes a turn's usage for both services. `correct_memory` stores a memory correction as the user's message and writes a `user_stated` record superseding the old one (ADR-0030).

Dependencies: `openchums-protocol`, `openchums-core`, `openchums-util` (`Timers`), `serde_json`. Never another subsystem crate (AGENTS.md
rule 4); tests that need the real store live in `crates/testkit/tests/`.

Invariants/scenarios: INV-08 (one task per event, key and occurrence), INV-15 (no model call), §10.5 /
ADR-0016 (event payloads are tainted, event tasks untrusted, their sessions start tainted, taint survives
rotation), INV-07 (sessions rebuilt from the store), INV-09 (one owner per task, leases for shared resources), §15.2 (concurrency
limits, budgets, usage per turn); SC-01 to SC-03 at M1; §7.3 routing (`tests/conversation.rs`).

Validation: `cargo test -p openchums-testkit --test event_router --test scheduler --test sessions --test coordinator --test conversation`;
`cargo test -p openchums-core schedule session coordinator conversation`.

- `Housekeeping::new(HousekeepingDeps)` (ADR-0050): `tick()` queues memory consolidation tasks for Chums that
  wrote enough records and deletes the transcripts of sessions that ended more than the retention ago
  (archived, audited); `start()` ticks now and every hour; `stop()`. The coordinator runs maintenance tasks in
  `maintenance` sessions and records their usage under `maintenance`.
- Cache planning (ADR-0051): every `send` plans the turn on the session's per-model continuation
  (`plan_session_turn`), stores its `ContinuationState`, passes the key to the engine only when it reports
  `prompt_cache_key` supported, and returns `SessionTurn.cache` (`TurnCache`: key, cold boundary, sent);
  usage records carry the key and boundary. `SessionManagerDeps.installation_id` scopes keys.
