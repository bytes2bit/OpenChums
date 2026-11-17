import { join } from "node:path";
import { type Chum, type ChumId, type Responsibility, Trigger } from "@openchums/protocol";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  chumRepository,
  type Database,
  MIGRATIONS,
  migrate,
  openDatabase,
  responsibilityRepository,
  triggerRepository,
} from "../src/index.ts";
import { fixedClock, tempDir } from "./helpers.ts";

let db: Database;
let cleanup: () => void;
beforeEach(() => {
  const t = tempDir();
  cleanup = t.cleanup;
  db = openDatabase(join(t.path, "openchums.db"));
  migrate(db, MIGRATIONS, fixedClock());
});
afterEach(() => {
  db.close();
  cleanup();
});

const chum: Chum = {
  id: "chum_000001" as ChumId,
  name: "Ledger",
  timezone: "Europe/Paris" as Chum["timezone"],
  locale: "fr-FR",
  paused: false,
  appearance: { palette: "sea", mascot: { pose: "wave" } },
  createdAt: 1_763_337_600_000 as Chum["createdAt"],
};

describe("repositories: Chum, Responsibility, Trigger (S-031)", () => {
  it("round-trips a Chum, including opaque appearance data", () => {
    const repo = chumRepository(db);
    repo.insert(chum);
    expect(repo.get(chum.id)).toEqual(chum);
    repo.update({ ...chum, paused: true });
    expect(repo.get(chum.id)?.paused).toBe(true);
    expect(repo.list()).toHaveLength(1);
    expect(repo.get("chum_000404" as ChumId)).toBeUndefined();
  });

  it("rejects invalid entities before writing and duplicate ids at the database", () => {
    const repo = chumRepository(db);
    expect(() => repo.insert({ ...chum, timezone: "Nowhere/Land" as Chum["timezone"] })).toThrow();
    repo.insert(chum);
    expect(() => repo.insert(chum)).toThrow(/UNIQUE|PRIMARY KEY/);
  });

  it("round-trips responsibilities and triggers and enforces the Chum foreign key", () => {
    chumRepository(db).insert(chum);
    const resp: Responsibility = {
      id: "resp_000001" as Responsibility["id"],
      chumId: chum.id,
      title: "Daily report",
      description: "Prepare the quantity report.",
      triggerIds: ["trg_000001" as Trigger["id"]],
      skillNames: ["quantity-report"],
    };
    responsibilityRepository(db).insert(resp);
    expect(responsibilityRepository(db).listByChum(chum.id)).toEqual([resp]);

    const trig = Trigger.parse({
      id: "trg_000001",
      chumId: chum.id,
      title: "Weekdays 07:30",
      spec: { kind: "schedule", cron: "30 7 * * 1-5" },
    });
    const triggers = triggerRepository(db);
    triggers.insert(trig);
    expect(triggers.get(trig.id)).toEqual(trig);
    expect(triggers.listEnabled()).toEqual([trig]);
    triggers.update({ ...trig, enabled: false });
    expect(triggers.listEnabled()).toEqual([]);
    expect(triggers.getEvaluatedUntil(trig.id)).toBeUndefined();
    triggers.setEvaluatedUntil(trig.id, 123 as never);
    expect(triggers.getEvaluatedUntil(trig.id)).toBe(123);

    expect(() =>
      triggers.insert({ ...trig, id: "trg_000002" as Trigger["id"], chumId: "chum_000404" as ChumId }),
    ).toThrow(/FOREIGN KEY/);
  });

  it("detects a corrupted row on read", () => {
    chumRepository(db).insert(chum);
    db.raw
      .prepare("UPDATE chums SET data = ? WHERE id = ?")
      .run(JSON.stringify({ ...chum, locale: 42 }), chum.id);
    expect(() => chumRepository(db).get(chum.id)).toThrow(/fails validation/);
  });
});
