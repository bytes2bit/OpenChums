import type { Migration } from "../migrate.ts";

export const m0007: Migration = {
  version: 7,
  name: "model routes, prefix versions, continuations, usage",
  sql: `
CREATE TABLE model_routes (
  id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL,
  task_id TEXT,
  created_at INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;
CREATE INDEX model_routes_session ON model_routes(session_id, created_at);
CREATE INDEX model_routes_task ON model_routes(task_id, created_at);

CREATE TABLE prefix_versions (
  id TEXT PRIMARY KEY,
  chum_id TEXT NOT NULL REFERENCES chums(id) ON DELETE CASCADE,
  fingerprint TEXT NOT NULL,
  data TEXT NOT NULL,
  UNIQUE (chum_id, fingerprint)
) STRICT;
CREATE TRIGGER prefix_versions_immutable BEFORE UPDATE ON prefix_versions BEGIN SELECT RAISE(ABORT, 'prefix versions are immutable'); END;

CREATE TABLE continuations (
  session_id TEXT NOT NULL,
  family TEXT NOT NULL,
  data TEXT NOT NULL,
  PRIMARY KEY (session_id, family)
) STRICT;

CREATE TABLE usage_records (
  turn_id TEXT PRIMARY KEY,
  chum_id TEXT NOT NULL REFERENCES chums(id) ON DELETE CASCADE,
  session_id TEXT NOT NULL,
  task_id TEXT,
  category TEXT NOT NULL,
  recorded_at INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;
CREATE INDEX usage_chum ON usage_records(chum_id, recorded_at);
CREATE INDEX usage_task ON usage_records(task_id);
`,
};
