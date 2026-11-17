import type {
  ConnectorClient,
  ConnectorToolCall,
  DenyRule,
  ToolCallResult,
  ToolDescriptor,
} from "@openchums/core";
import {
  type AccountRef,
  type ActionId,
  type Chum,
  type ClientId,
  type Grant,
  type SessionId,
  type SkillStatus,
  Task,
  type TaskId,
  type ToolName,
} from "@openchums/protocol";
import {
  ActionPipeline,
  type ActionPipelineDeps,
  FakeEngine,
  Gateway,
  type GatewayCall,
  mcpToolInvoker,
  runTurn,
} from "@openchums/runtime";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { type Scenario, startScenario } from "../src/index.ts";

const tool = (name: string, over: Partial<ToolDescriptor> = {}): ToolDescriptor => ({
  name: name as ToolName,
  description: name,
  inputSchema: { type: "object" },
  ...over,
});
const WRITE = tool("files.write", { effect: "external.reversible", destinationParams: ["path"] });
const SEND = tool("mail.send", {
  effect: "external.irreversible",
  destinationParams: ["to"],
  account: "acct:mail.work" as AccountRef,
});
const READ = tool("files.read", { effect: "read", destinationParams: ["path"] });
const CLIENT = "client_000001" as ClientId;

class RecordingConnector implements ConnectorClient {
  calls: ConnectorToolCall[] = [];
  mode: "ok" | "error" | "throw" = "ok";
  async callTool(call: ConnectorToolCall): Promise<ToolCallResult> {
    this.calls.push(call);
    if (this.mode === "throw") throw new Error("connection reset");
    return {
      content: [{ type: "text", text: this.mode === "ok" ? `did ${call.tool}` : "provider refused" }],
      isError: this.mode === "error",
    };
  }
  async reconcile(): Promise<"unknown"> {
    return "unknown";
  }
}

let sc: Scenario;
let chum: Chum;
let task: Task;
let conn: RecordingConnector;
let control: {
  runtimePaused: boolean;
  tainted: boolean;
  skill: SkillStatus | undefined;
  denyRules: DenyRule[];
  destinations?: string[];
};
let deps: ActionPipelineDeps;
let pipeline: ActionPipeline;

const session = (taskId: TaskId | undefined) => ({
  sessionId: "ses_000001" as SessionId,
  chumId: chum.id,
  ...(taskId ? { taskId } : {}),
});
const call = (t: ToolDescriptor, args: Record<string, unknown>, taskId?: TaskId | null): GatewayCall => ({
  session: session(taskId === null ? undefined : (taskId ?? task.id)),
  tool: t,
  arguments: args,
  capabilityVersion: 1,
});
const actions = () =>
  sc.repos.actions.listByState([
    "proposed",
    "awaiting_approval",
    "approved",
    "executing",
    "succeeded",
    "failed",
    "in_doubt",
    "denied",
    "expired",
  ]);
const alerts = () => sc.repos.alerts.listByChum(chum.id);
const status = (r: ToolCallResult) => (r.structuredContent as { status?: string } | undefined)?.status;

function grant(over: Partial<Grant> = {}): Grant {
  const g = {
    id: sc.ids.next("grant"),
    chumId: chum.id,
    tool: "files.write" as ToolName,
    constraints: { destinations: ["reports/daily.xlsx"] },
    effectCeiling: "external.reversible",
    expiresAt: sc.clock.now() + 86_400_000,
    dailyLimit: 5,
    allowTainted: false,
    createdByClientId: CLIENT,
    createdAt: sc.clock.now(),
    ...over,
  } as Grant;
  sc.repos.grants.insert(g);
  return g;
}

beforeEach(() => {
  sc = startScenario({ start: "2026-11-17T08:00:00Z" });
  chum = sc.addChum();
  task = Task.parse({
    id: sc.ids.next("task"),
    chumId: chum.id,
    idempotencyKey: "k1",
    title: "Daily report",
    state: "running",
    leases: [],
    budget: {},
    routePolicy: {},
    createdAt: sc.clock.now(),
    updatedAt: sc.clock.now(),
  });
  sc.repos.tasks.insertIfNew(task);
  conn = new RecordingConnector();
  control = { runtimePaused: false, tainted: false, skill: "verified", denyRules: [] };
  deps = {
    clock: sc.clock,
    ids: sc.ids,
    tx: sc.db,
    actions: sc.repos.actions,
    grants: sc.repos.grants,
    alerts: sc.repos.alerts,
    audit: sc.repos.audit,
    artifacts: sc.repos.artifacts,
    timers: sc.clock,
    control: {
      runtimePaused: () => control.runtimePaused,
      chum: (id) => sc.repos.chums.get(id),
      sessionTainted: () => control.tainted,
      skillStatus: () => control.skill,
      denyRules: () => control.denyRules,
      scope: () => ({
        accounts: ["acct:mail.work" as AccountRef],
        ...(control.destinations ? { destinations: control.destinations } : {}),
      }),
    },
    executor: (ns) => (ns === "files" || ns === "mail" ? conn : undefined),
  };
  pipeline = new ActionPipeline(deps);
});

