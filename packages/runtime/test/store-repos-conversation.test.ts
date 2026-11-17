import { join } from "node:path";
import { type ChumId, epochMs, type MessageId, type Session, type SessionId } from "@openchums/protocol";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  chumRepository,
  type Database,
  eventStream,
  MIGRATIONS,
  messageRepository,
  migrate,
  openDatabase,
  sessionRepository,
} from "../src/index.ts";
import { fixedClock, tempDir } from "./helpers.ts";

let db: Database;
let dbPath: string;
let cleanup: () => void;
const T0 = epochMs(1_763_337_600_000);
const A = "chum_00000a" as ChumId;
const B = "chum_00000b" as ChumId;
const session = (id: string, chumId: ChumId, over: Partial<Session> = {}): Session =>
  ({
    id,
    chumId,
    kind: "conversation",
    state: "active",
    tainted: false,
    continuations: [],
    turns: 0,
    createdAt: T0,
    ...over,
  }) as Session;

beforeEach(() => {
  const t = tempDir();
  cleanup = t.cleanup;
  dbPath = join(t.path, "openchums.db");
  db = openDatabase(dbPath);
  migrate(db, MIGRATIONS, fixedClock());
  for (const id of [A, B])
    chumRepository(db).insert({
      id,
      name: id,
      timezone: "UTC" as never,
      locale: "en",
      paused: false,
      createdAt: T0,
    });
  sessionRepository(db).insert(session("ses_00000a", A));
  sessionRepository(db).insert(session("ses_00000b", B));
});
afterEach(() => {
  db.close();
  cleanup();
});

let n = 0;
const msg = (chumId: ChumId, sessionId: string, text = "hi") => ({
  id: `msg_${String(++n).padStart(6, "0")}` as MessageId,
  chumId,
  sessionId: sessionId as SessionId,
  role: "user" as const,
  content: { text },
  createdAt: T0,
});

describe("sessions (S-033)", () => {
  it("round-trip, foreground pointer, task lookup", () => {
    const sessions = sessionRepository(db);
    const s = sessions.get("ses_00000a" as SessionId)!;
    sessions.update({ ...s, state: "parked" });
    expect(sessions.get(s.id)?.state).toBe("parked");
    expect(sessions.getForeground(A)).toBeUndefined();
    sessions.setForeground(A, s.id);
    expect(sessions.getForeground(A)).toBe(s.id);
    sessions.setForeground(A, undefined);
    expect(sessions.getForeground(A)).toBeUndefined();
  });
});

describe("INV-07: per-Chum message sequences are gap-free and monotonic", () => {
  it("interleaved writers on two connections produce 1..N per Chum", async () => {
    const other = openDatabase(dbPath);
    try {
      const writers = [messageRepository(db), messageRepository(other)];
      await Promise.all(
        Array.from({ length: 40 }, async (_, i) => {
          await new Promise((r) => setTimeout(r, i % 3));
          const chum = i % 2 ? A : B;
          writers[i % 2 === 0 ? 0 : 1]!.append(msg(chum, chum === A ? "ses_00000a" : "ses_00000b"));
        }),
      );
      const seqA = messageRepository(db)
        .listByChum(A)
        .map((m) => m.seq);
      const seqB = messageRepository(db)
        .listByChum(B)
        .map((m) => m.seq);
      expect(seqA).toEqual(Array.from({ length: 20 }, (_, i) => i + 1));
      expect(seqB).toEqual(Array.from({ length: 20 }, (_, i) => i + 1));
    } finally {
      other.close();
    }
  });

  it("a failed append leaves no gap", () => {
    const messages = messageRepository(db);
    messages.append(msg(A, "ses_00000a"));
    expect(() => messages.append(msg(A, "ses_404404"))).toThrow(/FOREIGN KEY/);
    messages.append(msg(A, "ses_00000a"));
    expect(messages.listByChum(A).map((m) => m.seq)).toEqual([1, 2]);
    expect(messages.listByChum(A, 1).map((m) => m.seq)).toEqual([2]);
    expect(messages.listBySession("ses_00000a" as SessionId)).toHaveLength(2);
  });
});

describe("client event stream (§12.2)", () => {
  it("publishes gap-free per-Chum sequences and resumes from a sequence number", () => {
    const stream = eventStream(db);
    for (let i = 0; i < 5; i++) stream.publish(A, "task.updated", { i }, T0);
    stream.publish(B, "task.updated", { i: 0 }, T0);
    expect(stream.since(A, 0).map((e) => e.seq)).toEqual([1, 2, 3, 4, 5]);
    expect(stream.since(A, 3)).toEqual([
      { chumId: A, seq: 4, at: T0, kind: "task.updated", data: { i: 3 } },
      { chumId: A, seq: 5, at: T0, kind: "task.updated", data: { i: 4 } },
    ]);
    expect(stream.since(B, 0).map((e) => e.seq)).toEqual([1]);
  });
});
