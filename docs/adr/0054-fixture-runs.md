# ADR-0054: Fixture runs as readiness evidence

- Status: Accepted (default, reversible)
- Date: 2026-11-19
- Decision IDs: §9.1, §9.2, D-14, INV-10, INV-12 · Step: S-101a

## Context

The readiness gate (D-14, ADR-0030) verifies a version only when every declared check passes on at least three fixture cases from distinct real runs. §9.1 puts the cases in `fixtures/<case>/` with `inputs/` and `expected/`. Until now nothing ran a version on its fixtures, so `skill.confirm` always reported zero fixture results (ADR-0053). §9.1 also does not say how a case names the real run it came from, how a case's inputs map to the declared inputs, or what happens when the script's outputs differ from `expected/`.

## Decision

**Case layout.** A case is the folder `fixtures/<case>/` of a stored version, holding exactly:

- `inputs/<NAME>` for each declared input,
- `expected/<NAME>` for each declared output,
- `fixture.json`: `{"source": "<the real run it came from>", "description": "…"}` (description optional).

A missing or extra file refuses the whole check before anything runs (`core::fixture_cases`).

**Running a case** (`SkillRunner::check_fixtures`). The runner opens a `maintenance` session with no task, then for each case, in name order:

1. It stages the version's files in `skill-runs/<run>/skill/` as for a task run (ADR-0053) and copies the case's inputs to `skill-runs/<run>/in/<NAME>`.
2. It runs the same steps as a task run: checks `before`, the script, checks `after`. The step loop is shared with task runs, so outputs must exist after the script and be unchanged after the last check.
3. It compares each output's bytes with `expected/<NAME>`.
4. It writes one audit entry `skill.fixture_checked`. The refs name the Chum, `name@version`, the version's content hash, the case, its source, the run folder, `expected` (`match`, `differ` or `not_run`) and `check:<name>` for each declared check (`pass`, `fail` or `not_run`). The hashes are the inputs', the scripts' and the outputs'. No content is recorded.

The session is closed afterwards. Nothing a case writes becomes an artifact. A failing check, a failing script or a differing output is a result: it is recorded, and the next case runs. A refusal stops the check and records nothing for that case: the policy table declined a step, no worker could run, or the fixtures are incomplete.

**Policy rows (ADR-0052).** Fixture steps have their own origin, `fixture_step`, and two rows after the skill rows:

| # | Row | Matches | Verdict |
| --- | --- | --- | --- |
| 7 | `fixture-changed` | fixture step whose staged files differ from the stored version | deny |
| 8 | `fixture-step` | fixture step, intact | allow |

The rows before them still apply: paused, outside the workspace, budget. Fixture steps do not consult `may_run`, because a draft must be checkable before it is published (§9.4 step 6). A fixture step runs the stored version on the stored version's own inputs. It is confined to the workspace, and it produces only evidence. Verification still needs the user's confirmation (INV-04).

**Readiness evidence.** `core::recorded_fixture_results` reads the `skill.fixture_checked` entries for exactly this version: same Chum, name, version and content hash. The latest entry per case wins. The daemon's `TaskSkillEvidence` adds them to the run outcomes. `FixtureResult` gains `expected_matched`. A case counts toward the gate only when every declared check passed **and** every output equals its expected file. Distinct real runs are counted by `source` (D-14).

## Consequences

- `skill.confirm` can verify a version once its cases passed on three distinct sources and the user confirms.
- Synthetic fixtures name a synthetic source and exercise the readiness path in tests. Evidence for verifying a deployed skill comes from distinct real runs (§9.2, ADR-0057).
- No client method starts a fixture check yet. The publish flow (S-113) runs it from the learning session, and the daemon exposes the runner (`Daemon::skill_runner`) to tests and embedders.
- A re-run after a fix replaces each case's earlier result. A new version starts with no results, because the content hash differs.
