import { readFileSync } from "node:fs";
import { join } from "node:path";
import { normalizeProviderUsage, sumUsage } from "@openchums/core";
import {
  type ChumId,
  epochMs,
  type PromptPrefixVersion,
  type SessionId,
  type TaskId,
  type UsageRecord,
} from "@openchums/protocol";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  chumRepository,
  clearRegisteredSecrets,
  encryptedFileSecretStore,
  initHome,
  MIGRATIONS,
  migrate,
  openDatabase,
  routingRepository,
  usageRepository,
} from "../src/index.ts";
import { fixedClock, tempDir } from "./helpers.ts";

let root: string;
let cleanup: () => void;
const T0 = epochMs(1_763_337_600_000);
const A = "chum_00000a" as ChumId;
const S = "ses_000001" as SessionId;
const TOKEN = "chatgpt-access-token-6d1f2a9e8b7c";
beforeEach(() => {
  const t = tempDir();
  root = join(t.path, "home");
  cleanup = t.cleanup;
  clearRegisteredSecrets();
});
afterEach(() => cleanup());

const prefix = (id: string): PromptPrefixVersion =>
  ({
    id,
    chumId: A,
    profileHash: "a".repeat(64),
    instructionsHash: "b".repeat(64),
    skillPins: [{ name: "quantity-report", version: 2 }],
    toolSchemaHash: "c".repeat(64),
    serializationVersion: 1,
    createdAt: T0,
  }) as PromptPrefixVersion;
const usage = (
  turn: string,
  raw: Parameters<typeof normalizeProviderUsage>[0],
  family: "luna" | "sol" = "luna",
): UsageRecord =>
  ({
    turnId: turn,
    sessionId: S,
    chumId: A,
    taskId: "task_000001" as TaskId,
    category: "execution",
    family,
    modelId: family === "luna" ? "gpt-luna-6" : "gpt-6.1-sol",
    effort: "medium",
    ...normalizeProviderUsage(raw),
    recordedAt: T0,
  }) as UsageRecord;

function open() {
  const home = initHome(root);
  const db = openDatabase(home.database);
  migrate(db, MIGRATIONS, fixedClock());
  return { home, db };
}

describe("routing and accounting survive restart (S-039)", () => {
  it("routes, prefix versions, continuations and usage (with metric availability) are restored", () => {
    let { home, db } = open();
    chumRepository(db).insert({
      id: A,
      name: "A",
      timezone: "UTC" as never,
      locale: "en",
      paused: false,
      createdAt: T0,
    });
    encryptedFileSecretStore(home.secrets, "correct horse battery staple").set(
      "auth:chatgpt",
      Buffer.from(TOKEN),
    );
    const routing = routingRepository(db);
    routing.insertRoute({
      id: "route_000001",
      sessionId: S,
      taskId: "task_000001",
      role: "base",
      family: "luna",
      resolvedModelId: "gpt-luna-6",
      effort: "medium",
      reason: "routine",
      budget: {},
      createdAt: T0,
    } as never);
    routing.insertRoute({
      id: "route_000002",
      sessionId: S,
      taskId: "task_000001",
      role: "specialist_analysis",
      family: "sol",
      resolvedModelId: "gpt-6.1-sol",
      effort: "high",
      reason: "task_requirement",
      budget: {},
      createdAt: epochMs(T0 + 1),
    } as never);
    const p1 = routing.internPrefixVersion(prefix("pfx_000001"));
    expect(routing.internPrefixVersion(prefix("pfx_000002")).id).toBe(p1.id);
    routing.saveContinuation({
      sessionId: S,
      family: "luna",
      modelId: "gpt-luna-6",
      prefixHash: "d".repeat(64),
      effort: "medium",
      cacheKey: `oc_${"e".repeat(40)}`,
      turns: 3,
      tokens: 1500,
      ref: "resp_abc",
      generation: 0,
    } as never);
    usageRepository(db).insert(
      usage("turn_000001", { inputTokens: 1000, cachedInputTokens: 800, outputTokens: 100 }),
    );
    usageRepository(db).insert(usage("turn_000002", { outputTokens: 50 }, "sol"));
    const before = sumUsage(usageRepository(db).list({ taskId: "task_000001" as TaskId }));
    db.close();

    ({ db } = open());
    const r = routingRepository(db);
    expect(r.routesByTask("task_000001" as TaskId).map((x) => `${x.family}:${x.reason}`)).toEqual([
      "luna:routine",
      "sol:task_requirement",
    ]);
    expect(r.getPrefixVersion(p1.id)).toEqual(p1);
    expect(r.continuations(S)).toMatchObject([{ family: "luna", turns: 3, ref: "resp_abc" }]);
    const after = sumUsage(usageRepository(db).list({ taskId: "task_000001" as TaskId }));
    expect(after).toEqual(before);
    expect(after.unmeasured).toContain("inputTokens");
    expect(() => db.raw.prepare("UPDATE prefix_versions SET data = '{}'").run()).toThrow(/immutable/);
    db.raw.exec("PRAGMA wal_checkpoint(TRUNCATE)");
    db.close();

    expect(readFileSync(join(root, "openchums.db")).includes(Buffer.from(TOKEN))).toBe(false);
  });
});
