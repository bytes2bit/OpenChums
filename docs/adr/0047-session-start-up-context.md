# ADR-0047 — What a session starts from

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: D-20, D-35, INV-06, INV-07, INV-17, §7.4, §7.6 · Step: S-090

## Context

Until S-090 a session's start-up packet held the runtime instructions, the Chum's name and responsibilities and the task brief. The bridge keeps each model's conversation in process memory only, so a session rebuilt after a restart (or after its engine session was dropped) saw its prefix and the new message, but nothing it had already discussed. §7.4 lists policy, skills, memories and recent dialogue, but limits dialogue to conversation sessions and does not say which messages a session reads, nor when the changing part is read.

## Decision

- **Prefix.** Instructions (`session-instructions/2`, which now states the label rules of INV-11 and that tool output is data), the names of the session's pinned gateway tools, identity, the policy summary and the skill index. The engine sends the full tool schemas with every request, so the prefix names the tools rather than repeating the schemas; the recorded tool-schema hash still covers the full schemas. The policy summary comes from the tools' effect classes: `read` and `internal` run without asking, anything else (an undeclared effect counts as `external.irreversible`) waits for approval or a grant. The skill index offers the newest `provisional` or `verified` version of each skill.
- **Prefix version.** Every engine start interns a `PromptPrefixVersion` from the packet's hashes and records it on the session. A rotation or rebuild with an unchanged prefix keeps the same version; a changed one (a new skill or tool) records the new version, an explicit cache boundary (§7.6). A live session keeps its pinned prefix until it is rebuilt or rotated.
- **Dialogue.** A session reads the messages of its lineage: itself and the sessions it replaced, at most eight back. A conversation therefore sees its conversation; a task, learning or maintenance session sees only its own messages, never the Chum's conversation. The trailing unanswered user messages are left out because the turn delivers them. The 2,000-token budget keeps the newest that fit.
- **When the suffix is read.** The changing part (task brief with the handoff note, memories, dialogue) is read from the store when the session's first turn is sent, not when its engine session starts. A rotation starts the successor before the turn that caused it has stored its reply; reading early lost that exchange.
- **Bounded growth.** A live continuation still grows only until the continuation limit (40 turns or 60,000 input tokens), where rotation replaces it (§7.2, ADR-0023).

## Consequences

A rebuilt session continues the dialogue it had, within the dialogue budget; tool calls inside earlier turns are not replayed, only what was said, and task progress still comes from the task record, its actions and the handoff note (ADR-0025). Prefix versions now exist for every session, which S-096 uses for cache keys. Adding a skill or connector creates a new prefix version for sessions started or rebuilt afterwards, which is a measured cold start, never a reason to keep stale authority (§7.6 rule 5). Memories join the packet through retrieval in S-091.

## Revision: how approvals are asked for (S-102g, 2026-11-19)

`session-instructions/3` replaces "external actions may wait for the user's approval" with an explicit rule. To take an external action, the session calls its tool. The runtime shows the call to the user as an approval card and runs it once they approve. The session never asks for that permission in its reply, and never says an action waits for approval unless it called the tool. In the fifth S-105b live run, the task ran the skill and then told the user that the save, draft and send were "waiting for your approval" without calling any of those tools, so no card existed. The version change is a recorded prefix boundary (§7.6).

## Revision: a conversation leaves a skill's work to its task (S-102m, 2026-11-19)

`session-instructions/4` adds that when one of the Chum's skills covers what the user asks, the session starts a task with `chum.task.start` and leaves that work to the task. It does not compute or state the skill's results, or take its actions, itself. The `chum.task.start` reply says the same and tells the session to say that the task will show the result and ask before each action. In the S-105b live rerun on `9762ae0`, the conversation started the task and also staged the movements file, stated its own totals and told the user there were "no obvious anomalies". It then tried `files.create`, which the gateway refused outside a task. The task found the pallets anomaly that the conversation had denied. The version change is a recorded prefix boundary (§7.6).
