/**
 * Rules-based model and effort routing (§7.5, INV-18, D-34). Plain code, no model call (INV-15).
 *
 * - Routine work stays on the configurable base role (Luna by default) at its default effort.
 * - A first validation failure raises the base effort; repeated failures, or a task/skill that declares hard
 *   code or analysis work, use the matching specialist (Terra for code, Sol for analysis, by default).
 * - Escalations are capped per task; budgets are never bypassed; the next routine route returns to base.
 * - Astra is never selectable: configuration naming it is rejected, and no fallback exists that could reach it.
 * - A configured model or effort the account cannot use is an explicit `model_unavailable` blocker (SC-31),
 *   never a silent substitution.
 */
import type {
  BlockedInfo,
  Effort,
  EngineCapabilities,
  ModelFamily,
  ModelRole,
  RoutePolicy,
  RouteReason,
} from "@openchums/protocol";

/** Known efforts from weakest to strongest (upstream Codex order). Unknown efforts are treated as unordered. */
export const EFFORT_LADDER: readonly Effort[] = [
  "none",
  "minimal",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
  "ultra",
];

export interface RoleConfig {
  readonly family: ModelFamily;
  /** Transport model id, validated against the account (never derived from a display name). */
  readonly modelId: string;
  readonly defaultEffort: Effort;
  /** Effort used when escalating within this role. */
  readonly raisedEffort: Effort;
}

export type RoutingConfig = Readonly<Record<ModelRole, RoleConfig>>;

/** Owner defaults (D-34). The base model id is configurable; the specialist ids are placeholders until S-084/S-085 resolve them. */
export const DEFAULT_ROUTING_CONFIG: RoutingConfig = {
  base: { family: "luna", modelId: "gpt-luna-6", defaultEffort: "medium", raisedEffort: "high" },
  specialist_code: {
    family: "terra",
    modelId: "gpt-6.1-terra",
    defaultEffort: "high",
    raisedEffort: "xhigh",
  },
  specialist_analysis: {
    family: "sol",
    modelId: "gpt-6.1-sol",
    defaultEffort: "high",
    raisedEffort: "xhigh",
  },
};

const isAstra = (s: string) => /astra/i.test(s);

/** Problems with a configuration against the account's capabilities; empty means usable. */
export function validateRoutingConfig(config: RoutingConfig, models: EngineCapabilities["models"]): string[] {
  const problems: string[] = [];
  for (const [role, c] of Object.entries(config) as [ModelRole, RoleConfig][]) {
    if (isAstra(c.modelId) || isAstra(c.family)) {
      problems.push(`${role}: Astra is excluded (INV-18)`);
      continue;
    }
    const m = models.find((x) => x.modelId === c.modelId);
    if (!m) problems.push(`${role}: ${c.modelId} is not available to this account`);
    else if (m.family !== c.family)
      problems.push(`${role}: ${c.modelId} belongs to ${m.family}, configured as ${c.family}`);
    else {
      for (const e of [c.defaultEffort, c.raisedEffort]) {
        if (!m.efforts.includes(e)) problems.push(`${role}: ${c.modelId} does not support effort "${e}"`);
      }
    }
  }
  return problems;
}

export type TaskNeed = "routine" | "hard_code" | "hard_analysis" | "ambiguous_classification";

export interface RouteRequest {
  readonly need: TaskNeed;
  /** Where a hard need came from, for the recorded reason. */
  readonly needSource?: "task" | "skill";
  /** Consecutive failed output checks on this task. */
  readonly validationFailures: number;
  /** The user explicitly asked for a stronger model or more effort. */
  readonly userRequest?: { readonly role?: ModelRole; readonly moreEffort?: boolean };
  readonly policy: RoutePolicy;
  readonly escalationsSoFar: number;
  readonly previousRole?: ModelRole;
  readonly remaining: { readonly tokens?: number; readonly specialistCalls?: number };
  readonly models: EngineCapabilities["models"];
}

export interface RouteChoice {
  readonly kind: "route";
  readonly role: ModelRole;
  readonly family: ModelFamily;
  readonly modelId: string;
  readonly effort: Effort;
  readonly reason: RouteReason;
  readonly detail: string;
  /** True when this choice is an escalation (counts against `maxEscalations`). */
  readonly escalation: boolean;
  /** True when escalation was wanted but the cap or policy prevented it; the caller decides to fail or ask. */
  readonly capped: boolean;
}

