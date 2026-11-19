# ADR-0052: Worker-run policy table

- Status: Accepted. The owner set the shape (a table of rows, not a fixed "ask every time"); the rows are defaults.
- Date: 2026-11-19
- Decision IDs: E3, §10.1, §15.2, INV-01, INV-02, INV-03, INV-04 · Step: S-100a

## Context

A worker runs a program in the task workspace under the engine's sandbox (ADR-0040). The bridge asks the runtime before each run (E3), and until now the runtime declined every one. S-100 runs skill scripts in workers, so the runtime must decide when a run is warranted.

The owner asked for that decision to be a policy table. Each row matches facts about the run: its effect class (§10.1), the user's grants and the task's budgets (§15.2). Each row decides allow, ask or deny. The table is pure logic in `core`, and every decision records the row that matched and why. A later mode, such as an owner-enabled auto-approve, should be one more row and not a new runner. The table must keep INV-02 (external writes always alert), INV-03 (approval binds to a payload hash) and INV-04 (only the user creates grants or policy).

## Decision

**Shape.** `core::worker_policy` holds `WORKER_POLICY`, a constant slice of `WorkerRule { id, when, verdict, why }`. `when` is a `WorkerMatch` whose fields are each "don't care" or a required value:

| Field | Fact (`WorkerRunFacts`) | Where it comes from |
| --- | --- | --- |
| `origin` | `skill_step` (planned by the runtime's skill runner) or `command` (composed by the model, `builtin.exec`) | who asked |
| `effects` | the widest effect the run can have: `internal` when the engine reports `workersEnforced`, `external.irreversible` otherwise | engine capabilities |
| `paused` | runtime or Chum paused (§10.7) | runtime control, Chum record |
| `runs_left` | worker runs the task may still start | audit log, per-task limit |
| `skill_may_run` | the pinned version may run in this mode (`may_run`, §9.2) | skill status, session kind |
| `skill_intact` | the staged files have the pinned version's bytes (INV-10) | skill store, workspace |

`decide_worker_run` evaluates the rows in order, and the first match decides. Every request also has a `run_hash` that covers the command, the skill pin and each planned file's hash. The decision carries the verdict, the row id, a plain-language reason and that hash. `services::WorkerGate` gathers the facts from the store, evaluates the table and writes an audit entry (`worker.allowed`, `worker.asked` or `worker.denied`). The entry records the session, the task, the rule, the reason, the origin and the skill, with the run hash in `hashes`. It writes the entry before anything runs. The session manager answers the engine's approval requests through the gate. With no gate configured, every request is declined, as before.

**Rows (first match wins):**

| # | Row | Matches | Verdict |
| --- | --- | --- | --- |
| 1 | `paused` | runtime or Chum paused | deny |
| 2 | `outside-workspace` | effect `egress`, `external.reversible` or `external.irreversible` | deny |
| 3 | `budget` | no worker runs left for the task | deny |
| 4 | `skill-changed` | skill step whose staged files differ from the pinned version | deny |
| 5 | `skill-not-runnable` | skill step whose version may not run in this mode; the reason is `may_run`'s | deny |
| 6 | `skill-step` | skill step, runnable and intact | allow |
| 7 | `model-command` | a command the model composed | deny |
| 8 | `default` | anything | deny |

**Budget.** `[DEFAULT]` A task may start at most 50 worker runs (`DEFAULT_WORKER_RUNS_PER_TASK`), counted from its `worker.allowed` entries. Sessions without a task have no limit, but their model-composed commands are denied.

**Invariants.**

- INV-01, INV-02: no row before `outside-workspace` allows anything, so a worker that could reach outside the workspace is always denied. External effects keep going through the gateway, where they alert. A test checks every combination of facts.
- INV-03: each decision is bound to its `run_hash`, and changing the command, the skill version or any planned file's bytes changes the hash. A later approval row must compare the user's approval with this hash.
- INV-04: the rows are a constant in `core`. Skills, memories, manifests and tool output supply no rows. The only facts that can allow a run come from the user's own records. A skill runs unattended only after the user verified it, and a provisional one runs only while the user attends (§9.2). A model-composed command is never allowed by the current table.

**Taint does not gate a confined run.** The sandbox confines the run to the workspace, so taint cannot widen its effect. Taint still gates grants for external effects (§10.5), and artifacts written by a tainted session stay tainted (ADR-0016).

## Consequences

- Each worker run, allowed or denied, leaves an audit entry naming the row and the run hash.
- Grants (ADR-0029) cover only external effect classes. The runtime has no worker approval card yet. So no row consults a grant or a user approval today, and the `ask` verdict is defined but unused.
- **Adding modes.** Each mode adds one fact and one row:
  - **Single-run approval:** `approved` (the user's approval equals `run_hash`), checked before `model-command`, gives allow. A matching `ask` row for attended model commands holds the turn's request until the user decides.
  - **Owner auto-approve:** a user-set flag on the Chum, checked before `model-command` and only for `internal` effects, gives allow.
- **Prerequisite for single-run approval.** Today the bridge sends a model command to the runtime only as a summary of at most 400 characters, and the gate hashes that summary. Before the single-run approval row is added, the approval request must carry the exact command, so that the approval binds to what runs.
- Learning sessions do not yet record which skill they teach, so a draft skill runs nowhere until learning entry (S-110, S-113) records it.

## Revision (S-101a)

Fixture runs add the origin `fixture_step` and two rows after `skill-step`: `fixture-changed` (deny) and `fixture-step` (allow when the staged files are the stored version's). They do not consult `may_run`, so a draft can be checked before it is published. See ADR-0054.
