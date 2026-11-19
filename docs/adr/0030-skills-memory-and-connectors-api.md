# ADR-0030: Skills, memory and connectors in the Client API

- Status: Accepted (default, reversible)
- Date: 2026-11-18
- Decision IDs: §8, §9.2, §11.5, §11.6, §12.2, §15.4, D-14, D-17 · Step: S-074

## Context
§12.2 lists `skill.*` (list, inspect, confirm verification, retire), `memory.*` (search, correct, delete) and
`connector.*` (install, configure, enable, disable, remove). ADR-0020 left the Client API to accept only
`pinned` or `untrusted` installs from clients and to pass the user's `allowUntrusted` and update decisions
through. Not settled: what "confirm verification" does while fixture results are not yet recorded, how a
correction keeps its epistemic label, and where a package comes from.

## Decision
- **Skills.** `skill.list`, `skill.inspect` (the version, its `SKILL.md` and what the readiness gate still
  misses) and `skill.retire`. `skill.confirm` is the user's confirmation: the version becomes `verified` only if
  the whole D-14 gate passes with it; otherwise it is refused with the missing items and nothing changes. The
  gate's evidence comes through a port: run outcomes are the terminal states of tasks pinned to the version;
  fixture results are recorded by the skill runner (S-100) and the publish flow (S-113), so until then none
  exist and confirmation is refused. Running tasks keep their pinned version when one is retired (INV-10).
- **Memory.** `memory.search` (default 20, at most 100). `memory.correct {memoryId, statement}` stores the
  correction as the user's message in the Chum's conversation and writes a record for the same subject, kind
  and scope labelled `user_stated` with that message as provenance, superseding the old one (INV-11); a record
  already superseded cannot be corrected. The session reads the message with the user's next one; no turn
  runs for it. `memory.delete` deletes at once (§15.4). Corrections and deletions are audited.
- **Connectors.** `connector.list` (installs with connection state, tools and the last redacted error),
  `connector.install {source, trust}`, `configure`, `enable {allowUntrusted?}`, `disable`, `remove`,
  `update {source, packageHash?, …}` and `classify {tool, effect?}`. `trust` is `pinned` or `untrusted`: the
  wire type has no `builtin`, so a client cannot claim it. `source` is a package directory on the runtime's
  machine (a local client's path); uploading packages is left to remote clients (M8). Every call acts as the
  calling client and goes through the connector runtime, so enabling starts the connection and updating a
  running connector needs the decision for the exact package hash that a refusal's details carry. Secret
  configuration values go to the secret store and never appear in results.

## Consequences
- `SPEC.md` §12.2's `connector.*` row gains list, update and classify.
- Verifying a skill becomes possible once fixture results are recorded (S-100, S-113); nothing here changes then.

## Revision (S-100, 2026-11-19)

The skill runner (ADR-0053) records task runs but not fixture results. Fixture runs and their `FixtureResult`s come with the example skill (S-101) and the publish flow (S-113). Until then, `skill.confirm` is still refused for missing fixtures.
