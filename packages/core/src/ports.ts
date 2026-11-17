/**
 * Port interfaces (S-023). Outer layers implement them: the SQLite store, the engine adapters (fake engine,
 * Codex bridge), connector clients and notifiers. Core and services depend only on these.
 *
 * Repository ports are synchronous: the store is SQLite through `node:sqlite`, which is synchronous, and
 * `Transactor.transaction` makes multi-step writes atomic. Engine, connector and notifier ports are async.
 */
import type {
  Action,
  ActionId,
  Alert,
  AlertId,
  ApprovalDecision,
  Artifact,
  AuditEntry,
  Chum,
  ChumId,
  ConnectorInstall,
  ContinuationState,
  EffectClass,
  EngineCapabilities,
  EngineEvent,
  EpochMs,
  Event,
  Grant,
  GrantId,
  Lease,
  LeaseName,
  MemoryId,
  MemoryRecord,
  Message,
  ModelRoute,
  PromptPrefixVersion,
  Responsibility,
  Session,
  SessionId,
  SessionSpec,
  Sha256,
  SkillVersion,
  Task,
  TaskId,
  TaskState,
  Trigger,
  TriggerId,
  TurnInput,
  UsageRecord,
} from "@openchums/protocol";
import type { AcquireResult } from "./lease.ts";
import type { MemoryWrite } from "./memory.ts";

// ── Persistence ───────────────────────────────────────────────────────────────────────────────────

export interface Transactor {
  /** Runs `fn` atomically. Nested calls join the outer transaction. */
  transaction<T>(fn: () => T): T;
}

export interface ChumRepository {
  insert(chum: Chum): void;
  update(chum: Chum): void;
  get(id: ChumId): Chum | undefined;
  list(): Chum[];
}

export interface ResponsibilityRepository {
  insert(r: Responsibility): void;
  listByChum(chumId: ChumId): Responsibility[];
}

export interface TriggerRepository {
  insert(t: Trigger): void;
  update(t: Trigger): void;
  get(id: TriggerId): Trigger | undefined;
  listByChum(chumId: ChumId): Trigger[];
  listEnabled(): Trigger[];
  /** Scheduler bookkeeping: the instant up to which this trigger has been evaluated. */
  getEvaluatedUntil(id: TriggerId): EpochMs | undefined;
  setEvaluatedUntil(id: TriggerId, at: EpochMs): void;
}

export interface EventRepository {
  /** Inserts unless (source, external_id) already exists. Returns whether this delivery was new (INV-08). */
  insertIfNew(e: Event): boolean;
  getBySourceExternalId(source: string, externalId: string): Event | undefined;
}

export interface TaskRepository {
  /** Inserts unless the idempotency key exists; returns the existing task in that case (INV-08). */
  insertIfNew(t: Task): { task: Task; created: boolean };
  update(t: Task): void;
  get(id: TaskId): Task | undefined;
  getByIdempotencyKey(key: string): Task | undefined;
  listByState(states: readonly TaskState[], chumId?: ChumId): Task[];
}

export interface LeaseRepository {
  /** All-or-nothing acquisition, atomically against the persisted table. */
  acquire(names: readonly LeaseName[], holder: TaskId, now: EpochMs, ttlMs: number): AcquireResult;
  heartbeat(holder: TaskId, now: EpochMs, ttlMs: number): boolean;
  release(holder: TaskId): void;
  /** Removes expired leases, returning them. */
  expire(now: EpochMs): Lease[];
  list(): Lease[];
}

export interface SessionRepository {
  insert(s: Session): void;
  update(s: Session): void;
  get(id: SessionId): Session | undefined;
  listByChum(chumId: ChumId): Session[];
  listByTask(taskId: TaskId): Session[];
  /** The Chum's foreground conversation session pointer (§7.3). */
  getForeground(chumId: ChumId): SessionId | undefined;
  setForeground(chumId: ChumId, sessionId: SessionId | undefined): void;
}

export interface MessageRepository {
  /** Assigns the next gap-free per-Chum sequence number (§12.2). */
  append(m: Omit<Message, "seq">): Message;
  listByChum(chumId: ChumId, afterSeq?: number, limit?: number): Message[];
  listBySession(sessionId: SessionId): Message[];
}

/** One entry of the per-Chum client event stream (§12.2): every state change, gap-free and resumable. */
export interface StreamEvent {
  readonly chumId: ChumId;
  readonly seq: number;
  readonly at: EpochMs;
  readonly kind: string;
  readonly data: Readonly<Record<string, unknown>>;
}

export interface EventStream {
  publish(chumId: ChumId, kind: string, data: Readonly<Record<string, unknown>>, at: EpochMs): StreamEvent;
  since(chumId: ChumId, afterSeq: number, limit?: number): StreamEvent[];
}

export interface MemoryRepository {
  activeFor(chumId: ChumId, subjectKey: string): MemoryRecord | undefined;
  /** Applies a planned write atomically; the database enforces one active record per subject. */
  apply(write: MemoryWrite): void;
  /** Active records only; deterministic for a fixed store and query (§8.2). Does not mutate. */
  search(chumId: ChumId, query: string, limit: number): MemoryRecord[];
  /** Records retrieval use, which feeds ranking. */
  markUsed(ids: readonly MemoryId[], at: EpochMs): void;
  /** History of a subject, newest first, including superseded records. */
  history(chumId: ChumId, subjectKey: string): MemoryRecord[];
  get(id: MemoryId): MemoryRecord | undefined;
  /** Real deletion (§8.2); callers add a contentless audit entry. */
  delete(id: MemoryId): void;
}

