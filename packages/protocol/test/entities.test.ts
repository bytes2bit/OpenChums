import { describe, expect, it } from "vitest";
import { ENTITY_SCHEMAS, type EntityName, Lease } from "../src/index.ts";
import { ENTITY_FIXTURES } from "./fixtures/entities.ts";

describe("entity schemas (§5)", () => {
  it("covers every entity of the data model", () => {
    expect(Object.keys(ENTITY_FIXTURES).sort()).toEqual(Object.keys(ENTITY_SCHEMAS).sort());
    expect(Object.keys(ENTITY_SCHEMAS)).toHaveLength(18);
  });

  for (const name of Object.keys(ENTITY_SCHEMAS) as EntityName[]) {
    const schema = ENTITY_SCHEMAS[name];
    const fixture = ENTITY_FIXTURES[name];
    it(`${name}: accepts the valid fixture`, () => {
      const r = schema.safeParse(fixture.valid);
      expect(r.error?.issues ?? []).toEqual([]);
    });
    it(`${name}: rejects the invalid fixture (${fixture.why})`, () => {
      expect(schema.safeParse(fixture.invalid).success).toBe(false);
    });
  }

  it("INV-05: no entity declares a field that could hold a credential value", () => {
    const forbidden = /(password|secret|token|credential|api_?key|cookie)/i;
    const fields = (s: unknown): string[] => {
      const shape = (
        s as { shape?: Record<string, unknown>; _zod?: { def?: { in?: unknown; schema?: unknown } } }
      ).shape;
      if (shape) return Object.keys(shape);
      const def = (s as { _zod?: { def?: { in?: unknown; schema?: unknown } } })._zod?.def;
      return def?.in ? fields(def.in) : def?.schema ? fields(def.schema) : [];
    };
    for (const [name, schema] of Object.entries(ENTITY_SCHEMAS)) {
      const names = fields(schema);
      expect(names.length, `${name} exposes its fields`).toBeGreaterThan(0);
      for (const f of names) {
        // Usage counters such as `inputTokens` count tokens; they never hold one.
        if (/[a-z]Tokens$/.test(f)) continue;
        expect(f, `${name}.${f}`).not.toMatch(forbidden);
      }
    }
  });

  it("Lease: accepts a live lease and rejects one that expires before its heartbeat", () => {
    const base = {
      name: "device:laptop/desktop",
      leaseId: "lease_000001",
      holderTaskId: "task_000001",
      acquiredAt: 10,
      heartbeatAt: 20,
    };
    expect(Lease.safeParse({ ...base, expiresAt: 30 }).success).toBe(true);
    expect(Lease.safeParse({ ...base, expiresAt: 20 }).success).toBe(false);
  });
});
