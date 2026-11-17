# ADR-0011: Gateway action pipeline — outbox payload, non-blocking approval, task-bound external actions

- Status: Accepted (default, reversible)
- Date: 2026-11-17
- Decision IDs: D-11, D-12 · Step: S-051

## Context
§10 fixes the policy order, the action lifecycle and approval binding, but leaves open where the approved payload
lives between the model's call and execution, what the model's tool call returns while a user decides (possibly
hours later), and how an external action from a session without a task is recorded (`Action.taskId` is required
by §5).

## Decision
- **Outbox payload as an artifact.** Before anything else happens, the canonical JSON of the payload document
  (`{v, tool, account, destination, payload}`) is stored as a content-addressed artifact of the Chum. Its SHA-256 is
  exactly the payload hash, so an approval binds to stored, hash-verified bytes, and execution after approval
  re-reads and re-checks them (INV-03). The audit log keeps only the hash and refs.
- **Approval does not block the turn.** An `ask` call writes `awaiting_approval`, raises the approval alert and
  returns a structured "awaiting approval" result (optionally after waiting `approvalWaitMs` for a quick decision).
  The user's approval, arriving through the Client API, executes the action; its outcome is recorded on the action
  for the task's next turn. A changed payload is a new call, hence a new action and a new approval (SC-05).
- **External actions belong to a task.** A session without a task (e.g. the conversation) gets a refusal and no
  action row; the coordinator turns the user's request into a task first.
- **Read/internal calls are not actions.** They need no approval, alert or reconciliation; policy still holds or
  denies them (pause, deny rules, scope).
- **Outcomes.** A connector-reported error is `failed`. A call that throws after `executing` was written is
  `in_doubt` with an alert and is reconciled, never retried (INV-08). Stalled actions (`proposed` while paused,
  `approved` while the connector was down) move forward through `reconsider`, which re-checks the approval or
  re-runs policy for grant-backed actions and voids them when the authority no longer holds.

## Consequences
- The Client API (M2) only needs `approve(actionId, payloadHash)` / `deny(actionId)`; there is no approval tool
  (INV-04).
- Payload artifacts are user data in the Chum's private directory, never credentials (INV-05 unaffected); retention
  follows artifact retention (D-18).
- Long-running sessions do not hold an HTTP request open for approvals, so engine turns stay bounded.