export interface SkillStore {
  /** Writes an immutable version; rewriting an existing (chum, name, version) fails. */
  put(skill: SkillVersion, files: ReadonlyMap<string, Uint8Array>): void;
  get(chumId: ChumId, name: string, version: number): SkillVersion | undefined;
  list(chumId: ChumId, name?: string): SkillVersion[];
  updateStatus(skill: SkillVersion): void;
  readFile(chumId: ChumId, name: string, version: number, path: string): Uint8Array;
}

export interface ArtifactStore {
  /** Content-addressed; storing identical bytes twice is a no-op returning the same hash. */
  put(chumId: ChumId, bytes: Uint8Array, meta: Omit<Artifact, "sha256" | "chumId" | "size">): Artifact;
  /** Verifies the hash on read. */
  get(chumId: ChumId, sha256: Sha256): { artifact: Artifact; bytes: Uint8Array } | undefined;
}

export interface ActionRepository {
  insert(a: Action): void;
  update(a: Action): void;
  get(id: ActionId): Action | undefined;
  listByState(states: readonly Action["state"][], chumId?: ChumId): Action[];
  /** Executions under a grant since an instant (for daily limits). */
  countExecutedUnderGrant(grantId: GrantId, since: EpochMs): number;
}

export interface GrantRepository {
  insert(g: Grant): void;
  update(g: Grant): void;
  get(id: GrantId): Grant | undefined;
  listActive(chumId: ChumId, now: EpochMs): Grant[];
}

export interface AlertRepository {
  insert(a: Alert): void;
  update(a: Alert): void;
  get(id: AlertId): Alert | undefined;
  listByChum(chumId: ChumId, states?: readonly Alert["state"][]): Alert[];
}

export interface ConnectorRepository {
  insert(c: ConnectorInstall): void;
  update(c: ConnectorInstall): void;
  get(id: ConnectorInstall["id"]): ConnectorInstall | undefined;
  list(): ConnectorInstall[];
}

export interface AuditLog {
  /** Append-only: there is no update or delete. */
  append(entry: AuditEntry): void;
  list(filter?: { what?: string; since?: EpochMs }): AuditEntry[];
}

export interface UsageRepository {
  insert(u: UsageRecord): void;
  list(filter: { chumId?: ChumId; taskId?: TaskId; since?: EpochMs }): UsageRecord[];
}

export interface RoutingRepository {
  insertRoute(r: ModelRoute): void;
  routesBySession(sessionId: SessionId): ModelRoute[];
  routesByTask(taskId: TaskId): ModelRoute[];
  /** Prefix versions are immutable; inserting an identical fingerprint returns the existing version. */
  internPrefixVersion(p: PromptPrefixVersion): PromptPrefixVersion;
  getPrefixVersion(id: PromptPrefixVersion["id"]): PromptPrefixVersion | undefined;
  saveContinuation(c: ContinuationState): void;
  continuations(sessionId: SessionId): ContinuationState[];
}

/** Secrets live outside SQLite (INV-05). Values are returned only to trusted runtime code, never to sessions. */
export interface SecretStore {
  set(ref: string, value: Uint8Array): void;
  get(ref: string): Uint8Array | undefined;
  delete(ref: string): void;
  has(ref: string): boolean;
}

// ── Engine (§4.3) ─────────────────────────────────────────────────────────────────────────────────

export interface EngineSession {
  send(input: TurnInput): AsyncIterable<EngineEvent>;
  /** E3: answers an engine-side approval request with the runtime's policy decision. */
  answerApproval(requestId: string, decision: ApprovalDecision): Promise<void>;
  interrupt(): Promise<void>;
  close(): Promise<void>;
}

export interface AgentEngine {
  capabilities(): Promise<EngineCapabilities>;
  startSession(spec: SessionSpec): Promise<EngineSession>;
}

// ── Connectors and notification ──────────────────────────────────────────────────────────────────

export interface ToolCallResult {
  /** Standard MCP content, passed through as data (INV-04: it carries no authority). */
  readonly content: readonly unknown[];
  readonly isError: boolean;
  readonly structuredContent?: unknown;
}

export interface ConnectorToolCall {
  readonly connector: string;
  readonly tool: string;
  readonly arguments: Readonly<Record<string, unknown>>;
  /** INV-08: passed to the connector, which should pass it to the provider. */
  readonly idempotencyKey: string;
  readonly effect: EffectClass;
}

export type ReconcileOutcome = "succeeded" | "not_found" | "unknown";

export interface ConnectorClient {
  callTool(call: ConnectorToolCall): Promise<ToolCallResult>;
  /** Looks for the effect of an `in_doubt` action (e.g. a sent message by idempotency header). */
  reconcile(call: ConnectorToolCall): Promise<ReconcileOutcome>;
}

export interface Notifier {
  /** Delivery may fail; the alert itself is already stored and is never lost. */
  notify(alert: Alert): Promise<void>;
}
