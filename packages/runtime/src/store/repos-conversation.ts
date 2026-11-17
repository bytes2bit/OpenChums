import type { EventStream, MessageRepository, SessionRepository, StreamEvent } from "@openchums/core";
import { type ChumId, Message, Session, type SessionId, type TaskId } from "@openchums/protocol";
import type { Database } from "./db.ts";
import { decode, encode } from "./json.ts";

type Row = { data: string };

export function sessionRepository(db: Database): SessionRepository {
  const ins = db.raw.prepare(
    "INSERT INTO sessions (id, chum_id, kind, task_id, state, created_at, data) VALUES (?, ?, ?, ?, ?, ?, ?)",
  );
  const upd = db.raw.prepare("UPDATE sessions SET state = ?, task_id = ?, data = ? WHERE id = ?");
  const one = db.raw.prepare("SELECT data FROM sessions WHERE id = ?");
  const byChum = db.raw.prepare("SELECT data FROM sessions WHERE chum_id = ? ORDER BY created_at, id");
  const byTask = db.raw.prepare("SELECT data FROM sessions WHERE task_id = ? ORDER BY created_at, id");
  const getFg = db.raw.prepare("SELECT session_id AS id FROM foreground_sessions WHERE chum_id = ?");
  const setFg = db.raw.prepare(
    "INSERT INTO foreground_sessions (chum_id, session_id) VALUES (?, ?) ON CONFLICT (chum_id) DO UPDATE SET session_id = excluded.session_id",
  );
  const clrFg = db.raw.prepare("DELETE FROM foreground_sessions WHERE chum_id = ?");
  return {
    insert: (s) => {
      const v = Session.parse(s);
      ins.run(v.id, v.chumId, v.kind, v.taskId ?? null, v.state, v.createdAt, encode(v));
    },
    update: (s) => {
      const v = Session.parse(s);
      if (upd.run(v.state, v.taskId ?? null, encode(v), v.id).changes !== 1)
        throw new Error(`session ${v.id} not found`);
    },
    get: (id: SessionId) => {
      const r = one.get(id) as Row | undefined;
      return r && decode(Session, r.data, `session ${id}`);
    },
    listByChum: (chumId) => (byChum.all(chumId) as Row[]).map((r) => decode(Session, r.data, "session")),
    listByTask: (taskId: TaskId) =>
      (byTask.all(taskId) as Row[]).map((r) => decode(Session, r.data, "session")),
    getForeground: (chumId) => (getFg.get(chumId) as { id: SessionId } | undefined)?.id,
    setForeground: (chumId, sessionId) => {
      if (sessionId === undefined) clrFg.run(chumId);
      else setFg.run(chumId, sessionId);
    },
  };
}

function nextSeq(db: Database, chumId: ChumId, column: "message_seq" | "stream_seq"): number {
  const r = db.raw
    .prepare(
      `INSERT INTO chum_sequences (chum_id, ${column}) VALUES (?, 1) ON CONFLICT (chum_id) DO UPDATE SET ${column} = ${column} + 1 RETURNING ${column} AS seq`,
    )
    .get(chumId) as { seq: number };
  return r.seq;
}

export function messageRepository(db: Database): MessageRepository {
  const ins = db.raw.prepare(
    "INSERT INTO messages (id, chum_id, seq, session_id, created_at, data) VALUES (?, ?, ?, ?, ?, ?)",
  );
  const bySession = db.raw.prepare("SELECT data FROM messages WHERE session_id = ? ORDER BY seq");
  return {
    append: (m) =>
      db.transaction(() => {
        const seq = nextSeq(db, m.chumId, "message_seq");
        const v = Message.parse({ ...m, seq });
        ins.run(v.id, v.chumId, v.seq, v.sessionId, v.createdAt, encode(v));
        return v;
      }),
    listByChum: (chumId, afterSeq = 0, limit = 1000) =>
      (
        db.raw
          .prepare("SELECT data FROM messages WHERE chum_id = ? AND seq > ? ORDER BY seq LIMIT ?")
          .all(chumId, afterSeq, limit) as Row[]
      ).map((r) => decode(Message, r.data, "message")),
    listBySession: (sessionId) =>
      (bySession.all(sessionId) as Row[]).map((r) => decode(Message, r.data, "message")),
  };
}

/** The per-Chum client event stream (§12.2): gap-free sequence numbers; clients resume from their last one. */
export function eventStream(db: Database): EventStream {
  const ins = db.raw.prepare(
    "INSERT INTO stream_events (chum_id, seq, at, kind, data) VALUES (?, ?, ?, ?, ?)",
  );
  const since = db.raw.prepare(
    "SELECT chum_id, seq, at, kind, data FROM stream_events WHERE chum_id = ? AND seq > ? ORDER BY seq LIMIT ?",
  );
  return {
    publish: (chumId, kind, data, at) =>
      db.transaction(() => {
        const seq = nextSeq(db, chumId, "stream_seq");
        ins.run(chumId, seq, at, kind, JSON.stringify(data));
        return { chumId, seq, at, kind, data };
      }),
    since: (chumId, afterSeq, limit = 1000) =>
      (
        since.all(chumId, afterSeq, limit) as {
          chum_id: string;
          seq: number;
          at: number;
          kind: string;
          data: string;
        }[]
      ).map(
        (r): StreamEvent => ({
          chumId: r.chum_id as ChumId,
          seq: r.seq,
          at: r.at as StreamEvent["at"],
          kind: r.kind,
          data: JSON.parse(r.data),
        }),
      ),
  };
}
