import { join } from "node:path";
import { type MemoryProposal, planMemoryWrite } from "@openchums/core";
import { type ChumId, epochMs, type MemoryId } from "@openchums/protocol";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  chumRepository,
  type Database,
  ftsQuery,
  MIGRATIONS,
  memoryRepository,
  migrate,
  openDatabase,
} from "../src/index.ts";
import { fixedClock, tempDir } from "./helpers.ts";

let db: Database;
let cleanup: () => void;
const T0 = epochMs(1_763_337_600_000);
const A = "chum_00000a" as ChumId;
const B = "chum_00000b" as ChumId;
const clean = { tainted: false, userMessageIds: new Set<string>() };
let n = 0;
const id = () => `mem_${String(++n).padStart(6, "0")}` as MemoryId;
const proposal = (subjectKey: string, statement: string): MemoryProposal => ({
  kind: "fact",
  subjectKey,
  statement,
  epistemic: "observed",
  provenance: [{ kind: "artifact", ref: "a".repeat(64) }],
  scope: "chum",
});

beforeEach(() => {
  const t = tempDir();
  cleanup = t.cleanup;
  db = openDatabase(join(t.path, "openchums.db"));
  migrate(db, MIGRATIONS, fixedClock());
  for (const c of [A, B])
    chumRepository(db).insert({
      id: c,
      name: c,
      timezone: "UTC" as never,
      locale: "en",
      paused: false,
      createdAt: T0,
    });
});
afterEach(() => {
  db.close();
  cleanup();
});

function remember(chum: ChumId, key: string, statement: string, at = T0) {
  const repo = memoryRepository(db);
  const w = planMemoryWrite(chum, repo.activeFor(chum, key), proposal(key, statement), clean, id(), at);
  repo.apply(w);
  return w;
}

describe("memory store (S-034)", () => {
  it("supersession keeps history and exactly one active record", () => {
    remember(A, "report.daily.input_folder", "Inputs arrive in ~/Inbox/Reports.");
    remember(A, "report.daily.input_folder", "Inputs arrive in ~/Inbox/Quantities.", epochMs(T0 + 1));
    const repo = memoryRepository(db);
    expect(repo.activeFor(A, "report.daily.input_folder")?.statement).toBe(
      "Inputs arrive in ~/Inbox/Quantities.",
    );
    const history = repo.history(A, "report.daily.input_folder");
    expect(history.map((m) => m.supersededBy !== undefined)).toEqual([false, true]);
  });

  it("the database refuses a second active record for the same subject", () => {
    remember(A, "report.daily.count", "Twelve reports.");
    const repo = memoryRepository(db);
    const bypass = planMemoryWrite(
      A,
      undefined,
      proposal("report.daily.count", "Thirteen reports."),
      clean,
      id(),
      T0,
    );
    expect(() => repo.apply(bypass)).toThrow(/UNIQUE/);
    expect(repo.history(A, "report.daily.count")).toHaveLength(1);
  });

  it("full-text search is deterministic, scoped to the Chum and returns active records only", () => {
    remember(A, "report.daily.input_folder", "Daily report inputs arrive in the Inbox folder.");
    remember(A, "report.weekly.recipient", "The weekly report goes to the warehouse manager.");
    remember(A, "pref.language", "The user prefers replies in French.");
    remember(B, "report.daily.input_folder", "Chum B also has a daily report folder.");
    remember(
      A,
      "report.daily.input_folder",
      "Daily report inputs now arrive in Quantities.",
      epochMs(T0 + 5),
    );
    const repo = memoryRepository(db);
    const first = repo.search(A, "daily report folder", 10);
    expect(first.every((m) => m.chumId === A && m.supersededBy === undefined)).toBe(true);
    expect(first.map((m) => m.subjectKey)).toContain("report.daily.input_folder");
    expect(first.map((m) => m.statement)).not.toContain("Daily report inputs arrive in the Inbox folder.");
    for (let i = 0; i < 5; i++) expect(repo.search(A, "daily report folder", 10)).toEqual(first);
    expect(repo.search(A, "français FRENCH", 10).map((m) => m.subjectKey)).toEqual(["pref.language"]);
  });

  it("queries cannot inject FTS syntax", () => {
    expect(ftsQuery('report" OR chum_id:* NEAR(')).toBe('"report"* OR "or"* OR "chum_id"* OR "near"*');
    expect(ftsQuery("  ")).toBeUndefined();
    expect(memoryRepository(db).search(A, '") OR 1=1 --', 10)).toEqual([]);
  });

  it("marking use feeds ranking; deletion is real", () => {
    remember(A, "a.one", "warehouse stock count");
    remember(A, "a.two", "warehouse stock count");
    const repo = memoryRepository(db);
    const [x, y] = repo.search(A, "warehouse stock", 10);
    repo.markUsed([y!.id], epochMs(T0 + 100));
    expect(repo.search(A, "warehouse stock", 10).map((m) => m.id)).toEqual([y!.id, x!.id]);
    repo.delete(y!.id);
    expect(repo.get(y!.id)).toBeUndefined();
    expect(repo.search(A, "warehouse stock", 10).map((m) => m.id)).toEqual([x!.id]);
    expect(db.raw.prepare("SELECT count(*) AS n FROM memories_fts").get()).toEqual({ n: 1 });
  });
});
