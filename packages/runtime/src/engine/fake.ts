/**
 * The scripted fake engine (§4.3): a first-class `AgentEngine` for every offline test and scenario.
 * No network, no credentials. A script maps each turn to steps; tool calls go through an injected invoker,
 * which in the running system is an MCP client for the session gateway (E1).
 */
import type { AgentEngine, EngineSession } from "@openchums/core";
import type {
  ApprovalDecision,
  EngineCapabilities,
  EngineEvent,
  InferenceFailureMessage,
  RawUsage,
  SessionSpec,
  TurnInput,
} from "@openchums/protocol";

export type FakeStep =
  | { readonly say: string }
  | { readonly call: { readonly tool: string; readonly args?: Readonly<Record<string, unknown>> } }
  | {
      readonly approve: { readonly kind?: "exec" | "patch" | "network" | "other"; readonly summary: string };
      readonly onApprove: readonly FakeStep[];
    }
  | { readonly fail: InferenceFailureMessage }
  | { readonly usage: RawUsage }
  | { readonly wait: number };

export interface FakeTurnContext {
  readonly spec: SessionSpec;
  /** 0-based index of this turn within the session. */
  readonly turnIndex: number;
  /** Results of tool calls made earlier in this turn, in order. */
  readonly toolResults: readonly unknown[];
}

export type FakeScript = (input: TurnInput, ctx: FakeTurnContext) => readonly FakeStep[];

export type ToolInvoker = (
  spec: SessionSpec,
  tool: string,
  args: Readonly<Record<string, unknown>>,
) => Promise<{ ok: boolean; result: unknown }>;

export interface FakeEngineOptions {
  readonly script: FakeScript;
  readonly invokeTool?: ToolInvoker;
  readonly capabilities?: Partial<EngineCapabilities>;
  /** Which usage counters the fake reports; others are omitted (and become `unavailable`). */
  readonly reports?: { readonly cachedInputTokens?: boolean; readonly reasoningTokens?: boolean };
}

export interface FakeCall {
  readonly sessionId: string;
  readonly turnId: string;
  readonly text: string;
  readonly modelId: string;
  readonly effort: string;
}

export const FAKE_CAPABILITIES: EngineCapabilities = {
  engine: "fake",
  protocolVersion: 1,
  auth: { method: "none", state: "not_applicable" },
  models: [
    { family: "luna", modelId: "gpt-luna-6", efforts: ["low", "medium", "high"], defaultEffort: "medium" },
    {
      family: "terra",
      modelId: "gpt-6.1-terra",
      efforts: ["medium", "high", "xhigh"],
      defaultEffort: "high",
    },
    { family: "sol", modelId: "gpt-6.1-sol", efforts: ["medium", "high", "xhigh"], defaultEffort: "high" },
  ],
  cache: {
    promptCacheKey: "unsupported",
    explicitBreakpoints: "unsupported",
    retention: "unsupported",
    appendedEffortUpdate: "unsupported",
  },
  usageMetrics: {
    inputTokens: true,
    cachedInputTokens: false,
    cacheWriteTokens: false,
    outputTokens: true,
    reasoningTokens: false,
    quota: false,
  },
  sandbox: {
    workersEnforced: false,
    detail: "fake engine: no shell, file or script workers; built-in tools are disabled",
  },
};

const estimate = (s: string) => Math.ceil(s.length / 3);

export class FakeEngine implements AgentEngine {
  readonly calls: FakeCall[] = [];
  readonly closedSessions = new Set<string>();
  private readonly caps: EngineCapabilities;
  private readonly opts: FakeEngineOptions;

  constructor(opts: FakeEngineOptions) {
    this.opts = opts;
    this.caps = { ...FAKE_CAPABILITIES, ...opts.capabilities };
  }

  async capabilities(): Promise<EngineCapabilities> {
    return this.caps;
  }