afterEach(() => sc.close());

describe("action pipeline: ask (S-051, §10)", () => {
  it("INV-02: an external write with no grant waits, raises an approval alert and runs nothing", async () => {
    const r = await pipeline.handle(call(WRITE, { path: "reports/daily.xlsx", rows: 12 }));
    expect(status(r)).toBe("awaiting_approval");
    expect(r.isError).toBe(false);
    expect(conn.calls).toHaveLength(0);
    const [a] = actions();
    expect(a).toMatchObject({
      state: "awaiting_approval",
      destination: "reports/daily.xlsx",
      tainted: false,
    });
    expect(alerts()).toMatchObject([{ kind: "approval_request", actionId: a!.id, state: "unread" }]);
  });

  it("INV-03 / INV-08: approval binds to the payload hash and executes once with the idempotency key", async () => {
    await pipeline.handle(call(WRITE, { path: "reports/daily.xlsx", rows: 12 }));
    const [a] = actions();
    await expect(
      pipeline.approve(a!.id, { clientId: CLIENT, payloadHash: "0".repeat(64) as never }),
    ).rejects.toThrow(/different content/);
    expect(conn.calls).toHaveLength(0);

    const done = await pipeline.approve(a!.id, { clientId: CLIENT, payloadHash: a!.payloadHash });
    expect(done.state).toBe("succeeded");
    expect(conn.calls).toEqual([
      {
        connector: "files",
        tool: "write",
        arguments: { path: "reports/daily.xlsx", rows: 12 },
        idempotencyKey: a!.idempotencyKey,
        effect: "external.reversible",
      },
    ]);
    expect(alerts()[0]!.state).toBe("resolved");
    await expect(
      pipeline.approve(a!.id, { clientId: CLIENT, payloadHash: a!.payloadHash }),
    ).rejects.toThrow();
    expect(conn.calls).toHaveLength(1);
  });

  it("the outbox payload is a verified artifact whose hash is the payload hash; the audit log holds no payload", async () => {
    await pipeline.handle(call(SEND, { to: "boss@example.test", body: "secret quarterly numbers" }));
    const [a] = actions();
    expect(sc.repos.artifacts.get(chum.id, a!.payloadHash)?.artifact.sha256).toBe(a!.payloadHash);
    const audit = JSON.stringify(sc.repos.audit.list());
    expect(audit).toContain(a!.payloadHash);
    expect(audit).not.toContain("secret quarterly numbers");
  });

  it("an approval arriving within the wait window returns the executed result to the session", async () => {
    pipeline = new ActionPipeline({ ...deps, approvalWaitMs: 60_000 });
    const pending = pipeline.handle(call(WRITE, { path: "reports/daily.xlsx" }));
    await new Promise((r) => setTimeout(r, 0));
    const [a] = actions();
    await pipeline.approve(a!.id, { clientId: CLIENT, payloadHash: a!.payloadHash });
    const r = await pending;
    expect(r.isError).toBe(false);
    expect(status(r)).toBeUndefined();
    expect(conn.calls).toHaveLength(1);
  });

  it("without a decision the wait ends with 'awaiting approval'; a user denial runs nothing", async () => {
    pipeline = new ActionPipeline({ ...deps, approvalWaitMs: 60_000 });
    const pending = pipeline.handle(call(WRITE, { path: "x.txt" }));
    await new Promise((r) => setTimeout(r, 0));
    await sc.clock.advance(60_000);
    expect(status(await pending)).toBe("awaiting_approval");
    const [a] = actions();
    expect(pipeline.deny(a!.id, CLIENT).state).toBe("denied");
    expect(conn.calls).toHaveLength(0);
    expect(alerts()[0]!.state).toBe("resolved");
  });

  it("a tainted session's matching grant does not apply: ask, with the taint flag on the card", async () => {
    grant();
    control.tainted = true;
    const r = await pipeline.handle(call(WRITE, { path: "reports/daily.xlsx" }));
    expect(status(r)).toBe("awaiting_approval");
    expect(actions()[0]!.tainted).toBe(true);
    expect(alerts()[0]!.body).toMatch(/Tainted/);
  });

  it("grants never apply to provisional skills", async () => {
    grant();
    control.skill = "provisional";
    expect(status(await pipeline.handle(call(WRITE, { path: "reports/daily.xlsx" })))).toBe(
      "awaiting_approval",
    );
  });
});

