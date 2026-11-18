# ADR-0033: Reconciling in-doubt actions before any retry

- Status: Accepted (default, reversible)
- Date: 2026-11-18
- Decision IDs: §10.6, §15.1, INV-08 · Step: S-078a, S-078b

## Context
§10.6 says an action left `executing` by a restart becomes `in_doubt` and is resolved by the connector's
`reconcile` capability or, failing that, by asking the user; it is never retried blindly. The pipeline already
marks a call that did not complete as `in_doubt` with an alert, and recovery on open does the same for actions
left `executing` (S-064); ADR-0025 lets the task continue in its session. Not settled: when reconciliation runs,
what stops a duplicate meanwhile, and how the user answers.

## Decision
- **When.** The daemon reconciles every `in_doubt` action at boot, after connectors start and before the
  scheduler and coordinator run, so no task runs again while an outcome is unknown.
- **How.** `ActionPipeline::reconcile` asks the action's connector by its idempotency key: `succeeded` settles
  it `succeeded` (it happened), `not_found` settles it `failed` (it did not happen), and both resolve its
  in-doubt alert. `unknown`, an error or an unavailable connector leave it `in_doubt` and raise one
  `action_in_doubt` alert asking the user. Reconciliation never calls the tool.
- **No repeat while in doubt.** The gateway refuses an external action whose payload hash equals that of an
  `in_doubt` action of the same Chum, without recording or running it, until reconciliation or the user settles
  the earlier one. Once settled as not having happened, the same action may run again, once.
- **Tasks continue.** As ADR-0025 decided, a task recovered after a restart continues in its own session; its
  continue prompt lists what became of its actions, `in_doubt` ones included, so the session neither assumes nor
  repeats the effect (and the gateway would refuse an identical repeat). A task that already proposed an action
  continues rather than starts over. Every coordinator pass resumes a `waiting_approval` task once none of its
  actions waits for the user's decision.
- **The user answers** with `action.resolve {actionId, outcome?}`: without an outcome the runtime reconciles
  again; with `succeeded` or `failed` the user's word settles it. It is audited with the client as actor.

## Consequences
- `SPEC.md` §10.6 records the timing and the waiting task.
- Reconciliation while the daemon runs (not only at boot) happens when the user asks through
  `action.resolve`; periodic reconciliation can be added later without changing this contract.
