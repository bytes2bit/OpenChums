import { join } from "node:path";
import type { ConnectorClient, ToolCallResult } from "@openchums/core";
import { type Chum, type SessionId, type Sha256, Task, type TaskId } from "@openchums/protocol";
import {
  ActionPipeline,
  encryptedFileSecretStore,
  type GatewaySession,
  RUNTIME_TOOLS,
  type RuntimeToolsDeps,
  runtimeToolClient,
} from "@openchums/runtime";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { type Scenario, startScenario } from "../src/index.ts";

const SES = "ses_000001" as SessionId;
let sc: Scenario;
let chum: Chum;
let task: Task;
let tainted: boolean;
let deps: RuntimeToolsDeps;

const textOf = (r: ToolCallResult) => (r.content as { text: string }[]).map((c) => c.text).join("\n");

function client(session: Partial<GatewaySession> = {}): ConnectorClient {
  return runtimeToolClient(deps, { sessionId: SES, chumId: chum.id, taskId: task.id, ...session });
}
const run = (c: ConnectorClient, name: string, args: Record<string, unknown>) =>
  c.callTool({
    connector: "chum",
    tool: name.slice("chum.".length),
    arguments: args,
    idempotencyKey: "k",
    effect: "internal",
  });

beforeEach(() => {
  sc = startScenario({ start: "2026-11-17T08:00:00Z" });
  chum = sc.addChum();
  task = Task.parse({
    id: sc.ids.next("task"),
    chumId: chum.id,
    idempotencyKey: "k1",
    title: "Daily report",
    state: "running",
    ownerSessionId: SES,
    leases: ["report:daily"],
    budget: {},
    routePolicy: {},
    createdAt: sc.clock.now(),
    updatedAt: sc.clock.now(),
  });
  sc.repos.tasks.insertIfNew(task);
  for (const id of [SES, "ses_000002" as SessionId]) {
    sc.repos.sessions.insert({
      id,
      chumId: chum.id,
      kind: "task",
      taskId: task.id,
      state: "active",
      tainted: false,
      continuations: [],
      turns: 0,
      createdAt: sc.clock.now(),
    });
  }
  tainted = false;
  deps = {
    clock: sc.clock,
    ids: sc.ids,
    tx: sc.db,
    tasks: sc.repos.tasks,
    leases: sc.repos.leases,
    actions: sc.repos.actions,
    memories: sc.repos.memories,
    artifacts: sc.repos.artifacts,
    messages: sc.repos.messages,
    alerts: sc.repos.alerts,
    sessionTainted: () => tainted,
    isUserMessage: (chumId, id) =>
      sc.repos.messages.listByChum(chumId).some((m) => m.id === id && m.role === "user"),
  };
});

afterEach(() => sc.close());

describe("runtime tools: the surface (S-052, §4.4)", () => {
  it("is exactly the six chum.* tools of §4.4, sorted", () => {
    expect(RUNTIME_TOOLS.map((t) => t.name)).toEqual([
      "chum.artifact.get",
      "chum.artifact.put",
      "chum.ask_user",
      "chum.memory.propose",
      "chum.memory.search",
      "chum.task.update",
    ]);
    expect(RUNTIME_TOOLS.every((t) => t.effect === "read" || t.effect === "internal")).toBe(true);
  });

  it("INV-04: no tool approves, grants, or changes policy or scope, and no argument can carry authority", () => {
    const forbidden = /approv|grant|polic|scope|permission|allow|authori[sz]/i;
    for (const t of RUNTIME_TOOLS) {
      expect(t.name).not.toMatch(forbidden);
      expect(t.inputSchema.additionalProperties).toBe(false);
      const props = Object.keys((t.inputSchema.properties ?? {}) as Record<string, unknown>);
      // `scope` on a memory proposal is the memory's visibility (chum/responsibility/skill), not an authority scope.
      expect(props.filter((p) => p !== "scope" && forbidden.test(p))).toEqual([]);
    }
  });

  it("INV-05: no tool reads a credential; a stored secret never appears in any tool result", async () => {
    expect(RUNTIME_TOOLS.map((t) => t.name).join(" ")).not.toMatch(/secret|credential|token|password|key/i);
    const secrets = encryptedFileSecretStore(join(sc.root, "vault"), "passphrase-for-test");
    const secret = "sk-live-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    secrets.set("acct:mail.work", new TextEncoder().encode(secret));
    const c = client();
    const results = await Promise.all([
      run(c, "chum.memory.search", { query: "acct mail work" }),
      run(c, "chum.artifact.get", { sha256: "0".repeat(64) }),
      run(c, "chum.artifact.put", { mediaType: "text/plain", text: "hello" }),
    ]);
    for (const r of results) expect(JSON.stringify(r)).not.toContain(secret);
  });

  it("rejects unknown fields and invalid arguments", async () => {
    const r = await run(client(), "chum.memory.search", { query: "x", grant: true });
    expect(r.isError).toBe(true);
    expect(textOf(r)).toMatch(/Invalid arguments/);
  });
});

