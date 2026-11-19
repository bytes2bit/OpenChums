# ADR-0057: M5 acceptance with synthetic fixtures

- Status: Accepted (default, reversible)
- Date: 2026-11-19
- Decision IDs: D-21, D-22, §9.4, §14, §16, §17 · Step: S-105, S-105a

## Context

The plan originally tied M5 acceptance to the owner's real report algorithm and example files.
The synthetic example already exercises the attended CLI flow, deterministic checks, output
provenance, and refusal to publish when the input period is wrong.

## Decision

S-105 records M5 acceptance using the attended CLI test and SC-14/SC-15 with synthetic fixtures.
Keep the example skill as the reusable test case. Record native verification separately for each
platform.

If a user later wants to deploy the real procedure, they teach it to their Chum or import an
existing script as a skill. The skill uses connectors authorized by the user where the workflow
needs external access. D-22 applies to any use of company data, including teaching examples.
The readiness rules in §9.2 apply to the deployed skill.

## Revision: live acceptance (S-105a, 2026-11-19)

The offline gate uses a fake engine for the attended CLI test and scripted model responses for SC-14 and SC-15. These tests cannot show that a real model, given an ordinary request, chooses the skill, gives the task what it needs, presents the result and proposes each action. A live smoke run on `c37bcfa` failed on the valid request, while all offline tests still passed.

M5 on a platform now needs both of the following on one revision:

- `cargo xtask check` passes.
- Two live ChatGPT subscription cases pass (`gpt-6-luna` at medium effort, the real release bridge and the platform sandbox). Each case starts from an ordinary user request that names the fixture file, the day, the output path and a synthetic recipient. The harness may approve cards through a paired test client after it checks each payload. It may not seed the task, name tools, or supply output bytes, hashes or draft IDs.
  - **Valid** (`item-overdrawn`, `2026-11-17`): the pinned skill runs in the sandbox, and all four checks pass. Both outputs equal the fixture and keep their provenance. The user sees the report and anomaly in history before approving. There are three separate approval cards (save, draft and send). Each effect happens once, after its own approval. The send card names the draft ID the connector issued.
  - **Wrong period** (the same bytes, `2026-11-18`): the task fails at the period check, and the date mismatch is shown to the user. Only input artifacts remain, and no save, draft or send action exists.

A guided retry may help diagnose a failure, but only the ordinary request counts. The live run is opt-in and never part of `cargo xtask check`. Evidence records the revision, platform, model and effort, provider usage, task outcomes, checks, artifact matches and approvals, without credentials.

## Linux result (S-105c, 2026-11-19)

Linux passed both live cases and the offline gate at `d49c6db` with a clean tree. The evidence is in `docs/evidence/s-105-linux.json`. Earlier live runs found five further gaps, fixed in S-102d to S-102h: waiting for approvals (ADR-0055), loading the pinned skill (ADR-0059), asking for approval by calling the tool (ADR-0047), and decisions made while a turn runs (ADR-0058). Native Windows M5 keeps its own checklist.
