import { existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { appliedVersions, homeLayout, initHome, journalMode, migrate, openDatabase } from "../src/index.ts";
import { fixedClock, tempDir } from "./helpers.ts";

let cleanup: () => void = () => {};
afterEach(() => cleanup());

const migrations = [
  { version: 1, name: "a", sql: "CREATE TABLE a (id INTEGER PRIMARY KEY) STRICT" },
  {
    version: 2,
    name: "b",
    sql: "CREATE TABLE b (id INTEGER PRIMARY KEY, a_id INTEGER REFERENCES a(id)) STRICT",
  },
];

describe("store: home, connection, migrations (S-030)", () => {
  it("creates and migrates a fresh home in a temp directory", () => {
    const t = tempDir();
    cleanup = t.cleanup;
    const home = initHome(join(t.path, "home"));
    for (const p of [home.config, home.engineState, home.connectors, home.chums, home.secrets])
      expect(existsSync(p)).toBe(true);
    expect(statSync(home.root).mode & 0o777).toBe(0o700);
    const db = openDatabase(home.database);
    expect(journalMode(db)).toBe("wal");
    expect(migrate(db, migrations, fixedClock())).toEqual([1, 2]);
    expect(migrate(db, migrations, fixedClock())).toEqual([]);
    expect(appliedVersions(db)).toEqual([1, 2]);
    db.close();
  });

  it("never overwrites an existing config", () => {
    const t = tempDir();
    cleanup = t.cleanup;
    const root = join(t.path, "home");
    initHome(root);
    writeFileSync(homeLayout(root).config, "# mine\n");
    initHome(root);
    expect(readFileSync(homeLayout(root).config, "utf8")).toBe("# mine\n");
  });

  it("a failing migration rolls back and is not recorded", () => {
    const t = tempDir();
    cleanup = t.cleanup;
    const db = openDatabase(join(t.path, "x.db"));
    const bad = [
      ...migrations,
      {
        version: 3,
        name: "bad",
        sql: "CREATE TABLE c (id INTEGER PRIMARY KEY); INSERT INTO nope VALUES (1);",
      },
    ];
    expect(() => migrate(db, bad, fixedClock())).toThrow();
    expect(appliedVersions(db)).toEqual([1, 2]);
    expect(db.raw.prepare("SELECT name FROM sqlite_master WHERE name = 'c'").get()).toBeUndefined();
    db.close();
  });

  it("refuses a database that has migrations this runtime does not know", () => {
    const t = tempDir();
    cleanup = t.cleanup;
    const db = openDatabase(join(t.path, "x.db"));
    migrate(db, migrations, fixedClock());
    expect(() => migrate(db, migrations.slice(0, 1), fixedClock())).toThrow(/unknown to this runtime/);
    db.close();
  });

  it("transactions roll back on error and nest", () => {
    const t = tempDir();
    cleanup = t.cleanup;
    const db = openDatabase(join(t.path, "x.db"));
    migrate(db, migrations, fixedClock());
    expect(() =>
      db.transaction(() => {
        db.raw.prepare("INSERT INTO a (id) VALUES (1)").run();
        db.transaction(() => db.raw.prepare("INSERT INTO a (id) VALUES (2)").run());
        throw new Error("boom");
      }),
    ).toThrow("boom");
    expect(db.raw.prepare("SELECT count(*) AS n FROM a").get()).toEqual({ n: 0 });
    db.close();
  });
});
