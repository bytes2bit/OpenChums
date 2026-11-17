import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import type { ActionId, TaskId } from "@openchums/protocol";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  actionRepository,
  initHome,
  leaseRepository,
  MIGRATIONS,
  migrate,
  openDatabase,
  recoverOnOpen,
} from "../src/index.ts";
import { fixedClock, tempDir } from "./helpers.ts";

let root: string;
let cleanup: () => void;
beforeEach(() => {
  const t = tempDir();
  root = join(t.path, "home");
  cleanup = t.cleanup;
});
afterEach(() => cleanup());

const runtimeEntry = pathToFileURL(join(import.meta.dirname, "..", "src", "index.ts")).href;
const coreEntry = pathToFileURL(join(import.meta.dirname, "..", "..", "core", "src", "index.ts")).href;
const protocolEntry = pathToFileURL(
  join(import.meta.dirname, "..", "..", "protocol", "src", "index.ts"),
).href;

/** A child process that sets up work, starts executing an action, holds leases, and is killed with SIGKILL. */
const CHILD = `
import { initHome, openDatabase, migrate, MIGRATIONS, chumRepository, taskRepository, actionRepository, leaseRepository } from ${JSON.stringify(runtimeEntry)};
import { payloadHash } from ${JSON.stringify(coreEntry)};
import { Task, makeId } from ${JSON.stringify(protocolEntry)};
const home = initHome(process.argv[1]);
const db = openDatabase(home.database);
const clock = { now: () => 1763337600000 };
migrate(db, MIGRATIONS, clock);
chumRepository(db).insert({ id: "chum_000001", name: "A", timezone: "UTC", locale: "en", paused: false, createdAt: 0 });
taskRepository(db).insertIfNew(Task.parse({ id: "task_000001", chumId: "chum_000001", idempotencyKey: "k", title: "send report", state: "running", leases: ["report:daily"], budget: {}, routePolicy: {}, createdAt: 0, updatedAt: 0 }));
let n = 0;
leaseRepository(db, { next: (k) => makeId(k, String(++n).padStart(6, "0")) }).acquire(["report:daily", "sap:main"], "task_000001", 1763337600000, 30000);
const content = { tool: "mail.send", destination: "boss@example.test", payload: { body: "report" } };
const actions = actionRepository(db);
actions.insert({ id: "act_000001", chumId: "chum_000001", taskId: "task_000001", sessionId: "ses_000001", tool: "mail.send", effectClass: "external.irreversible", destination: "boss@example.test", payloadHash: payloadHash(content), idempotencyKey: "openchums-act_000001", state: "approved", tainted: false, createdAt: 0, updatedAt: 1 });
actions.update({ ...actions.get("act_000001"), state: "executing", updatedAt: 2 });
process.stdout.write("executing\\n");
process.kill(process.pid, "SIGKILL");
`;

describe("crash recovery primitives (§10.6)", () => {
  it("after SIGKILL mid-execution, the action is in_doubt and expired leases are released", () => {
    const child = spawnSync(process.execPath, ["--input-type=module", "-e", CHILD, root], {
      encoding: "utf8",
    });
    expect(child.signal).toBe("SIGKILL");
    expect(child.stdout).toContain("executing");

    const home = initHome(root);
    const db = openDatabase(home.database);
    const clock = fixedClock(1_763_337_600_000 + 60_000);
    migrate(db, MIGRATIONS, clock);
    const report = recoverOnOpen(db, clock);
    expect(report.inDoubt.map((a) => [a.id, a.state])).toEqual([["act_000001", "in_doubt"]]);
    expect(actionRepository(db).get("act_000001" as ActionId)?.state).toBe("in_doubt");
    expect(report.releasedLeases.map((l) => l.name).sort()).toEqual(["report:daily", "sap:main"]);
    expect(
      leaseRepository(db, {
        next: () => {
          throw new Error("unused");
        },
      }).list(),
    ).toEqual([]);

    // Recovery is idempotent and never re-executes.
    expect(recoverOnOpen(db, clock).inDoubt).toEqual([]);
    expect(actionRepository(db).get("act_000001" as ActionId)?.state).toBe("in_doubt");
    db.close();
  });

  it("live leases survive a restart", () => {
    const child = spawnSync(process.execPath, ["--input-type=module", "-e", CHILD, root], {
      encoding: "utf8",
    });
    expect(child.signal).toBe("SIGKILL");
    const db = openDatabase(initHome(root).database);
    const report = recoverOnOpen(db, fixedClock(1_763_337_600_000 + 1_000));
    expect(report.releasedLeases).toEqual([]);
    expect(
      leaseRepository(db, {
        next: () => {
          throw new Error("unused");
        },
      })
        .list()
        .map((l) => l.holderTaskId),
    ).toEqual(["task_000001", "task_000001"] as TaskId[]);
    db.close();
  });
});
