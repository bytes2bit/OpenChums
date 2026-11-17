import { describe, expect, it } from "vitest";
import { EngineCapabilities, EngineEvent, SessionSpec } from "../src/index.ts";

describe("engine boundary messages (§4.3)", () => {
  it("accepts a well-formed turn event stream", () => {
    const events = [
      { type: "text_delta", text: "Ch" },
      { type: "tool_activity", callId: "c1", tool: "files.read", phase: "started" },
      { type: "approval_request", requestId: "r1", kind: "exec", summary: "run script" },
      {
        type: "usage",
        model: { family: "luna", modelId: "gpt-luna-6", effort: "medium" },
        usage: { inputTokens: 10, outputTokens: 2 },
      },
      { type: "turn_end", status: "failed", failure: { kind: "usage_limit", resetsAt: 1 } },
    ];
    for (const e of events) expect(EngineEvent.safeParse(e).success, e.type).toBe(true);
  });

  it("rejects unknown events and malformed usage", () => {
    expect(EngineEvent.safeParse({ type: "approve_self", requestId: "r1" }).success).toBe(false);
    expect(
      EngineEvent.safeParse({
        type: "usage",
        model: { family: "luna", modelId: "m", effort: "low" },
        usage: { inputTokens: -1 },
      }).success,
    ).toBe(false);
  });

  it("models are limited to the Luna/Terra/Sol families", () => {
    const caps = {
      engine: "fake",
      protocolVersion: 1,
      auth: { method: "none", state: "not_applicable" },
      models: [{ family: "astra", modelId: "gpt-6.1-astra", efforts: ["high"], defaultEffort: "high" }],
      cache: {
        promptCacheKey: "unverified",
        explicitBreakpoints: "unverified",
        retention: "unverified",
        appendedEffortUpdate: "unverified",
      },
      usageMetrics: {
        inputTokens: true,
        cachedInputTokens: false,
        cacheWriteTokens: false,
        outputTokens: true,
        reasoningTokens: false,
        quota: false,
      },
      sandbox: { workersEnforced: false, detail: "fake" },
    };
    expect(EngineCapabilities.safeParse(caps).success).toBe(false);
  });

  it("session specs carry a gateway endpoint and a pinned prefix hash", () => {
    const spec = {
      sessionId: "ses_000001",
      chumId: "chum_000001",
      kind: "task",
      model: { family: "luna", modelId: "gpt-luna-6", effort: "medium" },
      prefix: { text: "# Runtime instructions", hash: "a".repeat(64) },
      gateway: { url: "http://127.0.0.1:4100/mcp/ses_000001", token: "t".repeat(32) },
      workspaceDir: "/home/u/.openchums/chums/chum_000001/workspace/task_000001",
    };
    expect(SessionSpec.safeParse(spec).success).toBe(true);
    expect(SessionSpec.safeParse({ ...spec, prefix: { text: "x", hash: "nothex" } }).success).toBe(false);
  });
});
