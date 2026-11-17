/**
 * Usage normalisation and budget accounting across every model role and category (§15.2, E4).
 *
 * Provider counters are normalised once, at the engine boundary, into non-overlapping parts (see `UsageRecord`):
 * total = uncached input + cache read + cache write + output. Reasoning is part of output and is never added.
 * Unavailable counters stay unavailable: totals report which parts were unmeasured instead of treating them as 0.
 *
 * Local limits block with `budget_exhausted`; provider limits and auth/model problems have their own reasons
 * (`subscription_limited`, `auth_required`, `model_unavailable`) and never trigger a provider or billing switch.
 */
import type {
  BlockedInfo,
  EpochMs,
  Metric,
  TaskBudget,
  UsageCategory,
  UsageRecord,
} from "@openchums/protocol";

/** Raw counters as an OpenAI-style transport reports them, before normalisation. */
export interface ProviderUsage {
  /** Total input tokens, *including* cached tokens. */
  readonly inputTokens?: number;
  readonly cachedInputTokens?: number;
  readonly cacheWriteTokens?: number;
  /** Total output tokens, *including* reasoning tokens. */
  readonly outputTokens?: number;
  readonly reasoningTokens?: number;
}

const provider = (v: number | undefined): Metric =>
  v === undefined ? { availability: "unavailable" } : { availability: "provider", value: v };

export function normalizeProviderUsage(
  u: ProviderUsage,
): Pick<
  UsageRecord,
  "inputTokens" | "outputTokens" | "cacheReadTokens" | "cacheWriteTokens" | "reasoningTokens"
> {
  const uncached =
    u.inputTokens === undefined
      ? undefined
      : u.cachedInputTokens === undefined
        ? u.inputTokens
        : Math.max(0, u.inputTokens - u.cachedInputTokens);
  return {
    // If the cached share is unknown, the whole input is reported as uncached input and cache reads as unavailable.
    inputTokens: provider(uncached),
    cacheReadTokens: provider(u.cachedInputTokens),
    cacheWriteTokens: provider(u.cacheWriteTokens),
    outputTokens: provider(u.outputTokens),
    reasoningTokens: provider(u.reasoningTokens),
  };
}

export interface UsageTotals {
  readonly tokens: number;
  readonly reasoningTokens: number;
  readonly cacheReadTokens: number;
  readonly turns: number;
  /** Counter names that were unavailable on at least one turn; `tokens` is then a lower bound. */
  readonly unmeasured: readonly string[];
  readonly estimated: boolean;
}

const value = (m: Metric): number | undefined => (m.availability === "unavailable" ? undefined : m.value);

export function sumUsage(records: readonly UsageRecord[]): UsageTotals {
  let tokens = 0;
  let reasoning = 0;
  let cacheRead = 0;
  let estimated = false;
  const unmeasured = new Set<string>();
  for (const r of records) {
    const parts = {
      inputTokens: r.inputTokens,
      cacheReadTokens: r.cacheReadTokens,
      cacheWriteTokens: r.cacheWriteTokens,
      outputTokens: r.outputTokens,
    };
    for (const [name, m] of Object.entries(parts)) {
      const v = value(m);
      if (v === undefined) unmeasured.add(name);
      else tokens += v;
      if (m.availability === "estimated") estimated = true;
    }
    reasoning += value(r.reasoningTokens) ?? 0;
    cacheRead += value(r.cacheReadTokens) ?? 0;
  }
  return {
    tokens,
    reasoningTokens: reasoning,
    cacheReadTokens: cacheRead,
    turns: records.length,
    unmeasured: [...unmeasured].sort(),
    estimated,
  };
}

export interface UsageFilter {
  readonly taskId?: string;
  readonly chumId?: string;
  readonly category?: UsageCategory;
  readonly since?: EpochMs;
}

export function filterUsage(records: readonly UsageRecord[], f: UsageFilter): UsageRecord[] {
  return records.filter(
    (r) =>
      (f.taskId === undefined || r.taskId === f.taskId) &&
      (f.chumId === undefined || r.chumId === f.chumId) &&
      (f.category === undefined || r.category === f.category) &&
      (f.since === undefined || r.recordedAt >= f.since),
  );
}

export interface BudgetUse {
  readonly tokens: number;
  readonly turns: number;
  readonly specialistCalls: number;
  readonly retries: number;
  readonly elapsedMs: number;
}

/** First exceeded local limit as a plain-language `budget_exhausted` block, or undefined. Never raises a limit. */
export function checkTaskBudget(budget: TaskBudget, use: BudgetUse): BlockedInfo | undefined {
  const over = (limit: number | undefined, used: number) => limit !== undefined && used >= limit;
  const msg = (what: string, used: number, limit: number) => ({
    reason: "budget_exhausted" as const,
    message: `This task used its ${what} budget (${used} of ${limit}). Raise the budget or narrow the task to continue.`,
  });
  if (over(budget.tokens, use.tokens)) return msg("token", use.tokens, budget.tokens!);
  if (over(budget.turns, use.turns)) return msg("turn", use.turns, budget.turns!);
  if (over(budget.specialistCalls, use.specialistCalls))
    return msg("specialist-call", use.specialistCalls, budget.specialistCalls!);
  if (over(budget.retries, use.retries)) return msg("retry", use.retries, budget.retries!);
  if (over(budget.wallClockMs, use.elapsedMs)) return msg("time", use.elapsedMs, budget.wallClockMs!);
  return undefined;
}

/** Failures reported by the engine/transport, mapped to specific blockers (§4.7, SC-31). */
export type InferenceFailure =
  | { readonly kind: "auth_required"; readonly detail?: string }
  | { readonly kind: "model_not_entitled"; readonly model: string }
  | { readonly kind: "effort_unsupported"; readonly model: string; readonly effort: string }
  | { readonly kind: "usage_limit"; readonly resetsAt?: EpochMs }
  | { readonly kind: "rate_limited"; readonly retryAfterMs?: number };

export function blockForInferenceFailure(
  f: InferenceFailure,
): BlockedInfo & { readonly retryAt?: EpochMs; readonly retryAfterMs?: number } {
  switch (f.kind) {
    case "auth_required":
      return {
        reason: "auth_required",
        message:
          "The ChatGPT sign-in for OpenChums has expired or was revoked. Sign in again from a client to continue.",
      };
    case "model_not_entitled":
      return {
        reason: "model_unavailable",
        message: `The configured model ${f.model} is not available to this ChatGPT account. Choose a supported model in the configuration.`,
      };
    case "effort_unsupported":
      return {
        reason: "model_unavailable",
        message: `${f.model} does not support reasoning effort "${f.effort}" on this account.`,
      };
    case "usage_limit":
      return f.resetsAt !== undefined
        ? {
            reason: "subscription_limited",
            message: "The ChatGPT subscription usage limit was reached. Work resumes when the limit resets.",
            retryAt: f.resetsAt,
          }
        : {
            reason: "subscription_limited",
            message:
              "The ChatGPT subscription usage limit was reached. Work resumes when the provider allows it.",
          };
    case "rate_limited":
      return f.retryAfterMs !== undefined
        ? {
            reason: "subscription_limited",
            message: "The provider asked OpenChums to slow down; it will retry when allowed.",
            retryAfterMs: f.retryAfterMs,
          }
        : {
            reason: "subscription_limited",
            message: "The provider asked OpenChums to slow down; it will retry when allowed.",
          };
  }
}
