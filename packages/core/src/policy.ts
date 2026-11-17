/**
 * Effect classification (§10.1) and policy evaluation (§10.2).
 *
 * Policy order, first match wins:
 *   1. runtime or Chum paused → hold
 *   2. a matching deny rule → deny
 *   3. scope check (account, destination, resource) fails → deny
 *   4. read or internal → allow
 *   5. a grant matches, the skill is verified and taint rules pass → notify
 *   6. otherwise → ask
 *
 * INV-02: the only mode that executes without an alert is `allow`, and `allow` is reachable only for `read` and
 * `internal`. Every other effect is approved before execution (`ask`) or reported at execution (`notify`).
 */
import type { AccountRef, EffectClass, Grant, GrantId, SkillStatus, ToolName } from "@openchums/protocol";
import { globToRegExp } from "./trigger.ts";

const EFFECT_RANK: Readonly<Record<EffectClass, number>> = {
  read: 0,
  internal: 1,
  egress: 2,
  "external.reversible": 3,
  "external.irreversible": 4,
};

export const effectRank = (e: EffectClass): number => EFFECT_RANK[e];
export const maxEffect = (a: EffectClass, b: EffectClass): EffectClass =>
  EFFECT_RANK[a] >= EFFECT_RANK[b] ? a : b;
export const isExternalEffect = (e: EffectClass): boolean => EFFECT_RANK[e] >= EFFECT_RANK.egress;

export interface ClassifyInput {
  /** The class declared by the connector manifest or by the user's classification; absent for unmanifested tools. */
  readonly declared?: EffectClass | undefined;
  /** What the gateway itself observed about the affected resource (e.g. an existing file would be overwritten). */
  readonly observed?: EffectClass | undefined;
}

/**
 * Unmanifested tools are `external.irreversible` until the user classifies them. The gateway's own observations
 * can raise the class, never lower it.
 */
export function classifyEffect(input: ClassifyInput): EffectClass {
  const declared = input.declared ?? "external.irreversible";
  return input.observed ? maxEffect(declared, input.observed) : declared;
}

/** A user-configured deny rule. `tool` is an exact name or a glob such as `mail.*`. */
export interface DenyRule {
  readonly tool: string;
  /** Deny only at or above this effect class. */
  readonly minEffect?: EffectClass;
}

export function denyRuleMatches(rule: DenyRule, tool: ToolName, effect: EffectClass): boolean {
  const toolMatches =
    rule.tool === tool || globToRegExp(rule.tool.replaceAll(".", "/")).test(tool.replaceAll(".", "/"));
  return toolMatches && (rule.minEffect === undefined || effectRank(effect) >= effectRank(rule.minEffect));
}

export type ScopeCheck = { readonly ok: true } | { readonly ok: false; readonly reason: string };

export interface ScopeRequest {
  readonly account?: AccountRef | undefined;
  readonly destination?: string | undefined;
}

export interface AuthorizedScope {
  /** Accounts this Chum may use with this connector. Empty or absent: no account-bound tools. */
  readonly accounts?: readonly AccountRef[];
  /** Destination globs (paths, domains, recipients) this Chum may touch at all. Absent: unrestricted by scope. */
  readonly destinations?: readonly string[];
}

/** Rule 3: the account, destination and resource must lie within what the user authorised. */
export function checkScope(req: ScopeRequest, scope: AuthorizedScope): ScopeCheck {
  if (req.account !== undefined && !(scope.accounts ?? []).includes(req.account)) {
    return { ok: false, reason: `account ${req.account} is not authorised for this Chum` };
  }
  if (req.destination !== undefined && scope.destinations !== undefined) {
    const inside = scope.destinations.some((g) => globToRegExp(g).test(req.destination!));
    if (!inside) return { ok: false, reason: "destination is outside the authorised scope" };
  }
  return { ok: true };
}

export type PolicyMode = "hold" | "deny" | "allow" | "notify" | "ask";
/** What the user sees: nothing (read/internal), an approval request before, or a report at execution. */
export type AlertTiming = "none" | "before_execution" | "at_execution";

export interface PolicyInput {
  readonly runtimePaused: boolean;
  readonly chumPaused: boolean;
  readonly tool: ToolName;
  readonly effect: EffectClass;
  readonly denyRules: readonly DenyRule[];
  readonly scope: ScopeCheck;
  /** Status of the skill the task pinned; undefined when the work runs without a skill. */
  readonly skillStatus?: SkillStatus | undefined;
  readonly tainted: boolean;
  /** The grant that matches this exact action (S-018 matcher), if any. */
  readonly grant?: Grant | undefined;
}

export interface PolicyDecision {
  readonly mode: PolicyMode;
  /** Which row of the §10.2 order decided. */
  readonly rule: 1 | 2 | 3 | 4 | 5 | 6;
  readonly alert: AlertTiming;
  readonly reason: string;
  readonly grantId?: GrantId;
  /** Shown on the approval card when taint made a grant inapplicable (§10.5). */
  readonly taintFlag: boolean;
}

export function evaluatePolicy(input: PolicyInput): PolicyDecision {
  const base = { taintFlag: input.tainted };
  if (input.runtimePaused || input.chumPaused) {
    return {
      ...base,
      mode: "hold",
      rule: 1,
      alert: "none",
      reason: input.runtimePaused ? "runtime paused" : "Chum paused",
    };
  }
  if (input.denyRules.some((r) => denyRuleMatches(r, input.tool, input.effect))) {
    return { ...base, mode: "deny", rule: 2, alert: "none", reason: "a deny rule matches" };
  }
  if (!input.scope.ok) {
    return { ...base, mode: "deny", rule: 3, alert: "none", reason: input.scope.reason };
  }
  if (!isExternalEffect(input.effect)) {
    return { ...base, mode: "allow", rule: 4, alert: "none", reason: `${input.effect} is allowed in scope` };
  }
  const g = input.grant;
  if (g && input.skillStatus === "verified" && (!input.tainted || g.allowTainted)) {
    return {
      ...base,
      mode: "notify",
      rule: 5,
      alert: "at_execution",
      reason: "a standing grant matches",
      grantId: g.id,
    };
  }
  const why = !g
    ? "no grant matches"
    : input.skillStatus !== "verified"
      ? `grants do not apply to ${input.skillStatus ?? "unskilled"} work`
      : "grants do not apply in a tainted session";
  return { ...base, mode: "ask", rule: 6, alert: "before_execution", reason: why };
}
