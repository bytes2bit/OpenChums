/**
 * Engine boundary messages (§4.3). These are the shapes exchanged between the runtime and an `AgentEngine`
 * (the fake engine, or the OpenChums headless bridge to the forked Codex harness). They are validated on both
 * sides; the Rust bridge contract is generated from them at S-081.
 *
 * INV-05: no field carries a credential value. The gateway token is a per-session, runtime-issued capability for
 * the trusted harness transport; it never enters model input.
 */
import { z } from "zod";
import { Effort, ModelFamily, SessionKind } from "./entities.ts";
import { ChumId, SessionId, Sha256, TurnId } from "./ids.ts";

export const ENGINE_PROTOCOL_VERSION = 1;

/** A concrete model choice for a session or a turn. */
export const ModelSelection = z
  .object({ family: ModelFamily, modelId: z.string().min(1), effort: Effort })
  .strict();
export type ModelSelection = z.infer<typeof ModelSelection>;

export const Support = z.enum(["supported", "unsupported", "unverified"]);
export type Support = z.infer<typeof Support>;

export const EngineCapabilities = z
  .object({
    engine: z.string().min(1),
    protocolVersion: z.number().int().positive(),
    auth: z
      .object({
        method: z.enum(["chatgpt", "none"]),
        state: z.enum(["signed_in", "signed_out", "expired", "not_applicable"]),
      })
      .strict(),
    /** Models the authenticated account can use, with the efforts each supports (E6). */
    models: z.array(
      z
        .object({
          family: ModelFamily,
          modelId: z.string().min(1),
          efforts: z.array(Effort).min(1),
          defaultEffort: Effort,
        })
        .strict(),
    ),
    cache: z
      .object({
        promptCacheKey: Support,
        explicitBreakpoints: Support,
        retention: Support,
        /** Whether an effort change can be appended without a new prefix (§7.6 item 3). */
        appendedEffortUpdate: Support,
      })
      .strict(),
    /** Which usage counters this engine reports (E4). Unreported counters are recorded as unavailable. */
    usageMetrics: z
      .object({
        inputTokens: z.boolean(),
        cachedInputTokens: z.boolean(),
        cacheWriteTokens: z.boolean(),
        outputTokens: z.boolean(),
        reasoningTokens: z.boolean(),
        quota: z.boolean(),
      })
      .strict(),
    sandbox: z.object({ workersEnforced: z.boolean(), detail: z.string() }).strict(),
  })
  .strict();
export type EngineCapabilities = z.infer<typeof EngineCapabilities>;

export const SessionSpec = z
  .object({
    sessionId: SessionId,
    chumId: ChumId,
    kind: SessionKind,
    model: ModelSelection,
    /** The stable prefix (§7.6), pinned for the session. */
    prefix: z.object({ text: z.string(), hash: Sha256 }).strict(),
    /** The single external tool endpoint (E1): the session gateway. */
    gateway: z.object({ url: z.string().url(), token: z.string().min(16) }).strict(),
    /** The only directory workers may write (E2). */
    workspaceDir: z.string().min(1),
    /** Opaque engine thread to resume, if the engine still has it (E5: optimisation only). */
    resumeRef: z.string().max(512).optional(),
    /** Opaque, scoped cache identifier, used only where verified (§7.6 item 4). */
    cacheKey: z.string().max(256).optional(),
  })
  .strict();
export type SessionSpec = z.infer<typeof SessionSpec>;

export const TurnInput = z
  .object({
    turnId: TurnId,
    /** Changing content for this turn: the context suffix and/or the user's message. */
    text: z.string(),
    /** Per-turn model/effort (escalation within a continuation); defaults to the session's. */
    model: ModelSelection.optional(),
  })
  .strict();
export type TurnInput = z.infer<typeof TurnInput>;

export const RawUsage = z
  .object({
    inputTokens: z.number().int().nonnegative().optional(),
    cachedInputTokens: z.number().int().nonnegative().optional(),
    cacheWriteTokens: z.number().int().nonnegative().optional(),
    outputTokens: z.number().int().nonnegative().optional(),
    reasoningTokens: z.number().int().nonnegative().optional(),
  })
  .strict();
export type RawUsage = z.infer<typeof RawUsage>;

export const InferenceFailureSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("auth_required"), detail: z.string().optional() }).strict(),
  z.object({ kind: z.literal("model_not_entitled"), model: z.string() }).strict(),
  z.object({ kind: z.literal("effort_unsupported"), model: z.string(), effort: z.string() }).strict(),
  z.object({ kind: z.literal("usage_limit"), resetsAt: z.number().int().nonnegative().optional() }).strict(),
  z
    .object({ kind: z.literal("rate_limited"), retryAfterMs: z.number().int().nonnegative().optional() })
    .strict(),
  z.object({ kind: z.literal("engine_error"), message: z.string() }).strict(),
]);
export type InferenceFailureMessage = z.infer<typeof InferenceFailureSchema>;

export const EngineEvent = z.discriminatedUnion("type", [
  z.object({ type: z.literal("text_delta"), text: z.string() }).strict(),
  z.object({ type: z.literal("message"), text: z.string() }).strict(),
  /** Observability only: tool calls go to the gateway, which records them itself. */
  z
    .object({
      type: z.literal("tool_activity"),
      callId: z.string().min(1),
      tool: z.string().min(1),
      phase: z.enum(["started", "finished"]),
      ok: z.boolean().optional(),
    })
    .strict(),
  /** E3: an engine-side approval request; the runtime's policy answers it, never the model. */
  z
    .object({
      type: z.literal("approval_request"),
      requestId: z.string().min(1),
      kind: z.enum(["exec", "patch", "network", "other"]),
      summary: z.string(),
    })
    .strict(),
  /** E4: per-turn usage with the model and effort actually used. */
  z.object({ type: z.literal("usage"), model: ModelSelection, usage: RawUsage }).strict(),
  z
    .object({
      type: z.literal("turn_end"),
      status: z.enum(["completed", "interrupted", "failed"]),
      failure: InferenceFailureSchema.optional(),
      /** Opaque continuation/thread reference after this turn, if any (disposable). */
      continuationRef: z.string().max(512).optional(),
    })
    .strict(),
]);
export type EngineEvent = z.infer<typeof EngineEvent>;

export const ApprovalDecision = z.enum(["approve", "deny"]);
export type ApprovalDecision = z.infer<typeof ApprovalDecision>;
