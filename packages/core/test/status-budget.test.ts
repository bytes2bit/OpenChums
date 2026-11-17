import { epochMs, type Session, type SessionId, type UsageRecord } from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import {
  blockForInferenceFailure,
  checkTaskBudget,
  deriveStatus,
  filterUsage,
  normalizeProviderUsage,
  sumUsage,
} from "../src/index.ts";
import { makeTask, T0 } from "./helpers.ts";

const session = (over: Partial<Session>): Session =>
  ({
    id: "ses_000001",
    chumId: "chum_000001",
    kind: "learning",
    state: "active",
    tainted: false,
    continuations: [],
    turns: 0,
    createdAt: T0,
    ...over,
  }) as Session;

describe("status derivation (§12.3, INV-14)", () => {
  it("headline priority: waiting_approval > waiting_input > blocked > learning > working > available", () => {
    const blocked = { reason: "missing_input", message: "Put the files in the folder." } as const;
    const all = [
      makeTask({ id: "task_000001" as never, state: "running", title: "a" }),
      makeTask({ id: "task_000002" as never, state: "blocked", blocked, title: "b" }),
      makeTask({ id: "task_000003" as never, state: "waiting_input", title: "c" }),
      makeTask({ id: "task_000004" as never, state: "waiting_approval", title: "d" }),
    ];
    const learning = [session({})];
    expect(deriveStatus(false, all, learning).headline).toBe("waiting_approval");
    expect(deriveStatus(false, all.slice(0, 3), learning).headline).toBe("waiting_input");
    expect(deriveStatus(false, all.slice(0, 2), learning).headline).toBe("blocked");
    expect(deriveStatus(false, all.slice(0, 1), learning).headline).toBe("learning");
    expect(deriveStatus(false, all.slice(0, 1), []).headline).toBe("working");
    expect(deriveStatus(false, [], []).headline).toBe("available");
  });

  it("queued and finished tasks are not activities; parked learning is listed but does not drive the headline", () => {
    const s = deriveStatus(
      true,
      [makeTask({ state: "queued" }), makeTask({ state: "succeeded" })],
      [session({ state: "parked", id: "ses_00000p" as SessionId })],
    );
    expect(s.headline).toBe("available");
    expect(s.paused).toBe(true);
    expect(s.activities).toEqual([
      { kind: "learning", title: "learning session", sessionId: "ses_00000p", parked: true },
    ]);
  });

  it("blocked activities carry their machine and plain reason", () => {
    const blocked = { reason: "lease_held", message: "Waiting for the SAP window." } as const;
    expect(deriveStatus(false, [makeTask({ state: "blocked", blocked })], []).activities[0]?.blocked).toEqual(
      blocked,
    );
  });
});

const usage = (over: Partial<UsageRecord>): UsageRecord =>
  ({
    turnId: "turn_000001",
    sessionId: "ses_000001",
    chumId: "chum_000001",
    taskId: "task_000001",
    category: "execution",
    family: "luna",
    modelId: "gpt-luna-6",
    effort: "medium",
    ...normalizeProviderUsage({
      inputTokens: 1000,
      cachedInputTokens: 800,
      outputTokens: 300,
      reasoningTokens: 200,
    }),
    recordedAt: T0,
    ...over,
  }) as UsageRecord;

describe("budget accounting across models (§15.2)", () => {
  it("normalises overlapping provider fields without double counting", () => {
    const n = normalizeProviderUsage({
      inputTokens: 1000,
      cachedInputTokens: 800,
      outputTokens: 300,
      reasoningTokens: 200,
    });
    expect(n.inputTokens).toEqual({ availability: "provider", value: 200 });
    expect(n.cacheReadTokens).toEqual({ availability: "provider", value: 800 });
    const t = sumUsage([usage({})]);
    expect(t.tokens).toBe(1000 + 300); // reasoning is inside output; cache write unavailable
    expect(t.reasoningTokens).toBe(200);
    expect(t.unmeasured).toEqual(["cacheWriteTokens"]);
  });

  it("missing counters are unavailable, never zero", () => {
    const n = normalizeProviderUsage({ outputTokens: 10 });
    expect(n.inputTokens).toEqual({ availability: "unavailable" });
    expect(sumUsage([usage(n)]).unmeasured).toEqual(["cacheReadTokens", "cacheWriteTokens", "inputTokens"]);
  });

  it("counts base, specialist, routing and maintenance usage against one task budget", () => {
    const records = [
      usage({}),
      usage({ family: "terra", modelId: "gpt-6.1-terra", effort: "high" }),
      usage({ family: "sol", modelId: "gpt-6.1-sol" }),
      usage({ category: "routing" }),
      usage({ category: "maintenance", taskId: undefined }),
    ];
    const task = sumUsage(filterUsage(records, { taskId: "task_000001" }));
    expect(task.tokens).toBe(4 * 1300);
    expect(sumUsage(filterUsage(records, { category: "maintenance" })).tokens).toBe(1300);
    const block = checkTaskBudget(
      { tokens: 5000, specialistCalls: 2 },
      { tokens: task.tokens, turns: 4, specialistCalls: 2, retries: 0, elapsedMs: 0 },
    );
    expect(block?.reason).toBe("budget_exhausted");
    expect(
      checkTaskBudget(
        { tokens: 10_000 },
        { tokens: task.tokens, turns: 4, specialistCalls: 2, retries: 0, elapsedMs: 0 },
      ),
    ).toBeUndefined();
  });

  it("SC-31 groundwork: provider and auth problems are distinct from local exhaustion", () => {
    expect(blockForInferenceFailure({ kind: "auth_required" }).reason).toBe("auth_required");
    expect(blockForInferenceFailure({ kind: "model_not_entitled", model: "gpt-6.1-sol" }).reason).toBe(
      "model_unavailable",
    );
    expect(
      blockForInferenceFailure({ kind: "effort_unsupported", model: "gpt-luna-6", effort: "ultra" }).reason,
    ).toBe("model_unavailable");
    const limited = blockForInferenceFailure({ kind: "usage_limit", resetsAt: epochMs(T0 + 3_600_000) });
    expect([limited.reason, limited.retryAt]).toEqual(["subscription_limited", T0 + 3_600_000]);
    for (const f of [
      { kind: "auth_required" },
      { kind: "usage_limit" },
      { kind: "rate_limited", retryAfterMs: 1000 },
    ] as const) {
      expect(blockForInferenceFailure(f).message).not.toMatch(/api key|billing|another provider/i);
    }
  });
});
