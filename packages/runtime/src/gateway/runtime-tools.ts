/**
 * Runtime tools in the `chum.` namespace (§4.4): the session's own memory, task, artifacts and a question to the
 * user. They run through the same action pipeline as connector tools (all are `read` or `internal`).
 *
 * INV-04 / INV-05 by construction: there is no tool for approving an action, creating or widening a grant, changing
 * policy or scope, or reading a credential, and `RuntimeToolsDeps` holds no secret store and no grant or policy
 * repository, so no tool here could reach one. Every tool acts only on the calling session's Chum (INV-16) and,
 * for task changes, only on the task that session owns (INV-09).
 */
import {
  type ActionRepository,
  type AlertRepository,
  type ArtifactStore,
  type ConnectorClient,
  type LeaseRepository,
  type MemoryRepository,
  type MessageRepository,
  type Notifier,
  phraseWithLabel,
  planMemoryWrite,
  type TaskRepository,
  type ToolCallResult,
  type ToolDescriptor,
  type Transactor,
  transitionTask,
} from "@openchums/core";
import {
  type Alert,
  type Clock,
  EpistemicLabel,
  type IdGen,
  MemoryKind,
  MemoryScope,
  ProvenanceRef,
  Sha256,
  SubjectKey,
  type ToolName,
} from "@openchums/protocol";
import { z } from "zod";
import type { GatewaySession } from "./server.ts";

export interface RuntimeToolsDeps {
  readonly clock: Clock;
  readonly ids: IdGen;
  readonly tx: Transactor;
  readonly tasks: TaskRepository;
  readonly leases: LeaseRepository;
  readonly actions: ActionRepository;
  readonly memories: MemoryRepository;
  readonly artifacts: ArtifactStore;
  readonly messages: MessageRepository;
  readonly alerts: AlertRepository;
  readonly sessionTainted: (sessionId: GatewaySession["sessionId"]) => boolean;
  /** Whether a message id is a user-authored message of this Chum (memory label ceilings, §8.2). */
  readonly isUserMessage: (chumId: GatewaySession["chumId"], messageId: string) => boolean;
  readonly notifier?: Notifier;
}

const MAX_ARTIFACT_BYTES = 8 * 1024 * 1024;
const MAX_INLINE_READ = 256 * 1024;

