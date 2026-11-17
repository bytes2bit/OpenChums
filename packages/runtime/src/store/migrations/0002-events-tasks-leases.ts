import type { Migration } from "../migrate.ts";

export const m0002: Migration = {
  version: 2,
  name: "events, tasks, leases",
  sql: `
CREATE TABLE events (
  id TEXT PRIMARY KEY,
  source TEXT NOT NULL,
  external_id TEXT NOT NULL,
  type TEXT NOT NULL,
  received_at INTEGER NOT NULL,
  data TEXT NOT NULL,
  UNIQUE (source, external_id)
) STRICT;

CREATE TABLE tasks (
  id TEXT PRIMARY KEY,
  chum_id TEXT NOT NULL REFERENCES chums(id) ON DELETE CASCADE,
  idempotency_key TEXT NOT NULL UNIQUE,
  state TEXT NOT NULL,
  owner_session_id TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;
CREATE INDEX tasks_state ON tasks(state, chum_id);

CREATE TABLE leases (
  name TEXT PRIMARY KEY,
  lease_id TEXT NOT NULL UNIQUE,
  holder_task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  acquired_at INTEGER NOT NULL,
  heartbeat_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  CHECK (expires_at > heartbeat_at AND heartbeat_at >= acquired_at)
) STRICT;
CREATE INDEX leases_holder ON leases(holder_task_id);
`,
};
