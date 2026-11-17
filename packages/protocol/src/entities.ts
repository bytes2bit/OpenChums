/**
 * Entity schemas: one per row of the SPEC §5 data model. Persisted rows and Client API payloads use these.
 * INV-05: no entity has a field for a credential value; accounts are referenced by opaque refs only.
 */
import { z } from "zod";
import { BlockedReason } from "./errors.ts";
import {
  ActionId,
  AlertId,
  AuditId,
  ChumId,
  ClientId,
  ConnectorInstallId,
  EventId,
  GrantId,
  LeaseId,
  MemoryId,
  MessageId,
  PrefixVersionId,
  ResponsibilityId,
  RouteId,
  SessionId,
  Sha256,
  TaskId,
  TriggerId,
  TurnId,
} from "./ids.ts";
import { DurationMs, EpochMs, Locale, TimeZone } from "./time.ts";

// ── Shared value types ─────────────────────────────────────────────────────────────────────────────

/** Skill names are portable lowercase slugs. */
export const SkillName = z.string().regex(/^[a-z0-9][a-z0-9-]{0,63}$/, "expected a lowercase skill slug");
export type SkillName = z.infer<typeof SkillName>;

/** Skill versions are positive integers, immutable once written (§9.1). */
export const SkillVersionNumber = z.number().int().positive();
export type SkillVersionNumber = z.infer<typeof SkillVersionNumber>;

export const SkillPin = z.object({ name: SkillName, version: SkillVersionNumber }).strict();
export type SkillPin = z.infer<typeof SkillPin>;

/** Namespaced tool names: `connector.tool`, runtime tools under `chum.` (§4.4). */
export const ToolName = z
  .string()
  .regex(/^[a-z][a-z0-9_-]*(\.[a-z][a-z0-9_-]*)+$/, "expected a namespaced tool name such as files.read");
export type ToolName = z.infer<typeof ToolName>;

/** Named contended resources: `file:<path>`, `report:<id>`, `device:<id>/desktop`, `sap:<session>` (§6.3). */
export const LeaseName = z.string().regex(/^[a-z][a-z0-9_-]*:.+$/, "expected <kind>:<resource>");
export type LeaseName = z.infer<typeof LeaseName>;

/** Dotted stable subject identifiers such as `report.daily.input_folder` (§8.1). */
export const SubjectKey = z.string().regex(/^[a-z0-9_]+(\.[a-z0-9_]+)*$/, "expected a dotted lowercase key");
export type SubjectKey = z.infer<typeof SubjectKey>;

/** §10.1 effect classes, ordered from least to most consequential. */
export const EffectClass = z.enum([
  "read",
  "internal",
  "egress",
  "external.reversible",
  "external.irreversible",
]);
export type EffectClass = z.infer<typeof EffectClass>;

/** Opaque reference to an account held by the runtime secret store. Never the secret itself (INV-05). */
export const AccountRef = z.string().regex(/^acct:[a-z0-9][a-z0-9._:-]{0,127}$/, "expected acct:<ref>");
export type AccountRef = z.infer<typeof AccountRef>;

const Title = z.string().min(1).max(200);
const NonNegInt = z.number().int().nonnegative();
const JsonObject = z.record(z.string(), z.unknown());

// ── Chum, responsibility, trigger, event ──────────────────────────────────────────────────────────

export const Chum = z
  .object({
    id: ChumId,
    name: z.string().min(1).max(80),
    timezone: TimeZone,
    locale: Locale,
    paused: z.boolean(),
    /** Client-owned presentation data. The core stores it and never interprets it (§5, INV-14). */
    appearance: JsonObject.optional(),
    createdAt: EpochMs,
  })
  .strict();
export type Chum = z.infer<typeof Chum>;

export const Responsibility = z
  .object({
    id: ResponsibilityId,
    chumId: ChumId,
    title: Title,
    description: z.string().max(4000),
    triggerIds: z.array(TriggerId),
    skillNames: z.array(SkillName),
  })
  .strict();
export type Responsibility = z.infer<typeof Responsibility>;

export const TriggerKind = z.enum(["schedule", "event", "file", "deadline", "manual"]);
export type TriggerKind = z.infer<typeof TriggerKind>;