const ARGS = {
  "chum.artifact.get": z
    .object({ sha256: Sha256.describe("Content hash of one of your artifacts.") })
    .strict(),
  "chum.artifact.put": z
    .object({
      mediaType: z
        .string()
        .regex(/^[a-z0-9!#$&^_.+-]+\/[a-z0-9!#$&^_.+-]+$/i)
        .describe("Media type, e.g. text/csv."),
      text: z.string().optional().describe("Text content (use this or base64)."),
      base64: z.string().optional().describe("Binary content, base64-encoded (use this or text)."),
      inputs: z.array(Sha256).optional().describe("Hashes of the artifacts this one was derived from."),
    })
    .strict(),
  "chum.ask_user": z
    .object({ question: z.string().min(1).max(4000).describe("One clear question for the user.") })
    .strict(),
  "chum.memory.propose": z
    .object({
      kind: MemoryKind,
      subjectKey: SubjectKey.describe("Stable dotted key, e.g. report.daily.input_folder."),
      statement: z.string().min(1).max(1000),
      epistemic: EpistemicLabel.describe("How you know it. The runtime may lower it, never raise it."),
      provenance: z.array(ProvenanceRef).max(20).optional(),
      scope: MemoryScope.optional(),
    })
    .strict(),
  "chum.memory.search": z
    .object({
      query: z.string().min(1).max(500),
      limit: z.number().int().min(1).max(20).optional(),
    })
    .strict(),
  "chum.task.update": z
    .object({
      status: z
        .enum(["succeeded", "failed", "waiting_input"])
        .describe("succeeded/failed end your task; waiting_input pauses it until the user answers."),
      summary: z.string().min(1).max(4000).describe("Plain-language outcome or what you are waiting for."),
      artifacts: z
        .array(Sha256)
        .max(50)
        .optional()
        .describe("Hashes of artifacts that are the task's output."),
    })
    .strict(),
} as const;

type RuntimeToolName = keyof typeof ARGS;

const DESCRIPTIONS: Readonly<Record<RuntimeToolName, string>> = {
  "chum.artifact.get": "Read one of your stored artifacts by its sha256.",
  "chum.artifact.put": "Store content as an artifact in your private store; returns its sha256.",
  "chum.ask_user": "Ask the user a question. The answer arrives later as a user message.",
  "chum.memory.propose": "Propose a memory about a subject. It replaces the current one for that subject.",
  "chum.memory.search": "Search your memories. Results carry how each one is known.",
  "chum.task.update": "Report your task's outcome, or that it waits for the user's input.",
};

const EFFECTS: Readonly<Record<RuntimeToolName, "read" | "internal">> = {
  "chum.artifact.get": "read",
  "chum.artifact.put": "internal",
  "chum.ask_user": "internal",
  "chum.memory.propose": "internal",
  "chum.memory.search": "read",
  "chum.task.update": "internal",
};

function jsonSchema(schema: z.ZodType): Record<string, unknown> {
  const { $schema: _drop, ...rest } = z.toJSONSchema(schema) as Record<string, unknown>;
  return rest;
}

/** The runtime tools, sorted by name. Enabled for every Chum; the gateway still filters them per session. */
export const RUNTIME_TOOLS: readonly ToolDescriptor[] = (Object.keys(ARGS) as RuntimeToolName[])
  .sort()
  .map((name) => ({
    name: name as ToolName,
    description: DESCRIPTIONS[name],
    inputSchema: jsonSchema(ARGS[name]),
    effect: EFFECTS[name],
  }));

const ok = (text: string, structured?: Record<string, unknown>): ToolCallResult => ({
  content: [{ type: "text", text }],
  isError: false,
  ...(structured ? { structuredContent: structured } : {}),
});
const fail = (text: string): ToolCallResult => ({ content: [{ type: "text", text }], isError: true });

const PENDING_ACTION_STATES = ["proposed", "awaiting_approval", "approved", "executing", "in_doubt"] as const;

/** The executor for the `chum` namespace, bound to one session. */
export function runtimeToolClient(deps: RuntimeToolsDeps, session: GatewaySession): ConnectorClient {
  const handlers: Record<RuntimeToolName, (args: never) => ToolCallResult> = {
    "chum.artifact.get": (a: z.infer<(typeof ARGS)["chum.artifact.get"]>) => {
      const found = deps.artifacts.get(session.chumId, a.sha256);
      if (!found) return fail(`No artifact ${a.sha256} in your store.`);
      const { artifact, bytes } = found;
      const textual = /^text\/|[/+]json$|[/+]xml$|^application\/csv$/i.test(artifact.mediaType);
      const meta = { sha256: artifact.sha256, mediaType: artifact.mediaType, size: artifact.size };
      if (bytes.byteLength > MAX_INLINE_READ) {
        return ok(`Artifact ${a.sha256} is ${bytes.byteLength} bytes; too large to return inline.`, meta);
      }
      return textual
        ? ok(new TextDecoder().decode(bytes), meta)
        : ok(Buffer.from(bytes).toString("base64"), { ...meta, encoding: "base64" });
    },
    "chum.artifact.put": (a: z.infer<(typeof ARGS)["chum.artifact.put"]>) => {
      if ((a.text === undefined) === (a.base64 === undefined))
        return fail("Give exactly one of text or base64.");
      const bytes =
        a.text !== undefined
          ? new TextEncoder().encode(a.text)
          : new Uint8Array(Buffer.from(a.base64!, "base64"));
      if (bytes.byteLength > MAX_ARTIFACT_BYTES) return fail("Artifact too large.");
      const artifact = deps.artifacts.put(session.chumId, bytes, {
        mediaType: a.mediaType,
        provenance: { inputs: a.inputs ?? [], ...(session.taskId ? { taskId: session.taskId } : {}) },
        createdAt: deps.clock.now(),
      });
      return ok(`Stored as ${artifact.sha256}.`, { sha256: artifact.sha256, size: artifact.size });
    },
    "chum.ask_user": (a: z.infer<(typeof ARGS)["chum.ask_user"]>) => {
      const now = deps.clock.now();
      let alert: Alert | undefined;
      deps.tx.transaction(() => {
        deps.messages.append({
          id: deps.ids.next("message"),
          chumId: session.chumId,
          sessionId: session.sessionId,
          role: "chum",
          content: { text: a.question },
          createdAt: now,
        });
        alert = {
          id: deps.ids.next("alert"),
          chumId: session.chumId,
          kind: "blocker",
          ...(session.taskId ? { taskId: session.taskId } : {}),
          state: "unread",
          title: "A question for you",
          body: a.question,
          createdAt: now,
        };
        deps.alerts.insert(alert);
      });
      void deps.notifier?.notify(alert!).catch(() => undefined);
      return ok("Your question was sent. The answer will arrive as a user message.");
    },
    "chum.memory.propose": (a: z.infer<(typeof ARGS)["chum.memory.propose"]>) => {
      const now = deps.clock.now();
      const provenance = [{ kind: "session" as const, ref: session.sessionId }, ...(a.provenance ?? [])];
      const userMessageIds = new Set(
        provenance
          .filter((p) => p.kind === "message" && deps.isUserMessage(session.chumId, p.ref))
          .map((p) => p.ref),
      );
      let label = a.epistemic;
      let outcome = "";
      deps.tx.transaction(() => {
        const write = planMemoryWrite(
          session.chumId,
          deps.memories.activeFor(session.chumId, a.subjectKey),
          {
            kind: a.kind,
            subjectKey: a.subjectKey,
            statement: a.statement,
            epistemic: a.epistemic,
            provenance,
            scope: a.scope ?? "chum",
          },
          { tainted: deps.sessionTainted(session.sessionId), userMessageIds },
          deps.ids.next("memory"),
          now,
        );
        deps.memories.apply(write);
        label = write.record.epistemic;
        outcome = write.kind;
      });
      return ok(`Memory ${outcome}: ${phraseWithLabel(label, a.statement)}`, {
        subjectKey: a.subjectKey,
        epistemic: label,
        write: outcome,
      });
    },
    "chum.memory.search": (a: z.infer<(typeof ARGS)["chum.memory.search"]>) => {
      const found = deps.memories.search(session.chumId, a.query, a.limit ?? 8);
      deps.memories.markUsed(
        found.map((m) => m.id),
        deps.clock.now(),
      );
      const items = found.map((m) => ({
        id: m.id,
        subjectKey: m.subjectKey,
        kind: m.kind,
        epistemic: m.epistemic,
        statement: m.statement,
      }));
      const lines = found.map((m) => `- ${m.subjectKey}: ${phraseWithLabel(m.epistemic, m.statement)}`);
      return ok(lines.length ? lines.join("\n") : "Nothing found.", { memories: items });
    },
    "chum.task.update": (a: z.infer<(typeof ARGS)["chum.task.update"]>) => {
      if (!session.taskId) return fail("This session has no task to update.");
      const task = deps.tasks.get(session.taskId);
      if (!task || task.chumId !== session.chumId) return fail("Your task was not found.");
      if (task.ownerSessionId !== session.sessionId) return fail("This session does not own the task.");
      for (const h of a.artifacts ?? []) {
        if (!deps.artifacts.get(session.chumId, h)) return fail(`No artifact ${h} in your store.`);
      }
      if (a.status === "succeeded") {
        const pending = deps.actions
          .listByState(PENDING_ACTION_STATES, session.chumId)
          .filter((x) => x.taskId === task.id);
        if (pending.length > 0) {
          return fail(`${pending.length} action(s) of this task are not finished; it cannot succeed yet.`);
        }
      }
      const now = deps.clock.now();
      const t = transitionTask(task, a.status, { at: now });
      if (!t.ok) return fail(t.error.message);
      const next =
        a.status === "waiting_input"
          ? t.value.task
          : { ...t.value.task, outcome: { summary: a.summary, artifacts: a.artifacts ?? [] } };
      deps.tx.transaction(() => {
        deps.tasks.update(next);
        if (t.value.effects.includes("release_leases")) deps.leases.release(task.id);
      });
      return ok(`Task is now ${a.status}.`, { taskId: task.id, state: a.status });
    },
  };

  return {
    async callTool(call) {
      const name = `${call.connector}.${call.tool}` as RuntimeToolName;
      const schema = ARGS[name];
      if (!schema) return fail(`Unknown runtime tool ${name}.`);
      const parsed = schema.safeParse(call.arguments);
      if (!parsed.success) {
        return fail(
          `Invalid arguments: ${parsed.error.issues.map((i) => `${i.path.join(".")}: ${i.message}`).join("; ")}`,
        );
      }
      return (handlers[name] as (a: unknown) => ToolCallResult)(parsed.data);
    },
    async reconcile() {
      // Runtime tools never leave the runtime; there is nothing external to reconcile.
      return "not_found";
    },
  };
}
