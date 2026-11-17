import type { MemoryRepository, MemoryWrite } from "@openchums/core";
import { type ChumId, type EpochMs, type MemoryId, MemoryRecord } from "@openchums/protocol";
import type { Database } from "./db.ts";
import { decode, encode } from "./json.ts";

type Row = { data: string };

/**
 * Turns free text into a safe FTS5 query: each word becomes a quoted prefix term, OR-ed together.
 * No FTS syntax from the query reaches SQLite.
 */
export function ftsQuery(text: string): string | undefined {
  const words = text.toLowerCase().match(/[\p{L}\p{N}_]+/gu) ?? [];
  const unique = [...new Set(words)].slice(0, 32);
  return unique.length ? unique.map((w) => `"${w}"*`).join(" OR ") : undefined;
}

export function memoryRepository(db: Database): MemoryRepository {
  const ins = db.raw.prepare(
    "INSERT INTO memories (id, chum_id, subject_key, superseded_by, epistemic, created_at, last_used_at, data) VALUES (?, ?, ?, NULL, ?, ?, ?, ?)",
  );
  const insFts = db.raw.prepare("INSERT INTO memories_fts (rowid, statement, subject_key) VALUES (?, ?, ?)");
  const supersede = db.raw.prepare(
    "UPDATE memories SET superseded_by = ?, data = ? WHERE id = ? AND superseded_by IS NULL",
  );
  const active = db.raw.prepare(
    "SELECT data FROM memories WHERE chum_id = ? AND subject_key = ? AND superseded_by IS NULL",
  );
  const one = db.raw.prepare("SELECT data FROM memories WHERE id = ?");
  const rowOf = db.raw.prepare("SELECT rowid AS r FROM memories WHERE id = ?");
  const del = db.raw.prepare("DELETE FROM memories WHERE id = ?");
  const delFts = db.raw.prepare("DELETE FROM memories_fts WHERE rowid = ?");
  const used = db.raw.prepare(
    "UPDATE memories SET last_used_at = ?, data = json_set(data, '$.lastUsedAt', ?) WHERE id = ?",
  );
  const hist = db.raw.prepare(
    "SELECT data FROM memories WHERE chum_id = ? AND subject_key = ? ORDER BY created_at DESC, id DESC",
  );
  const search = db.raw.prepare(`
    SELECT m.data FROM memories_fts f JOIN memories m ON m.rowid = f.rowid
    WHERE memories_fts MATCH ? AND m.chum_id = ? AND m.superseded_by IS NULL
    ORDER BY bm25(memories_fts) ASC, coalesce(m.last_used_at, m.created_at) DESC, m.id ASC
    LIMIT ?`);

  const get = (id: MemoryId) => {
    const r = one.get(id) as Row | undefined;
    return r && decode(MemoryRecord, r.data, `memory ${id}`);
  };

  return {
    activeFor: (chumId: ChumId, subjectKey) => {
      const r = active.get(chumId, subjectKey) as Row | undefined;
      return r && decode(MemoryRecord, r.data, "memory");
    },
    apply: (write: MemoryWrite) => {
      if (write.kind === "unchanged") return;
      const rec = MemoryRecord.parse(write.record);
      db.transaction(() => {
        if (write.supersedes) {
          const old = get(write.supersedes);
          if (!old) throw new Error(`memory ${write.supersedes} not found`);
          if (supersede.run(rec.id, encode({ ...old, supersededBy: rec.id }), old.id).changes !== 1) {
            throw new Error(`memory ${old.id} is no longer active`);
          }
        }
        ins.run(
          rec.id,
          rec.chumId,
          rec.subjectKey,
          rec.epistemic,
          rec.createdAt,
          rec.lastUsedAt ?? null,
          encode(rec),
        );
        const { r } = rowOf.get(rec.id) as { r: number };
        insFts.run(r, rec.statement, rec.subjectKey.replaceAll(".", " "));
      });
    },
    search: (chumId, query, limit) => {
      const q = ftsQuery(query);
      if (!q) return [];
      return (search.all(q, chumId, limit) as Row[]).map((r) => decode(MemoryRecord, r.data, "memory"));
    },
    markUsed: (ids, at: EpochMs) =>
      db.transaction(() => {
        for (const id of ids) used.run(at, at, id);
      }),
    history: (chumId, subjectKey) =>
      (hist.all(chumId, subjectKey) as Row[]).map((r) => decode(MemoryRecord, r.data, "memory")),
    get,
    delete: (id) =>
      db.transaction(() => {
        const row = rowOf.get(id) as { r: number } | undefined;
        if (!row) return;
        delFts.run(row.r);
        del.run(id);
      }),
  };
}
