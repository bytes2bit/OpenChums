# core

Purpose: pure domain rules and port traits (SPEC §4.2); I/O belongs to outer implementations.
The S-013 task module implements SPEC §6.1 and INV-09 without runtime effects or ambient time.

Public API: exported from `src/lib.rs`:

- `TASK_TRANSITIONS`, `TERMINAL_TASK_STATES`, `can_transition(from, to)` describe the complete task graph.
- `transition_task(&task, to, TransitionOptions { at, blocked })` returns the updated task and ordered
  `TaskTransitionEffect` cleanup instructions. Terminal or ready entries release leases and ownership;
  cancellation additionally voids pending approvals. The caller performs cleanup. Entering `blocked` requires
  its machine and plain-language reasons; leaving it clears both. Completed outputs are retained.
- `assign_owner(&task, &session_id, at)` claims an unowned nonterminal task or refreshes the same owner.
  `hand_off_owner(&task, &from, &to, at)` moves ownership only from its current owner. The archived handoff
  checks ownership alone, including same-owner refresh and already-owned terminal tasks.

Operations borrow the input and return owned results using native Rust `Result<_, ErrorEnvelope>`. Inputs use
validated protocol primitives and boundary-validated entities. Illegal transitions are reported before blocker
option errors; terminal assignment is rejected before ownership conflicts. Task fields and timestamps are
preserved except for the specified update and caller-supplied `at`. Wire and stored task shapes remain owned
by `openchums-protocol`; these functions do not introduce a separate wire format.

Dependencies: only openchums-protocol; future pure dependencies must follow the AGENTS.md allowlist.

Invariants: INV-09 (one owner per task), INV-07 (recovery requeues disposable engine work), INV-15 (plain-code
bookkeeping). Task cancellation implements SPEC §6.1/§10.7. Other domain invariants arrive in later port steps.

Validation: `cargo test -p openchums-core`, `cargo xtask check` (offline). The task suite carries all 87 expanded
archived cases (81 separately named state pairs and six other cases), plus 16 cleanup, timestamp, error, and
ownership regression tests: 103 total.
