import type { EngineCapabilities, RoutePolicy } from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import {
  chooseRoute,
  DEFAULT_ROUTING_CONFIG,
  type RouteRequest,
  type RoutingConfig,
  validateRoutingConfig,
} from "../src/index.ts";

const models: EngineCapabilities["models"] = [
  { family: "luna", modelId: "gpt-luna-6", efforts: ["low", "medium", "high"], defaultEffort: "medium" },
  { family: "terra", modelId: "gpt-6.1-terra", efforts: ["medium", "high", "xhigh"], defaultEffort: "high" },
  { family: "sol", modelId: "gpt-6.1-sol", efforts: ["medium", "high", "xhigh"], defaultEffort: "high" },
];
const policy: RoutePolicy = {
  allowedRoles: ["base", "specialist_code", "specialist_analysis"],
  maxEscalations: 2,
};
const req = (over: Partial<RouteRequest> = {}): RouteRequest => ({
  need: "routine",
  validationFailures: 0,
  policy,
  escalationsSoFar: 0,
  remaining: {},
  models,
  ...over,
});
const route = (over: Partial<RouteRequest> = {}, config: RoutingConfig = DEFAULT_ROUTING_CONFIG) =>
  chooseRoute(config, req(over));

describe("model/effort routing (§7.5, INV-18)", () => {
  it("routine work stays on the Luna base at default effort", () => {
    expect(route()).toMatchObject({
      kind: "route",
      role: "base",
      modelId: "gpt-luna-6",
      effort: "medium",
      reason: "routine",
      escalation: false,
    });
  });

  it("hard code goes to Terra, hard analysis to Sol, with the source recorded", () => {
    expect(route({ need: "hard_code", needSource: "skill" })).toMatchObject({
      role: "specialist_code",
      family: "terra",
      reason: "skill_requirement",
    });
    expect(route({ need: "hard_analysis" })).toMatchObject({
      role: "specialist_analysis",
      family: "sol",
      reason: "task_requirement",
    });
  });

  it("a first validation failure raises base effort; a second escalates to a specialist", () => {
    expect(route({ validationFailures: 1 })).toMatchObject({
      role: "base",
      effort: "high",
      reason: "validation_failure",
      escalation: true,
    });
    expect(route({ validationFailures: 2 })).toMatchObject({
      role: "specialist_analysis",
      reason: "validation_failure",
    });
  });

  it("SC-28 groundwork: base → specialist → back to base, with reasons", () => {
    const steps = [route(), route({ need: "hard_analysis" }), route({ previousRole: "specialist_analysis" })];
    expect(steps.map((s) => (s.kind === "route" ? `${s.family}:${s.reason}` : "blocked"))).toEqual([
      "luna:routine",
      "sol:task_requirement",
      "luna:return_to_base",
    ]);
  });

  it("the escalation cap holds the task on base and says so", () => {
    expect(route({ need: "hard_code", escalationsSoFar: 2 })).toMatchObject({
      role: "base",
      effort: "medium",
      capped: true,
    });
  });

  it("policy and specialist budgets keep work on base with raised effort", () => {
    expect(route({ need: "hard_code", policy: { allowedRoles: ["base"], maxEscalations: 2 } })).toMatchObject(
      { role: "base", effort: "high" },
    );
    expect(route({ need: "hard_code", remaining: { specialistCalls: 0 } })).toMatchObject({
      role: "base",
      effort: "high",
    });
  });

  it("never bypasses an exhausted token budget", () => {
    expect(route({ need: "hard_code", remaining: { tokens: 0 } })).toMatchObject({
      kind: "blocked",
      blocked: { reason: "budget_exhausted" },
    });
  });

  it("an unsupported effort steps down to the highest supported one, recorded in the detail", () => {
    const r = route({ need: "hard_code", validationFailures: 2 });
    expect(r).toMatchObject({ role: "specialist_code", effort: "xhigh" });
    const lowOnly = route({
      validationFailures: 1,
      models: [{ ...models[0]!, efforts: ["low", "medium"] }, models[1]!, models[2]!],
    });
    expect(lowOnly).toMatchObject({ role: "base", effort: "medium" });
    expect(lowOnly.kind === "route" && lowOnly.detail).toMatch(/unsupported/);
  });

  it("SC-31 groundwork: an unavailable configured model is an explicit blocker, not a substitution", () => {
    const r = route({ need: "hard_analysis", models: models.filter((m) => m.family !== "sol") });
    expect(r).toMatchObject({ kind: "blocked", blocked: { reason: "model_unavailable" } });
  });

  it("INV-18: no route or configuration ever selects Astra", () => {
    const astra: RoutingConfig = {
      ...DEFAULT_ROUTING_CONFIG,
      specialist_analysis: {
        family: "sol",
        modelId: "gpt-6.1-astra",
        defaultEffort: "high",
        raisedEffort: "xhigh",
      },
    };
    const withAstra = [
      ...models,
      { family: "sol" as const, modelId: "gpt-6.1-astra", efforts: ["high", "xhigh"], defaultEffort: "high" },
    ];
    expect(validateRoutingConfig(astra, withAstra)).toContain(
      "specialist_analysis: Astra is excluded (INV-18)",
    );
    for (const need of ["routine", "hard_code", "hard_analysis", "ambiguous_classification"] as const) {
      for (const failures of [0, 1, 2, 3]) {
        const r = chooseRoute(astra, req({ need, validationFailures: failures, models: withAstra }));
        if (r.kind === "route") expect(r.modelId).not.toMatch(/astra/i);
      }
    }
  });

  it("validates the default configuration against account capabilities", () => {
    expect(validateRoutingConfig(DEFAULT_ROUTING_CONFIG, models)).toEqual([]);
    expect(validateRoutingConfig(DEFAULT_ROUTING_CONFIG, models.slice(0, 1))).toHaveLength(2);
  });
});
