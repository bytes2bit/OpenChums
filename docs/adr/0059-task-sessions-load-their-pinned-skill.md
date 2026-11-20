# ADR-0059: Task sessions load their pinned skill

- Status: Accepted (default, reversible)
- Date: 2026-11-19
- Decision IDs: §7.4, §9.1, §14.1, INV-10, INV-12, INV-17 · Step: S-102f

## Context

§7.4 gives the skill index only a skill's name and description and says "full text loads on demand". Nothing loaded it. A task pinned to a skill therefore never saw the skill's `SKILL.md`. It did not see that it should run the skill with `chum.skill.run`, which inputs to bind, that it must never compute the results itself, or how to present the result and propose actions. In the third S-105b live run, the task wrote its own totals table, called the item that went out more than it came in "not an anomaly", and proposed saving that file. It never ran the skill. INV-12 requires the pinned skill's script to do the established arithmetic.

## Decision

- A task session whose task is pinned to a skill version loads that version's `SKILL.md`, with the version's declared inputs and outputs, into its changing context. The block comes right after the task brief and says to run the skill with `chum.skill.run`, binding inputs by name, and never to compute its results.
- It is loaded content (§7.4: counted in the request, not the 6,000-token assembly budget). It is bounded at 16,000 UTF-16 units, and the cut is marked.
- It sits in the suffix, so the stable prefix, its fingerprint and cache key are unchanged (INV-17). The pinned version is immutable (INV-10), so a rebuilt session loads the same text.
- Sessions without a pinned task, and pinned versions the store cannot read, get no block.

## Consequences

- A pinned task follows its skill's own instructions without the model asking for them. Skills remain portable `SKILL.md` files (§9.1).
- A skill's instructions carry no authority (§9.6). Every action still goes through the gateway and its policy.
- The runtime does not yet refuse a pinned task's external actions before a successful run of its skill. The approval card and its payload remain the user's check. A refusal rule can be added if a live run shows the instructions are not enough.

## Revision: the refusal rule (S-102i, 2026-11-19)

The refusal rule now exists. The gateway refuses a pinned task's external actions until a run of its skill has succeeded, when the pinned version declares a script. See the ADR-0055 revision.

## Revision: pinned tool requirements (S-102n, 2026-11-20)

- The daemon looks up the task's exact skill release for MCP `tools/list` and `tools/call`. It intersects the
  release's `neededTools` with connected, enabled tools and current tool-level policy. The result is also
  intersected with the session's pinned capability surface (§4.4, §7.6). Runtime `chum.*` tools follow the
  existing session-kind restrictions and policy. The action pipeline checks the call's arguments and any
  approval or grant (§9.6, §10.2).
- Before each task turn, the coordinator uses the same tool selection. A missing required tool produces a
  durable `connector_unavailable` blocker listing the missing tools. A missing pinned release produces
  `skill_verification_required`. Recovery of connector-blocked work is tracked separately.
