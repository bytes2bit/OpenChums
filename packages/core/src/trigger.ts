/**
 * Trigger pipeline logic (§6.2): `source → normalize → dedupe → filter → batch → create task`. Plain code (INV-15).
 *
 * The task idempotency key is derived from the trigger id, the batch window and the dedupe key, so a redelivered
 * event or a restarted scheduler cannot create duplicate work (INV-08). Events themselves are deduplicated on
 * (source, external_id) by the store before they reach this code.
 *
 * Batch windows are tumbling windows aligned to the epoch (`windowStart = t - t mod window`), so they are
 * deterministic across restarts and need no in-memory state.
 */
import { createHash } from "node:crypto";
import type { EpochMs, Event, Trigger, TriggerSpec } from "@openchums/protocol";
import { type CronSchedule, fireTimesBetween, nextFireTime, parseCron } from "./cron.ts";

const MAX_KEY_PART = 128;

/** Keeps keys bounded and free of separators: long or unusual values are replaced by their sha256. */
function keyPart(value: string): string {
  if (value.length <= MAX_KEY_PART && /^[A-Za-z0-9_.@-]+$/.test(value)) return value;
  return `h${createHash("sha256").update(value).digest("hex")}`;
}

export function scheduleIdempotencyKey(trigger: Pick<Trigger, "id">, fireAt: EpochMs): string {
  return `sched:${trigger.id}:${fireAt}`;
}

export function deadlineIdempotencyKey(trigger: Pick<Trigger, "id">, at: EpochMs): string {
  return `deadline:${trigger.id}:${at}`;
}

/** A user/client request: the client's request id makes retries of the same request idempotent. */
export function manualIdempotencyKey(scope: string, requestId: string): string {
  return `manual:${keyPart(scope)}:${keyPart(requestId)}`;
}

/** Reads the trigger's dedupe field from an event: `externalId` or a `payload.<field>` path. */
export function dedupeValue(trigger: Pick<Trigger, "dedupeKey">, event: Event): string | undefined {
  const path = trigger.dedupeKey;
  if (path === "externalId") return event.externalId;
  if (!path.startsWith("payload.")) return undefined;
  let cur: unknown = event.payload;
  for (const part of path.slice("payload.".length).split(".")) {
    if (typeof cur !== "object" || cur === null) return undefined;
    cur = (cur as Record<string, unknown>)[part];
  }
  return typeof cur === "string" || typeof cur === "number" || typeof cur === "boolean"
    ? String(cur)
    : undefined;
}

export function batchWindowStart(receivedAt: EpochMs, windowMs: number): EpochMs {
  return (receivedAt - (receivedAt % windowMs)) as EpochMs;
}

/**
 * The idempotency key of the task an event creates. Without batching, one task per dedupe value; with a batch
 * window, one task per window.
 */
export function eventIdempotencyKey(
  trigger: Pick<Trigger, "id" | "dedupeKey" | "batchWindowMs">,
  event: Event,
): string {
  if (trigger.batchWindowMs > 0) {
    return `evt:${trigger.id}:batch:${batchWindowStart(event.receivedAt, trigger.batchWindowMs)}`;
  }
  return `evt:${trigger.id}:${keyPart(dedupeValue(trigger, event) ?? event.externalId)}`;
}

/** Minimal glob: `**` crosses directories, `*` and `?` do not. */
export function globToRegExp(glob: string): RegExp {
  let re = "";
  for (let i = 0; i < glob.length; i++) {
    const c = glob[i]!;
    if (c === "*" && glob[i + 1] === "*") {
      re += ".*";
      i++;
      if (glob[i + 1] === "/") i++;
    } else if (c === "*") re += "[^/]*";
    else if (c === "?") re += "[^/]";
    else re += c.replace(/[.+^${}()|[\]\\]/g, "\\$&");
  }
  return new RegExp(`^${re}$`);
}

/** Filter stage: does this enabled trigger want this event? */
export function eventMatchesTrigger(trigger: Pick<Trigger, "spec" | "enabled">, event: Event): boolean {
  if (!trigger.enabled) return false;
  const spec: TriggerSpec = trigger.spec;
  if (spec.kind === "event") {
    if (spec.source !== event.source || spec.eventType !== event.type) return false;
    for (const [field, expected] of Object.entries(spec.filter ?? {})) {
      if (event.payload?.[field] !== expected) return false;
    }
    return true;
  }
  if (spec.kind === "file") {
    const path = event.payload?.path;
    return spec.source === event.source && typeof path === "string" && globToRegExp(spec.pattern).test(path);
  }
  return false;
}

const cronCache = new Map<string, CronSchedule>();
function cronOf(source: string): CronSchedule {
  let s = cronCache.get(source);
  if (!s) {
    const r = parseCron(source);
    if (!r.ok) throw new RangeError(r.error.message);
    s = r.value;
    cronCache.set(source, s);
  }
  return s;
}

export interface DueFire {
  readonly fireAt: EpochMs;
  readonly idempotencyKey: string;
}

/**
 * Schedule and deadline occurrences due in `(lastEvaluated, now]`, in the Chum's time zone.
 * `maxCatchUp` bounds how many missed occurrences are returned after downtime; the most recent ones win.
 */
export function dueFires(
  trigger: Pick<Trigger, "id" | "spec" | "enabled">,
  timeZone: string,
  lastEvaluated: EpochMs,
  now: EpochMs,
  maxCatchUp = 1,
): DueFire[] {
  if (!trigger.enabled) return [];
  const spec = trigger.spec;
  if (spec.kind === "schedule") {
    const times = fireTimesBetween(cronOf(spec.cron), timeZone, lastEvaluated, now);
    return times
      .slice(-Math.max(1, maxCatchUp))
      .map((fireAt) => ({ fireAt, idempotencyKey: scheduleIdempotencyKey(trigger, fireAt) }));
  }
  if (spec.kind === "deadline") {
    const fireAt = (spec.at - spec.leadMs) as EpochMs;
    return fireAt > lastEvaluated && fireAt <= now
      ? [{ fireAt, idempotencyKey: deadlineIdempotencyKey(trigger, spec.at) }]
      : [];
  }
  return [];
}

/** When the scheduler should next wake for this trigger, if ever. */
export function nextWake(
  trigger: Pick<Trigger, "spec" | "enabled">,
  timeZone: string,
  after: EpochMs,
): EpochMs | undefined {
  if (!trigger.enabled) return undefined;
  const spec = trigger.spec;
  if (spec.kind === "schedule") return nextFireTime(cronOf(spec.cron), timeZone, after);
  if (spec.kind === "deadline") {
    const fireAt = (spec.at - spec.leadMs) as EpochMs;
    return fireAt > after ? fireAt : undefined;
  }
  return undefined;
}
