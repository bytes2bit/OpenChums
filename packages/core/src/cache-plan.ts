/**
 * Per-model continuations and cache planning (§7.6, INV-17, D-35).
 *
 * Each model family keeps its own bounded, append-only continuation inside a session, so a specialist call
 * never destroys the base model's reusable history and no cross-model cache hit is ever assumed. Every event
 * that can invalidate provider reuse is an explicit, recorded boundary:
 *
 * - `new_continuation`   first use of a family in this session (cold by construction);
 * - `prefix_change`      the pinned prefix (instructions, tool schemas, identity…) changed: restart that family;
 * - `model_change`       a different transport model within the family: restart that family;
 * - `effort_change`      effort changed and the transport cannot append it: kept, but measured as cold;
 * - `rotation`           the continuation reached its turn/token limit (§7.2): the session rotates.
 *
 * Cache keys are opaque hashes scoped by installation, Chum, continuation scope, model and prefix version. They
 * are neither credentials nor permissions, and they cannot force a hit.
 */
import type { Effort, ModelFamily, Sha256, Support } from "@openchums/protocol";
import { hashCanonical } from "./canonical.ts";

export interface Continuation {
  readonly family: ModelFamily;
  readonly modelId: string;
  readonly prefixHash: Sha256;
  readonly effort: Effort;
  readonly cacheKey: string;
  readonly turns: number;
  /** Approximate tokens accumulated beyond the prefix. */
  readonly tokens: number;
  /** Disposable provider reference (E5). */
  readonly ref?: string;
  /** Generation counter: increments on every restart of this family's continuation. */
  readonly generation: number;
}

export type BoundaryKind =
  | "new_continuation"
  | "prefix_change"
  | "model_change"
  | "effort_change"
  | "rotation";

export interface Boundary {
  readonly kind: BoundaryKind;
  readonly family: ModelFamily;
  readonly detail: string;
  /** Usage for the next turn on this family should be reported as a cold run. */
  readonly measureAsCold: boolean;
}

export interface CachePlanState {
  readonly scope: CacheScope;
  readonly continuations: ReadonlyMap<ModelFamily, Continuation>;
}

export interface CacheScope {
  readonly installationId: string;
  readonly chumId: string;
  /** The related-work scope: a task id, or the conversation session lineage. */
  readonly continuationScope: string;
}

export interface ContinuationLimits {
  readonly maxTurns: number;
  readonly maxTokens: number;
}

export const DEFAULT_CONTINUATION_LIMITS: ContinuationLimits = { maxTurns: 40, maxTokens: 60_000 };

export interface TurnRequest {
  readonly family: ModelFamily;
  readonly modelId: string;
  readonly effort: Effort;
  readonly prefixHash: Sha256;
  /** Engine capability: can an effort change be appended without a new prefix? */
  readonly appendedEffortUpdate: Support;
}

export interface TurnPlan {
  readonly continuation: Continuation;
  /** Whether this turn appends to an existing continuation of the same family. */
  readonly appends: boolean;
  readonly effortUpdate: "none" | "appended" | "boundary";
  readonly boundaries: readonly Boundary[];
}

export function newCachePlan(scope: CacheScope): CachePlanState {
  return { scope, continuations: new Map() };
}

/** Opaque, stable identifier. Contains no raw user data. */
export function cacheKeyFor(
  scope: CacheScope,
  family: ModelFamily,
  modelId: string,
  prefixHash: Sha256,
  generation: number,
): string {
  const h = hashCanonical({
    v: 1,
    i: scope.installationId,
    c: scope.chumId,
    s: scope.continuationScope,
    f: family,
    m: modelId,
    p: prefixHash,
    g: generation,
  });
  return `oc_${h.slice(0, 40)}`;
}

function fresh(state: CachePlanState, req: TurnRequest, generation: number): Continuation {
  return {
    family: req.family,
    modelId: req.modelId,
    prefixHash: req.prefixHash,
    effort: req.effort,
    cacheKey: cacheKeyFor(state.scope, req.family, req.modelId, req.prefixHash, generation),
    turns: 0,
    tokens: 0,
    generation,
  };
}

/** Plans one turn. Other families' continuations are never touched. */
export function planTurn(state: CachePlanState, req: TurnRequest): { state: CachePlanState; plan: TurnPlan } {
  const existing = state.continuations.get(req.family);
  const boundaries: Boundary[] = [];
  let continuation: Continuation;
  let appends = false;
  let effortUpdate: TurnPlan["effortUpdate"] = "none";

  if (!existing) {
    continuation = fresh(state, req, 0);
    boundaries.push({
      kind: "new_continuation",
      family: req.family,
      detail: `first ${req.family} turn in this scope`,
      measureAsCold: true,
    });
  } else if (existing.prefixHash !== req.prefixHash) {
    continuation = fresh(state, req, existing.generation + 1);
    boundaries.push({
      kind: "prefix_change",
      family: req.family,
      detail: "the pinned prefix version changed",
      measureAsCold: true,
    });
  } else if (existing.modelId !== req.modelId) {
    continuation = fresh(state, req, existing.generation + 1);
    boundaries.push({
      kind: "model_change",
      family: req.family,
      detail: `${existing.modelId} → ${req.modelId}`,
      measureAsCold: true,
    });
  } else {
    appends = true;
    continuation = existing;
    if (existing.effort !== req.effort) {
      if (req.appendedEffortUpdate === "supported") {
        effortUpdate = "appended";
      } else {
        effortUpdate = "boundary";
        boundaries.push({
          kind: "effort_change",
          family: req.family,
          detail: `effort ${existing.effort} → ${req.effort}; appending is ${req.appendedEffortUpdate} on this transport`,
          measureAsCold: true,
        });
      }
      continuation = { ...continuation, effort: req.effort };
    }
  }
  const continuations = new Map(state.continuations);
  continuations.set(req.family, continuation);
  return { state: { ...state, continuations }, plan: { continuation, appends, effortUpdate, boundaries } };
}

/** Records a finished turn's growth and provider reference. */
export function recordTurn(
  state: CachePlanState,
  family: ModelFamily,
  tokensAdded: number,
  ref?: string,
): CachePlanState {
  const c = state.continuations.get(family);
  if (!c) throw new RangeError(`no ${family} continuation to record`);
  const continuations = new Map(state.continuations);
  continuations.set(family, {
    ...c,
    turns: c.turns + 1,
    tokens: c.tokens + tokensAdded,
    ...(ref !== undefined ? { ref } : {}),
  });
  return { ...state, continuations };
}

/**
 * Rotation is due when the continuation reached its bounds (§7.2). Rotation is an explicit cache boundary; it is
 * never done every turn, and history is never kept unbounded just for a cache hit.
 */
export function rotationDue(
  c: Continuation,
  limits: ContinuationLimits = DEFAULT_CONTINUATION_LIMITS,
): Boundary | undefined {
  if (c.turns >= limits.maxTurns || c.tokens >= limits.maxTokens) {
    return {
      kind: "rotation",
      family: c.family,
      detail: `${c.turns} turns, ~${c.tokens} tokens`,
      measureAsCold: true,
    };
  }
  return undefined;
}
