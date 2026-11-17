/**
 * SQLite connection (D-09, ADR-0010): `node:sqlite`, WAL journal, foreign keys on, synchronous NORMAL.
 * One connection per process; the daemon is the only writer (one authoritative host, D-08).
 */
import { DatabaseSync } from "node:sqlite";
import type { Transactor } from "@openchums/core";

export interface Database extends Transactor {
  readonly raw: DatabaseSync;
  readonly path: string;
  close(): void;
}

export function openDatabase(path: string): Database {
  const raw = new DatabaseSync(path, { enableForeignKeyConstraints: true });
  raw.exec("PRAGMA journal_mode = WAL");
  raw.exec("PRAGMA synchronous = NORMAL");
  raw.exec("PRAGMA busy_timeout = 5000");
  raw.exec("PRAGMA foreign_keys = ON");
  let depth = 0;
  return {
    raw,
    path,
    transaction<T>(fn: () => T): T {
      if (depth > 0) {
        depth++;
        try {
          return fn();
        } finally {
          depth--;
        }
      }
      raw.exec("BEGIN IMMEDIATE");
      depth = 1;
      try {
        const out = fn();
        raw.exec("COMMIT");
        return out;
      } catch (e) {
        raw.exec("ROLLBACK");
        throw e;
      } finally {
        depth = 0;
      }
    },
    close: () => raw.close(),
  };
}

export function journalMode(db: Database): string {
  return String((db.raw.prepare("PRAGMA journal_mode").get() as { journal_mode: string }).journal_mode);
}
