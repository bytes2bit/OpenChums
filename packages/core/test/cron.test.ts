import { type EpochMs, epochMs } from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import { type CronSchedule, fireTimesBetween, nextFireTime, parseCron } from "../src/index.ts";

const ms = (iso: string) => epochMs(Date.parse(iso));
const iso = (t: EpochMs) => new Date(t).toISOString();
const cron = (s: string): CronSchedule => {
  const r = parseCron(s);
  if (!r.ok) throw new Error(r.error.message);
  return r.value;
};
const PARIS = "Europe/Paris";
const NY = "America/New_York";

describe("cron parsing", () => {
  it("rejects malformed expressions with a precise message", () => {
    for (const bad of [
      "60 * * * *",
      "* * *",
      "1-2-3 * * * *",
      "*/0 * * * *",
      "* * 0 * *",
      "* * * 13 *",
      "x * * * *",
    ]) {
      const r = parseCron(bad);
      expect(r.ok, bad).toBe(false);
    }
  });

  it("accepts names, steps, ranges and lists", () => {
    const s = cron("*/15 8-10/2 1,15 JAN-MAR MON-FRI");
    expect(s.minutes).toEqual([0, 15, 30, 45]);
    expect(s.hours).toEqual([8, 10]);
    expect([...s.months]).toEqual([1, 2, 3]);
    expect([...s.daysOfWeek]).toEqual([1, 2, 3, 4, 5]);
  });
});

describe("schedules in the Chum's time zone (§6.2)", () => {
  it("weekday 07:30 keeps local wall time across the spring-forward change", () => {
    const fires = fireTimesBetween(
      cron("30 7 * * 1-5"),
      PARIS,
      ms("2026-03-26T00:00:00Z"),
      ms("2026-04-01T00:00:00Z"),
    ).map(iso);
    expect(fires).toEqual([
      "2026-03-26T06:30:00.000Z", // Thu, UTC+1
      "2026-03-27T06:30:00.000Z", // Fri
      "2026-03-30T05:30:00.000Z", // Mon, UTC+2 after DST
      "2026-03-31T05:30:00.000Z", // Tue
    ]);
  });

  it("a wall time inside the spring-forward gap fires once, shifted forward (Paris 02:30 → 03:30)", () => {
    const fires = fireTimesBetween(
      cron("30 2 * * *"),
      PARIS,
      ms("2026-03-28T12:00:00Z"),
      ms("2026-03-30T12:00:00Z"),
    ).map(iso);
    expect(fires).toEqual(["2026-03-29T01:30:00.000Z", "2026-03-30T00:30:00.000Z"]);
  });

  it("a wall time inside the fall-back overlap fires once, at its first occurrence", () => {
    const fires = fireTimesBetween(
      cron("30 2 * * *"),
      PARIS,
      ms("2026-10-24T12:00:00Z"),
      ms("2026-10-25T12:00:00Z"),
    ).map(iso);
    expect(fires).toEqual(["2026-10-25T00:30:00.000Z"]);
  });

  it("every half hour on the 25-hour fall-back day yields each wall time exactly once", () => {
    const fires = fireTimesBetween(
      cron("*/30 * * * *"),
      PARIS,
      ms("2026-10-24T21:59:00Z"),
      ms("2026-10-25T22:59:00Z"),
    );
    expect(fires).toHaveLength(48);
    const wall = new Set(
      fires.map((t) =>
        Temporal.Instant.fromEpochMilliseconds(t).toZonedDateTimeISO(PARIS).toPlainTime().toString(),
      ),
    );
    expect(wall.size).toBe(48);
  });

  it("New York 02:00 on the spring-forward day runs at 03:00 EDT", () => {
    const fires = fireTimesBetween(
      cron("0 2 * * *"),
      NY,
      ms("2026-03-08T00:00:00Z"),
      ms("2026-03-09T00:00:00Z"),
    ).map(iso);
    expect(fires).toEqual(["2026-03-08T07:00:00.000Z"]);
  });

  it("restricted day-of-month and day-of-week match either; 7 is Sunday", () => {
    const fires = fireTimesBetween(
      cron("0 9 1 * 7"),
      "UTC",
      ms("2026-11-01T00:00:00Z"),
      ms("2026-12-02T00:00:00Z"),
    ).map(iso);
    expect(fires).toEqual([
      "2026-11-01T09:00:00.000Z", // the 1st (also a Sunday)
      "2026-11-08T09:00:00.000Z",
      "2026-11-15T09:00:00.000Z",
      "2026-11-22T09:00:00.000Z",
      "2026-11-29T09:00:00.000Z",
      "2026-12-01T09:00:00.000Z", // the 1st (a Tuesday)
    ]);
  });

  it("nextFireTime finds rare dates such as 29 February", () => {
    expect(iso(nextFireTime(cron("0 0 29 2 *"), "UTC", ms("2026-03-01T00:00:00Z"))!)).toBe(
      "2028-02-29T00:00:00.000Z",
    );
    expect(nextFireTime(cron("0 0 31 2 *"), "UTC", ms("2026-03-01T00:00:00Z"))).toBeUndefined();
  });
});
