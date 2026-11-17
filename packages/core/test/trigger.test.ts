import { type EpochMs, type Event, epochMs, type Trigger } from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import {
  dueFires,
  eventIdempotencyKey,
  eventMatchesTrigger,
  globToRegExp,
  manualIdempotencyKey,
  nextWake,
} from "../src/index.ts";

const ms = (iso: string) => epochMs(Date.parse(iso));
const trigger = (over: Partial<Trigger>): Trigger =>
  ({
    id: "trg_000001",
    chumId: "chum_000001",
    title: "t",
    spec: { kind: "schedule", cron: "30 7 * * *" },
    dedupeKey: "externalId",
    batchWindowMs: 0,
    triage: "none",
    enabled: true,
    ...over,
  }) as Trigger;
const event = (over: Partial<Event>): Event =>
  ({
    id: "evt_000001",
    source: "mail",
    type: "message.received",
    externalId: "<m1@example.test>",
    receivedAt: ms("2026-11-17T08:00:00Z"),
    ...over,
  }) as Event;

/** A fake clock driving a minute-tick scheduler that remembers its last evaluation point. */
function simulate(t: Trigger, tz: string, from: EpochMs, to: EpochMs, tickMs = 60_000): string[] {
  const keys: string[] = [];
  let last = from;
  for (let now = from + tickMs; now <= to; now += tickMs) {
    for (const f of dueFires(t, tz, last, epochMs(now))) keys.push(f.idempotencyKey);
    last = epochMs(now);
  }
  return keys;
}

describe("schedule triggers with a fake clock (INV-15, INV-08)", () => {
  it("SC-01 groundwork: a daily schedule fires exactly once per day across a DST change", () => {
    const t = trigger({ spec: { kind: "schedule", cron: "30 2 * * *" } });
    const keys = simulate(t, "Europe/Paris", ms("2026-03-28T00:00:00Z"), ms("2026-03-31T00:00:00Z"));
    expect(keys).toHaveLength(3);
    expect(new Set(keys).size).toBe(3);
  });

  it("a restarted scheduler re-evaluating the same window derives the same idempotency keys", () => {
    const t = trigger({});
    const a = dueFires(t, "Europe/Paris", ms("2026-11-17T00:00:00Z"), ms("2026-11-17T12:00:00Z"));
    const b = dueFires(t, "Europe/Paris", ms("2026-11-17T00:00:00Z"), ms("2026-11-17T12:00:00Z"));
    expect(a).toHaveLength(1);
    expect(b).toEqual(a);
  });

  it("after downtime only the most recent missed occurrence is caught up by default", () => {
    const t = trigger({});
    const fires = dueFires(t, "UTC", ms("2026-11-10T00:00:00Z"), ms("2026-11-17T12:00:00Z"));
    expect(fires.map((f) => new Date(f.fireAt).toISOString())).toEqual(["2026-11-17T07:30:00.000Z"]);
    expect(dueFires(t, "UTC", ms("2026-11-10T00:00:00Z"), ms("2026-11-17T12:00:00Z"), 3)).toHaveLength(3);
  });

  it("disabled triggers never fire; deadlines fire once at at − lead", () => {
    expect(
      dueFires(trigger({ enabled: false }), "UTC", ms("2026-11-17T00:00:00Z"), ms("2026-11-18T00:00:00Z")),
    ).toEqual([]);
    const d = trigger({ spec: { kind: "deadline", at: ms("2026-11-20T12:00:00Z"), leadMs: 3_600_000 } });
    expect(nextWake(d, "UTC", ms("2026-11-17T00:00:00Z"))).toBe(ms("2026-11-20T11:00:00Z"));
    expect(simulate(d, "UTC", ms("2026-11-20T10:00:00Z"), ms("2026-11-20T13:00:00Z"))).toHaveLength(1);
  });
});

describe("event triggers: dedupe, filter, batch (§6.2, INV-08)", () => {
  const et = trigger({
    spec: { kind: "event", source: "mail", eventType: "message.received", filter: { label: "reports" } },
  });

  it("a redelivered event yields the same idempotency key", () => {
    const first = event({ payload: { label: "reports" } });
    const redelivered = event({
      id: "evt_000002" as Event["id"],
      receivedAt: ms("2026-11-17T09:30:00Z"),
      payload: { label: "reports" },
    });
    expect(eventIdempotencyKey(et, redelivered)).toBe(eventIdempotencyKey(et, first));
  });

  it("dedupes on a payload field when configured, hashing unsafe values", () => {
    const t = trigger({ ...et, dedupeKey: "payload.invoice" });
    const k1 = eventIdempotencyKey(t, event({ externalId: "a", payload: { invoice: "INV/2026 #7" } }));
    const k2 = eventIdempotencyKey(t, event({ externalId: "b", payload: { invoice: "INV/2026 #7" } }));
    expect(k1).toBe(k2);
    expect(k1).toMatch(/^evt:trg_000001:h[0-9a-f]{64}$/);
  });

  it("batches events in the same tumbling window into one task", () => {
    const t = trigger({ ...et, batchWindowMs: 15 * 60_000 });
    const a = eventIdempotencyKey(t, event({ externalId: "a", receivedAt: ms("2026-11-17T08:01:00Z") }));
    const b = eventIdempotencyKey(t, event({ externalId: "b", receivedAt: ms("2026-11-17T08:14:59Z") }));
    const c = eventIdempotencyKey(t, event({ externalId: "c", receivedAt: ms("2026-11-17T08:15:00Z") }));
    expect(a).toBe(b);
    expect(c).not.toBe(a);
  });

  it("filters on source, type and exact payload fields", () => {
    expect(eventMatchesTrigger(et, event({ payload: { label: "reports" } }))).toBe(true);
    expect(eventMatchesTrigger(et, event({ payload: { label: "spam" } }))).toBe(false);
    expect(eventMatchesTrigger(et, event({ type: "message.deleted", payload: { label: "reports" } }))).toBe(
      false,
    );
  });

  it("file triggers match paths by glob", () => {
    const ft = trigger({ spec: { kind: "file", source: "files", pattern: "inbox/**/*.xlsx" } });
    expect(
      eventMatchesTrigger(
        ft,
        event({ source: "files", type: "file.created", payload: { path: "inbox/2026/11/q.xlsx" } }),
      ),
    ).toBe(true);
    expect(
      eventMatchesTrigger(
        ft,
        event({ source: "files", type: "file.created", payload: { path: "inbox/q.csv" } }),
      ),
    ).toBe(false);
    expect(globToRegExp("a/*.txt").test("a/b/c.txt")).toBe(false);
  });

  it("manual requests are idempotent per client request id", () => {
    expect(manualIdempotencyKey("chum_000001", "req-1")).toBe(manualIdempotencyKey("chum_000001", "req-1"));
    expect(manualIdempotencyKey("chum_000001", "req-1")).not.toBe(
      manualIdempotencyKey("chum_000001", "req-2"),
    );
  });
});
