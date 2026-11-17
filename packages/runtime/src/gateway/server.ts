/**
 * The session gateway (§4.4, E1, INV-01): one loopback HTTP listener serving a standard MCP endpoint per session
 * at `/mcp/<sessionId>`, using the official SDK's low-level `Server` with a stateless Streamable HTTP transport
 * per request (no MCP fork, no private handshake; D-05).
 *
 * - **Auth.** Each session gets a random bearer token, issued at open and revoked at close. Only its SHA-256
 *   digest is kept, compared in constant time. An unknown session and a wrong token look the same (401). The token
 *   is a runtime-issued capability for the trusted harness transport; it never enters model input.
 * - **Surface.** The session pins a tool surface (sorted schemas, capability version). Every listing and every
 *   call re-reads the permitted tools: revocations apply at once, additions need `refreshCapabilities`.
 * - **Dispatch.** A visible tool's call goes to the injected dispatcher, which runs the action pipeline (S-051).
 *
 * The listener binds 127.0.0.1 by default and validates the Host header (DNS-rebinding protection).
 */
import { createHash, randomBytes, timingSafeEqual } from "node:crypto";
import {
  createServer,
  type Server as HttpServer,
  type IncomingMessage,
  type ServerResponse,
} from "node:http";
import type { AddressInfo } from "node:net";
import { Server } from "@modelcontextprotocol/sdk/server/index.js";
import { StreamableHTTPServerTransport } from "@modelcontextprotocol/sdk/server/streamableHttp.js";
import {
  CallToolRequestSchema,
  type CallToolResult,
  ListToolsRequestSchema,
  type Tool,
} from "@modelcontextprotocol/sdk/types.js";
import {
  listedSchema,
  nextSurface,
  pinSurface,
  type ToolCallResult,
  type ToolDescriptor,
  type ToolSurface,
  visibleTools,
} from "@openchums/core";
import type { ChumId, SessionId, TaskId } from "@openchums/protocol";
import { registerSecret } from "../util/index.ts";

export interface GatewaySession {
  readonly sessionId: SessionId;
  readonly chumId: ChumId;
  readonly taskId?: TaskId | undefined;
}

export interface GatewayCall {
  readonly session: GatewaySession;
  readonly tool: ToolDescriptor;
  readonly arguments: Readonly<Record<string, unknown>>;
  readonly capabilityVersion: number;
}

export interface GatewayOptions {
  /** The tools this session may use now (§4.4 intersection). Re-read on every listing and every call. */
  readonly permitted: (session: GatewaySession) => readonly ToolDescriptor[];
  /** Runs a call to a visible tool. S-051 supplies the action pipeline. */
  readonly dispatch: (call: GatewayCall) => Promise<ToolCallResult>;
  /** Default 127.0.0.1. Never bind a non-loopback address. */
  readonly host?: string;
  /** Default 0 (an ephemeral port). */
  readonly port?: number;
  readonly version?: string;
}

export interface OpenedGatewaySession {
  readonly url: string;
  readonly token: string;
  readonly surface: ToolSurface;
}

interface Entry {
  readonly session: GatewaySession;
  readonly tokenDigest: Buffer;
  surface: ToolSurface;
}

const LOOPBACK = new Set(["127.0.0.1", "::1", "localhost"]);
const PATH = /^\/mcp\/([A-Za-z0-9_-]{1,128})$/;

const digest = (token: string): Buffer => createHash("sha256").update(token, "utf8").digest();

function plain(
  res: ServerResponse,
  status: number,
  message: string,
  headers: Record<string, string> = {},
): void {
  res.writeHead(status, { "content-type": "text/plain; charset=utf-8", ...headers });
  res.end(message);
}

const errorResult = (text: string): CallToolResult => ({ content: [{ type: "text", text }], isError: true });

export class Gateway {
  readonly #opts: GatewayOptions;
  readonly #sessions = new Map<string, Entry>();
  readonly #dummy = digest(randomBytes(32).toString("base64url"));
  #http: HttpServer | undefined;
  #base: string | undefined;

  constructor(opts: GatewayOptions) {
    const host = opts.host ?? "127.0.0.1";
    if (!LOOPBACK.has(host)) throw new RangeError(`the gateway binds loopback only, not ${host}`);
    this.#opts = opts;
  }

  async start(): Promise<void> {
    if (this.#http) return;
    const host = this.#opts.host ?? "127.0.0.1";
    const http = createServer((req, res) => {
      this.#handle(req, res).catch(() => {
        if (!res.headersSent) plain(res, 500, "gateway error");
        else res.end();
      });
    });
    await new Promise<void>((resolve, reject) => {
      http.once("error", reject);
      http.listen(this.#opts.port ?? 0, host, () => resolve());
    });
    const { port } = http.address() as AddressInfo;
    this.#http = http;
    this.#base = `http://${host.includes(":") ? `[${host}]` : host}:${port}`;
  }

