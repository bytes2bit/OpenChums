/**
 * Lease rules (§6.3, INV-09). Contended resources are named (`file:<path>`, `report:<id>`,
 * `device:<id>/desktop`, `sap:<session>`). A task acquires its leases before acting, heartbeats while holding
 * them and loses them on expiry.
 *
 * `LeaseTable` is an immutable value; every operation returns a new table. Acquisition of several names is
 * all-or-nothing, which prevents two tasks from each holding part of what the other needs (no hold-and-wait).
 * Persistence (S-032) applies the same rules inside one database transaction.
 */
import {
  type BlockedInfo,
  type DurationMs,
  type EpochMs,
  type ErrorEnvelope,
  err,
  errorEnvelope,
  type Lease,
  type LeaseId,
  type LeaseName,
  ok,
  type Result,
  type TaskId,
} from "@openchums/protocol";

export type LeaseTable = ReadonlyMap<LeaseName, Lease>;
export const emptyLeaseTable = (): LeaseTable => new Map();

/** Default lease time-to-live; holders heartbeat well within it. */
export const DEFAULT_LEASE_TTL_MS: DurationMs = 60_000;

export const isLive = (lease: Lease, now: EpochMs): boolean => lease.expiresAt > now;

export interface LeaseConflict {
  readonly name: LeaseName;
  readonly holderTaskId: TaskId;
}

export interface AcquireRequest {
  readonly names: readonly LeaseName[];
  readonly holder: TaskId;
  readonly now: EpochMs;
  readonly ttlMs?: DurationMs;
  /** One lease id per name, from `IdGen`. */
  readonly leaseIds: readonly LeaseId[];
}

export type AcquireResult =
  | { readonly ok: true; readonly table: LeaseTable; readonly leases: readonly Lease[] }
  | { readonly ok: false; readonly conflicts: readonly LeaseConflict[] };

/** All-or-nothing acquisition. Re-acquiring a lease the holder already has renews it. */
export function acquireLeases(table: LeaseTable, req: AcquireRequest): AcquireResult {
  if (req.leaseIds.length !== req.names.length) throw new RangeError("one lease id per name");
  const conflicts: LeaseConflict[] = [];
  for (const name of new Set(req.names)) {
    const held = table.get(name);
    if (held && isLive(held, req.now) && held.holderTaskId !== req.holder) {
      conflicts.push({ name, holderTaskId: held.holderTaskId });
    }
  }
  if (conflicts.length > 0) return { ok: false, conflicts };

  const ttl = req.ttlMs ?? DEFAULT_LEASE_TTL_MS;
  const next = new Map(table);
  const leases: Lease[] = [];
  req.names.forEach((name, i) => {
    const held = next.get(name);
    const keep = held && isLive(held, req.now) && held.holderTaskId === req.holder;
    const lease: Lease = {
      name,
      leaseId: keep ? held.leaseId : req.leaseIds[i]!,
      holderTaskId: req.holder,
      acquiredAt: keep ? held.acquiredAt : req.now,
      heartbeatAt: req.now,
      expiresAt: (req.now + ttl) as EpochMs,
    };
    next.set(name, lease);
    leases.push(lease);
  });
  return { ok: true, table: next, leases };
}

/** Extends every live lease of `holder`. A lease that already expired cannot be revived by a heartbeat. */
export function heartbeatLeases(
  table: LeaseTable,
  holder: TaskId,
  now: EpochMs,
  ttlMs: DurationMs = DEFAULT_LEASE_TTL_MS,
): Result<LeaseTable, ErrorEnvelope> {
  const next = new Map(table);
  const lost: LeaseName[] = [];
  for (const [name, lease] of table) {
    if (lease.holderTaskId !== holder) continue;
    if (!isLive(lease, now)) {
      lost.push(name);
      continue;
    }
    next.set(name, { ...lease, heartbeatAt: now, expiresAt: (now + ttlMs) as EpochMs });
  }
  if (lost.length > 0) {
    return err(
      errorEnvelope("failed_precondition", `lease expired before heartbeat: ${lost.join(", ")}`, { lost }),
    );
  }
  return ok(next);
}

/** Releases every lease `holder` holds (all names, or just `names`). Releasing nothing is not an error. */
export function releaseLeases(table: LeaseTable, holder: TaskId, names?: readonly LeaseName[]): LeaseTable {
  const next = new Map(table);
  for (const [name, lease] of table) {
    if (lease.holderTaskId === holder && (!names || names.includes(name))) next.delete(name);
  }
  return next;
}

/** Drops expired leases and reports them so their holders can be told they lost them. */
export function expireLeases(table: LeaseTable, now: EpochMs): { table: LeaseTable; expired: Lease[] } {
  const next = new Map(table);
  const expired: Lease[] = [];
  for (const [name, lease] of table) {
    if (!isLive(lease, now)) {
      next.delete(name);
      expired.push(lease);
    }
  }
  return { table: next, expired };
}

/** Plain-language resource description for user-facing messages. */
export function describeLease(name: LeaseName): string {
  const i = name.indexOf(":");
  const kind = name.slice(0, i);
  const rest = name.slice(i + 1);
  switch (kind) {
    case "file":
      return `the file ${rest}`;
    case "report":
      return `the report ${rest}`;
    case "device":
      return rest.endsWith("/desktop")
        ? `the desktop on ${rest.slice(0, -"/desktop".length)}`
        : `the device ${rest}`;
    case "sap":
      return "the SAP window";
    default:
      return name;
  }
}

/** The `lease_held` blocked reason a waiting task carries (§6.3). */
export function leaseHeldBlock(conflict: LeaseConflict, holderTitle?: string): BlockedInfo {
  const what = describeLease(conflict.name);
  const who = holderTitle ? `; ${holderTitle} is using it` : "; another task is using it";
  return { reason: "lease_held", message: `Waiting for ${what}${who}.` };
}
