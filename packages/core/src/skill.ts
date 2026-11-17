/**
 * Skill lifecycle (§9.2), readiness gate (D-14) and version pinning (INV-10).
 *
 *   draft → provisional → verified → retired      (draft and provisional may also be retired)
 *
 * Versions are immutable: a content change is a new version that starts as `draft`.
 */
import {
  type EpochMs,
  type ErrorEnvelope,
  err,
  errorEnvelope,
  ok,
  type Result,
  type SkillPin,
  type SkillStatus,
  type SkillVersion,
  type Task,
} from "@openchums/protocol";

export const SKILL_TRANSITIONS: Readonly<Record<SkillStatus, readonly SkillStatus[]>> = {
  draft: ["provisional", "retired"],
  provisional: ["verified", "retired"],
  verified: ["retired"],
  retired: [],
};

export interface FixtureResult {
  readonly caseId: string;
  /** The real run the fixture was captured from; three distinct runs are required. */
  readonly sourceRunId: string;
  readonly checks: Readonly<Record<string, "pass" | "fail">>;
}

export interface ReadinessEvidence {
  readonly fixtureResults: readonly FixtureResult[];
  /** Outcomes of runs of this exact version (versions are immutable, so "since its content changed"). */
  readonly runOutcomes: readonly ("succeeded" | "failed")[];
  readonly userConfirmed: boolean;
}

export const MIN_VERIFIED_FIXTURES = 3;

export type Readiness =
  | { readonly ready: true }
  | { readonly ready: false; readonly missing: readonly string[] };

/** D-14: every declared check passes on ≥3 fixture cases from distinct real runs; user confirms; no failed run. */
export function readiness(skill: SkillVersion, evidence: ReadinessEvidence): Readiness {
  const missing: string[] = [];
  const declared = skill.meta.checks.map((c) => c.name);
  if (declared.length === 0) missing.push("the skill declares no checks");
  const passing = evidence.fixtureResults.filter(
    (f) => declared.length > 0 && declared.every((c) => f.checks[c] === "pass"),
  );
  const distinctRuns = new Set(passing.map((f) => f.sourceRunId)).size;
  const distinctCases = new Set(passing.map((f) => f.caseId)).size;
  if (Math.min(distinctRuns, distinctCases) < MIN_VERIFIED_FIXTURES) {
    missing.push(
      `all checks must pass on ${MIN_VERIFIED_FIXTURES} fixture cases from distinct real runs (have ${Math.min(distinctRuns, distinctCases)})`,
    );
  }
  if (evidence.runOutcomes.includes("failed")) missing.push("a run of this version has failed");
  if (!evidence.userConfirmed) missing.push("the user has not confirmed");
  return missing.length === 0 ? { ready: true } : { ready: false, missing };
}

export function transitionSkill(
  skill: SkillVersion,
  to: SkillStatus,
  at: EpochMs,
  evidence?: ReadinessEvidence,
): Result<SkillVersion, ErrorEnvelope> {
  if (!SKILL_TRANSITIONS[skill.status].includes(to)) {
    return err(
      errorEnvelope(
        "failed_precondition",
        `skill ${skill.name}@${skill.version} cannot move from ${skill.status} to ${to}`,
      ),
    );
  }
  if (to === "verified") {
    const r = evidence
      ? readiness(skill, evidence)
      : { ready: false as const, missing: ["no readiness evidence"] };
    if (!r.ready) {
      return err(
        errorEnvelope("failed_precondition", `not ready for verification: ${r.missing.join("; ")}`, {
          missing: r.missing,
        }),
      );
    }
  }
  return ok({
    ...skill,
    status: to,
    meta: { ...skill.meta, statusHistory: [...skill.meta.statusHistory, { status: to, at }] },
  });
}

export type RunMode =
  | { readonly kind: "learning"; readonly learningSkill: string }
  | { readonly kind: "attended" }
  | { readonly kind: "unattended" };

/** §9.2 "May run". A refusal says what would make the run possible (SC-20). */
export function mayRun(skill: SkillVersion, mode: RunMode): Result<true, ErrorEnvelope> {
  const refuse = (msg: string) => err(errorEnvelope("failed_precondition", msg));
  switch (skill.status) {
    case "retired":
      return refuse(`${skill.name}@${skill.version} is retired`);
    case "draft":
      return mode.kind === "learning" && mode.learningSkill === skill.name
        ? ok(true)
        : refuse(`${skill.name}@${skill.version} is a draft and runs only inside its learning session`);
    case "provisional":
      return mode.kind === "unattended"
        ? refuse(
            `${skill.name}@${skill.version} is provisional: it runs only while you watch. Verify it to let it run on its own.`,
          )
        : ok(true);
    case "verified":
      return ok(true);
  }
}

/** The version a new task pins: the highest version allowed to run in this mode. */
export function selectVersion(
  versions: readonly SkillVersion[],
  name: string,
  mode: RunMode,
): SkillVersion | undefined {
  return versions
    .filter((v) => v.name === name && mayRun(v, mode).ok)
    .sort((a, b) => b.version - a.version)[0];
}

/**
 * INV-10: a running task keeps its pinned version. Changing it requires an explicit handoff record.
 */
export function repinTask(
  task: Task,
  pin: SkillPin,
  handoff: { readonly reason: string; readonly at: EpochMs } | undefined,
): Result<Task, ErrorEnvelope> {
  if (
    task.skillPin &&
    (task.skillPin.name !== pin.name || task.skillPin.version !== pin.version) &&
    !handoff
  ) {
    return err(
      errorEnvelope(
        "failed_precondition",
        `task ${task.id} is pinned to ${task.skillPin.name}@${task.skillPin.version}; switching needs an explicit handoff`,
      ),
    );
  }
  return ok({ ...task, skillPin: pin, updatedAt: handoff?.at ?? task.updatedAt });
}
