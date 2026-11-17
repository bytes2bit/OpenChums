import type {
  ActionRepository,
  AlertRepository,
  AuditLog,
  ConnectorRepository,
  GrantRepository,
} from "@openchums/core";
import {
  Action,
  type ActionId,
  Alert,
  type AlertId,
  AuditEntry,
  type ChumId,
  ConnectorInstall,
  type EpochMs,
  Grant,
  type GrantId,
} from "@openchums/protocol";
import type { Database } from "./db.ts";
import { decode, encode } from "./json.ts";

type Row = { data: string };
const EXECUTED: readonly Action["state"][] = ["executing", "succeeded", "failed", "in_doubt"];

export function actionRepository(db: Database): ActionRepository {
  const ins = db.raw.prepare(
    "INSERT INTO actions (id, chum_id, task_id, session_id, state, grant_id, idempotency_key, executed_at, updated_at, data) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
  );
  const upd = db.raw.prepare(
    "UPDATE actions SET state = ?, grant_id = ?, executed_at = coalesce(executed_at, ?), updated_at = ?, data = ? WHERE id = ?",
  );
  const one = db.raw.prepare("SELECT data FROM actions WHERE id = ?");
  const countGrant = db.raw.prepare(
    "SELECT count(*) AS n FROM actions WHERE grant_id = ? AND executed_at >= ?",
  );
  const repo: ActionRepository = {
    insert: (a) => {
      const v = Action.parse(a);
      ins.run(
        v.id,
        v.chumId,
        v.taskId,
        v.sessionId,
        v.state,
        v.grantId ?? null,
        v.idempotencyKey,
        EXECUTED.includes(v.state) ? v.updatedAt : null,
        v.updatedAt,
        encode(v),
      );
    },
    update: (a) => {
      const v = Action.parse(a);
      const prev = repo.get(v.id);
      if (!prev) throw new Error(`action ${v.id} not found`);
      if (
        prev.payloadHash !== v.payloadHash ||
        prev.idempotencyKey !== v.idempotencyKey ||
        prev.tool !== v.tool
      ) {
        throw new Error(
          `action ${v.id}: tool, payload hash and idempotency key are immutable (INV-03, INV-08)`,
        );
      }
      upd.run(
        v.state,
        v.grantId ?? null,
        EXECUTED.includes(v.state) ? v.updatedAt : null,
        v.updatedAt,
        encode(v),
        v.id,
      );
    },
    get: (id: ActionId) => {
      const r = one.get(id) as Row | undefined;
      return r && decode(Action, r.data, `action ${id}`);
    },
    listByState: (states, chumId) => {
      if (states.length === 0) return [];
      const marks = states.map(() => "?").join(", ");
      const sql = `SELECT data FROM actions WHERE state IN (${marks})${chumId ? " AND chum_id = ?" : ""} ORDER BY updated_at, id`;
      return (db.raw.prepare(sql).all(...(chumId ? [...states, chumId] : states)) as Row[]).map((r) =>
        decode(Action, r.data, "action"),
      );
    },
    countExecutedUnderGrant: (grantId: GrantId, since: EpochMs) =>
      (countGrant.get(grantId, since) as { n: number }).n,
  };
  return repo;
}

export function grantRepository(db: Database): GrantRepository {
  const ins = db.raw.prepare(
    "INSERT INTO grants (id, chum_id, tool, expires_at, revoked_at, data) VALUES (?, ?, ?, ?, ?, ?)",
  );
  const upd = db.raw.prepare("UPDATE grants SET expires_at = ?, revoked_at = ?, data = ? WHERE id = ?");
  const one = db.raw.prepare("SELECT data FROM grants WHERE id = ?");
  const active = db.raw.prepare(
    "SELECT data FROM grants WHERE chum_id = ? AND revoked_at IS NULL AND expires_at > ? ORDER BY id",
  );
  return {
    insert: (g) => {
      const v = Grant.parse(g);
      ins.run(v.id, v.chumId, v.tool, v.expiresAt, v.revokedAt ?? null, encode(v));
    },
    update: (g) => {
      const v = Grant.parse(g);
      if (upd.run(v.expiresAt, v.revokedAt ?? null, encode(v), v.id).changes !== 1)
        throw new Error(`grant ${v.id} not found`);
    },
    get: (id) => {
      const r = one.get(id) as Row | undefined;
      return r && decode(Grant, r.data, `grant ${id}`);
    },
    listActive: (chumId: ChumId, now: EpochMs) =>
      (active.all(chumId, now) as Row[]).map((r) => decode(Grant, r.data, "grant")),
  };
}

