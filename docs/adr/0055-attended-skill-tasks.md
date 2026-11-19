# ADR-0055: Attended skill tasks from a conversation

- Status: Accepted (default, reversible)
- Date: 2026-11-19
- Decision IDs: §14.1, §9.2, §10.2, §10.5, ADR-0011, INV-04, INV-09, INV-12 · Step: S-102

## Context

In §14.1 the user says "let's do today's quantity report" and the Chum checks the inputs, runs the skill, presents the result with any anomalies, and proposes three separate external actions. The pieces existed, but they did not connect:

- The message reaches the conversation session. Skills run only inside a task (ADR-0053), and external actions need a task (ADR-0011). A conversation session has neither, and no tool let it start one.
- `chum.skill.run` bound inputs to workspace paths only. The model cannot write workspace files. Files it stages from the user's folder (`files.stage`) and text it stores (`chum.artifact.put`) become artifacts, not workspace files (ADR-0021).
- When a task turn ended with actions awaiting approval, its text was dropped. So the user never saw the result the approvals were about.

## Decision

**Starting the task.** A new runtime tool, `chum.task.start {skill, title, request}` (effect `internal`), is offered to every session. It is refused from a session that has a task. The runtime does the rest in plain code (INV-15):

- It pins the newest version of the named skill that may run attended (`provisional` or `verified`, §9.2). A draft or retired skill is refused, and so is a name the Chum does not have.
- It creates a `queued` task with no trigger, so its runs are attended. The task input holds the user's request (`request`) and the conversation session it came from.
- If the conversation session is tainted, the task input is marked `untrusted`, so the task session starts tainted (§10.5). Taint cannot be shed by moving work into a new task.
- It writes a `task.start` audit entry and wakes the coordinator.

The task brief shows the request as the task's scope. A task carries no authority: its actions follow §10 like any other, and the provisional skill gets no grants (§10.3).

**Inputs from artifacts.** `chum.skill.run` takes each input either as a workspace path or as `{"artifact": "<sha256>"}`. The runner writes an artifact input to `skill-runs/<run>/in/<input>` before it hashes the inputs, so provenance records the artifact's own hash. If an input artifact is tainted, the run's outputs are tainted too, as when the session itself is tainted.

**Presenting the result.** When a task turn ends with the task `waiting_approval`, the coordinator stores the turn's text as a Chum message in the task session, as it already did for `waiting_input`. That text is the result and its anomalies, which the user reads before deciding. It shows in `conversation.history`. Each proposed action is a separate approval card bound to its payload hash (INV-03). Saving to the output folder, creating the draft and sending are three tools and so three actions.

## Consequences

- The attended flow runs on the existing coordinator, gateway, policy and approval paths. Nothing in it is specific to the example skill.
- The model passes the report's bytes into the save and the draft. The approval card shows those exact bytes and the approval binds to their hash, but the action does not record which artifact they came from. A gateway that resolves artifact references in arguments is left open.
- `openchums chat` prints the conversation's reply ("started the report as a task"). The task's presentation reaches the user through the history and the approval cards, not through the `chat` command's wait.
- The example skill's scripts need POSIX `sh` and `awk`, so this CLI test runs on Unix. See the progress log for the separate Windows M5 verification.

## Revision: the user's own words (S-102b, 2026-11-19)

In a live run, the Chum summarized the request in `chum.task.start` and left out the file path. The task then looked for a file it could not find and ran nothing. The model's summary is still the task's scope, but it is no longer the only record of the request:

- The conversation service records the user messages each turn answers while that turn runs (`services::TurnMessages`) and clears them when the turn ends.
- `chum.task.start` attaches those messages to the task input as `userWords`, verbatim with their message IDs. The model cannot supply or change them. Only the user's own messages in the calling session of the same Chum are kept, the newest 8, each cut at 4,000 UTF-16 units.
- A message that arrives while the turn runs waits for the next turn. It is not recorded for the running turn, so it never attaches to a task that turn starts.
- The task brief shows the words after the scope, attributed to their messages, as the source for paths, dates, names and recipients.

The words are the user's own, so they carry no taint. A tainted conversation still starts a tainted task. Tasks stored without `userWords` render as before.

## Revision: waiting for approvals (S-102d, 2026-11-19)

In the first live run after S-102c, the task presented the report and proposed the save and the draft. Then it reported `chum.task.update` with `waiting_input` to say it was waiting for the user. A `waiting_input` task resumes only when the user answers its question, and approvals are not answers, so the task would never have continued. Now, when a task reports `waiting_input` while any of its own actions are `proposed` or `awaiting_approval`, the runtime records `waiting_approval` and tells the session to end its turn. As at the end of any turn with pending approvals (ADR-0024, ADR-0029), the task resumes once those actions are decided. With no pending action, `waiting_input` is unchanged.

## Revision: waiting decided at the end of the turn (S-102e, 2026-11-19)

The second live run showed a different order. The task reported `waiting_input` and then proposed the draft in the same turn, so the S-102d check found no pending action at the time of the report. The coordinator now applies the same rule at the end of the turn. A task that the turn left in `waiting_input` with its own actions awaiting approval waits in `waiting_approval`. It moves through `running` (§6.1 has no direct move), and its text is stored as its presentation. Either order now resumes the task on the approvals.

## Revision: the skill runs before any external action (S-102i, 2026-11-19)

The skill's script, not the model, computes the result (§14.1, INV-12). In the third S-105b live run, the task skipped the skill and proposed saving a table it had computed itself; only the runner's check caught it. Loading the skill's instructions (ADR-0059) fixed that run, but nothing in the runtime held it. The gateway now refuses an external action proposed by a task that is pinned to a version of its Chum's skill that declares a script, until a run of that skill has succeeded for the task (`skill.ran` in the audit log). Nothing is recorded, and the session is told to run the skill first. The rule is `core::awaits_skill_run`. Work without a pin and skills made of instructions only are not held. A pin to a version the Chum does not have is not held either: it cannot run, and its actions ask the user under no grant (SC-24). A failed run stops the task (ADR-0053), so a held task never acts on a failed run.

## Revision: the outcome reaches history (S-102k, 2026-11-19)

In every live wrong-period run, the task failed at the period check with the right reason, but the user could read it only with `openchums tasks show`. Shared history, where the user reads the conversation, said nothing. Text a task says before its actions wait is stored, but text from a turn that ends the task is not. When a task that a conversation started ends, the coordinator now stores one runtime note in the task's session, in the same transaction as the final state: "The task "<title>" stopped: <reason>", "… is done: <summary>" or "… was cancelled.". The rule is `core::task_outcome_note`. It is written from the stored outcome with no model call (INV-15). It is a `system` message in the task's own session, so a tainted task's text never enters the conversation's context, while shared history shows it. Scheduled and other work that no conversation started gets no note. A cancellation by the user outside a turn gets none either, since the user did it.