/** Five-field cron (minute hour day-of-month month day-of-week), evaluated in the Chum's time zone. */
export const CronExpression = z
  .string()
  .regex(/^\s*\S+\s+\S+\s+\S+\s+\S+\s+\S+\s*$/, "expected a five-field cron expression");

export const TriggerSpec = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("schedule"), cron: CronExpression }).strict(),
  z
    .object({
      kind: z.literal("event"),
      source: z.string().min(1),
      eventType: z.string().min(1),
      /** Exact-match filters on top-level payload fields. */
      filter: z.record(z.string(), z.union([z.string(), z.number(), z.boolean()])).optional(),
    })
    .strict(),
  z.object({ kind: z.literal("file"), source: z.string().min(1), pattern: z.string().min(1) }).strict(),
  z.object({ kind: z.literal("deadline"), at: EpochMs, leadMs: DurationMs }).strict(),
  z.object({ kind: z.literal("manual") }).strict(),
]);
export type TriggerSpec = z.infer<typeof TriggerSpec>;

export const Triage = z.enum(["none", "model"]);
export type Triage = z.infer<typeof Triage>;

export const Trigger = z
  .object({
    id: TriggerId,
    chumId: ChumId,
    spec: TriggerSpec,
    /**
     * Which event field identifies duplicate deliveries. Defaults to the event's external id; schedules dedupe on
     * the scheduled fire time (§6.2).
     */
    dedupeKey: z.string().min(1).default("externalId"),
    /** Events in the same tumbling window (aligned to the epoch) are batched into one task. 0 = no batching. */
    batchWindowMs: DurationMs.default(0),
    triage: Triage.default("none"),
    enabled: z.boolean().default(true),
    /** Skill the created task should pin, if the trigger is bound to one. */
    skill: SkillName.optional(),
    title: Title,
  })
  .strict();
export type Trigger = z.infer<typeof Trigger>;

export const Event = z
  .object({
    id: EventId,
    source: z.string().min(1),
    type: z.string().min(1),
    externalId: z.string().min(1),
    /** Small structured payload. Large payloads are artifacts referenced by `payloadRef`. */
    payload: JsonObject.optional(),
    payloadRef: Sha256.optional(),
    receivedAt: EpochMs,
  })
  .strict();
export type Event = z.infer<typeof Event>;

// ── Tasks and sessions ────────────────────────────────────────────────────────────────────────────

export const TaskState = z.enum([
  "queued",
  "ready",
  "running",
  "waiting_input",
  "waiting_approval",
  "blocked",
  "succeeded",
  "failed",
  "cancelled",
]);
export type TaskState = z.infer<typeof TaskState>;

export const BlockedInfo = z.object({ reason: BlockedReason, message: z.string().min(1) }).strict();
export type BlockedInfo = z.infer<typeof BlockedInfo>;

export const TaskBudget = z
  .object({
    /** Total input+output tokens across all model roles for this task. */
    tokens: NonNegInt.optional(),
    specialistCalls: NonNegInt.optional(),
    turns: NonNegInt.optional(),
    retries: NonNegInt.optional(),
    wallClockMs: DurationMs.optional(),
  })
  .strict();
export type TaskBudget = z.infer<typeof TaskBudget>;

/** Model roles (§7.5). Configuration maps roles to model families; Astra is not a family. */
export const ModelRole = z.enum(["base", "specialist_code", "specialist_analysis"]);
export type ModelRole = z.infer<typeof ModelRole>;

export const ModelFamily = z.enum(["luna", "terra", "sol"]);
export type ModelFamily = z.infer<typeof ModelFamily>;

/**
 * Reasoning effort. Upstream Codex knows none/minimal/low/medium/high/xhigh/max/ultra/persistent and accepts
 * model-defined values, so this is an open slug validated against account capabilities at runtime (E6).
 */
export const Effort = z.string().regex(/^[a-z][a-z0-9_-]{0,31}$/);
export type Effort = z.infer<typeof Effort>;

export const RoutePolicy = z
  .object({
    allowedRoles: z.array(ModelRole).min(1).default(["base", "specialist_code", "specialist_analysis"]),
    maxEscalations: NonNegInt.default(2),
  })
  .strict();
export type RoutePolicy = z.infer<typeof RoutePolicy>;

