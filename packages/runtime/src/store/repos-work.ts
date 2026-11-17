import {
  acquireLeases,
  type EventRepository,
  type LeaseRepository,
  type LeaseTable,
  type TaskRepository,
} from "@openchums/core";
import {
  type EpochMs,
  Event,
  type IdGen,
  Lease,
  type LeaseName,
  Task,
  type TaskId,
  type TaskState,
} from "@openchums/protocol";
import type { Database } from "./db.ts";
import { decode, encode } from "./json.ts";

type Row = { data: string };

export function eventRepository(db: Database): EventRepository {
  const ins = db.raw.prepare(
    "INSERT INTO events (id, source, external_id, type, received_at, data) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (source, external_id) DO NOTHING",
  );
  const bySrc = db.raw.prepare("SELECT data FROM events WHERE source = ? AND external_id = ?");
  return {
    insertIfNew: (e) => {
      const v = Event.parse(e);
      return ins.run(v.id, v.source, v.externalId, v.type, v.receivedAt, encode(v)).changes === 1;
    },
    getBySourceExternalId: (source, externalId) => {
      const r = bySrc.get(source, externalId) as Row | undefined;
      return r && decode(Event, r.data, "event");
    },
  };
}

export function taskRepository(db: Database): TaskRepository {
  const ins = db.raw.prepare(
    "INSERT INTO tasks (id, chum_id, idempotency_key, state, owner_session_id, created_at, updated_at, data) VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (idempotency_key) DO NOTHING",
  );
  const upd = db.raw.prepare(
    "UPDATE tasks SET state = ?, owner_session_id = ?, updated_at = ?, data = ? WHERE id = ?",
  );
  const one = db.raw.prepare("SELECT data FROM tasks WHERE id = ?");
  const byKey = db.raw.prepare("SELECT data FROM tasks WHERE idempotency_key = ?");
  const repo: TaskRepository = {
    insertIfNew: (t) => {
      const v = Task.parse(t);
      const created =
        ins.run(
          v.id,
          v.chumId,
          v.idempotencyKey,
          v.state,
          v.ownerSessionId ?? null,
          v.createdAt,
          v.updatedAt,
          encode(v),
        ).changes === 1;
      return { task: created ? v : repo.getByIdempotencyKey(v.idempotencyKey)!, created };
    },
    update: (t) => {
      const v = Task.parse(t);
      const prev = repo.get(v.id);
      if (!prev) throw new Error(`task ${v.id} not found`);
      if (prev.idempotencyKey !== v.idempotencyKey || prev.chumId !== v.chumId)
        throw new Error(`task ${v.id}: identity fields are immutable`);
      upd.run(v.state, v.ownerSessionId ?? null, v.updatedAt, encode(v), v.id);
    },
    get: (id: TaskId) => {
      const r = one.get(id) as Row | undefined;
      return r && decode(Task, r.data, `task ${id}`);
    },
    getByIdempotencyKey: (key) => {
      const r = byKey.get(key) as Row | undefined;
      return r && decode(Task, r.data, "task");
    },
    listByState: (states: readonly TaskState[], chumId) => {
      if (states.length === 0) return [];
      const marks = states.map(() => "?").join(", ");
      const sql = `SELECT data FROM tasks WHERE state IN (${marks})${chumId ? " AND chum_id = ?" : ""} ORDER BY created_at, id`;
      const args = chumId ? [...states, chumId] : [...states];
      return (db.raw.prepare(sql).all(...args) as Row[]).map((r) => decode(Task, r.data, "task"));
    },
  };
  return repo;
}

type LeaseRow = {
  name: string;
  lease_id: string;
  holder_task_id: string;
  acquired_at: number;
  heartbeat_at: number;
  expires_at: number;
};
const toLease = (r: LeaseRow): Lease =>
  Lease.parse({
    name: r.name,
    leaseId: r.lease_id,
    holderTaskId: r.holder_task_id,
    acquiredAt: r.acquired_at,
    heartbeatAt: r.heartbeat_at,
    expiresAt: r.expires_at,
  });

/** Applies the core lease rules inside one IMMEDIATE transaction against the persisted table (INV-09). */
export function leaseRepository(db: Database, ids: IdGen): LeaseRepository {
  const all = db.raw.prepare("SELECT * FROM leases ORDER BY name");
  const upsert = db.raw.prepare(
    "INSERT INTO leases (name, lease_id, holder_task_id, acquired_at, heartbeat_at, expires_at) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (name) DO UPDATE SET lease_id = excluded.lease_id, holder_task_id = excluded.holder_task_id, acquired_at = excluded.acquired_at, heartbeat_at = excluded.heartbeat_at, expires_at = excluded.expires_at",
  );
  const beat = db.raw.prepare(
    "UPDATE leases SET heartbeat_at = ?, expires_at = ? WHERE holder_task_id = ? AND expires_at > ?",
  );
  const lostFor = db.raw.prepare(
    "SELECT count(*) AS n FROM leases WHERE holder_task_id = ? AND expires_at <= ?",
  );
  const rel = db.raw.prepare("DELETE FROM leases WHERE holder_task_id = ?");
  const expired = db.raw.prepare("SELECT * FROM leases WHERE expires_at <= ? ORDER BY name");
  const delExpired = db.raw.prepare("DELETE FROM leases WHERE expires_at <= ?");
  const table = (): LeaseTable =>
    new Map((all.all() as LeaseRow[]).map((r) => [r.name as LeaseName, toLease(r)]));
  return {
    acquire: (names, holder, now, ttlMs) =>
      db.transaction(() => {
        const r = acquireLeases(table(), {
          names,
          holder,
          now,
          ttlMs,
          leaseIds: names.map(() => ids.next("lease")),
        });
        if (r.ok)
          for (const l of r.leases)
            upsert.run(l.name, l.leaseId, l.holderTaskId, l.acquiredAt, l.heartbeatAt, l.expiresAt);
        return r;
      }),
    heartbeat: (holder: TaskId, now: EpochMs, ttlMs) =>
      db.transaction(() => {
        const lost = (lostFor.get(holder, now) as { n: number }).n;
        if (lost > 0) return false;
        beat.run(now, now + ttlMs, holder, now);
        return true;
      }),
    release: (holder) => void rel.run(holder),
    expire: (now) =>
      db.transaction(() => {
        const out = (expired.all(now) as LeaseRow[]).map(toLease);
        delExpired.run(now);
        return out;
      }),
    list: () => [...table().values()],
  };
}
