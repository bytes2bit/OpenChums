/**
 * Forward-only migration runner. Each migration runs in its own transaction and is recorded in
 * `schema_migrations`. Migrations are append-only: never edit one that has shipped; add a new one.
 */
import type { Clock } from "@openchums/protocol";
import type { Database } from "./db.ts";

export interface Migration {
  readonly version: number;
  readonly name: string;
  readonly sql: string;
}

export function appliedVersions(db: Database): number[] {
  db.raw.exec(
    "CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at INTEGER NOT NULL) STRICT",
  );
  return (
    db.raw.prepare("SELECT version FROM schema_migrations ORDER BY version").all() as { version: number }[]
  ).map((r) => r.version);
}

export function migrate(db: Database, migrations: readonly Migration[], clock: Clock): number[] {
  const sorted = [...migrations].sort((a, b) => a.version - b.version);
  for (let i = 1; i < sorted.length; i++) {
    if (sorted[i]!.version === sorted[i - 1]!.version)
      throw new Error(`duplicate migration version ${sorted[i]!.version}`);
  }
  const applied = new Set(appliedVersions(db));
  const known = new Set(sorted.map((m) => m.version));
  for (const v of applied) {
    if (!known.has(v)) throw new Error(`database has migration ${v}, unknown to this runtime (downgrade?)`);
  }
  const ran: number[] = [];
  for (const m of sorted) {
    if (applied.has(m.version)) continue;
    db.transaction(() => {
      db.raw.exec(m.sql);
      db.raw
        .prepare("INSERT INTO schema_migrations (version, name, applied_at) VALUES (?, ?, ?)")
        .run(m.version, m.name, clock.now());
    });
    ran.push(m.version);
  }
  return ran;
}