export const Task = z
  .object({
    id: TaskId,
    chumId: ChumId,
    triggerId: TriggerId.optional(),
    parentId: TaskId.optional(),
    idempotencyKey: z.string().min(1).max(512),
    title: Title,
    state: TaskState,
    blocked: BlockedInfo.optional(),
    skillPin: SkillPin.optional(),
    ownerSessionId: SessionId.optional(),
    leases: z.array(LeaseName),
    budget: TaskBudget,
    routePolicy: RoutePolicy,
    /** Structured task brief inputs (small); large inputs are artifacts. */
    input: JsonObject.optional(),
    outcome: z
      .object({ summary: z.string(), artifacts: z.array(Sha256).default([]) })
      .strict()
      .optional(),
    createdAt: EpochMs,
    updatedAt: EpochMs,
  })
  .strict()
  .refine((t) => (t.state === "blocked") === (t.blocked !== undefined), {
    message: "a blocked task carries exactly one blocked reason; other states carry none",
    path: ["blocked"],
  });
export type Task = z.infer<typeof Task>;

export const SessionKind = z.enum(["conversation", "learning", "task", "maintenance"]);
export type SessionKind = z.infer<typeof SessionKind>;

export const SessionState = z.enum(["active", "parked", "closed", "archived"]);
export type SessionState = z.infer<typeof SessionState>;

/** A disposable provider continuation for one model family (§7.6). Losing it loses no durable state. */
export const ContinuationRef = z.object({ family: ModelFamily, ref: z.string().min(1).max(512) }).strict();
export type ContinuationRef = z.infer<typeof ContinuationRef>;

export const HandoffNote = z
  .object({
    goal: z.string(),
    state: z.string(),
    decisions: z.array(z.string()),
    openQuestions: z.array(z.string()),
  })
  .strict();
export type HandoffNote = z.infer<typeof HandoffNote>;

export const Session = z
  .object({
    id: SessionId,
    chumId: ChumId,
    kind: SessionKind,
    taskId: TaskId.optional(),
    state: SessionState,
    tainted: z.boolean(),
    /** Opaque engine thread reference; a resume optimisation only (E5). */
    engineRef: z.string().max(512).optional(),
    continuations: z.array(ContinuationRef),
    prefixVersionId: PrefixVersionId.optional(),
    /** Session this one continues after rotation. */
    previousSessionId: SessionId.optional(),
    handoff: HandoffNote.optional(),
    turns: NonNegInt,
    createdAt: EpochMs,
    closedAt: EpochMs.optional(),
  })
  .strict()
  .refine((s) => s.kind !== "task" || s.taskId !== undefined, {
    message: "task sessions belong to a task",
    path: ["taskId"],
  });
export type Session = z.infer<typeof Session>;

// ── Routing, prefixes, usage ──────────────────────────────────────────────────────────────────────

export const RouteReason = z.enum([
  "routine",
  "task_requirement",
  "skill_requirement",
  "validation_failure",
  "user_request",
  "ambiguous_classification",
  "return_to_base",
]);
export type RouteReason = z.infer<typeof RouteReason>;

export const ModelRoute = z
  .object({
    id: RouteId,
    sessionId: SessionId,
    taskId: TaskId.optional(),
    role: ModelRole,
    family: ModelFamily,
    /** Transport identifier resolved from configuration and account capabilities, never guessed (§4.7). */
    resolvedModelId: z
      .string()
      .min(1)
      .refine((id) => !/astra/i.test(id), "Astra is never selectable (INV-18)"),
    effort: Effort,
    reason: RouteReason,
    detail: z.string().max(1000).optional(),
    budget: TaskBudget,
    continuationRef: z.string().max(512).optional(),
    createdAt: EpochMs,
  })
  .strict();
export type ModelRoute = z.infer<typeof ModelRoute>;

export const PromptPrefixVersion = z
  .object({
    id: PrefixVersionId,
    chumId: ChumId,
    profileHash: Sha256,
    instructionsHash: Sha256,
    skillPins: z.array(SkillPin),
    toolSchemaHash: Sha256,
    serializationVersion: z.number().int().positive(),
    createdAt: EpochMs,
  })
  .strict();
export type PromptPrefixVersion = z.infer<typeof PromptPrefixVersion>;

/**
 * A usage counter whose provenance is explicit: provider-reported, locally estimated, or unavailable.
 * Unavailable is never zero (E4, §15.2).
 */
