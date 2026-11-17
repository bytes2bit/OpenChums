import type { SessionSpec, TurnInput } from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import { FakeEngine, type FakeStep, runEngineContract, runTurn } from "../src/index.ts";

const spec = {
  sessionId: "ses_000001",
  chumId: "chum_000001",
  kind: "task",
  model: { family: "luna", modelId: "gpt-luna-6", effort: "medium" },
  prefix: { text: "# Runtime instructions\nBe careful.", hash: "a".repeat(64) },
  gateway: { url: "http://127.0.0.1:1/mcp/ses_000001", token: "t".repeat(32) },
  workspaceDir: "/tmp/ws",
} as SessionSpec;
const turn = (text: string, model?: TurnInput["model"]): TurnInput =>
  ({ turnId: "turn_000001", text, ...(model ? { model } : {}) }) as TurnInput;

const script = (input: TurnInput): FakeStep[] => {
  switch (input.text) {
    case "approval":
      return [
        {
          approve: { kind: "exec", summary: "write the report" },
          onApprove: [{ call: { tool: "files.write", args: { path: "out.xlsx" } } }],
        },
      ];
    case "long":
      return [{ say: "x".repeat(400) }];
    default:
      return [{ say: "Twelve reports have arrived." }];
  }
};

describe("fake engine (S-041)", () => {
  it("passes the E1–E6 contract suite", async () => {
    const engine = new FakeEngine({ script, invokeTool: async () => ({ ok: true, result: "written" }) });
    const results = await runEngineContract({
      engine,
      spec,
      routineTurn: turn("hello"),
      approvalTurn: turn("approval"),
      longTurn: turn("long"),
      unsupportedEffortTurn: turn("hello", { family: "luna", modelId: "gpt-luna-6", effort: "ultra" }),
      gatewayTools: ["files.write"],
    });
    expect(results.filter((r) => !r.ok)).toEqual([]);
  });

  it("calls tools through the injected invoker and records turns", async () => {
    const invoked: string[] = [];
    const engine = new FakeEngine({
      script: () => [{ call: { tool: "chum.memory.search", args: { query: "inputs" } } }, { say: "done" }],
      invokeTool: async (_s, tool) => {
        invoked.push(tool);
        return { ok: true, result: [] };
      },
    });
    const s = await engine.startSession(spec);
    const r = await runTurn(s, turn("go"));
    expect(invoked).toEqual(["chum.memory.search"]);
    expect(r.toolActivity.map((t) => t.phase)).toEqual(["started", "finished"]);
    expect(r.text).toBe("done");
    expect(engine.calls).toMatchObject([
      { sessionId: "ses_000001", modelId: "gpt-luna-6", effort: "medium" },
    ]);
  });

  it("E4: counters it does not report are absent, so the runtime records them as unavailable", async () => {
    const s = await new FakeEngine({ script }).startSession(spec);
    const r = await runTurn(s, turn("hello"));
    expect(r.usage[0]!.usage.cachedInputTokens).toBeUndefined();
    expect(r.usage[0]!.usage.inputTokens).toBeGreaterThan(0);
  });

  it("SC-31 groundwork: signed-out auth, unknown models and scripted provider limits fail explicitly", async () => {
    const out = await new FakeEngine({
      script,
      capabilities: { auth: { method: "chatgpt", state: "expired" } },
    }).startSession(spec);
    expect((await runTurn(out, turn("hello"))).failure).toEqual({ kind: "auth_required" });
    const s = await new FakeEngine({ script }).startSession(spec);
    expect(
      (await runTurn(s, turn("hello", { family: "sol", modelId: "gpt-6.1-astra", effort: "high" }))).failure,
    ).toEqual({
      kind: "model_not_entitled",
      model: "gpt-6.1-astra",
    });
    const limited = await new FakeEngine({
      script: () => [{ fail: { kind: "usage_limit", resetsAt: 5 } }],
    }).startSession(spec);
    expect(await runTurn(limited, turn("x"))).toMatchObject({
      status: "failed",
      failure: { kind: "usage_limit", resetsAt: 5 },
    });
  });
});
