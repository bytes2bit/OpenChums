import type { Migration } from "../migrate.ts";

export const m0004: Migration = {
  version: 4,
  name: "memories with full-text search",
  sql: `
CREATE TABLE memories (
  id TEXT PRIMARY KEY,
  chum_id TEXT NOT NULL REFERENCES chums(id) ON DELETE CASCADE,
  subject_key TEXT NOT NULL,
  superseded_by TEXT,
  epistemic TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  last_used_at INTEGER,
  data TEXT NOT NULL
) STRICT;
-- §8.2: at most one active record per (chum_id, subject_key), enforced by the database.
CREATE UNIQUE INDEX memories_one_active ON memories(chum_id, subject_key) WHERE superseded_by IS NULL;
CREATE INDEX memories_subject ON memories(chum_id, subject_key, created_at);

CREATE VIRTUAL TABLE memories_fts USING fts5(statement, subject_key, tokenize = 'unicode61 remove_diacritics 2');
`,
};
