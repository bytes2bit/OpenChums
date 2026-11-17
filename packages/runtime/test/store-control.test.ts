import { join } from "node:path";
import { payloadHash } from "@openchums/core";
import { type Action, type ChumId, epochMs, type Grant, Task } from "@openchums/protocol";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  actionRepository,
  alertRepository,
  auditLog,
  chumRepository,
  connectorRepository,
  type Database,
  grantRepository,
  MIGRATIONS,
  migrate,
  openDatabase,
  taskRepository,
} from "../src/index.ts";
import { fixedClock, tempDir } from "./helpers.ts";

let db: Database;
let cleanup: () => void;
const T0 = epochMs(1_763_337_600_000);
const A = "chum_00000a" as ChumId;
const content = { tool: "mail.send", destination: "boss@example.test", payload: { body: "hi" } };

beforeEach(() => {
  const t = tempDir();
  cleanup = t.cleanup;
  db = openDatabase(join(t.path, "openchums.db"));
  migrate(db, MIGRATIONS, fixedClock());
  chumRepository(db).insert({
    id: A,
    name: "A",
    timezone: "UTC" as never,
    locale: "en",
    paused: false,
    createdAt: T0,
  });
  taskRepository(db).insertIfNew(
    Task.parse({
      id: "task_000001",
      chumId: A,
      idempotencyKey: "k",
      title: "t",
      state: "running",
      leases: [],
      budget: {},
      routePolicy: {},
      createdAt: T0,
      updatedAt: T0,
    }),
  );
});
afterEach(() => {
  db.close();
  cleanup();
});

const action = (over: Partial<Action> = {}): Action =>
  ({
    id: "act_000001",
    chumId: A,
    taskId: "task_000001",
    sessionId: "ses_000001",
    tool: content.tool,
    effectClass: "external.irreversible",
    destination: content.destination,
    payloadHash: payloadHash(content),
    idempotencyKey: "openchums-act_000001",
    state: "proposed",
    tainted: false,
    createdAt: T0,
    updatedAt: T0,
    ...over,
  }) as Action;
const grant = (over: Partial<Grant> = {}): Grant =>
  ({
    id: "grant_000001",
    chumId: A,
    tool: "mail.send",
    constraints: { destinations: ["boss@example.test"] },
    effectCeiling: "external.irreversible",
    expiresAt: epochMs(T0 + 1000),
    dailyLimit: 3,
    allowTainted: false,
    createdByClientId: "client_000001",
    createdAt: T0,
    ...over,
  }) as Grant;

describe("actions, grants, alerts, connectors (S-036)", () => {
  it("actions round-trip; content identity is immutable; executions under a grant are counted", () => {
    const actions = actionRepository(db);
    actions.insert(action());
    actions.update(
      action({ state: "approved", grantId: "grant_000001" as Grant["id"], updatedAt: epochMs(T0 + 1) }),
    );
    expect(actions.countExecutedUnderGrant("grant_000001" as Grant["id"], T0)).toBe(0);
    actions.update(
      action({ state: "executing", grantId: "grant_000001" as Grant["id"], updatedAt: epochMs(T0 + 2) }),
    );
    actions.update(
      action({ state: "succeeded", grantId: "grant_000001" as Grant["id"], updatedAt: epochMs(T0 + 3) }),
    );
    expect(actions.countExecutedUnderGrant("grant_000001" as Grant["id"], T0)).toBe(1);
    expect(actions.countExecutedUnderGrant("grant_000001" as Grant["id"], epochMs(T0 + 3))).toBe(0);
    expect(actions.listByState(["succeeded"])).toHaveLength(1);
    expect(() =>
      actions.update(action({ payloadHash: payloadHash({ ...content, payload: { body: "changed" } }) })),
    ).toThrow(/immutable/);
    expect(() => actions.insert(action({ id: "act_000002" as Action["id"] }))).toThrow(/UNIQUE/);
  });

  it("only active grants are listed", () => {
    const grants = grantRepository(db);
    grants.insert(grant());
    grants.insert(grant({ id: "grant_000002" as Grant["id"], expiresAt: T0 }));
    grants.insert(grant({ id: "grant_000003" as Grant["id"] }));
    grants.update(grant({ id: "grant_000003" as Grant["id"], revokedAt: T0 }));
    expect(grants.listActive(A, T0).map((g) => g.id)).toEqual(["grant_000001"]);
  });

  it("alerts and connector installs round-trip", () => {
    const alerts = alertRepository(db);
    alerts.insert({
      id: "alert_000001",
      chumId: A,
      kind: "finding",
      state: "unread",
      title: "Twelve reports arrived",
      body: "",
      createdAt: T0,
    } as never);
    alerts.update({ ...alerts.get("alert_000001" as never)!, state: "seen" });
    expect(alerts.listByChum(A, ["unread"])).toEqual([]);
    expect(alerts.listByChum(A)).toHaveLength(1);
    const connectors = connectorRepository(db);
    const install = {
      id: "conn_000001",
      connector: "files",
      version: "0.1.0",
      packageHash: "a".repeat(64),
      trustTier: "builtin",
      state: "installed",
      enabledTools: [],
      accountRefs: [],
      installedAt: T0,
    } as never;
    connectors.insert(install);
    expect(connectors.list()).toHaveLength(1);
    expect(() => connectors.insert({ ...(install as object), id: "conn_000002" } as never)).toThrow(/UNIQUE/);
  });
});

describe("audit log is append-only (§5)", () => {
  it("the repository offers no update or delete, and the database refuses both", () => {
    const audit = auditLog(db);
    audit.append({
      id: "audit_000001" as never,
      at: T0,
      actor: { kind: "client", id: "client_000001" },
      what: "grant.create",
      refs: { grantId: "grant_000001" },
      hashes: [],
    });
    expect(Object.keys(audit).sort()).toEqual(["append", "list"]);
    expect(() => db.raw.prepare("UPDATE audit_log SET what = 'x'").run()).toThrow(/append-only/);
    expect(() => db.raw.prepare("DELETE FROM audit_log").run()).toThrow(/append-only/);
    expect(audit.list({ what: "grant.create" })).toHaveLength(1);
  });

  it("audit entries cannot carry payload content", () => {
    const audit = auditLog(db);
    expect(() =>
      audit.append({
        id: "audit_000002",
        at: T0,
        actor: { kind: "runtime" },
        what: "action.execute",
        refs: {},
        hashes: [],
        payload: { body: "secret" },
      } as never),
    ).toThrow();
  });
});
