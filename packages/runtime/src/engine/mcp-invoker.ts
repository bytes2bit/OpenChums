/**
 * A `ToolInvoker` that calls the session gateway as a standard MCP client (E1), the way the forked harness does:
 * the session spec carries the gateway URL and bearer token, and the gateway is the only external tool endpoint.
 * Each call opens a short-lived client, so the fake engine survives a gateway restart between calls.
 */
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";
import type { SessionSpec } from "@openchums/protocol";
import type { ToolInvoker } from "./fake.ts";

/** Opens an MCP client for the session's gateway. The caller closes it. */
export async function connectGateway(spec: SessionSpec): Promise<Client> {
  const client = new Client({ name: "openchums-engine", version: "0.0.0" });
  const transport = new StreamableHTTPClientTransport(new URL(spec.gateway.url), {
    requestInit: { headers: { authorization: `Bearer ${spec.gateway.token}` } },
  });
  await client.connect(transport);
  return client;
}

export function mcpToolInvoker(): ToolInvoker {
  return async (spec, tool, args) => {
    let client: Client | undefined;
    try {
      client = await connectGateway(spec);
      const r = await client.callTool({ name: tool, arguments: { ...args } });
      return { ok: r.isError !== true, result: r.structuredContent ?? r.content };
    } catch (e) {
      return { ok: false, result: `gateway unreachable: ${(e as Error).message}` };
    } finally {
      await client?.close();
    }
  };
}
