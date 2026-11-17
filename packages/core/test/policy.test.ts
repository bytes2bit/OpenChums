import { EffectClass, type Grant, SkillStatus } from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import { checkScope, classifyEffect, evaluatePolicy, type PolicyInput } from "../src/index.ts";
import { T0 } from "./helpers.ts";

const grant = (over: Partial<Grant> = {}): Grant =>
  ({
    id: "grant_000001",
    chumId: "chum_000001",
    tool: "mail.send",
    constraints: { destinations: ["boss@example.test"] },
    effectCeiling: "external.irreversible",
    expiresAt: T0 + 1e9,
    dailyLimit: 3,
    allowTainted: false,
    createdByClientId: "client_000001",
    createdAt: T0,
    ...over,
  }) as Grant;

const input = (over: Partial<PolicyInput> = {}): PolicyInput => ({
  runtimePaused: false,
  chumPaused: false,
  tool: "mail.send",
  effect: "external.irreversible",
  denyRules: [],
  scope: { ok: true },
  skillStatus: "verified",
  tainted: false,
  ...over,
});

describe("effect classification (§10.1)", () => {
  it("unmanifested tools are external.irreversible", () => {
    expect(classifyEffect({})).toBe("external.irreversible");
  });
  it("the gateway's observation can raise but never lower the declared class", () => {
    expect(classifyEffect({ declared: "external.reversible", observed: "external.irreversible" })).toBe(
      "external.irreversible",
    );
    expect(classifyEffect({ declared: "external.irreversible", observed: "read" })).toBe(
      "external.irreversible",
    );
  });
});

describe("policy order (§10.2), one case per row", () => {
  it("row 1: a paused runtime or Chum holds, even for reads", () => {
    expect(evaluatePolicy(input({ runtimePaused: true, effect: "read" })).mode).toBe("hold");
    expect(evaluatePolicy(input({ chumPaused: true, grant: grant() })).mode).toBe("hold");
  });
  it("row 2: a matching deny rule denies, even with a grant", () => {
    const d = evaluatePolicy(input({ denyRules: [{ tool: "mail.*" }], grant: grant() }));
    expect([d.mode, d.rule]).toEqual(["deny", 2]);
    expect(
      evaluatePolicy(
        input({ denyRules: [{ tool: "mail.*", minEffect: "external.irreversible" }], effect: "read" }),
      ).mode,
    ).toBe("allow");
  });
  it("row 3: a failed scope check denies", () => {
    const scope = checkScope({ account: "acct:mail:personal" }, { accounts: ["acct:mail:work"] });
    const d = evaluatePolicy(input({ scope, grant: grant() }));
    expect([d.mode, d.rule]).toEqual(["deny", 3]);
    expect(
      checkScope({ destination: "/home/u/Documents/x" }, { destinations: ["/home/u/Reports/**"] }).ok,
    ).toBe(false);
    expect(
      checkScope({ destination: "/home/u/Reports/2026/x" }, { destinations: ["/home/u/Reports/**"] }).ok,
    ).toBe(true);
  });
  it("row 4: read and internal are allowed without an alert", () => {
    for (const effect of ["read", "internal"] as const) {
      expect(evaluatePolicy(input({ effect, skillStatus: undefined }))).toMatchObject({
        mode: "allow",
        rule: 4,
        alert: "none",
      });
    }
  });
  it("row 5: a matching grant on verified work notifies at execution", () => {
    expect(evaluatePolicy(input({ grant: grant() }))).toMatchObject({
      mode: "notify",
      rule: 5,
      alert: "at_execution",
      grantId: "grant_000001",
    });
    expect(evaluatePolicy(input({ grant: grant({ allowTainted: true }), tainted: true })).mode).toBe(
      "notify",
    );
  });
  it("row 6: otherwise ask before execution — no grant, unverified skill, or taint", () => {
    expect(evaluatePolicy(input())).toMatchObject({ mode: "ask", rule: 6, alert: "before_execution" });
    for (const s of ["draft", "provisional", "retired", undefined] as const) {
      expect(evaluatePolicy(input({ grant: grant(), skillStatus: s })).mode).toBe("ask");
    }
    const tainted = evaluatePolicy(input({ grant: grant(), tainted: true }));
    expect([tainted.mode, tainted.taintFlag]).toEqual(["ask", true]);
  });
});

describe("INV-02: no path yields silent external execution", () => {
  it("enumerates every input combination", () => {
    let combos = 0;
    for (const effect of EffectClass.options)
      for (const runtimePaused of [false, true])
        for (const chumPaused of [false, true])
          for (const deny of [false, true])
            for (const scopeOk of [false, true])
              for (const skillStatus of [...SkillStatus.options, undefined])
                for (const tainted of [false, true])
                  for (const g of [undefined, grant(), grant({ allowTainted: true })]) {
                    combos++;
                    const d = evaluatePolicy({
                      runtimePaused,
                      chumPaused,
                      tool: "mail.send",
                      effect,
                      denyRules: deny ? [{ tool: "mail.send" }] : [],
                      scope: scopeOk ? { ok: true } : { ok: false, reason: "out of scope" },
                      skillStatus,
                      tainted,
                      grant: g,
                    });
                    if (effect !== "read" && effect !== "internal") {
                      expect(d.mode).not.toBe("allow");
                      if (d.mode === "ask") expect(d.alert).toBe("before_execution");
                      if (d.mode === "notify") expect(d.alert).toBe("at_execution");
                    }
                    if (d.mode === "allow") expect(["read", "internal"]).toContain(effect);
                  }
    expect(combos).toBe(5 * 2 * 2 * 2 * 2 * 5 * 2 * 3);
  });
});
