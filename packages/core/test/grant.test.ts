import { epochMs, type Grant } from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import { findMatchingGrant, type GrantRequest, localDayStart, matchGrant } from "../src/index.ts";
import { T0 } from "./helpers.ts";

const grant = (over: Partial<Grant> = {}): Grant =>
  ({
    id: "grant_000001",
    chumId: "chum_000001",
    tool: "mail.send",
    constraints: { destinations: ["Boss@Example.test"], account: "acct:mail:work" },
    effectCeiling: "external.irreversible",
    expiresAt: epochMs(T0 + 90 * 86_400_000),
    dailyLimit: 2,
    allowTainted: false,
    createdByClientId: "client_000001",
    createdAt: T0,
    ...over,
  }) as Grant;

const req = (over: Partial<GrantRequest> = {}): GrantRequest => ({
  chumId: "chum_000001" as GrantRequest["chumId"],
  tool: "mail.send",
  effect: "external.irreversible",
  account: "acct:mail:work",
  destination: "boss@example.test",
  tainted: false,
  now: T0,
  usedToday: 0,
  ...over,
});

describe("grant matching (§10.3)", () => {
  it("matches the exact destination (emails compare case-insensitively)", () => {
    expect(matchGrant(grant(), req())).toEqual({ matches: true });
  });

  const refusals: Array<[string, Partial<Grant>, Partial<GrantRequest>]> = [
    ["revoked", { revokedAt: T0 }, {}],
    ["expired", { expiresAt: T0 }, {}],
    ["other_chum", {}, { chumId: "chum_000002" as GrantRequest["chumId"] }],
    ["other_tool", {}, { tool: "mail.draft" }],
    [
      "effect_above_ceiling",
      { effectCeiling: "external.reversible", constraints: { destinations: ["boss@example.test"] } },
      {},
    ],
    ["destination_required", { constraints: {} }, {}],
    ["destination_required", {}, { destination: undefined }],
    ["destination_not_granted", {}, { destination: "everyone@example.test" }],
    ["destination_not_granted", {}, { destination: "boss@example.test, everyone@example.test" }],
    ["account_mismatch", {}, { account: "acct:mail:personal" }],
    [
      "filename_mismatch",
      { constraints: { destinations: ["boss@example.test"], filenamePattern: "report-*.xlsx" } },
      { filename: "secrets.txt" },
    ],
    [
      "param_mismatch",
      { constraints: { destinations: ["boss@example.test"], params: { priority: "normal" } } },
      { params: { priority: "high" } },
    ],
    ["daily_limit_reached", {}, { usedToday: 2 }],
    ["tainted_session", {}, { tainted: true }],
  ];
  for (const [reason, g, r] of refusals) {
    it(`refuses: ${reason}`, () => {
      expect(matchGrant(grant(g), req(r))).toEqual({ matches: false, reason });
    });
  }

  it("allow_tainted grants apply in tainted sessions; reversible grants need no destination", () => {
    expect(matchGrant(grant({ allowTainted: true }), req({ tainted: true })).matches).toBe(true);
    const draft = grant({ tool: "mail.draft", effectCeiling: "external.reversible", constraints: {} });
    expect(
      matchGrant(draft, req({ tool: "mail.draft", effect: "external.reversible", destination: undefined }))
        .matches,
    ).toBe(true);
  });

  it("filename patterns and params match when equal", () => {
    const g = grant({
      constraints: {
        destinations: ["boss@example.test"],
        filenamePattern: "report-*.xlsx",
        params: { priority: "normal" },
      },
    });
    expect(
      matchGrant(g, req({ filename: "report-2026-11-17.xlsx", params: { priority: "normal" } })).matches,
    ).toBe(true);
  });

  it("finds the oldest matching grant and explains the rest", () => {
    const older = grant({ id: "grant_000002" as Grant["id"], createdAt: T0, expiresAt: T0 });
    const newer = grant({ id: "grant_000003" as Grant["id"], createdAt: epochMs(T0 + 1) });
    const r = findMatchingGrant([newer, older], req(), () => 0);
    expect(r.grant?.id).toBe("grant_000003");
    expect(r.refusals).toEqual([{ grantId: "grant_000002", reason: "expired" }]);
  });

  it("daily limits reset at local midnight in the Chum's zone", () => {
    const now = epochMs(Date.parse("2026-11-17T22:30:00Z")); // 23:30 in Paris
    expect(new Date(localDayStart(now, "Europe/Paris")).toISOString()).toBe("2026-11-16T23:00:00.000Z");
    expect(new Date(localDayStart(now, "UTC")).toISOString()).toBe("2026-11-17T00:00:00.000Z");
  });
});