describe("action pipeline: notify (S-051, §10.2 rule 5)", () => {
  it("INV-02: a matching grant runs at once and raises an alert at execution", async () => {
    const g = grant();
    const r = await pipeline.handle(call(WRITE, { path: "reports/daily.xlsx" }));
    expect(r.isError).toBe(false);
    expect(conn.calls).toHaveLength(1);
    expect(actions()[0]).toMatchObject({ state: "succeeded", grantId: g.id });
    expect(alerts()).toMatchObject([{ kind: "action_executed" }]);
  });

  it("a destination outside the grant falls back to ask", async () => {
    grant();
    expect(status(await pipeline.handle(call(WRITE, { path: "reports/other.xlsx" })))).toBe(
      "awaiting_approval",
    );
    expect(conn.calls).toHaveLength(0);
  });

  it("the daily limit counts executions in the Chum's local day", async () => {
    grant({ dailyLimit: 1 });
    await pipeline.handle(call(WRITE, { path: "reports/daily.xlsx" }));
    expect(status(await pipeline.handle(call(WRITE, { path: "reports/daily.xlsx" })))).toBe(
      "awaiting_approval",
    );
    expect(conn.calls).toHaveLength(1);
  });
});

describe("action pipeline: deny and hold (S-051, §10.2 rules 1–3)", () => {
  it("a deny rule denies; nothing runs and no alert is raised", async () => {
    control.denyRules = [{ tool: "files.write" }];
    const r = await pipeline.handle(call(WRITE, { path: "x" }));
    expect(status(r)).toBe("denied");
    expect(r.isError).toBe(true);
    expect(actions()[0]!.state).toBe("denied");
    expect(conn.calls).toHaveLength(0);
    expect(alerts()).toHaveLength(0);
  });

  it("a destination outside the authorised scope is denied", async () => {
    control.destinations = ["reports/**"];
    expect(status(await pipeline.handle(call(WRITE, { path: "/etc/passwd" })))).toBe("denied");
    expect(status(await pipeline.handle(call(READ, { path: "/etc/passwd" })))).toBe("denied");
    expect(conn.calls).toHaveLength(0);
  });

  it("an account the Chum is not authorised for is denied", async () => {
    const other = tool("mail.send", { ...SEND, account: "acct:mail.private" as AccountRef });
    expect(status(await pipeline.handle(call(other, { to: "a@b.test" })))).toBe("denied");
  });

  it("a paused Chum holds the action; after resume it is reconsidered and asks", async () => {
    sc.repos.chums.update({ ...chum, paused: true });
    const r = await pipeline.handle(call(WRITE, { path: "x" }));
    expect(status(r)).toBe("held");
    const [a] = actions();
    expect(a!.state).toBe("proposed");
    expect(conn.calls).toHaveLength(0);
    expect(alerts()).toHaveLength(0);

    expect((await pipeline.reconsider(a!.id)).state).toBe("proposed");
    sc.repos.chums.update({ ...chum, paused: false });
    expect((await pipeline.reconsider(a!.id)).state).toBe("awaiting_approval");
    expect(conn.calls).toHaveLength(0);
  });

  it("a paused runtime holds reads too", async () => {
    control.runtimePaused = true;
    expect(status(await pipeline.handle(call(READ, { path: "a" })))).toBe("held");
    expect(conn.calls).toHaveLength(0);
  });
});

