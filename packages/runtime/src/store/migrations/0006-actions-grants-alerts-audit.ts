import type { Migration } from "../migrate.ts";

export const m0006: Migration = {
  version: 6,
  name: "actions, grants, alerts, connector installs, audit log",
  sql: `
CREATE TABLE actions (
  id TEXT PRIMARY KEY,
  chum_id TEXT NOT NULL REFERENCES chums(id) ON DELETE CASCADE,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  session_id TEXT NOT NULL,
  state TEXT NOT NULL,
  grant_id TEXT,
  idempotency_key TEXT NOT NULL UNIQUE,
  -- First time the action entered 'executing'; used for grant daily limits.
  executed_at INTEGER,
  updated_at INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;
CREATE INDEX actions_state ON actions(state, chum_id);
CREATE INDEX actions_grant ON actions(grant_id, executed_at);

CREATE TABLE grants (
  id TEXT PRIMARY KEY,
  chum_id TEXT NOT NULL REFERENCES chums(id) ON DELETE CASCADE,
  tool TEXT NOT NULL,
  expires_at INTEGER NOT NULL,
  revoked_at INTEGER,
  data TEXT NOT NULL
) STRICT;
CREATE INDEX grants_chum ON grants(chum_id, tool);

CREATE TABLE alerts (
  id TEXT PRIMARY KEY,
  chum_id TEXT NOT NULL REFERENCES chums(id) ON DELETE CASCADE,
  state TEXT NOT NULL,
  action_id TEXT,
  created_at INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;
CREATE INDEX alerts_chum ON alerts(chum_id, state);

CREATE TABLE connector_installs (
  id TEXT PRIMARY KEY,
  connector TEXT NOT NULL UNIQUE,
  state TEXT NOT NULL,
  data TEXT NOT NULL
) STRICT;

-- Append-only: refs and hashes only, never payload content (§5).
CREATE TABLE audit_log (
  id TEXT PRIMARY KEY,
  at INTEGER NOT NULL,
  what TEXT NOT NULL,
  data TEXT NOT NULL
) STRICT;
CREATE INDEX audit_at ON audit_log(at);
CREATE TRIGGER audit_log_no_update BEFORE UPDATE ON audit_log BEGIN SELECT RAISE(ABORT, 'audit log is append-only'); END;
CREATE TRIGGER audit_log_no_delete BEFORE DELETE ON audit_log BEGIN SELECT RAISE(ABORT, 'audit log is append-only'); END;
`,
};
