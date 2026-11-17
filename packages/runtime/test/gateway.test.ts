import type { ToolCallResult, ToolDescriptor } from "@openchums/core";
import type { ChumId, SessionId, SessionSpec, ToolName, TurnInput } from "@openchums/protocol";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  connectGateway,
  FakeEngine,
  Gateway,
  type GatewayCall,
  type GatewaySession,
  mcpToolInvoker,
  redact,
  runTurn,
} from "../src/index.ts";

const tool = (name: string): ToolDescriptor => ({
  name: name as ToolName,
  description: `${name} tool`,
  inputSchema: { type: "object", properties: { path: { type: "string" } } },
  effect: "read",
});

const S1 = { sessionId: "ses_000001" as SessionId, chumId: "chum_000001" as ChumId };
const S2 = { sessionId: "ses_000002" as SessionId, chumId: "chum_000002" as ChumId };

let permitted: Map<string, ToolDescriptor[]>;
let calls: GatewayCall[];
let gateway: Gateway;

const specFor = (session: GatewaySession, url: string, token: string): SessionSpec =>
  ({
    sessionId: session.sessionId,
    chumId: session.chumId,
    kind: "conversation",
    model: { family: "luna", modelId: "gpt-luna-6", effort: "medium" },
    prefix: { text: "p", hash: "a".repeat(64) },
    gateway: { url, token },
    workspaceDir: "/tmp/ws",
  }) as SessionSpec;

async function listNames(spec: SessionSpec): Promise<string[]> {
  const c = await connectGateway(spec);
  try {
    return (await c.listTools()).tools.map((t) => t.name);
  } finally {
    await c.close();
  }
}

async function call(spec: SessionSpec, name: string, args: Record<string, unknown> = {}) {
  const c = await connectGateway(spec);
  try {
    return await c.callTool({ name, arguments: args });
  } finally {
    await c.close();
  }
}

beforeEach(async () => {
  permitted = new Map([
    [S1.sessionId, [tool("files.write"), tool("chum.memory.search"), tool("files.read")]],
    [S2.sessionId, [tool("mail.read")]],
  ]);
  calls = [];
  gateway = new Gateway({
    permitted: (s) => permitted.get(s.sessionId) ?? [],
    dispatch: async (c): Promise<ToolCallResult> => {
      calls.push(c);
      return { content: [{ type: "text", text: `ran ${c.tool.name}` }], isError: false };
    },
  });
  await gateway.start();
});

afterEach(async () => {
  await gateway.stop();
});

