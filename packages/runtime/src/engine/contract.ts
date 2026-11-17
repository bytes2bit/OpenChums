/**
 * The engine contract suite (§4.3, E1–E6). Plain code returning results, so the fake engine (S-041), the Codex
 * bridge (S-082) and `openchums doctor` all run the same checks. Live OS/auth/cache enforcement is verified
 * separately (S-083, S-085); this suite checks the contract an engine presents to the runtime.
 *
 * Ordering rule engines must follow: the runtime answers an `approval_request` as soon as it receives the event,
 * possibly before the engine starts waiting, so engines buffer answers by request id.
 */
import type { AgentEngine } from "@openchums/core";
import { EngineCapabilities, type SessionSpec, type TurnInput } from "@openchums/protocol";
import { EngineContractError, runTurn } from "./turn.ts";

export interface ContractResult {
  readonly id: "E1" | "E2" | "E3" | "E4" | "E5" | "E6";
  readonly check: string;
  readonly ok: boolean;
  readonly detail?: string;
}

/** Engine-specific inputs that provoke each behaviour (a script for the fake, a recorded transcript for the bridge). */
export interface ContractHarness {
  readonly engine: AgentEngine;
  readonly spec: SessionSpec;
  /** A routine turn that completes with text and usage. */
  readonly routineTurn: TurnInput;
  /** A turn whose first step asks for approval and, if approved, performs a gateway tool call. */
  readonly approvalTurn: TurnInput;
  /** A turn long enough to be interrupted mid-stream. */
  readonly longTurn: TurnInput;
  /** A turn selecting an effort the model does not support. */
  readonly unsupportedEffortTurn: TurnInput;
  /** Tool names the gateway serves for this session (E1). Built-ins must be namespaced `builtin.`. */
  readonly gatewayTools: readonly string[];
}

export async function runEngineContract(h: ContractHarness): Promise<ContractResult[]> {
  const results: ContractResult[] = [];
  const record = (id: ContractResult["id"], check: string, ok: boolean, detail?: string) =>
    results.push({ id, check, ok, ...(detail !== undefined ? { detail } : {}) });
  const attempt = async (id: ContractResult["id"], check: string, fn: () => Promise<boolean | string>) => {
    try {
      const r = await fn();
      record(id, check, r === true, typeof r === "string" ? r : undefined);
    } catch (e) {
      record(
        id,
        check,
        false,
        e instanceof EngineContractError ? e.message : `threw: ${(e as Error).message}`,
      );
    }
  };

  // E6: capabilities are well-formed and never list an Astra model.
  let caps: EngineCapabilities | undefined;
  await attempt("E6", "capabilities validate against the protocol", async () => {
    const parsed = EngineCapabilities.safeParse(await h.engine.capabilities());
    if (!parsed.success) return parsed.error.message;
    caps = parsed.data;
    return caps.models.every((m) => !/astra/i.test(m.modelId)) || "capabilities list an Astra model";
  });

  // E1 + E4: a routine turn yields valid events, usage with the selected model, and only gateway/built-in tools.
  await attempt(
    "E4",
    "routine turn reports usage for the selected model and ends with turn_end",
    async () => {
      const s = await h.engine.startSession(h.spec);
      try {
        const r = await runTurn(s, h.routineTurn);
        if (r.status !== "completed") return `status ${r.status}`;
        if (r.usage.length === 0) return "no usage event";
        const want = h.routineTurn.model ?? h.spec.model;
        return (
          r.usage.every((u) => u.model.modelId === want.modelId && u.model.effort === want.effort) ||
          "usage reports a different model/effort"
        );
      } finally {
        await s.close();
      }
    },
  );

  await attempt("E1", "tools come only from the session gateway or sandboxed built-ins", async () => {
    const s = await h.engine.startSession(h.spec);
    try {
      const r = await runTurn(s, h.approvalTurn, { onApproval: () => "approve" });
      const foreign = r.toolActivity.filter(
        (t) => !h.gatewayTools.includes(t.tool) && !t.tool.startsWith("builtin."),
      );
      if (foreign.length) return `unexpected tools: ${foreign.map((t) => t.tool).join(", ")}`;
      const builtins = r.toolActivity.filter((t) => t.tool.startsWith("builtin."));
      // E2: without an enforced worker sandbox, built-ins must be disabled.
      if (caps && !caps.sandbox.workersEnforced && builtins.length)
        return "built-in tools ran without an enforced sandbox (E2)";
      return true;
    } finally {
      await s.close();
    }
  });

  await attempt("E2", "sandbox status is reported explicitly", async () =>
    caps ? caps.sandbox.detail.length > 0 || "empty sandbox detail" : "no capabilities",
  );

  // E3: approval requests go to the runtime; a denial prevents the gated step.
  await attempt("E3", "a denied approval request prevents the gated step", async () => {
    const s = await h.engine.startSession(h.spec);
    try {
      const r = await runTurn(s, h.approvalTurn, { onApproval: () => "deny" });
      if (r.approvals.length === 0) return "the engine never asked for approval";
      const ran = r.toolActivity.some((t) => t.phase === "finished" && t.ok === true);
      return !ran || "the gated tool ran after a denial";
    } finally {
      await s.close();
    }
  });

  // E5: an interrupted session loses nothing the runtime needs; a fresh session from the same spec works.
  await attempt("E5", "interrupt mid-turn, close, and rebuild from the runtime's spec", async () => {
    const s = await h.engine.startSession(h.spec);
    const it = s.send(h.longTurn)[Symbol.asyncIterator]();
    await it.next();
    await s.interrupt();
    let end: string | undefined;
    for (let n = await it.next(); !n.done; n = await it.next()) {
      const e = n.value as { type: string; status?: string };
      if (e.type === "turn_end") end = e.status;
    }
    await s.close();
    if (end !== "interrupted") return `after interrupt the turn ended with ${end ?? "nothing"}`;
    const { resumeRef: _drop, ...fresh } = h.spec;
    const again = await h.engine.startSession(fresh);
    try {
      return (await runTurn(again, h.routineTurn)).status === "completed" || "a fresh session could not run";
    } finally {
      await again.close();
    }
  });

  // E6: explicit selection is honoured; an unsupported effort is reported, never substituted.
  await attempt("E6", "an unsupported effort fails explicitly instead of being substituted", async () => {
    const s = await h.engine.startSession(h.spec);
    try {
      const r = await runTurn(s, h.unsupportedEffortTurn);
      if (r.status !== "failed") return `status ${r.status}`;
      if (r.failure?.kind !== "effort_unsupported") return `failure ${r.failure?.kind ?? "none"}`;
      return r.usage.length === 0 || "usage reported for a refused effort";
    } finally {
      await s.close();
    }
  });

  return results;
}
