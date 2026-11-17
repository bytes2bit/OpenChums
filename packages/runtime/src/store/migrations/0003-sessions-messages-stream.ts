import type { Migration } from "../migrate.ts";

export const m0003: Migration = {
  version: 3,
  name: "sessions, messages, per-chum sequences, client event stream",
  sql: `
CREATE TABLE sessions (
  id TEXT PRIMARY KEY,
  chum_id TEXT NOT NULL REFERENCES chums(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,
  task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
  state TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;
CREATE INDEX sessions_chum ON sessions(chum_id, state);
CREATE INDEX sessions_task ON sessions(task_id);

CREATE TABLE foreground_sessions (
  chum_id TEXT PRIMARY KEY REFERENCES chums(id) ON DELETE CASCADE,
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE
) STRICT;

-- Per-Chum counters. Incremented inside the inserting transaction, so a rollback leaves no gap.
CREATE TABLE chum_sequences (
  chum_id TEXT PRIMARY KEY REFERENCES chums(id) ON DELETE CASCADE,
  message_seq INTEGER NOT NULL DEFAULT 0,
  stream_seq INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE TABLE messages (
  id TEXT PRIMARY KEY,
  chum_id TEXT NOT NULL REFERENCES chums(id) ON DELETE CASCADE,
  seq INTEGER NOT NULL,
  session_id TEXT NOT NULL REFERENCES sessions(id),
  created_at INTEGER NOT NULL,
  data TEXT NOT NULL,
  UNIQUE (chum_id, seq)
) STRICT;
CREATE INDEX messages_session ON messages(session_id);

CREATE TABLE stream_events (
  chum_id TEXT NOT NULL REFERENCES chums(id) ON DELETE CASCADE,
  seq INTEGER NOT NULL,
  at INTEGER NOT NULL,
  kind TEXT NOT NULL,
  data TEXT NOT NULL,
  PRIMARY KEY (chum_id, seq)
) STRICT;
`,
};