export function alertRepository(db: Database): AlertRepository {
  const ins = db.raw.prepare(
    "INSERT INTO alerts (id, chum_id, state, action_id, created_at, data) VALUES (?, ?, ?, ?, ?, ?)",
  );
  const upd = db.raw.prepare("UPDATE alerts SET state = ?, data = ? WHERE id = ?");
  const one = db.raw.prepare("SELECT data FROM alerts WHERE id = ?");
  return {
    insert: (a) => {
      const v = Alert.parse(a);
      ins.run(v.id, v.chumId, v.state, v.actionId ?? null, v.createdAt, encode(v));
    },
    update: (a) => {
      const v = Alert.parse(a);
      if (upd.run(v.state, encode(v), v.id).changes !== 1) throw new Error(`alert ${v.id} not found`);
    },
    get: (id: AlertId) => {
      const r = one.get(id) as Row | undefined;
      return r && decode(Alert, r.data, `alert ${id}`);
    },
    listByChum: (chumId, states) => {
      const sql = `SELECT data FROM alerts WHERE chum_id = ?${states?.length ? ` AND state IN (${states.map(() => "?").join(", ")})` : ""} ORDER BY created_at, id`;
      return (db.raw.prepare(sql).all(chumId, ...(states ?? [])) as Row[]).map((r) =>
        decode(Alert, r.data, "alert"),
      );
    },
  };
}

export function connectorRepository(db: Database): ConnectorRepository {
  const ins = db.raw.prepare(
    "INSERT INTO connector_installs (id, connector, state, data) VALUES (?, ?, ?, ?)",
  );
  const upd = db.raw.prepare("UPDATE connector_installs SET state = ?, data = ? WHERE id = ?");
  const one = db.raw.prepare("SELECT data FROM connector_installs WHERE id = ?");
  const all = db.raw.prepare("SELECT data FROM connector_installs ORDER BY connector");
  return {
    insert: (c) => {
      const v = ConnectorInstall.parse(c);
      ins.run(v.id, v.connector, v.state, encode(v));
    },
    update: (c) => {
      const v = ConnectorInstall.parse(c);
      if (upd.run(v.state, encode(v), v.id).changes !== 1)
        throw new Error(`connector install ${v.id} not found`);
    },
    get: (id) => {
      const r = one.get(id) as Row | undefined;
      return r && decode(ConnectorInstall, r.data, `connector ${id}`);
    },
    list: () => (all.all() as Row[]).map((r) => decode(ConnectorInstall, r.data, "connector")),
  };
}

/** Append-only by construction: this repository has no update or delete, and database triggers refuse both. */
export function auditLog(db: Database): AuditLog {
  const ins = db.raw.prepare("INSERT INTO audit_log (id, at, what, data) VALUES (?, ?, ?, ?)");
  return {
    append: (e) => {
      const v = AuditEntry.parse(e);
      ins.run(v.id, v.at, v.what, encode(v));
    },
    list: (filter = {}) => {
      const where: string[] = [];
      const args: (string | number)[] = [];
      if (filter.what) {
        where.push("what = ?");
        args.push(filter.what);
      }
      if (filter.since !== undefined) {
        where.push("at >= ?");
        args.push(filter.since);
      }
      const sql = `SELECT data FROM audit_log${where.length ? ` WHERE ${where.join(" AND ")}` : ""} ORDER BY at, id`;
      return (db.raw.prepare(sql).all(...args) as Row[]).map((r) => decode(AuditEntry, r.data, "audit"));
    },
  };
}