  async startSession(spec: SessionSpec): Promise<EngineSession> {
    const engine = this;
    let turnIndex = 0;
    let interrupted = false;
    let closed = false;
    const answers = new Map<string, ApprovalDecision>();
    const waiters = new Map<string, (d: ApprovalDecision) => void>();
    const decision = (id: string) =>
      answers.has(id)
        ? Promise.resolve(answers.get(id)!)
        : new Promise<ApprovalDecision>((r) => waiters.set(id, r));

    async function* send(input: TurnInput): AsyncGenerator<EngineEvent> {
      if (closed) throw new Error("session closed");
      interrupted = false;
      const model = input.model ?? spec.model;
      engine.calls.push({
        sessionId: spec.sessionId,
        turnId: input.turnId,
        text: input.text,
        modelId: model.modelId,
        effort: model.effort,
      });
      const index = turnIndex++;
      if (engine.caps.auth.state === "signed_out" || engine.caps.auth.state === "expired") {
        yield { type: "turn_end", status: "failed", failure: { kind: "auth_required" } };
        return;
      }
      const m = engine.caps.models.find((x) => x.modelId === model.modelId && x.family === model.family);
      if (!m) {
        yield {
          type: "turn_end",
          status: "failed",
          failure: { kind: "model_not_entitled", model: model.modelId },
        };
        return;
      }
      if (!m.efforts.includes(model.effort)) {
        yield {
          type: "turn_end",
          status: "failed",
          failure: { kind: "effort_unsupported", model: model.modelId, effort: model.effort },
        };
        return;
      }
      let output = "";
      let usageOverride: RawUsage | undefined;
      const toolResults: unknown[] = [];
      let approvals = 0;

      async function* run(steps: readonly FakeStep[]): AsyncGenerator<EngineEvent, "ok" | "stop"> {
        for (const step of steps) {
          if (interrupted) return "stop";
          if ("say" in step) {
            for (const chunk of step.say.match(/.{1,24}/gs) ?? [""]) {
              if (interrupted) return "stop";
              yield { type: "text_delta", text: chunk };
              await Promise.resolve();
            }
            output += step.say;
          } else if ("call" in step) {
            const callId = `${input.turnId}-c${toolResults.length + 1}`;
            yield { type: "tool_activity", callId, tool: step.call.tool, phase: "started" };
            const r = engine.opts.invokeTool
              ? await engine.opts.invokeTool(spec, step.call.tool, step.call.args ?? {})
              : { ok: false, result: "no tool invoker configured" };
            toolResults.push(r.result);
            yield { type: "tool_activity", callId, tool: step.call.tool, phase: "finished", ok: r.ok };
          } else if ("approve" in step) {
            const requestId = `${input.turnId}-a${++approvals}`;
            yield {
              type: "approval_request",
              requestId,
              kind: step.approve.kind ?? "other",
              summary: step.approve.summary,
            };
            if ((await decision(requestId)) === "approve") {
              const r = yield* run(step.onApprove);
              if (r === "stop") return "stop";
            }
          } else if ("fail" in step) {
            yield { type: "turn_end", status: "failed", failure: step.fail };
            return "stop";
          } else if ("usage" in step) {
            usageOverride = step.usage;
          } else if ("wait" in step) {
            await new Promise((r) => setTimeout(r, step.wait));
          }
        }
        return "ok";
      }

      const steps = engine.opts.script(input, { spec, turnIndex: index, toolResults });
      const outcome = yield* run(steps);
      if (interrupted) {
        yield { type: "turn_end", status: "interrupted" };
        return;
      }
      if (outcome === "stop") return; // a `fail` step already ended the turn
      if (output) yield { type: "message", text: output };
      const inputTokens = estimate(spec.prefix.text) + estimate(input.text);
      const usage: RawUsage = usageOverride ?? {
        inputTokens,
        outputTokens: estimate(output),
        ...(engine.opts.reports?.cachedInputTokens
          ? { cachedInputTokens: index > 0 ? estimate(spec.prefix.text) : 0 }
          : {}),
        ...(engine.opts.reports?.reasoningTokens ? { reasoningTokens: 0 } : {}),
      };
      yield { type: "usage", model, usage };
      yield { type: "turn_end", status: "completed", continuationRef: `fake-${spec.sessionId}-${index}` };
    }

    return {
      send,
      answerApproval: async (id, d) => {
        answers.set(id, d);
        waiters.get(id)?.(d);
      },
      interrupt: async () => {
        interrupted = true;
      },
      close: async () => {
        closed = true;
        engine.closedSessions.add(spec.sessionId);
      },
    };
  }
}

/** A script that answers every turn with the same steps. */
export const constantScript =
  (steps: readonly FakeStep[]): FakeScript =>
  () =>
    steps;
