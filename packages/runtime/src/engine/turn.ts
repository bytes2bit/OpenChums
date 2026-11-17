/**
 * Runtime side of the engine boundary: validates every event against the protocol schema and folds a turn's
 * events into a result. Invalid events are a contract violation, never silently dropped.
 */
import type { EngineSession } from "@openchums/core";
import {
  type ApprovalDecision,
  EngineEvent,
  type InferenceFailureMessage,
  type ModelSelection,
  type RawUsage,
  type TurnInput,
} from "@openchums/protocol";

export class EngineContractError extends Error {}

export async function* validatedEvents(source: AsyncIterable<unknown>): AsyncGenerator<EngineEvent> {
  for await (const raw of source) {
    const parsed = EngineEvent.safeParse(raw);
    if (!parsed.success)
      throw new EngineContractError(`engine emitted an invalid event: ${parsed.error.message}`);
    yield parsed.data;
  }
}

export interface TurnResult {
  readonly text: string;
  readonly toolActivity: readonly {
    readonly tool: string;
    readonly phase: "started" | "finished";
    readonly ok?: boolean;
  }[];
  readonly usage: readonly { readonly model: ModelSelection; readonly usage: RawUsage }[];
  readonly approvals: readonly { readonly requestId: string; readonly decision: ApprovalDecision }[];
  readonly status: "completed" | "interrupted" | "failed";
  readonly failure?: InferenceFailureMessage;
  readonly continuationRef?: string;
}

export interface TurnHandlers {
  /** E3: policy answers engine approval requests; the default denies. */
  readonly onApproval?: (
    req: Extract<EngineEvent, { type: "approval_request" }>,
  ) => Promise<ApprovalDecision> | ApprovalDecision;
  readonly onEvent?: (e: EngineEvent) => void;
}

export async function runTurn(
  session: EngineSession,
  input: TurnInput,
  handlers: TurnHandlers = {},
): Promise<TurnResult> {
  let text = "";
  let deltas = "";
  const toolActivity: { tool: string; phase: "started" | "finished"; ok?: boolean }[] = [];
  const usage: { model: ModelSelection; usage: RawUsage }[] = [];
  const approvals: { requestId: string; decision: ApprovalDecision }[] = [];
  for await (const e of validatedEvents(session.send(input))) {
    handlers.onEvent?.(e);
    switch (e.type) {
      case "text_delta":
        deltas += e.text;
        break;
      case "message":
        text += e.text;
        break;
      case "tool_activity":
        toolActivity.push({ tool: e.tool, phase: e.phase, ...(e.ok !== undefined ? { ok: e.ok } : {}) });
        break;
      case "approval_request": {
        const decision = handlers.onApproval ? await handlers.onApproval(e) : "deny";
        approvals.push({ requestId: e.requestId, decision });
        await session.answerApproval(e.requestId, decision);
        break;
      }
      case "usage":
        usage.push({ model: e.model, usage: e.usage });
        break;
      case "turn_end":
        return {
          text: text || deltas,
          toolActivity,
          usage,
          approvals,
          status: e.status,
          ...(e.failure ? { failure: e.failure } : {}),
          ...(e.continuationRef ? { continuationRef: e.continuationRef } : {}),
        };
    }
  }
  throw new EngineContractError("the turn ended without a turn_end event");
}
