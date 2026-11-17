/**
 * Grant matching (§10.3). A grant converts `ask` into `notify` for exactly the operations it matches.
 * Grants are created only through the Client API (INV-04); this module only decides whether one applies.
 */
import type { AccountRef, ChumId, EffectClass, EpochMs, Grant, ToolName } from "@openchums/protocol";
import { effectRank } from "./policy.ts";
import { globToRegExp } from "./trigger.ts";

export type GrantRefusal =
  | "revoked"
  | "expired"
  | "other_chum"
  | "other_tool"
  | "effect_above_ceiling"
  | "destination_required"
  | "destination_not_granted"
  | "account_mismatch"
  | "filename_mismatch"
  | "param_mismatch"
  | "daily_limit_reached"
  | "tainted_session";

export interface GrantRequest {
  readonly chumId: ChumId;
  readonly tool: ToolName;
  readonly effect: EffectClass;
  readonly account?: AccountRef | undefined;
  /** One destination, or several separated by commas (e.g. recipients). Every one must be granted. */
  readonly destination?: string | undefined;
  readonly filename?: string | undefined;
  readonly params?: Readonly<Record<string, unknown>>;
  readonly tainted: boolean;
  readonly now: EpochMs;
  /** Executions already made under this grant since the start of the Chum's local day. */
  readonly usedToday: number;
}

export type GrantMatch =
  | { readonly matches: true }
  | { readonly matches: false; readonly reason: GrantRefusal };

const normalizeDestination = (d: string): string => {
  const t = d.trim();
  return t.includes("@") ? t.toLowerCase() : t;
};

export function splitDestinations(destination: string | undefined): string[] {
  return (destination ?? "")
    .split(",")
    .map(normalizeDestination)
    .filter((d) => d.length > 0);
}

/** Effects whose grants must name exact destinations (§10.1: irreversible; egress by the same reasoning). */
const NEEDS_EXACT_DESTINATION: ReadonlySet<EffectClass> = new Set(["egress", "external.irreversible"]);

export function matchGrant(grant: Grant, req: GrantRequest): GrantMatch {
  const refuse = (reason: GrantRefusal): GrantMatch => ({ matches: false, reason });
  if (grant.revokedAt !== undefined && grant.revokedAt <= req.now) return refuse("revoked");
  if (req.now >= grant.expiresAt) return refuse("expired");
  if (grant.chumId !== req.chumId) return refuse("other_chum");
  if (grant.tool !== req.tool) return refuse("other_tool");
  if (effectRank(req.effect) > effectRank(grant.effectCeiling)) return refuse("effect_above_ceiling");

  const c = grant.constraints;
  const wanted = splitDestinations(req.destination);
  const granted = new Set((c.destinations ?? []).map(normalizeDestination));
  if (NEEDS_EXACT_DESTINATION.has(req.effect) && (granted.size === 0 || wanted.length === 0)) {
    return refuse("destination_required");
  }
  if (granted.size > 0) {
    if (wanted.length === 0 || wanted.some((d) => !granted.has(d))) return refuse("destination_not_granted");
  }
  if (c.account !== undefined && c.account !== req.account) return refuse("account_mismatch");
  if (c.filenamePattern !== undefined) {
    if (req.filename === undefined || !globToRegExp(c.filenamePattern).test(req.filename))
      return refuse("filename_mismatch");
  }
  for (const [key, expected] of Object.entries(c.params ?? {})) {
    if (req.params?.[key] !== expected) return refuse("param_mismatch");
  }
  if (req.usedToday >= grant.dailyLimit) return refuse("daily_limit_reached");
  if (req.tainted && !grant.allowTainted) return refuse("tainted_session");
  return { matches: true };
}

export interface GrantSearch {
  readonly grant?: Grant;
  readonly refusals: ReadonlyArray<{ readonly grantId: Grant["id"]; readonly reason: GrantRefusal }>;
}

/** First matching grant in a deterministic order (oldest first, then id), plus why the others did not match. */
export function findMatchingGrant(
  grants: readonly Grant[],
  req: Omit<GrantRequest, "usedToday">,
  usedToday: (grant: Grant) => number,
): GrantSearch {
  const ordered = [...grants].sort((a, b) => a.createdAt - b.createdAt || (a.id < b.id ? -1 : 1));
  const refusals: Array<{ grantId: Grant["id"]; reason: GrantRefusal }> = [];
  for (const g of ordered) {
    const m = matchGrant(g, { ...req, usedToday: usedToday(g) });
    if (m.matches) return { grant: g, refusals };
    refusals.push({ grantId: g.id, reason: m.reason });
  }
  return { refusals };
}

/** Start of the local calendar day containing `now`, for daily limits in the Chum's time zone. */
export function localDayStart(now: EpochMs, timeZone: string): EpochMs {
  return Temporal.Instant.fromEpochMilliseconds(now).toZonedDateTimeISO(timeZone).startOfDay()
    .epochMilliseconds as EpochMs;
}
