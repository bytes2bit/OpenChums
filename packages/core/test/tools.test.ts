import type { ToolName } from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import {
  assembleContext,
  diffSurface,
  nextSurface,
  permittedTools,
  pinSurface,
  type ToolDescriptor,
  visibleTools,
} from "../src/index.ts";

const tool = (name: string, over: Partial<ToolDescriptor> = {}): ToolDescriptor => ({
  name: name as ToolName,
  description: `${name} tool`,
  inputSchema: { type: "object", properties: {} },
  effect: "read",
  ...over,
});

const enabled = [
  tool("mail.send", { effect: "external.irreversible" }),
  tool("chum.memory.search"),
  tool("files.read"),
  tool("files.write", { effect: "external.reversible" }),
  tool("chum.task.update", { effect: "internal" }),
];

describe("permitted tools (§4.4)", () => {
  it("is sorted by name regardless of input order", () => {
    const a = permittedTools({ enabled, denyRules: [] }).map((t) => t.name);
    const b = permittedTools({ enabled: [...enabled].reverse(), denyRules: [] }).map((t) => t.name);
    expect(a).toEqual(["chum.memory.search", "chum.task.update", "files.read", "files.write", "mail.send"]);
    expect(b).toEqual(a);
  });

  it("a skill narrows connector tools but never adds one the Chum lacks", () => {
    const names = permittedTools({
      enabled,
      skillNeeds: ["files.read", "sap.export"] as ToolName[],
      denyRules: [],
    }).map((t) => t.name);
    expect(names).toEqual(["chum.memory.search", "chum.task.update", "files.read"]);
  });

  it("deny rules remove tools, using the declared effect (unmanifested = irreversible)", () => {
    const names = permittedTools({
      enabled: [...enabled, tool("web.fetch", { effect: undefined })],
      denyRules: [{ tool: "files.*", minEffect: "external.reversible" }, { tool: "mail.send" }],
    }).map((t) => t.name);
    expect(names).toEqual(["chum.memory.search", "chum.task.update", "files.read", "web.fetch"]);
    expect(
      permittedTools({
        enabled: [tool("web.fetch", { effect: undefined })],
        denyRules: [{ tool: "web.*", minEffect: "external.irreversible" }],
      }),
    ).toEqual([]);
  });

  it("rejects two different tools under one name", () => {
    expect(() =>
      permittedTools({
        enabled: [tool("files.read"), tool("files.read", { description: "x" })],
        denyRules: [],
      }),
    ).toThrow(/two different tools/);
  });
});

describe("pinned capability versions (§7.6 item 5)", () => {
  const base = permittedTools({ enabled, denyRules: [] });

  it("the schema hash matches the context fingerprint for the same tools", () => {
    const s = pinSurface(base);
    const packet = assembleContext({
      sessionKind: "task",
      instructions: { version: "1", text: "x" },
      toolSchemas: s.tools.map(({ name, description, inputSchema }) => ({ name, description, inputSchema })),
      identity: { chumName: "Ada", profile: "", preferences: [], responsibilities: [] },
      policy: { allowed: [], requiresApproval: [] },
      skills: [],
      skillPins: [],
      now: "2026-11-17",
      memories: [],
      dialogue: [],
    });
    expect(packet.fingerprint.toolSchemaHash).toBe(s.schemaHash);
  });

  it("a revoked tool disappears at once; the version does not change", () => {
    const s = pinSurface(base);
    const now = base.filter((t) => t.name !== "files.write");
    expect(visibleTools(s, now).map((t) => t.name)).not.toContain("files.write");
    expect(s.version).toBe(1);
  });

  it("a changed tool counts as removed until a new version pins it", () => {
    const s = pinSurface(base);
    const now = base.map((t) => (t.name === "files.read" ? { ...t, description: "changed" } : t));
    expect(visibleTools(s, now).map((t) => t.name)).not.toContain("files.read");
    expect(diffSurface(s, now)).toEqual({ added: ["files.read"], removed: ["files.read"] });
  });

  it("a new tool is invisible until a version update pins it", () => {
    const s = pinSurface(base);
    const now = [...base, tool("calendar.list")];
    expect(visibleTools(s, now).map((t) => t.name)).not.toContain("calendar.list");
    const s2 = nextSurface(s, now);
    expect(s2.version).toBe(2);
    expect(s2.schemaHash).not.toBe(s.schemaHash);
    expect(visibleTools(s2, now).map((t) => t.name)).toContain("calendar.list");
  });

  it("an unchanged tool set keeps its version and hash", () => {
    const s = pinSurface(base);
    expect(nextSurface(s, [...base].reverse())).toBe(s);
    expect(() => pinSurface(base, 0)).toThrow();
  });
});