export type RouteDecision = RouteChoice | { readonly kind: "blocked"; readonly blocked: BlockedInfo };

function supportedEffort(
  models: EngineCapabilities["models"],
  modelId: string,
  wanted: Effort,
): Effort | undefined {
  const m = models.find((x) => x.modelId === modelId);
  if (!m) return undefined;
  if (m.efforts.includes(wanted)) return wanted;
  const rank = EFFORT_LADDER.indexOf(wanted);
  if (rank < 0) return undefined;
  // Highest supported effort below the wanted one.
  return [...EFFORT_LADDER.slice(0, rank)].reverse().find((e) => m.efforts.includes(e));
}

export function chooseRoute(config: RoutingConfig, req: RouteRequest): RouteDecision {
  if (req.remaining.tokens !== undefined && req.remaining.tokens <= 0) {
    return {
      kind: "blocked",
      blocked: {
        reason: "budget_exhausted",
        message: "This task has no token budget left for another model call.",
      },
    };
  }

  // Desired role/effort and the reason, before policy, caps and capability checks.
  let role: ModelRole = "base";
  let raise = false;
  let reason: RouteReason = req.previousRole && req.previousRole !== "base" ? "return_to_base" : "routine";
  let detail =
    reason === "return_to_base"
      ? "routine work returns to the base model"
      : "routine work stays on the base model";

  if (req.need === "ambiguous_classification") {
    reason = "ambiguous_classification";
    detail = "rules could not classify the request; one bounded base-model call";
  } else if (req.need === "hard_code" || req.need === "hard_analysis") {
    role = req.need === "hard_code" ? "specialist_code" : "specialist_analysis";
    reason = req.needSource === "skill" ? "skill_requirement" : "task_requirement";
    detail = `the ${req.needSource ?? "task"} declares ${req.need === "hard_code" ? "difficult code/tool" : "difficult analysis"} work`;
  }
  if (req.validationFailures === 1 && role === "base") {
    raise = true;
    reason = "validation_failure";
    detail = "an output check failed once; raising base effort";
  } else if (req.validationFailures >= 2) {
    if (role === "base") role = req.need === "hard_code" ? "specialist_code" : "specialist_analysis";
    else raise = true;
    reason = "validation_failure";
    detail = `output checks failed ${req.validationFailures} times; escalating`;
  }
  if (req.userRequest) {
    if (req.userRequest.role) role = req.userRequest.role;
    if (req.userRequest.moreEffort) raise = true;
    reason = "user_request";
    detail = "the user asked for a stronger model or more effort";
  }

  const wantsEscalation = role !== "base" || raise;
  let capped = false;
  if (wantsEscalation && req.escalationsSoFar >= req.policy.maxEscalations) {
    role = "base";
    raise = false;
    capped = true;
    detail = `${detail}; escalation cap (${req.policy.maxEscalations}) reached, staying on base`;
  }
  if (role !== "base" && !req.policy.allowedRoles.includes(role)) {
    detail = `${detail}; ${role} is not allowed for this task, raising base effort instead`;
    role = "base";
    raise = true;
  }
  if (role !== "base" && req.remaining.specialistCalls !== undefined && req.remaining.specialistCalls <= 0) {
    detail = `${detail}; no specialist calls left in the budget, raising base effort instead`;
    role = "base";
    raise = true;
  }

  const c = config[role];
  if (isAstra(c.modelId) || isAstra(c.family)) {
    return {
      kind: "blocked",
      blocked: {
        reason: "model_unavailable",
        message: "The configuration names Astra, which OpenChums never uses.",
      },
    };
  }
  const model = req.models.find((m) => m.modelId === c.modelId && m.family === c.family);
  if (!model) {
    return {
      kind: "blocked",
      blocked: {
        reason: "model_unavailable",
        message: `The configured ${role} model ${c.modelId} is not available to this ChatGPT account.`,
      },
    };
  }
  const wanted = raise ? c.raisedEffort : c.defaultEffort;
  const effort = supportedEffort(req.models, c.modelId, wanted);
  if (!effort) {
    return {
      kind: "blocked",
      blocked: {
        reason: "model_unavailable",
        message: `${c.modelId} supports no effort at or below "${wanted}".`,
      },
    };
  }
  return {
    kind: "route",
    role,
    family: c.family,
    modelId: c.modelId,
    effort,
    reason,
    detail: effort === wanted ? detail : `${detail}; "${wanted}" unsupported, using "${effort}"`,
    escalation: role !== "base" || raise,
    capped,
  };
}