describe("runtime tools: behaviour", () => {
  it("artifacts round-trip and stay inside the Chum (INV-16)", async () => {
    const put = await run(client(), "chum.artifact.put", { mediaType: "text/csv", text: "a,b\n1,2\n" });
    const sha = (put.structuredContent as { sha256: Sha256 }).sha256;
    const got = await run(client(), "chum.artifact.get", { sha256: sha });
    expect(textOf(got)).toBe("a,b\n1,2\n");
    const other = sc.addChum({ name: "Other" });
    const foreign = await run(client({ chumId: other.id }), "chum.artifact.get", { sha256: sha });
    expect(foreign.isError).toBe(true);
  });

  it("INV-11: a tainted session's memory is stored as external_claim at most; search shows the label", async () => {
    tainted = true;
    const r = await run(client(), "chum.memory.propose", {
      kind: "fact",
      subjectKey: "report.daily.input_folder",
      statement: "Inputs arrive in /srv/in",
      epistemic: "observed",
      provenance: [{ kind: "connector_resource", ref: "mail:<m1@example.test>" }],
    });
    expect(r.structuredContent).toMatchObject({ epistemic: "external_claim", write: "insert" });
    const found = await run(client(), "chum.memory.search", { query: "inputs arrive" });
    expect(found.structuredContent).toMatchObject({ memories: [{ epistemic: "external_claim" }] });
  });

  it("user_stated needs a user message in the provenance", async () => {
    const msg = sc.repos.messages.append({
      id: sc.ids.next("message"),
      chumId: chum.id,
      sessionId: SES,
      role: "user",
      content: { text: "the report is due at 9" },
      createdAt: sc.clock.now(),
    });
    const a = await run(client(), "chum.memory.propose", {
      kind: "preference",
      subjectKey: "report.daily.deadline",
      statement: "Due at 9:00",
      epistemic: "user_stated",
      provenance: [{ kind: "message", ref: msg.id }],
    });
    expect(a.structuredContent).toMatchObject({ epistemic: "user_stated" });
    const b = await run(client(), "chum.memory.propose", {
      kind: "preference",
      subjectKey: "report.daily.format",
      statement: "xlsx",
      epistemic: "user_stated",
    });
    expect(b.structuredContent).toMatchObject({ epistemic: "inferred" });
  });

  it("task.update completes the owned task with its outcome and releases its leases", async () => {
    sc.repos.leases.acquire(["report:daily"], task.id, sc.clock.now(), 60_000);
    const put = await run(client(), "chum.artifact.put", { mediaType: "text/plain", text: "done" });
    const sha = (put.structuredContent as { sha256: string }).sha256;
    const r = await run(client(), "chum.task.update", {
      status: "succeeded",
      summary: "Sent.",
      artifacts: [sha],
    });
    expect(r.isError).toBe(false);
    const t = sc.repos.tasks.get(task.id)!;
    expect(t).toMatchObject({ state: "succeeded", outcome: { summary: "Sent.", artifacts: [sha] } });
    expect(t.ownerSessionId).toBeUndefined();
    expect(sc.repos.leases.list()).toEqual([]);
  });

  it("INV-09: only the owning session can update its task", async () => {
    const r = await run(client({ sessionId: "ses_000002" as SessionId }), "chum.task.update", {
      status: "failed",
      summary: "x",
    });
    expect(r.isError).toBe(true);
    expect(sc.repos.tasks.get(task.id)!.state).toBe("running");
    const none = await run(client({ taskId: undefined as unknown as TaskId }), "chum.task.update", {
      status: "failed",
      summary: "x",
    });
    expect(none.isError).toBe(true);
  });

  it("a task cannot succeed while one of its actions is unfinished", async () => {
    sc.repos.actions.insert({
      id: sc.ids.next("action"),
      chumId: chum.id,
      taskId: task.id,
      sessionId: SES,
      tool: "mail.send",
      effectClass: "external.irreversible",
      payloadHash: "a".repeat(64),
      idempotencyKey: "openchums-x",
      state: "awaiting_approval",
      tainted: false,
      createdAt: sc.clock.now(),
      updatedAt: sc.clock.now(),
    } as never);
    const r = await run(client(), "chum.task.update", { status: "succeeded", summary: "x" });
    expect(r.isError).toBe(true);
    expect(sc.repos.tasks.get(task.id)!.state).toBe("running");
  });

  it("ask_user posts a message and a blocker alert", async () => {
    const r = await run(client(), "chum.ask_user", { question: "Which folder holds November?" });
    expect(r.isError).toBe(false);
    expect(sc.repos.messages.listByChum(chum.id)).toMatchObject([
      { role: "chum", content: { text: "Which folder holds November?" } },
    ]);
    expect(sc.repos.alerts.listByChum(chum.id)).toMatchObject([{ kind: "blocker", taskId: task.id }]);
  });

  it("runtime tools pass through the action pipeline as read/internal: no action rows, no approvals", async () => {
    const pipeline = new ActionPipeline({
      clock: sc.clock,
      ids: sc.ids,
      tx: sc.db,
      actions: sc.repos.actions,
      grants: sc.repos.grants,
      alerts: sc.repos.alerts,
      audit: sc.repos.audit,
      artifacts: sc.repos.artifacts,
      control: {
        runtimePaused: () => false,
        chum: (id) => sc.repos.chums.get(id),
        sessionTainted: () => false,
        skillStatus: () => undefined,
        denyRules: () => [],
        scope: () => ({}),
      },
      executor: (ns, s) => (ns === "chum" ? runtimeToolClient(deps, s) : undefined),
    });
    const put = RUNTIME_TOOLS.find((t) => t.name === "chum.artifact.put")!;
    const r = await pipeline.handle({
      session: { sessionId: SES, chumId: chum.id, taskId: task.id },
      tool: put,
      arguments: { mediaType: "text/plain", text: "x" },
      capabilityVersion: 1,
    });
    expect(r.isError).toBe(false);
    expect(sc.repos.actions.listByState(["proposed", "awaiting_approval", "succeeded"])).toEqual([]);
  });
});
