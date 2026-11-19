# ADR-0060: Artifact references in action arguments

- Status: Accepted (default, reversible)
- Date: 2026-11-19
- Decision IDs: §10.4, §10.5, §14.1, INV-03, INV-12 · Step: S-102j

## Context

A skill's script writes the report, and the runtime stores it as an artifact (§14.1 step 7). Saving it or emailing it is a connector call, whose arguments the model writes. Until now the model copied the report's bytes into `files.create` and `mail.draft.create`. The approval card showed those bytes and the approval bound to their hash, so the user could catch a change. But only the model's care kept the saved file equal to the skill's output. A dropped line or a retyped total would reach the card looking like the report. INV-12 puts the arithmetic in the script, and nothing in the action path held to it.

## Decision

- A string argument of a connector call may name one of the Chum's artifacts as `{{artifact:<sha256>}}`. A reference can stand alone or sit inside longer text, such as a note around the report in an email body.
- The gateway replaces each reference with the artifact's text before it classifies the call, hashes the payload, records the action and shows its card. The card, the payload hash, the approval and the connector all see the same resolved bytes (INV-03).
- Resolution is one pass. Text that comes from an artifact is never read for further references. Object keys are never references. Text that only looks like a reference, such as a short hash, stays text.
- A reference to an artifact the Chum does not have, an artifact that is not UTF-8 text, more than 8 distinct artifacts or more than 1 MiB of text in one call refuses the call. Nothing is recorded, and the session is told why.
- Resolving a tainted artifact taints the session before the call goes on (§10.5, ADR-0016), so the action is tainted and no grant that excludes taint covers it.
- An action records the artifacts it took in. They are the provenance inputs of its stored payload, and its `action.propose` audit entry lists them after the payload hash.
- Runtime tools (`chum.*`) take artifacts as typed inputs already and resolve nothing.
- `chum.skill.run` tells the session how to write a reference to each output.

## Consequences

- The report a skill wrote reaches the file and the email byte for byte, whatever the model would have typed. The audit log shows which actions took which outputs.
- The model can still write its own text instead of a reference. The card shows that text and the user approves it or not. The skill-run gate (S-102i) still requires the skill to have run first.
- No stored or wire shape changes. A connector receives ordinary strings.
- A user who wants the literal text `{{artifact:<64 hex>}}` in an argument, naming an artifact their Chum has, gets the artifact's text instead. This is unlikely and is accepted.