  get url(): string {
    if (!this.#base) throw new Error("gateway not started");
    return this.#base;
  }

  async stop(): Promise<void> {
    const http = this.#http;
    this.#http = undefined;
    this.#sessions.clear();
    if (!http) return;
    http.closeAllConnections();
    await new Promise<void>((resolve) => http.close(() => resolve()));
  }

  /** Issues a token and pins the session's first capability version. */
  openSession(session: GatewaySession): OpenedGatewaySession {
    if (this.#sessions.has(session.sessionId))
      throw new Error(`gateway session ${session.sessionId} is open`);
    if (!PATH.test(`/mcp/${session.sessionId}`)) throw new RangeError("session id is not URL-safe");
    const token = randomBytes(32).toString("base64url");
    registerSecret(token);
    const surface = pinSurface(this.#opts.permitted(session));
    this.#sessions.set(session.sessionId, { session, tokenDigest: digest(token), surface });
    return { url: `${this.url}/mcp/${session.sessionId}`, token, surface };
  }

  /** Pins newly permitted tools as the next capability version (unchanged set: same version). */
  refreshCapabilities(sessionId: SessionId): ToolSurface {
    const e = this.#sessions.get(sessionId);
    if (!e) throw new Error(`gateway session ${sessionId} is not open`);
    e.surface = nextSurface(e.surface, this.#opts.permitted(e.session));
    return e.surface;
  }

  surface(sessionId: SessionId): ToolSurface | undefined {
    return this.#sessions.get(sessionId)?.surface;
  }

  /** Revokes the token. Requests already being served finish; every later request is refused. */
  closeSession(sessionId: SessionId): void {
    this.#sessions.delete(sessionId);
  }

  #authorized(req: IncomingMessage, entry: Entry | undefined): boolean {
    const h = req.headers.authorization;
    const m = typeof h === "string" ? /^Bearer\s+(\S+)$/.exec(h) : null;
    const presented = digest(m?.[1] ?? "");
    const expected = entry?.tokenDigest ?? this.#dummy;
    return timingSafeEqual(presented, expected) && entry !== undefined && m !== null;
  }

  async #handle(req: IncomingMessage, res: ServerResponse): Promise<void> {
    const path = (req.url ?? "/").split("?")[0]!;
    const m = PATH.exec(path);
    if (!m) return plain(res, 404, "not found");
    const entry = this.#sessions.get(m[1]!);
    if (!this.#authorized(req, entry)) {
      return plain(res, 401, "unauthorized", { "www-authenticate": 'Bearer realm="openchums-gateway"' });
    }
    // Stateless: no standalone SSE stream and no session to delete.
    if (req.method !== "POST") return plain(res, 405, "method not allowed", { allow: "POST" });

    const port = new URL(this.url).port;
    const server = this.#mcpServer(entry!);
    const transport = new StreamableHTTPServerTransport({
      sessionIdGenerator: undefined,
      enableJsonResponse: true,
      enableDnsRebindingProtection: true,
      allowedHosts: [`127.0.0.1:${port}`, `localhost:${port}`, `[::1]:${port}`],
    });
    res.on("close", () => {
      void transport.close();
      void server.close();
    });
    await server.connect(transport);
    await transport.handleRequest(req, res);
  }

  #mcpServer(entry: Entry): Server {
    const server = new Server(
      { name: "openchums-gateway", version: this.#opts.version ?? "0.0.0" },
      { capabilities: { tools: { listChanged: false } } },
    );
    const visible = (): ToolDescriptor[] => {
      // A session closed after this request was accepted sees nothing.
      if (this.#sessions.get(entry.session.sessionId) !== entry) return [];
      return visibleTools(entry.surface, this.#opts.permitted(entry.session));
    };
    server.setRequestHandler(ListToolsRequestSchema, () => ({
      tools: visible().map((t): Tool => {
        const s = listedSchema(t);
        return { ...s, inputSchema: s.inputSchema as Tool["inputSchema"] };
      }),
    }));
    server.setRequestHandler(CallToolRequestSchema, async (request): Promise<CallToolResult> => {
      const name = request.params.name;
      const tool = visible().find((t) => t.name === name);
      if (!tool) {
        return errorResult(
          `The tool ${name} is not available in this session. It may have been revoked; do not retry it.`,
        );
      }
      const r = await this.#opts.dispatch({
        session: entry.session,
        tool,
        arguments: request.params.arguments ?? {},
        capabilityVersion: entry.surface.version,
      });
      return {
        content: [...r.content] as CallToolResult["content"],
        isError: r.isError,
        ...(r.structuredContent !== undefined
          ? { structuredContent: r.structuredContent as Record<string, unknown> }
          : {}),
      };
    });
    return server;
  }
}