export const Metric = z.discriminatedUnion("availability", [
  z.object({ availability: z.literal("provider"), value: NonNegInt }).strict(),
  z.object({ availability: z.literal("estimated"), value: NonNegInt }).strict(),
  z.object({ availability: z.literal("unavailable") }).strict(),
]);
export type Metric = z.infer<typeof Metric>;

export const UsageCategory = z.enum(["execution", "learning", "maintenance", "routing"]);
export type UsageCategory = z.infer<typeof UsageCategory>;

export const UsageRecord = z
  .object({
    turnId: TurnId,
    sessionId: SessionId,
    chumId: ChumId,
    taskId: TaskId.optional(),
    /** The routine (trigger) this turn served, for G2 drift reporting. */
    routineId: TriggerId.optional(),
    category: UsageCategory,
    family: ModelFamily,
    modelId: z.string().min(1),
    effort: Effort,
    /**
     * Normalised so the parts never overlap: input processed = inputTokens (uncached) + cacheReadTokens +
     * cacheWriteTokens; outputTokens includes reasoning, and reasoningTokens is a breakdown of it, never added.
     */
    inputTokens: Metric,
    outputTokens: Metric,
    cacheReadTokens: Metric,
    cacheWriteTokens: Metric,
    reasoningTokens: Metric,
    /** Provider quota information where exposed; never credentials or prompt bodies. */
    quotaSnapshot: JsonObject.optional(),
    recordedAt: EpochMs,
  })
  .strict();
export type UsageRecord = z.infer<typeof UsageRecord>;

// ── Conversation, memory, skills, artifacts ──────────────────────────────────────────────────────

export const MessageRole = z.enum(["user", "chum", "system"]);
export type MessageRole = z.infer<typeof MessageRole>;

/** Short text is inline; long content is an artifact reference. */
export const MessageContent = z.union([
  z.object({ text: z.string().max(32_000) }).strict(),
  z.object({ ref: Sha256 }).strict(),
]);
export type MessageContent = z.infer<typeof MessageContent>;

export const Message = z
  .object({
    id: MessageId,
    chumId: ChumId,
    /** Per-Chum, gap-free, monotonically increasing (§12.2). */
    seq: z.number().int().positive(),
    sessionId: SessionId,
    role: MessageRole,
    content: MessageContent,
    clientId: ClientId.optional(),
    createdAt: EpochMs,
  })
  .strict();
export type Message = z.infer<typeof Message>;

export const MemoryKind = z.enum(["fact", "preference", "episode"]);
export type MemoryKind = z.infer<typeof MemoryKind>;

/** §8.1 epistemic labels, ordered from strongest to weakest provenance for ceilings. */
export const EpistemicLabel = z.enum(["observed", "user_stated", "external_claim", "inferred", "forecast"]);
export type EpistemicLabel = z.infer<typeof EpistemicLabel>;

export const MemoryScope = z
  .string()
  .regex(
    /^(chum|responsibility:resp_[0-9a-z]{6,48}|skill:[a-z0-9][a-z0-9-]{0,63})$/,
    "expected chum | responsibility:<id> | skill:<name>",
  );
export type MemoryScope = z.infer<typeof MemoryScope>;

export const ProvenanceRef = z
  .object({
    kind: z.enum(["session", "message", "artifact", "connector_resource"]),
    ref: z.string().min(1).max(1024),
  })
  .strict();
export type ProvenanceRef = z.infer<typeof ProvenanceRef>;

export const MemoryRecord = z
  .object({
    id: MemoryId,
    chumId: ChumId,
    kind: MemoryKind,
    subjectKey: SubjectKey,
    statement: z.string().min(1).max(1000),
    epistemic: EpistemicLabel,
    provenance: z.array(ProvenanceRef).min(1),
    scope: MemoryScope,
    supersededBy: MemoryId.optional(),
    createdAt: EpochMs,
    lastUsedAt: EpochMs.optional(),
  })
  .strict();
export type MemoryRecord = z.infer<typeof MemoryRecord>;

export const SkillStatus = z.enum(["draft", "provisional", "verified", "retired"]);
export type SkillStatus = z.infer<typeof SkillStatus>;

const NamedDescription = z.object({ name: z.string().min(1), description: z.string() }).strict();

