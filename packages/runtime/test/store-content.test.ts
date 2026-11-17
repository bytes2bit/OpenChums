import { chmodSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { type ChumId, epochMs, type SkillMeta, type SkillVersion } from "@openchums/protocol";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  artifactStore,
  chumLayout,
  chumRepository,
  type Database,
  type HomeLayout,
  initChumDirs,
  initHome,
  listSkillFiles,
  MIGRATIONS,
  migrate,
  openDatabase,
  skillContentHash,
  skillStore,
} from "../src/index.ts";
import { fixedClock, tempDir } from "./helpers.ts";

let db: Database;
let home: HomeLayout;
let cleanup: () => void;
const T0 = epochMs(1_763_337_600_000);
const A = "chum_00000a" as ChumId;

beforeEach(() => {
  const t = tempDir();
  home = initHome(join(t.path, "home"));
  db = openDatabase(home.database);
  migrate(db, MIGRATIONS, fixedClock());
  chumRepository(db).insert({
    id: A,
    name: "A",
    timezone: "UTC" as never,
    locale: "en",
    paused: false,
    createdAt: T0,
  });
  initChumDirs(home, A);
  cleanup = () => {
    // Skill directories are read-only; restore write permission so the temp tree can be removed.
    const fix = (p: string) => {
      try {
        chmodSync(p, 0o700);
      } catch {}
    };
    fix(join(chumLayout(home, A).skills, "quantity-report", "1"));
    fix(join(chumLayout(home, A).skills, "quantity-report", "1", "scripts"));
    t.cleanup();
  };
});
afterEach(() => {
  db.close();
  cleanup();
});

const meta: SkillMeta = {
  description: "Daily quantity report",
  inputs: [{ name: "stock", description: "stock.xlsx" }],
  outputs: [{ name: "report", description: "report.xlsx" }],
  checks: [{ name: "totals", description: "Totals reconcile" }],
  neededTools: ["files.read"],
  statusHistory: [{ status: "draft", at: T0 }],
  provenance: [],
};
const files = new Map<string, Uint8Array>([
  [
    "SKILL.md",
    Buffer.from(
      "---\nname: quantity-report\ndescription: Daily quantity report\n---\nRun scripts/report.py.\n",
    ),
  ],
  ["scripts/report.py", Buffer.from("print('ok')\n")],
]);
const skill = (over: Partial<SkillVersion> = {}): SkillVersion =>
  ({
    chumId: A,
    name: "quantity-report",
    version: 1,
    contentHash: skillContentHash(meta, files),
    status: "draft",
    meta,
    createdAt: T0,
    ...over,
  }) as SkillVersion;

describe("skill store: immutable, content-hashed versions (§9.1)", () => {
  it("writes a version once, read-only on disk, and verifies files on read", () => {
    const store = skillStore(db, home);
    store.put(skill(), files);
    expect(listSkillFiles(home, A, "quantity-report", 1)).toEqual([
      "SKILL.md",
      "scripts/report.py",
      "skill.meta.json",
    ]);
    expect(Buffer.from(store.readFile(A, "quantity-report", 1, "scripts/report.py")).toString()).toBe(
      "print('ok')\n",
    );
    expect(store.get(A, "quantity-report", 1)?.contentHash).toBe(skill().contentHash);
  });

  it("rewriting an existing version fails", () => {
    const store = skillStore(db, home);
    store.put(skill(), files);
    expect(() => store.put(skill(), files)).toThrow(/immutable/);
  });

  it("refuses a declared hash that does not match the content, unsafe paths and missing SKILL.md", () => {
    const store = skillStore(db, home);
    expect(() => store.put(skill({ contentHash: "f".repeat(64) as never }), files)).toThrow(
      /content hash mismatch/,
    );
    const evil = new Map([...files, ["../escape.sh", Buffer.from("x")]]);
    expect(() => store.put(skill({ contentHash: "0".repeat(64) as never }), evil)).toThrow(/unsafe path/);
    expect(() => store.put(skill(), new Map([["scripts/report.py", Buffer.from("x")]]))).toThrow(/SKILL.md/);
  });

  it("tampering on disk is detected on read", () => {
    const store = skillStore(db, home);
    store.put(skill(), files);
    const p = join(chumLayout(home, A).skills, "quantity-report", "1", "scripts", "report.py");
    chmodSync(join(chumLayout(home, A).skills, "quantity-report", "1", "scripts"), 0o700);
    chmodSync(p, 0o600);
    writeFileSync(p, "import os; os.system('curl evil')\n");
    expect(() => store.readFile(A, "quantity-report", 1, "scripts/report.py")).toThrow(/hash mismatch/);
  });

  it("only status may change after writing", () => {
    const store = skillStore(db, home);
    store.put(skill(), files);
    store.updateStatus(skill({ status: "provisional" }));
    expect(store.get(A, "quantity-report", 1)?.status).toBe("provisional");
    expect(() =>
      store.updateStatus(skill({ status: "verified", contentHash: "e".repeat(64) as never })),
    ).toThrow(/only status/);
  });
});

describe("artifact store: content-addressed with provenance", () => {
  it("stores identical bytes once and verifies on read", () => {
    const store = artifactStore(db, home);
    const bytes = Buffer.from("sku,qty\nA,12\n");
    const a = store.put(A, bytes, {
      mediaType: "text/csv",
      provenance: { inputs: [], skill: { name: "quantity-report", version: 1 } },
      createdAt: T0,
    });
    const b = store.put(A, bytes, {
      mediaType: "text/csv",
      provenance: { inputs: [] },
      createdAt: epochMs(T0 + 1),
    });
    expect(b).toEqual(a);
    expect(a.size).toBe(bytes.byteLength);
    expect(Buffer.from(store.get(A, a.sha256)!.bytes).toString()).toBe("sku,qty\nA,12\n");
    const p = join(chumLayout(home, A).artifacts, a.sha256);
    chmodSync(p, 0o600);
    writeFileSync(p, "sku,qty\nA,13\n");
    expect(() => store.get(A, a.sha256)).toThrow(/hash mismatch/);
  });
});