describe("gateway endpoint (S-050, §4.4)", () => {
  it("binds loopback only", () => {
    expect(new URL(gateway.url).hostname).toBe("127.0.0.1");
    expect(
      () =>
        new Gateway({
          permitted: () => [],
          dispatch: async () => ({ content: [], isError: false }),
          host: "0.0.0.0",
        }),
    ).toThrow(/loopback/);
  });

  it("a session sees only its permitted tools, sorted by name, over standard MCP", async () => {
    const o1 = gateway.openSession(S1);
    const o2 = gateway.openSession(S2);
    expect(await listNames(specFor(S1, o1.url, o1.token))).toEqual([
      "chum.memory.search",
      "files.read",
      "files.write",
    ]);
    expect(await listNames(specFor(S2, o2.url, o2.token))).toEqual(["mail.read"]);
    const r = await call(specFor(S1, o1.url, o1.token), "files.read", { path: "a.txt" });
    expect(r.isError).toBe(false);
    expect(calls).toHaveLength(1);
    expect(calls[0]!.session.sessionId).toBe(S1.sessionId);
    expect(calls[0]!.arguments).toEqual({ path: "a.txt" });
    expect(calls[0]!.capabilityVersion).toBe(1);
  });

  it("a tool outside the session's surface is refused without dispatch", async () => {
    const o1 = gateway.openSession(S1);
    const r = await call(specFor(S1, o1.url, o1.token), "mail.read");
    expect(r.isError).toBe(true);
    expect(calls).toHaveLength(0);
  });

  it("listing bytes are identical across requests (stable prefix input)", async () => {
    const o1 = gateway.openSession(S1);
    const spec = specFor(S1, o1.url, o1.token);
    const a = await connectGateway(spec);
    const b = await connectGateway(spec);
    try {
      expect(JSON.stringify(await a.listTools())).toBe(JSON.stringify(await b.listTools()));
    } finally {
      await a.close();
      await b.close();
    }
  });

  it("refuses a missing, wrong or other session's token with 401", async () => {
    const o1 = gateway.openSession(S1);
    const o2 = gateway.openSession(S2);
    const body = JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" });
    const post = (headers: Record<string, string>) =>
      fetch(o1.url, {
        method: "POST",
        headers: {
          "content-type": "application/json",
          accept: "application/json, text/event-stream",
          ...headers,
        },
        body,
      });
    expect((await post({})).status).toBe(401);
    expect((await post({ authorization: "Bearer wrong-token-wrong-token" })).status).toBe(401);
    expect((await post({ authorization: `Bearer ${o2.token}` })).status).toBe(401);
    expect((await fetch(`${gateway.url}/mcp/ses_999999`, { method: "POST", body })).status).toBe(401);
    expect((await fetch(`${gateway.url}/other`)).status).toBe(404);
    expect((await fetch(o1.url, { headers: { authorization: `Bearer ${o1.token}` } })).status).toBe(405);
  });

  it("rejects a non-loopback Host header (DNS rebinding)", async () => {
    const o1 = gateway.openSession(S1);
    const { request } = await import("node:http");
    const status = await new Promise<number>((resolve, reject) => {
      const req = request(
        o1.url,
        {
          method: "POST",
          headers: {
            host: "evil.example",
            authorization: `Bearer ${o1.token}`,
            "content-type": "application/json",
            accept: "application/json, text/event-stream",
          },
        },
        (res) => {
          res.resume();
          resolve(res.statusCode ?? 0);
        },
      );
      req.on("error", reject);
      req.end(JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" }));
    });
    expect(status).toBe(403);
  });

  it("a closed session's token fails immediately", async () => {
    const o1 = gateway.openSession(S1);
    const spec = specFor(S1, o1.url, o1.token);
    expect(await listNames(spec)).toHaveLength(3);
    gateway.closeSession(S1.sessionId);
    await expect(listNames(spec)).rejects.toThrow();
  });

  it("a revoked tool fails at once although the pinned prefix still describes it", async () => {
    const o1 = gateway.openSession(S1);
    const spec = specFor(S1, o1.url, o1.token);
    const cachedPolicySummary = o1.surface.tools.map((t) => t.name);
    permitted.set(
      S1.sessionId,
      permitted.get(S1.sessionId)!.filter((t) => t.name !== "files.write"),
    );
    expect(cachedPolicySummary).toContain("files.write");
    const r = await call(spec, "files.write", { path: "x" });
    expect(r.isError).toBe(true);
    expect(calls).toHaveLength(0);
    expect(await listNames(spec)).not.toContain("files.write");
    expect(gateway.surface(S1.sessionId)!.version).toBe(1);
  });

  it("new tools require a capability version update", async () => {
    const o1 = gateway.openSession(S1);
    const spec = specFor(S1, o1.url, o1.token);
    permitted.set(S1.sessionId, [...permitted.get(S1.sessionId)!, tool("calendar.list")]);
    expect(await listNames(spec)).not.toContain("calendar.list");
    expect((await call(spec, "calendar.list")).isError).toBe(true);
    const v2 = gateway.refreshCapabilities(S1.sessionId);
    expect(v2.version).toBe(2);
    expect(v2.schemaHash).not.toBe(o1.surface.schemaHash);
    expect(await listNames(spec)).toContain("calendar.list");
    expect((await call(spec, "calendar.list")).isError).toBe(false);
    expect(calls.at(-1)!.capabilityVersion).toBe(2);
    expect(gateway.refreshCapabilities(S1.sessionId)).toBe(v2);
  });

  it("INV-05: the issued token is registered for redaction", () => {
    const o1 = gateway.openSession(S1);
    expect(redact(`token=${o1.token}`)).toBe("token=[REDACTED]");
  });

  it("E1: the fake engine reaches tools only through the gateway", async () => {
    const o1 = gateway.openSession(S1);
    const engine = new FakeEngine({
      script: () => [{ call: { tool: "files.read", args: { path: "in.csv" } } }, { say: "done" }],
      invokeTool: mcpToolInvoker(),
    });
    const session = await engine.startSession(specFor(S1, o1.url, o1.token));
    const result = await runTurn(session, { turnId: "turn_000001", text: "go" } as TurnInput);
    expect(result.toolActivity.at(-1)).toMatchObject({ tool: "files.read", phase: "finished", ok: true });
    expect(result.text).toContain("done");
    expect(calls.map((c) => c.tool.name)).toEqual(["files.read"]);
    await session.close();
  });
});