export const SkillMeta = z
  .object({
    description: z.string().min(1).max(1000),
    inputs: z.array(NamedDescription),
    outputs: z.array(NamedDescription),
    checks: z.array(NamedDescription),
    /** Tools the skill needs. A request, never a grant (§9.6, INV-04). */
    neededTools: z.array(ToolName),
    statusHistory: z.array(
      z.object({ status: SkillStatus, at: EpochMs, note: z.string().optional() }).strict(),
    ),
    provenance: z.array(ProvenanceRef),
  })
  .strict();
export type SkillMeta = z.infer<typeof SkillMeta>;

export const SkillVersion = z
  .object({
    chumId: ChumId,
    name: SkillName,
    version: SkillVersionNumber,
    contentHash: Sha256,
    status: SkillStatus,
    meta: SkillMeta,
    createdAt: EpochMs,
  })
  .strict();
export type SkillVersion = z.infer<typeof SkillVersion>;

export const Artifact = z
  .object({
    sha256: Sha256,
    chumId: ChumId,
    mediaType: z.string().regex(/^[a-z0-9!#$&^_.+-]+\/[a-z0-9!#$&^_.+-]+$/i, "expected a media type"),
    size: NonNegInt,
    provenance: z
      .object({
        inputs: z.array(Sha256),
        skill: SkillPin.optional(),
        scriptHash: Sha256.optional(),
        taskId: TaskId.optional(),
      })
      .strict(),
    createdAt: EpochMs,
  })
  .strict();
export type Artifact = z.infer<typeof Artifact>;

// ── Actions, grants, alerts ───────────────────────────────────────────────────────────────────────

export const ActionState = z.enum([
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
export type ActionState = z.infer<typeof ActionState>;

/** An approval covers exactly one payload hash and expires (§10.4, INV-03). */
export const Approval = z
  .object({ payloadHash: Sha256, clientId: ClientId, approvedAt: EpochMs, expiresAt: EpochMs })
  .strict();
export type Approval = z.infer<typeof Approval>;

export const Action = z
  .object({
    id: ActionId,
    chumId: ChumId,
    taskId: TaskId,
    sessionId: SessionId,
    tool: ToolName,
    effectClass: EffectClass,
    account: AccountRef.optional(),
    destination: z.string().max(2048).optional(),
    payloadHash: Sha256,
    idempotencyKey: z.string().min(1).max(512),
    state: ActionState,
    tainted: z.boolean(),
    approval: Approval.optional(),
    grantId: GrantId.optional(),
    /** Plain-language result or failure; never payload content. */
    outcome: z.string().max(4000).optional(),
    createdAt: EpochMs,
    updatedAt: EpochMs,
  })
  .strict();
export type Action = z.infer<typeof Action>;

export const GrantConstraints = z
  .object({
    /** Exact destinations (recipients, folders, domains). Required for irreversible grants (§10.1). */
    destinations: z.array(z.string().min(1)).optional(),
    account: AccountRef.optional(),
    filenamePattern: z.string().min(1).optional(),
    /** Exact parameter matchers. */
    params: z.record(z.string(), z.union([z.string(), z.number(), z.boolean()])).optional(),
  })
  .strict();
export type GrantConstraints = z.infer<typeof GrantConstraints>;

export const Grant = z
  .object({
    id: GrantId,
    chumId: ChumId,
    tool: ToolName,
    constraints: GrantConstraints,
    effectCeiling: EffectClass,
    expiresAt: EpochMs,
    dailyLimit: z.number().int().positive(),
    allowTainted: z.boolean(),
    /** Grants are created only through the Client API (INV-04). */
    createdByClientId: ClientId,
    createdAt: EpochMs,
    revokedAt: EpochMs.optional(),
  })
  .strict()
  .refine(
    (g) => g.effectCeiling !== "external.irreversible" || (g.constraints.destinations?.length ?? 0) > 0,
    {
      message: "irreversible grants require exact destination constraints",
      path: ["constraints", "destinations"],
    },
  );
export type Grant = z.infer<typeof Grant>;

export const AlertKind = z.enum([
  "approval_request",
  "action_executed",
  "action_in_doubt",
  "finding",
  "blocker",
]);
export type AlertKind = z.infer<typeof AlertKind>;

export const AlertState = z.enum(["unread", "seen", "resolved"]);
export type AlertState = z.infer<typeof AlertState>;

export const Alert = z
  .object({
    id: AlertId,
    chumId: ChumId,
    kind: AlertKind,
    actionId: ActionId.optional(),
    taskId: TaskId.optional(),
    state: AlertState,
    title: Title,
    body: z.string().max(4000),
    createdAt: EpochMs,
  })
  .strict()
  .refine((a) => !["approval_request", "action_executed", "action_in_doubt"].includes(a.kind) || a.actionId, {
    message: "action alerts reference their action",
    path: ["actionId"],
  });
export type Alert = z.infer<typeof Alert>;

// ── Connectors and audit ──────────────────────────────────────────────────────────────────────────

export const TrustTier = z.enum(["builtin", "pinned", "untrusted"]);
export type TrustTier = z.infer<typeof TrustTier>;

export const ConnectorState = z.enum([
  "installed",
  "validated",
  "configured",
  "enabled",
  "degraded",
  "disabled",
  "removed",
]);
export type ConnectorState = z.infer<typeof ConnectorState>;

export const ConnectorInstall = z
  .object({
    id: ConnectorInstallId,
    /** Manifest identity, e.g. `files`. Also the tool namespace. */
    connector: z.string().regex(/^[a-z][a-z0-9_-]{0,63}$/),
    version: z.string().min(1).max(64),
    packageHash: Sha256,
    trustTier: TrustTier,
    state: ConnectorState,
    enabledTools: z.array(ToolName),
    accountRefs: z.array(AccountRef),
    installedAt: EpochMs,
  })
  .strict();
export type ConnectorInstall = z.infer<typeof ConnectorInstall>;

export const AuditActor = z
  .object({
    kind: z.enum(["client", "runtime", "chum", "connector"]),
    id: z.string().min(1).max(256).optional(),
  })
  .strict();
export type AuditActor = z.infer<typeof AuditActor>;

/** Append-only; refs and hashes only, never payload content (§5). */
export const AuditEntry = z
  .object({
    id: AuditId,
    at: EpochMs,
    actor: AuditActor,
    /** Dotted verb such as `grant.create`, `action.execute`, `memory.delete`. */
    what: z.string().regex(/^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$/),
    refs: z.record(z.string(), z.string().max(512)),
    hashes: z.array(Sha256).default([]),
  })
  .strict();
export type AuditEntry = z.infer<typeof AuditEntry>;

// ── Supporting records (not rows of §5, but persisted) ───────────────────────────────────────────

/** A held lease on a named contended resource (§6.3). Installation-wide: a desktop is shared by all Chums. */
export const Lease = z
  .object({
    name: LeaseName,
    leaseId: LeaseId,
    holderTaskId: TaskId,
    acquiredAt: EpochMs,
    heartbeatAt: EpochMs,
    expiresAt: EpochMs,
  })
  .strict()
  .refine((l) => l.expiresAt > l.heartbeatAt && l.heartbeatAt >= l.acquiredAt, {
    message: "acquiredAt <= heartbeatAt < expiresAt",
  });
export type Lease = z.infer<typeof Lease>;

/**
 * Planner state of one model family's continuation inside a session (§7.6). Disposable: losing it costs only
 * cache reuse, never durable state (INV-07, INV-17).
 */
export const ContinuationState = z
  .object({
    sessionId: SessionId,
    family: ModelFamily,
    modelId: z.string().min(1),
    prefixHash: Sha256,
    effort: Effort,
    cacheKey: z.string().regex(/^oc_[0-9a-f]{40}$/),
    turns: NonNegInt,
    tokens: NonNegInt,
    ref: z.string().max(512).optional(),
    generation: NonNegInt,
  })
  .strict();
export type ContinuationState = z.infer<typeof ContinuationState>;

/** Persisted records that support §5 entities. */
export const SUPPORTING_SCHEMAS = { Lease, ContinuationState } as const;
export type SupportingName = keyof typeof SUPPORTING_SCHEMAS;

/** Every §5 entity schema by name: used by doc generation and fixture tests. */
export const ENTITY_SCHEMAS = {
  Chum,
  Responsibility,
  Trigger,
  Event,
  Task,
  Session,
  ModelRoute,
  PromptPrefixVersion,
  UsageRecord,
  Message,
  MemoryRecord,
  SkillVersion,
  Artifact,
  Action,
  Grant,
  Alert,
  ConnectorInstall,
  AuditEntry,
} as const;
export type EntityName = keyof typeof ENTITY_SCHEMAS;
