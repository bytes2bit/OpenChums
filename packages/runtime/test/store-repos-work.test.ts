import { join } from "node:path";
import { type ChumId, type Event, epochMs, type LeaseName, Task, type TaskId } from "@openchums/protocol";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  chumRepository,
  type Database,
  eventRepository,
  leaseRepository,
  MIGRATIONS,
  migrate,
  openDatabase,
  taskRepository,
} from "../src/index.ts";
import { fixedClock, sequentialIds, tempDir } from "./helpers.ts";

let db: Database;
let dbPath: string;
let cleanup: () => void;
const T0 = epochMs(1_763_337_600_000);
const chumId = "chum_000001" as ChumId;
beforeEach(() => {
  const t = tempDir();
  cleanup = t.cleanup;
  dbPath = join(t.path, "openchums.db");
  db = openDatabase(dbPath);
  migrate(db, MIGRATIONS, fixedClock());
  chumRepository(db).insert({
    id: chumId,
    name: "Ledger",
    timezone: "UTC" as never,
    locale: "en",
    paused: false,
    createdAt: T0,
  });
});
afterEach(() => {
  db.close();
  cleanup();
});

const event = (over: Partial<Event> = {}): Event =>
  ({
    id: "evt_000001",
    source: "mail",
    type: "message.received",
    externalId: "<m1@example.test>",
    receivedAt: T0,
    ...over,
  }) as Event;
const task = (over: Partial<Task> = {}): Task =>
  Task.parse({
    id: "task_000001",
    chumId,
    idempotencyKey: "sched:trg_000001:1763366400000",
    title: "Daily report",
    state: "queued",
    leases: [],
    budget: {},
    routePolicy: {},
    createdAt: T0,
    updatedAt: T0,
    ...over,
  });

describe("INV-08: duplicates are rejected at the database level", () => {
  it("an event redelivered with the same (source, external_id) is not inserted again", () => {
    const events = eventRepository(db);
    expect(events.insertIfNew(event())).toBe(true);
    expect(
      events.insertIfNew(event({ id: "evt_000002" as Event["id"], receivedAt: epochMs(T0 + 5000) })),
    ).toBe(false);
    expect(events.getBySourceExternalId("mail", "<m1@example.test>")?.id).toBe("evt_000001");
    expect(() =>
      db.raw
        .prepare(
          "INSERT INTO events (id, source, external_id, type, received_at, data) VALUES ('evt_x', 'mail', '<m1@example.test>', 't', 0, '{}')",
        )
        .run(),
    ).toThrow(/UNIQUE/);
  });

  it("a task with an existing idempotency key returns the existing task", () => {
    const tasks = taskRepository(db);
    expect(tasks.insertIfNew(task()).created).toBe(true);
    const again = tasks.insertIfNew(task({ id: "task_000002" as TaskId }));
    expect(again).toMatchObject({ created: false, task: { id: "task_000001" } });
    expect(() =>
      db.raw
        .prepare(
          "INSERT INTO tasks (id, chum_id, idempotency_key, state, created_at, updated_at, data) VALUES ('task_x', ?, ?, 'queued', 0, 0, '{}')",
        )
        .run(chumId, task().idempotencyKey),
    ).toThrow(/UNIQUE/);
  });

  it("task updates round-trip, keep identity fields immutable, and filter by state", () => {
    const tasks = taskRepository(db);
    tasks.insertIfNew(task());
    tasks.update(
      task({
        state: "blocked",
        blocked: { reason: "missing_input", message: "Put the files in the folder." },
      }),
    );
    expect(tasks.listByState(["blocked"])).toHaveLength(1);
    expect(tasks.listByState(["blocked"], "chum_000002" as ChumId)).toHaveLength(0);
    expect(() => tasks.update(task({ idempotencyKey: "other" }))).toThrow(/immutable/);
  });
});

describe("INV-09: persisted leases", () => {
  const SAP = "sap:main" as LeaseName;
  beforeEach(() => {
    const tasks = taskRepository(db);
    tasks.insertIfNew(task());
    tasks.insertIfNew(task({ id: "task_000002" as TaskId, idempotencyKey: "k2" }));
  });

  it("only one task holds a lease, across two connections to the same database", () => {
    const other = openDatabase(dbPath);
    try {
      const a = leaseRepository(db, sequentialIds()).acquire([SAP], "task_000001" as TaskId, T0, 60_000);
      const b = leaseRepository(other, sequentialIds()).acquire(
        [SAP],
        "task_000002" as TaskId,
        epochMs(T0 + 1),
        60_000,
      );
      expect(a.ok).toBe(true);
      expect(b.ok).toBe(false);
    } finally {
      other.close();
    }
  });

  it("heartbeat, expiry and release", () => {
    const leases = leaseRepository(db, sequentialIds());
    leases.acquire([SAP], "task_000001" as TaskId, T0, 10_000);
    expect(leases.heartbeat("task_000001" as TaskId, epochMs(T0 + 9_000), 10_000)).toBe(true);
    expect(leases.list()[0]?.expiresAt).toBe(T0 + 19_000);
    expect(leases.heartbeat("task_000001" as TaskId, epochMs(T0 + 19_000), 10_000)).toBe(false);
    expect(leases.expire(epochMs(T0 + 19_000)).map((l) => l.name)).toEqual([SAP]);
    expect(leases.list()).toEqual([]);
    leases.acquire([SAP], "task_000002" as TaskId, epochMs(T0 + 20_000), 10_000);
    leases.release("task_000002" as TaskId);
    expect(leases.list()).toEqual([]);
  });
});
