import { hashCanonical, type RoutingRepository, type UsageRepository } from "@openchums/core";
import {
  ContinuationState,
  ModelRoute,
  PromptPrefixVersion,
  type SessionId,
  type TaskId,
  UsageRecord,
} from "@openchums/protocol";
import type { Database } from "./db.ts";
import { decode, encode } from "./json.ts";

type Row = { data: string };

const fingerprint = (p: PromptPrefixVersion) =>
  hashCanonical({
    profileHash: p.profileHash,
    instructionsHash: p.instructionsHash,
    toolSchemaHash: p.toolSchemaHash,
    skillPins: p.skillPins,
    serializationVersion: p.serializationVersion,
  });

export function routingRepository(db: Database): RoutingRepository {
  const insRoute = db.raw.prepare(
    "INSERT INTO model_routes (id, session_id, task_id, created_at, data) VALUES (?, ?, ?, ?, ?)",
  );
  const bySession = db.raw.prepare(
    "SELECT data FROM model_routes WHERE session_id = ? ORDER BY created_at, id",
  );
  const byTask = db.raw.prepare("SELECT data FROM model_routes WHERE task_id = ? ORDER BY created_at, id");
  const insPrefix = db.raw.prepare(
    "INSERT INTO prefix_versions (id, chum_id, fingerprint, data) VALUES (?, ?, ?, ?) ON CONFLICT (chum_id, fingerprint) DO NOTHING",
  );
  const prefixByFp = db.raw.prepare("SELECT data FROM prefix_versions WHERE chum_id = ? AND fingerprint = ?");
  const prefix = db.raw.prepare("SELECT data FROM prefix_versions WHERE id = ?");
  const saveCont = db.raw.prepare(
    "INSERT INTO continuations (session_id, family, data) VALUES (?, ?, ?) ON CONFLICT (session_id, family) DO UPDATE SET data = excluded.data",
  );
  const conts = db.raw.prepare("SELECT data FROM continuations WHERE session_id = ? ORDER BY family");
  return {
    insertRoute: (r) => {
      const v = ModelRoute.parse(r);
      insRoute.run(v.id, v.sessionId, v.taskId ?? null, v.createdAt, encode(v));
    },
    routesBySession: (sessionId: SessionId) =>
      (bySession.all(sessionId) as Row[]).map((r) => decode(ModelRoute, r.data, "route")),
    routesByTask: (taskId: TaskId) =>
      (byTask.all(taskId) as Row[]).map((r) => decode(ModelRoute, r.data, "route")),
    internPrefixVersion: (p) => {
      const v = PromptPrefixVersion.parse(p);
      const fp = fingerprint(v);
      insPrefix.run(v.id, v.chumId, fp, encode(v));
      return decode(PromptPrefixVersion, (prefixByFp.get(v.chumId, fp) as Row).data, "prefix version");
    },
    getPrefixVersion: (id) => {
      const r = prefix.get(id) as Row | undefined;
      return r && decode(PromptPrefixVersion, r.data, `prefix ${id}`);
    },
    saveContinuation: (c) => {
      const v = ContinuationState.parse(c);
      saveCont.run(v.sessionId, v.family, encode(v));
    },
    continuations: (sessionId) =>
      (conts.all(sessionId) as Row[]).map((r) => decode(ContinuationState, r.data, "continuation")),
  };
}

export function usageRepository(db: Database): UsageRepository {
  const ins = db.raw.prepare(
    "INSERT INTO usage_records (turn_id, chum_id, session_id, task_id, category, recorded_at, data) VALUES (?, ?, ?, ?, ?, ?, ?)",
  );
  return {
    insert: (u) => {
      const v = UsageRecord.parse(u);
      ins.run(v.turnId, v.chumId, v.sessionId, v.taskId ?? null, v.category, v.recordedAt, encode(v));
    },
    list: (f) => {
      const where: string[] = [];
      const args: (string | number)[] = [];
      if (f.chumId) {
        where.push("chum_id = ?");
        args.push(f.chumId);
      }
      if (f.taskId) {
        where.push("task_id = ?");
        args.push(f.taskId);
      }
      if (f.since !== undefined) {
        where.push("recorded_at >= ?");
        args.push(f.since);
      }
      const sql = `SELECT data FROM usage_records${where.length ? ` WHERE ${where.join(" AND ")}` : ""} ORDER BY recorded_at, turn_id`;
      return (db.raw.prepare(sql).all(...args) as Row[]).map((r) => decode(UsageRecord, r.data, "usage"));
    },
  };
}
