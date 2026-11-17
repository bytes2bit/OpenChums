import { describe, expect, it } from "vitest";
import {
  BlockedReason,
  blockedError,
  ChumId,
  EpochMs,
  ErrorEnvelope,
  err,
  ID_PREFIXES,
  Locale,
  makeId,
  ok,
  Sha256,
  TaskId,
  TimeZone,
  unwrap,
} from "../src/index.ts";

describe("ids", () => {
  it("accepts well-formed ids of the right kind and rejects others", () => {
    expect(ChumId.safeParse("chum_01h8xyz").success).toBe(true);
    expect(ChumId.safeParse("task_01h8xyz").success).toBe(false);
    expect(ChumId.safeParse("chum_ABC123").success).toBe(false);
    expect(TaskId.safeParse("task_").success).toBe(false);
  });

  it("makeId builds branded ids and rejects bad bodies", () => {
    expect(makeId("task", "000001")).toBe("task_000001");
    expect(() => makeId("task", "Not-OK")).toThrow(RangeError);
  });

  it("has a unique prefix per kind", () => {
    const prefixes = Object.values(ID_PREFIXES);
    expect(new Set(prefixes).size).toBe(prefixes.length);
  });

  it("validates sha256 hex digests", () => {
    expect(Sha256.safeParse("a".repeat(64)).success).toBe(true);
    expect(Sha256.safeParse("A".repeat(64)).success).toBe(false);
    expect(Sha256.safeParse("a".repeat(63)).success).toBe(false);
  });
});

describe("time", () => {
  it("epoch ms are non-negative integers", () => {
    expect(EpochMs.safeParse(0).success).toBe(true);
    expect(EpochMs.safeParse(-1).success).toBe(false);
    expect(EpochMs.safeParse(1.5).success).toBe(false);
  });

  it("time zones are IANA names; locales are BCP 47", () => {
    expect(TimeZone.safeParse("Europe/Paris").success).toBe(true);
    expect(TimeZone.safeParse("Mars/Olympus").success).toBe(false);
    expect(Locale.safeParse("fr-FR").success).toBe(true);
    expect(Locale.safeParse("not a locale!").success).toBe(false);
  });
});

describe("errors and results", () => {
  it("blocked errors carry a machine reason and a plain message", () => {
    const e = blockedError("lease_held", "Waiting for the SAP window; the monthly export is using it.");
    expect(ErrorEnvelope.parse(e)).toEqual(e);
    expect(BlockedReason.options).toContain("subscription_limited");
  });

  it("rejects blocked without a reason and a reason without blocked", () => {
    expect(ErrorEnvelope.safeParse({ code: "blocked", message: "x" }).success).toBe(false);
    expect(
      ErrorEnvelope.safeParse({ code: "internal", message: "x", blockedReason: "lease_held" }).success,
    ).toBe(false);
  });

  it("Result helpers", () => {
    expect(unwrap(ok(3))).toBe(3);
    expect(() => unwrap(err({ code: "not_found", message: "missing" }))).toThrow(/missing/);
  });
});