describe("action pipeline: execution outcomes", () => {
  it("reads run directly with no action row and no alert", async () => {
    const r = await pipeline.handle(call(READ, { path: "in/q.csv" }));
    expect(r.isError).toBe(false);
    expect(conn.calls[0]).toMatchObject({ connector: "files", tool: "read", effect: "read" });
    expect(actions()).toHaveLength(0);
    expect(alerts()).toHaveLength(0);
  });

  it("an unmanifested tool is treated as external.irreversible", async () => {
    await pipeline.handle(call(tool("files.mystery"), {}));
    expect(actions()[0]).toMatchObject({ effectClass: "external.irreversible", state: "awaiting_approval" });
  });

  it("the gateway's own observation raises the class (overwrite → irreversible)", async () => {
    pipeline = new ActionPipeline({ ...deps, observeEffect: async () => "external.irreversible" });
    grant();
    expect(status(await pipeline.handle(call(WRITE, { path: "reports/daily.xlsx" })))).toBe(
      "awaiting_approval",
    );
    expect(actions()[0]!.effectClass).toBe("external.irreversible");
  });

  it("INV-08: a call that does not complete is in_doubt with an alert and is never retried", async () => {
    grant();
    conn.mode = "throw";
    const r = await pipeline.handle(call(WRITE, { path: "reports/daily.xlsx" }));
    expect(status(r)).toBe("in_doubt");
    const [a] = actions();
    expect(a!.state).toBe("in_doubt");
    expect(
      alerts()
        .map((x) => x.kind)
        .sort(),
    ).toEqual(["action_executed", "action_in_doubt"]);
    expect((await pipeline.reconsider(a!.id)).state).toBe("in_doubt");
    expect(conn.calls).toHaveLength(1);
  });

  it("a connector-reported error is failed", async () => {
    grant();
    conn.mode = "error";
    const r = await pipeline.handle(call(WRITE, { path: "reports/daily.xlsx" }));
    expect(r.isError).toBe(true);
    expect(actions()[0]!.state).toBe("failed");
  });

  it("external actions need a task; a task-less session gets a refusal and no action row", async () => {
    const r = await pipeline.handle(call(WRITE, { path: "x" }, null));
    expect(status(r)).toBe("refused");
    expect(actions()).toHaveLength(0);
  });

  it("an unavailable connector blocks with connector_unavailable", async () => {
    const r = await pipeline.handle(call(tool("sap.export", { effect: "read" }), {}));
    expect(r.structuredContent).toMatchObject({ status: "blocked", blockedReason: "connector_unavailable" });
  });

  it("an approved action waits for its connector; an approval that expired meanwhile voids it", async () => {
    let up = true;
    pipeline = new ActionPipeline({ ...deps, executor: () => (up ? conn : undefined) });
    await pipeline.handle(call(SEND, { to: "boss@example.test" }));
    await pipeline.handle(call(WRITE, { path: "a.txt" }));
    const [send, write] = actions();
    up = false;
    expect(
      (await pipeline.approve(send!.id, { clientId: CLIENT, payloadHash: send!.payloadHash, ttlMs: 1000 }))
        .state,
    ).toBe("approved");
    expect(
      (await pipeline.approve(write!.id, { clientId: CLIENT, payloadHash: write!.payloadHash })).state,
    ).toBe("approved");
    await sc.clock.advance(5000);
    up = true;
    expect((await pipeline.reconsider(send!.id)).state).toBe("expired");
    expect((await pipeline.reconsider(write!.id)).state).toBe("succeeded");
    expect(conn.calls.map((c) => c.tool)).toEqual(["write"]);
  });

  it("a grant revoked before a stalled grant action runs voids it", async () => {
    const g = grant();
    let up = true;
    const flaky: ConnectorClient = {
      callTool: (c) => conn.callTool(c),
      reconcile: () => conn.reconcile(),
    };
    pipeline = new ActionPipeline({ ...deps, executor: () => (up ? flaky : undefined) });
    // Simulate a crash between `approved` and `executing` by writing the stalled state directly.
    await pipeline.handle(call(WRITE, { path: "reports/daily.xlsx" }, task.id));
    const [done] = actions();
    expect(done!.state).toBe("succeeded");
    sc.repos.grants.update({ ...g, revokedAt: sc.clock.now() });
    up = false;
    const stalled = {
      ...done!,
      id: sc.ids.next("action") as ActionId,
      state: "approved" as const,
      idempotencyKey: "openchums-stalled",
    };
    sc.repos.actions.insert(stalled);
    up = true;
    expect((await pipeline.reconsider(stalled.id)).state).toBe("denied");
    expect(conn.calls).toHaveLength(1);
  });
});

describe("gateway + pipeline end to end (INV-01, INV-02)", () => {
  it("a fake-engine session's external write reaches the pipeline only through the MCP gateway and waits", async () => {
    const gateway = new Gateway({ permitted: () => [READ, WRITE], dispatch: pipeline.dispatch });
    await gateway.start();
    try {
      const s = { sessionId: "ses_000001" as SessionId, chumId: chum.id, taskId: task.id };
      const opened = gateway.openSession(s);
      const engine = new FakeEngine({
        script: () => [
          { call: { tool: "files.read", args: { path: "in/q.csv" } } },
          { call: { tool: "files.write", args: { path: "out/report.xlsx" } } },
          { say: "Asked for approval." },
        ],
        invokeTool: mcpToolInvoker(),
      });
      const es = await engine.startSession({
        sessionId: s.sessionId,
        chumId: chum.id,
        kind: "task",
        model: { family: "luna", modelId: "gpt-luna-6", effort: "medium" },
        prefix: { text: "p", hash: "a".repeat(64) },
        gateway: { url: opened.url, token: opened.token },
        workspaceDir: "/tmp/ws",
      } as never);
      const result = await runTurn(es, { turnId: "turn_000001", text: "go" } as never);
      expect(result.status).toBe("completed");
      expect(conn.calls.map((c) => c.tool)).toEqual(["read"]);
      expect(actions()).toMatchObject([{ tool: "files.write", state: "awaiting_approval" }]);
      expect(alerts()).toMatchObject([{ kind: "approval_request" }]);
      await es.close();
    } finally {
      await gateway.stop();
    }
  });
});
