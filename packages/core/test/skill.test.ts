import { epochMs, type SkillVersion } from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import {
  type FixtureResult,
  mayRun,
  readiness,
  repinTask,
  selectVersion,
  transitionSkill,
} from "../src/index.ts";
import { makeTask, T0 } from "./helpers.ts";

const skill = (over: Partial<SkillVersion> = {}): SkillVersion =>
  ({
    chumId: "chum_000001",
    name: "quantity-report",
    version: 1,
    contentHash: "d".repeat(64),
    status: "provisional",
    createdAt: T0,
    meta: {
      description: "Daily quantity report",
      inputs: [],
      outputs: [],
      checks: [
        { name: "totals", description: "Totals reconcile" },
        { name: "period", description: "Period is correct" },
      ],
      neededTools: ["files.read"],
      statusHistory: [{ status: "draft", at: T0 }],
      provenance: [],
    },
    ...over,
  }) as SkillVersion;

const fixture = (caseId: string, run: string, totals: "pass" | "fail" = "pass"): FixtureResult => ({
  caseId,
  sourceRunId: run,
  checks: { totals, period: "pass" },
});
const good = {
  fixtureResults: [fixture("a", "r1"), fixture("b", "r2"), fixture("c", "r3")],
  runOutcomes: ["succeeded" as const],
  userConfirmed: true,
};

describe("D-14: readiness gate", () => {
  it("passes with three passing fixtures from distinct runs, confirmation and no failed run", () => {
    expect(readiness(skill(), good)).toEqual({ ready: true });
    const r = transitionSkill(skill(), "verified", epochMs(T0 + 1), good);
    expect(r.ok && r.value.status).toBe("verified");
  });

  it("one successful attempt never suffices", () => {
    expect(readiness(skill(), { ...good, fixtureResults: [fixture("a", "r1")] }).ready).toBe(false);
  });

  it("three cases from the same run do not count as three", () => {
    expect(
      readiness(skill(), {
        ...good,
        fixtureResults: [fixture("a", "r1"), fixture("b", "r1"), fixture("c", "r1")],
      }).ready,
    ).toBe(false);
  });

  it("a failing check on a fixture does not count", () => {
    const r = readiness(skill(), {
      ...good,
      fixtureResults: [fixture("a", "r1"), fixture("b", "r2"), fixture("c", "r3", "fail")],
    });
    expect(r.ready).toBe(false);
  });

  it("needs explicit user confirmation and no failed run of this version", () => {
    expect(readiness(skill(), { ...good, userConfirmed: false })).toMatchObject({
      ready: false,
      missing: ["the user has not confirmed"],
    });
    expect(readiness(skill(), { ...good, runOutcomes: ["succeeded", "failed"] }).ready).toBe(false);
  });

  it("verification without evidence is refused; illegal transitions are refused", () => {
    expect(transitionSkill(skill(), "verified", T0).ok).toBe(false);
    expect(transitionSkill(skill({ status: "draft" }), "verified", T0, good).ok).toBe(false);
    expect(transitionSkill(skill({ status: "retired" }), "draft", T0).ok).toBe(false);
  });
});

describe("who may run what (§9.2)", () => {
  it("SC-20 groundwork: a provisional skill triggered unattended is refused with a request for verification", () => {
    const r = mayRun(skill(), { kind: "unattended" });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.message).toMatch(/Verify it/);
    expect(mayRun(skill(), { kind: "attended" }).ok).toBe(true);
  });

  it("drafts run only inside their own learning session; retired never", () => {
    const draft = skill({ status: "draft" });
    expect(mayRun(draft, { kind: "learning", learningSkill: "quantity-report" }).ok).toBe(true);
    expect(mayRun(draft, { kind: "learning", learningSkill: "other" }).ok).toBe(false);
    expect(mayRun(draft, { kind: "attended" }).ok).toBe(false);
    expect(mayRun(skill({ status: "retired" }), { kind: "attended" }).ok).toBe(false);
  });

  it("new tasks pin the highest version allowed in their mode", () => {
    const versions = [
      skill({ version: 1, status: "verified" }),
      skill({ version: 2, status: "provisional" }),
      skill({ version: 3, status: "draft" }),
    ];
    expect(selectVersion(versions, "quantity-report", { kind: "unattended" })?.version).toBe(1);
    expect(selectVersion(versions, "quantity-report", { kind: "attended" })?.version).toBe(2);
  });
});

describe("INV-10: pinned skills", () => {
  it("a running task keeps its pinned version unless an explicit handoff records the switch", () => {
    const task = makeTask({ state: "running", skillPin: { name: "quantity-report", version: 1 } });
    expect(repinTask(task, { name: "quantity-report", version: 2 }, undefined).ok).toBe(false);
    const r = repinTask(
      task,
      { name: "quantity-report", version: 2 },
      { reason: "user asked to use v2", at: epochMs(T0 + 5) },
    );
    expect(r.ok && r.value.skillPin).toEqual({ name: "quantity-report", version: 2 });
    expect(repinTask(makeTask(), { name: "quantity-report", version: 2 }, undefined).ok).toBe(true);
  });
});
