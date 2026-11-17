import type { ChumRepository, ResponsibilityRepository, TriggerRepository } from "@openchums/core";
import {
  Chum,
  type ChumId,
  type EpochMs,
  Responsibility,
  Trigger,
  type TriggerId,
} from "@openchums/protocol";
import type { Database } from "./db.ts";
import { bool, decode, encode } from "./json.ts";

type Row = { data: string };

export function chumRepository(db: Database): ChumRepository {
  const ins = db.raw.prepare("INSERT INTO chums (id, created_at, data) VALUES (?, ?, ?)");
  const upd = db.raw.prepare("UPDATE chums SET data = ? WHERE id = ?");
  const one = db.raw.prepare("SELECT data FROM chums WHERE id = ?");
  const all = db.raw.prepare("SELECT data FROM chums ORDER BY created_at, id");
  return {
    insert: (c) => void ins.run(c.id, c.createdAt, encode(Chum.parse(c))),
    update: (c) => {
      if (upd.run(encode(Chum.parse(c)), c.id).changes !== 1) throw new Error(`chum ${c.id} not found`);
    },
    get: (id: ChumId) => {
      const r = one.get(id) as Row | undefined;
      return r && decode(Chum, r.data, `chum ${id}`);
    },
    list: () => (all.all() as Row[]).map((r) => decode(Chum, r.data, "chum")),
  };
}

export function responsibilityRepository(db: Database): ResponsibilityRepository {
  const ins = db.raw.prepare("INSERT INTO responsibilities (id, chum_id, data) VALUES (?, ?, ?)");
  const byChum = db.raw.prepare("SELECT data FROM responsibilities WHERE chum_id = ? ORDER BY id");
  return {
    insert: (r) => void ins.run(r.id, r.chumId, encode(Responsibility.parse(r))),
    listByChum: (chumId) =>
      (byChum.all(chumId) as Row[]).map((r) => decode(Responsibility, r.data, "responsibility")),
  };
}

export function triggerRepository(db: Database): TriggerRepository {
  const ins = db.raw.prepare("INSERT INTO triggers (id, chum_id, enabled, data) VALUES (?, ?, ?, ?)");
  const upd = db.raw.prepare("UPDATE triggers SET enabled = ?, data = ? WHERE id = ?");
  const one = db.raw.prepare("SELECT data FROM triggers WHERE id = ?");
  const byChum = db.raw.prepare("SELECT data FROM triggers WHERE chum_id = ? ORDER BY id");
  const enabled = db.raw.prepare("SELECT data FROM triggers WHERE enabled = 1 ORDER BY id");
  const getEval = db.raw.prepare("SELECT evaluated_until AS at FROM triggers WHERE id = ?");
  const setEval = db.raw.prepare("UPDATE triggers SET evaluated_until = ? WHERE id = ?");
  return {
    insert: (t) => {
      const v = Trigger.parse(t);
      ins.run(v.id, v.chumId, bool(v.enabled), encode(v));
    },
    update: (t) => {
      const v = Trigger.parse(t);
      if (upd.run(bool(v.enabled), encode(v), v.id).changes !== 1)
        throw new Error(`trigger ${v.id} not found`);
    },
    get: (id: TriggerId) => {
      const r = one.get(id) as Row | undefined;
      return r && decode(Trigger, r.data, `trigger ${id}`);
    },
    listByChum: (chumId) => (byChum.all(chumId) as Row[]).map((r) => decode(Trigger, r.data, "trigger")),
    listEnabled: () => (enabled.all() as Row[]).map((r) => decode(Trigger, r.data, "trigger")),
    getEvaluatedUntil: (id) => {
      const r = getEval.get(id) as { at: number | null } | undefined;
      return r?.at == null ? undefined : (r.at as EpochMs);
    },
    setEvaluatedUntil: (id, at) => {
      if (setEval.run(at, id).changes !== 1) throw new Error(`trigger ${id} not found`);
    },
  };
}
