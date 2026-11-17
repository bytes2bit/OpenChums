import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import { renderEntityDocs } from "../lib/schema-docs.ts";

const gen = join(import.meta.dirname, "..", "gen.ts");
const dir = mkdtempSync(join(tmpdir(), "openchums-gen-"));
afterAll(() => rmSync(dir, { recursive: true, force: true }));
const run = (...args: string[]) =>
  spawnSync(process.execPath, [gen, ...args, "--root", dir], { encoding: "utf8" });

describe("generated schema docs (S-012)", () => {
  it("renders deterministically and covers every entity", () => {
    const a = renderEntityDocs();
    expect(renderEntityDocs()).toEqual(a);
    expect(a.markdown).toContain("## UsageRecord");
    expect(JSON.parse(a.json).entities.Task.properties.state.enum).toContain("waiting_approval");
  });

  it("gen:check fails on missing or stale output and passes after regeneration", () => {
    expect(run("--check").status).toBe(1);
    expect(run().status).toBe(0);
    expect(run("--check").status).toBe(0);
    const md = join(dir, "docs/generated/entities.md");
    writeFileSync(md, `${readFileSync(md, "utf8")}\nhand edit\n`);
    const stale = run("--check");
    expect(stale.status).toBe(1);
    expect(stale.stderr).toContain("docs/generated/entities.md");
  });
});
