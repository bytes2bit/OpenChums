# ADR-0053: The skill runner

- Status: Accepted (default, reversible)
- Date: 2026-11-19
- Decision IDs: §9.1, §14.1, INV-10, INV-12, INV-15, E2 · Step: S-100

## Context

INV-12 requires established numeric transformations to run as scripts with checks, never as model arithmetic. In §14.1 the input checks run by script (step 3), the transformation runs as a skill script in the task workspace (step 4), the output checks follow (step 5), and provenance is recorded: input hashes, script hash, skill version and output hash (step 7). §9.1 puts the skill's inputs, outputs and checks in `skill.meta.json`, but it does not say how a script or a check is started. The only sandbox is the bridge's worker (ADR-0040). The policy table decides each worker run (ADR-0052).

## Decision

**What a skill declares.** `SkillMeta` gains an optional `run` (`SkillRunSpec`). It holds `command`, the transformation's arguments, and `checks`, one `{phase: before | after, command}` per declared check, keyed by name. Arguments may use four placeholders, each resolved to a workspace-relative path: `{skill}` (the staged version), `{run}` (the run's folder), `{input:NAME}` and `{output:NAME}`. Other braces stay as written. The version's content hash covers `run` when it is present, so the commands are as immutable as the files (§9.1). Versions without `run` keep their earlier hash.

**Who starts it.** The model calls the runtime tool `chum.skill.run {inputs: {NAME: path}}` (effect `internal`). The runtime runs the task's pinned version (INV-10). It does not run whatever the model names. The model sends no command text, and every step is plain code (INV-15).

**How a run proceeds** (`core::plan_skill_run`, `services::SkillRunner`):

1. The calling session must own a running task with a pinned skill. Every declared input must be bound to a file inside the workspace, and every declared check must have a command. Otherwise the run is refused and nothing starts.
2. The runtime hashes the inputs and stages the stored files in `skill-runs/<run>/skill/`. The store has already verified those files against the version's manifest. Outputs go to `skill-runs/<run>/out/<name>`.
3. The steps run in order: checks with phase `before`, then the script, then checks with phase `after`. Before each step, the worker gate decides it. It passes as facts whether the version may run in this mode and whether the staged files still match the stored hashes. Only an `allow` runs, through the new bridge command `run_worker`, in the session's sandboxed worker. That command asks for no further approval, because the runtime has already decided.
4. Right after the script, every declared output must exist inside the workspace and be at most 8 MiB. When the last check passes, the outputs must still have the script's bytes. They are then stored as artifacts with `ArtifactProvenance {inputs, skill, scriptHash, taskId, tainted}`. The `scripts/` file hashes give the script hash.
5. Every run leaves an audit entry. `skill.ran` carries the input, script and output hashes. `skill.run_failed` and `skill.run_refused` carry the reason.

**Failure stops the task.** A step that exits non-zero or times out stops the task, and so does a missing or oversized output or one changed during checking. The task fails, its leases are released and its outcome reads `Stopped while running <skill>@<version>: <reason>`. The reason is plain language: the check's name and description, then the first line the check printed. For example: `The check "totals" (totals reconcile with the inputs) failed: report total 12 does not match input total 13`. The tool tells the model the same and that the task is stopped. Nothing from that run is stored as an artifact. A failed run counts against the version's readiness through its task (D-14).

**What does not stop the task.** A refusal reports the reason to the model and leaves the task running: a missing input, the policy table declining a step (paused, out of runs, skill not runnable, files changed) or a worker that could not start. The model can then ask the user for the missing input.

**Mode.** A conversation, or a task without a trigger, is attended. A triggered or maintenance task is unattended (§9.2). A provisional skill therefore runs only for work the user asked for. Learning sessions count as attended until they record their skill (ADR-0052), so a draft runs nowhere yet.

## Consequences

- Skills run without the model writing commands, and the same table answers the model's own `builtin.exec` requests.
- The bridge contract gains `run_worker` and `worker_result`. The worker reply waits up to 90 seconds; the worker itself stops at 60 (ADR-0040).
- Fixture runs are not recorded yet. Running a version against `fixtures/<case>/` and recording `FixtureResult`s for the readiness gate (ADR-0030) comes with the example skill (S-101) and the publish flow (S-113).
- When checks are wrong or flaky, tasks fail. The reasons are shown to the user, and a correction creates a new version (§9.5).

## Revision (S-101a)

Fixture runs now exist (ADR-0054). They share this runner's step loop and record `skill.fixture_checked` entries, which the readiness gate reads.
