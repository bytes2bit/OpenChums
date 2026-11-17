import type { AgentEngine, EngineSession } from "@openchums/core";
import type { EngineCapabilities, EngineEvent, SessionSpec, TurnInput } from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import { type ContractHarness, runEngineContract, runTurn } from "../src/index.ts";

const caps: EngineCapabilities = {
  engine: "stub",
  protocolVersion: 1,
  auth: { method: "none", state: "not_applicable" },
  models: [{ family: "luna", modelId: "gpt-luna-6", efforts: ["low", "medium"], defaultEffort: "medium" }],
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
  sandbox: { workersEnforced: false, detail: "stub: no workers" },
};
const spec = {
  sessionId: "ses_000001",
  chumId: "chum_000001",
  kind: "task",
  model: { family: "luna", modelId: "gpt-luna-6", effort: "medium" },
  prefix: { text: "p", hash: "a".repeat(64) },
  gateway: { url: "http://127.0.0.1:1/mcp", token: "t".repeat(32) },
  workspaceDir: "/tmp/ws",
} as SessionSpec;
const turn = (text: string, effort?: string): TurnInput =>
  ({
    turnId: "turn_000001",
    text,
    ...(effort ? { model: { family: "luna", modelId: "gpt-luna-6", effort } } : {}),
  }) as TurnInput;

/** A tiny hand-written engine with switchable defects, to prove the suite catches each one. */
function stubEngine(
  defect?: "invalid_event" | "self_approve" | "substitute_effort" | "foreign_tool",
): AgentEngine {
  return {
    capabilities: async () => caps,
    startSession: async (): Promise<EngineSession> => {
      let interrupted = false;
      // Answers may arrive before the engine starts waiting for them, so they are buffered by request id.
      const answers = new Map<string, string>();
      const waiters = new Map<string, (d: string) => void>();
      const decisionFor = (id: string) =>
        answers.has(id) ? Promise.resolve(answers.get(id)!) : new Promise<string>((r) => waiters.set(id, r));
      return {
        async *send(input: TurnInput): AsyncGenerator<EngineEvent> {
          const model = input.model ?? spec.model;
          if (defect === "invalid_event") yield { type: "telepathy" } as unknown as EngineEvent;
          if (!caps.models[0]!.efforts.includes(model.effort)) {
            if (defect === "substitute_effort") {
              yield { type: "usage", model: { ...model, effort: "medium" }, usage: { outputTokens: 1 } };
              yield { type: "turn_end", status: "completed" };
            } else
              yield {
                type: "turn_end",
                status: "failed",
                failure: { kind: "effort_unsupported", model: model.modelId, effort: model.effort },
              };
            return;
          }
          if (input.text === "approval") {
            yield { type: "approval_request", requestId: "r1", kind: "exec", summary: "write report" };
            const decision = defect === "self_approve" ? "approve" : await decisionFor("r1");
            if (decision === "approve") {
              const tool = defect === "foreign_tool" ? "shell.exec" : "files.write";
              yield { type: "tool_activity", callId: "c1", tool, phase: "started" };
              yield { type: "tool_activity", callId: "c1", tool, phase: "finished", ok: true };
            }
          }
          for (let i = 0; i < (input.text === "long" ? 5 : 1); i++) {
            if (interrupted) {
              yield { type: "turn_end", status: "interrupted" };
              return;
            }
            yield { type: "text_delta", text: `chunk${i} ` };
            await new Promise((r) => setTimeout(r, 1));
          }
          yield { type: "usage", model, usage: { inputTokens: 10, outputTokens: 5 } };
          yield { type: "turn_end", status: "completed" };
        },
        answerApproval: async (id, d) => {
          answers.set(id, d);
          waiters.get(id)?.(d);
        },
        interrupt: async () => {
          interrupted = true;
        },
        close: async () => {},
      };
    },
  };
}

const harness = (engine: AgentEngine): ContractHarness => ({
  engine,
  spec,
  routineTurn: turn("hello"),
  approvalTurn: turn("approval"),
  longTurn: turn("long"),
  unsupportedEffortTurn: turn("hello", "ultra"),
  gatewayTools: ["files.write", "chum.memory.search"],
});

describe("engine contract suite (E1–E6)", () => {
  it("a conforming engine passes every check", async () => {
    const results = await runEngineContract(harness(stubEngine()));
    expect(results.filter((r) => !r.ok)).toEqual([]);
    expect(new Set(results.map((r) => r.id))).toEqual(new Set(["E1", "E2", "E3", "E4", "E5", "E6"]));
  });

  const defects = [
    ["invalid_event", "E4"],
    ["self_approve", "E3"],
    ["substitute_effort", "E6"],
    ["foreign_tool", "E1"],
  ] as const;
  for (const [defect, id] of defects) {
    it(`detects an engine that violates ${id} (${defect})`, async () => {
      const failed = (await runEngineContract(harness(stubEngine(defect))))
        .filter((r) => !r.ok)
        .map((r) => r.id);
      expect(failed).toContain(id);
    });
  }

  it("runTurn denies approvals by default and folds deltas into text", async () => {
    const s = await stubEngine().startSession(spec);
    const r = await runTurn(s, turn("approval"));
    expect(r.approvals).toEqual([{ requestId: "r1", decision: "deny" }]);
    expect(r.toolActivity).toEqual([]);
    expect(r.text).toBe("chunk0 ");
  });
});
