import type { Migration } from "../migrate.ts";

export const m0001: Migration = {
  version: 1,
  name: "chums, responsibilities, triggers",
  sql: `
CREATE TABLE chums (
  id TEXT PRIMARY KEY,
  created_at INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;

CREATE TABLE responsibilities (
  id TEXT PRIMARY KEY,
  chum_id TEXT NOT NULL REFERENCES chums(id) ON DELETE CASCADE,
  data TEXT NOT NULL
) STRICT;
CREATE INDEX responsibilities_chum ON responsibilities(chum_id);

CREATE TABLE triggers (
  id TEXT PRIMARY KEY,
  chum_id TEXT NOT NULL REFERENCES chums(id) ON DELETE CASCADE,
  enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
  evaluated_until INTEGER,
  data TEXT NOT NULL
) STRICT;
CREATE INDEX triggers_chum ON triggers(chum_id);
`,
};
