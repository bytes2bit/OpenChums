# ADR-0058: Action results reach the task that resumes

- Status: Accepted (default, reversible)
- Date: 2026-11-19
- Decision IDs: §10.4, §10.5, §10.6, §14.1, ADR-0011, ADR-0016, ADR-0024, ADR-0029, INV-03, INV-05, INV-08 · Step: S-102c

## Context

Approval does not block the turn (ADR-0011; the daemon sets no approval wait). When the user approves an action later, the pipeline runs it and hands the connector's result to a waiting call. No call is waiting by then, so the result was dropped. The action recorded only `completed`, and the resumed task's note (`decided_actions_note`) contained only that. In §14.1 the send must name the draft the connector created. A task that learns the draft ID only from the draft's result could not send it. The S-102 test hid this because its script named a fixed `draft-1`.

## Decision

- **Keep the result.** When an action's connector call completes, successfully or with an error, the pipeline stores the result as an artifact of the Chum. It is redacted (INV-05), and embedded files are staged as on delivery. The artifact's provenance names the action's payload hash and task. It is tainted when the tool's output is untrusted (always, for an approved action, whose descriptor is reloaded without output trust) or the session is tainted. The action records the artifact's hash in its new optional field `resultHash`. The effect has already happened, so a result that cannot be kept never changes the action's state. The action then has no `resultHash`. An `in_doubt` action that is later reconciled has no result.
- **Read it on resume.** When the coordinator resumes a task, each decided action with a result shows it under its line in the note as `Result: <text>`. The text uses the same rule as the bridge (ADR-0038): content text, then the structured result when it adds something. A result longer than 2,000 UTF-16 units is cut, and the note names the artifact that holds all of it. Only the task's own actions in its own Chum count.
- **Taint first.** Before a tainted result enters the resumed session's prompt, the coordinator marks that session tainted and audits the first mark (`session.taint`, with the artifact). If marking fails, the result is left out (ADR-0016).
- **No new authority.** The result is data. A send that uses the draft ID is a new action with its own payload, card and approval (§10.4, INV-03). Nothing is executed again: the result is read from the store, and reconciliation and `in_doubt` handling are unchanged (INV-08).

## Consequences

- A task can act on what the connector returned, such as a draft ID or a created file's path, across the approval and across restarts. The result is in the store, not in a process.
- The note repeats each executed action's result on every later resume of the task, up to 20 actions. The cut keeps the prompt bounded.
- `Action.resultHash` is a stored and wire shape change (§5). Existing actions have no result and read as before.
- A connector whose output its manifest declares trusted still yields a tainted result after an approval, because the reloaded descriptor has no manifest. This fails closed. Carrying the declared trust is left open.

## Revision: decisions made while the turn runs (S-102h, 2026-11-19)

In the sixth S-105b live run, the harness approved the send about 70 ms after the task proposed it, while the proposing turn was still running. The send executed once, and then the turn ended telling the user it was still awaiting approval (`waiting_input`). Nothing was left to decide, so nothing resumed the task. A user who approves quickly gets the same result. The coordinator now records the task's actions and their states when a turn starts. At the end of the turn, it treats an action decided during the turn without the session seeing it like a pending approval. Such an action waited for the user at the start of the turn, or the turn proposed it, and it is decided now. The task then waits in `waiting_approval`, and the next pass finds nothing left to decide. It resumes the task with the note and the action's kept result. A grant execution and an in-call policy denial already answered the call, so they do not count, and the rule cannot loop.
