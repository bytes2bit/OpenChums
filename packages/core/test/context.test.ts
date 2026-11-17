import type { Sha256 } from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import {
  approxTokenEstimator,
  assembleContext,
  type ContextInputs,
  DEFAULT_CONTEXT_BUDGETS,
} from "../src/index.ts";

const base = (over: Partial<ContextInputs> = {}): ContextInputs => ({
  sessionKind: "task",
  instructions: { version: "1", text: "Act only through your tools. Label forecasts as expectations." },
  toolSchemas: [
    {
      name: "files.read",
      description: "Read a granted file",
      inputSchema: { type: "object", properties: { path: { type: "string" } } },
    },
    { name: "chum.memory.search", description: "Search memory", inputSchema: { type: "object" } },
  ],
  identity: {
    chumName: "Ledger",
    profile: "Helps with the warehouse quantity report.",
    preferences: ["Reply in French"],
    responsibilities: [{ title: "Daily report", description: "Prepare the quantity report each weekday." }],
  },
  policy: { allowed: ["files.read", "chum.memory.search"], requiresApproval: ["files.write", "mail.send"] },
  skills: [{ name: "quantity-report", version: 2, status: "verified", description: "Daily quantity report" }],
  skillPins: [{ name: "quantity-report", version: 2 }],
  task: {
    objective: "Prepare today's quantity report",
    state: "running",
    inputs: [
      {
        name: "stock.xlsx",
        sha256: "a".repeat(64) as Sha256,
        mediaType: "application/vnd.ms-excel",
        size: 52_000_000,
      },
    ],
  },
  now: "2026-11-17 07:30 Europe/Paris",
  memories: [
    {
      id: "mem_000001",
      statement: "Inputs arrive in ~/Inbox/Reports.",
      epistemic: "user_stated",
      source: "conversation 2026-11-02",
    },
  ],
  dialogue: [],
  ...over,
});

const huge = (n: number) => "lorem ipsum dolor sit amet ".repeat(n);

describe("context assembler (§7.4, INV-06)", () => {
  it("never exceeds per-section budgets or the packet total, however large the inputs", () => {
    const p = assembleContext(
      base({
        sessionKind: "conversation",
        identity: {
          chumName: "Ledger",
          profile: huge(10_000),
          preferences: Array.from({ length: 500 }, (_, i) => `pref ${i}`),
          responsibilities: [],
        },
        skills: Array.from({ length: 2_000 }, (_, i) => ({
          name: `skill-${i}`,
          version: 1,
          status: "verified" as const,
          description: huge(5),
        })),
        task: { objective: huge(5_000), state: "running", inputs: [] },
        memories: Array.from({ length: 10_000 }, (_, i) => ({
          id: `m${i}`,
          statement: huge(3),
          epistemic: "observed" as const,
          source: "s",
        })),
        dialogue: Array.from({ length: 5_000 }, (_, i) => ({
          seq: i + 1,
          role: i % 2 ? ("chum" as const) : ("user" as const),
          text: huge(4),
        })),
      }),
    );
    for (const s of p.sections) expect(s.tokens, s.name).toBeLessThanOrEqual(DEFAULT_CONTEXT_BUDGETS[s.name]);
    expect(p.assembledTokens).toBeLessThanOrEqual(DEFAULT_CONTEXT_BUDGETS.total);
    expect(p.sections.every((s) => s.name === "policy" || s.truncated)).toBe(true);
  });

  it("INV-06: packet size depends on the task, not on how much history exists", () => {
    const mem = (n: number) =>
      Array.from({ length: n }, (_, i) => ({
        id: `m${i}`,
        statement: `fact ${i} ${huge(2)}`,
        epistemic: "observed" as const,
        source: "s",
      }));
    const small = assembleContext(base({ memories: mem(200) }));
    const big = assembleContext(base({ memories: mem(10_000) }));
    expect(big.assembledTokens).toBe(small.assembledTokens);
  });

  it("keeps the most recent dialogue, in chronological order, only for conversations", () => {
    const dialogue = Array.from({ length: 2_000 }, (_, i) => ({
      seq: i + 1,
      role: "user" as const,
      text: `message ${i + 1} ${huge(3)}`,
    }));
    const p = assembleContext(base({ sessionKind: "conversation", dialogue }));
    const text = p.sections.find((s) => s.name === "recentDialogue")!.text;
    expect(text).toContain("message 2000 ");
    expect(text).not.toContain("message 1 ");
    expect(text.indexOf("message 1999 ")).toBeLessThan(text.indexOf("message 2000 "));
    expect(assembleContext(base({ dialogue })).sections.find((s) => s.name === "recentDialogue")!.text).toBe(
      "",
    );
  });

  it("references large inputs instead of inlining them", () => {
    const p = assembleContext(base());
    expect(p.suffix).toContain(`sha256 ${"a".repeat(64)}`);
    expect(p.suffix).toContain("52000000 bytes");
  });
});

describe("INV-17: stable-first deterministic prefixes (§7.6)", () => {
  it("fixed inputs yield identical prefixes, independent of input order", () => {
    const a = assembleContext(base());
    const b = assembleContext(
      base({
        toolSchemas: [...base().toolSchemas].reverse(),
        identity: { ...base().identity, responsibilities: [...base().identity.responsibilities].reverse() },
      }),
    );
    expect(b.prefix).toBe(a.prefix);
    expect(b.fingerprint).toEqual(a.fingerprint);
  });

  it("changing task inputs, date, memories and dialogue does not rewrite the stable sections", () => {
    const a = assembleContext(base());
    const b = assembleContext(
      base({
        now: "2026-11-18 07:30 Europe/Paris",
        task: { objective: "Tomorrow's report", state: "ready", inputs: [] },
        memories: [{ id: "mem_000009", statement: "New fact", epistemic: "observed", source: "x" }],
      }),
    );
    expect(b.prefix).toBe(a.prefix);
    expect(b.fingerprint.prefixHash).toBe(a.fingerprint.prefixHash);
    expect(b.suffix).not.toBe(a.suffix);
    expect(a.prefix).not.toContain("2026-11-17");
  });

  it("a tool-schema or instructions change produces a new prefix version", () => {
    const a = assembleContext(base());
    const tools = assembleContext(
      base({
        toolSchemas: [...base().toolSchemas, { name: "files.write", description: "w", inputSchema: {} }],
      }),
    );
    expect(tools.fingerprint.toolSchemaHash).not.toBe(a.fingerprint.toolSchemaHash);
    expect(tools.fingerprint.prefixHash).not.toBe(a.fingerprint.prefixHash);
    const instr = assembleContext(base({ instructions: { version: "2", text: base().instructions.text } }));
    expect(instr.fingerprint.instructionsHash).not.toBe(a.fingerprint.instructionsHash);
  });

  it("the token estimator is pluggable", () => {
    const words = { estimate: (t: string) => t.split(/\s+/).filter(Boolean).length };
    const p = assembleContext(base(), DEFAULT_CONTEXT_BUDGETS, words);
    expect(p.assembledTokens).toBeLessThan(
      assembleContext(base(), DEFAULT_CONTEXT_BUDGETS, approxTokenEstimator).assembledTokens,
    );
  });
});
