import type { Sha256 } from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import {
  cacheKeyFor,
  newCachePlan,
  planTurn,
  recordTurn,
  rotationDue,
  type TurnRequest,
} from "../src/index.ts";

const P1 = "1".repeat(64) as Sha256;
const P2 = "2".repeat(64) as Sha256;
const scope = { installationId: "inst-1", chumId: "chum_000001", continuationScope: "task_000001" };
const luna = (over: Partial<TurnRequest> = {}): TurnRequest => ({
  family: "luna",
  modelId: "gpt-luna-6",
  effort: "medium",
  prefixHash: P1,
  appendedEffortUpdate: "unverified",
  ...over,
});

describe("INV-17: per-model continuations and cache boundaries (§7.6)", () => {
  it("same-model related turns append to one continuation with a stable key", () => {
    let s = newCachePlan(scope);
    const first = planTurn(s, luna());
    expect(first.plan.boundaries.map((b) => b.kind)).toEqual(["new_continuation"]);
    s = recordTurn(first.state, "luna", 500);
    const second = planTurn(s, luna());
    expect(second.plan.appends).toBe(true);
    expect(second.plan.boundaries).toEqual([]);
    expect(second.plan.continuation.cacheKey).toBe(first.plan.continuation.cacheKey);
  });

  it("a specialist uses its own continuation and leaves the base continuation intact", () => {
    let s = recordTurn(planTurn(newCachePlan(scope), luna()).state, "luna", 500);
    const baseBefore = s.continuations.get("luna");
    const sol = planTurn(s, luna({ family: "sol", modelId: "gpt-6.1-sol", effort: "high" }));
    expect(sol.plan.boundaries.map((b) => b.kind)).toEqual(["new_continuation"]);
    expect(sol.plan.continuation.cacheKey).not.toBe(baseBefore!.cacheKey);
    s = recordTurn(sol.state, "sol", 900);
    const back = planTurn(s, luna());
    expect(back.plan.appends).toBe(true);
    expect(back.plan.boundaries).toEqual([]);
    expect(back.plan.continuation).toEqual(baseBefore);
  });

  it("an effort change is appended only when the transport supports it; otherwise it is a recorded boundary", () => {
    const s = recordTurn(planTurn(newCachePlan(scope), luna()).state, "luna", 100);
    const unsupported = planTurn(s, luna({ effort: "high" }));
    expect(unsupported.plan.effortUpdate).toBe("boundary");
    expect(unsupported.plan.boundaries).toMatchObject([{ kind: "effort_change", measureAsCold: true }]);
    const supported = planTurn(s, luna({ effort: "high", appendedEffortUpdate: "supported" }));
    expect([supported.plan.effortUpdate, supported.plan.boundaries.length]).toEqual(["appended", 0]);
  });

  it("a prefix-version or model change restarts only that family with a new key", () => {
    const s = recordTurn(planTurn(newCachePlan(scope), luna()).state, "luna", 100);
    const changed = planTurn(s, luna({ prefixHash: P2 }));
    expect(changed.plan.boundaries.map((b) => b.kind)).toEqual(["prefix_change"]);
    expect(changed.plan.continuation.turns).toBe(0);
    expect(changed.plan.continuation.cacheKey).not.toBe(s.continuations.get("luna")!.cacheKey);
    expect(planTurn(s, luna({ modelId: "gpt-luna-6-mini" })).plan.boundaries.map((b) => b.kind)).toEqual([
      "model_change",
    ]);
  });

  it("cache keys are opaque, scoped, and contain no raw identifiers", () => {
    const k = cacheKeyFor(scope, "luna", "gpt-luna-6", P1, 0);
    expect(k).toMatch(/^oc_[0-9a-f]{40}$/);
    expect(k).not.toContain("chum_000001");
    expect(cacheKeyFor({ ...scope, chumId: "chum_000002" }, "luna", "gpt-luna-6", P1, 0)).not.toBe(k);
    expect(cacheKeyFor(scope, "terra", "gpt-luna-6", P1, 0)).not.toBe(k);
  });

  it("rotation is due only at the continuation's bounds, not every turn", () => {
    let s = planTurn(newCachePlan(scope), luna()).state;
    for (let i = 0; i < 39; i++) s = recordTurn(s, "luna", 100);
    expect(rotationDue(s.continuations.get("luna")!)).toBeUndefined();
    s = recordTurn(s, "luna", 100);
    expect(rotationDue(s.continuations.get("luna")!)).toMatchObject({
      kind: "rotation",
      measureAsCold: true,
    });
  });
});
