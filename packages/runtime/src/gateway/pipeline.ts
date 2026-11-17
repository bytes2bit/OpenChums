/**
 * The action pipeline (§10, INV-01, INV-02, INV-03, INV-08): every gateway call is classified, checked against
 * policy and then held, denied, executed, or turned into an approval request.
 *
 *   classify (declared ∪ observed) → policy (§10.2) → [external: write the action first] →
 *     hold   → nothing runs; the action stays `proposed` until `reconsider` (resume, restart)
 *     deny   → `denied`, nothing runs
 *     allow  → read/internal only: runs, no action row, no alert
 *     notify → `approved` under the grant → alert at execution → run with the idempotency key → record
 *     ask    → `awaiting_approval` + approval alert; runs only after `approve` binds to the payload hash
 *
 * Decided here (spec gaps; ADR-0011):
 * - **Outbox payload.** The payload document (`payloadDocument`) is stored as a content-addressed artifact, so its
 *   SHA-256 *is* the payload hash: execution after approval reads verified bytes and re-checks the binding.
 * - **Approval does not block the turn.** An `ask` call returns "awaiting approval" (optionally after a short
 *   `approvalWaitMs`); the user's approval executes the action and its outcome is recorded for the task.
 * - **External actions belong to a task** (`Action.taskId` is required by §5). A session without a task gets a
 *   refusal and no action row.
 * - **Unknown outcome.** A call that throws after `executing` was written becomes `in_doubt` with an alert; it is
 *   reconciled later, never retried (INV-08). A connector-reported error is `failed`.
 * - Read/internal calls are not recorded as actions: they need no approval, alert or reconciliation.
 */
import {
  type ActionContent,
  type ActionRepository,
  type AlertRepository,
  type ArtifactStore,
  type AuditLog,
  type AuthorizedScope,
  actionContentOf,
  actionIdempotencyKey,
  approveAction,
  type ConnectorClient,
  canonicalJson,
  checkApproval,
  checkScope,
  classifyEffect,
  contentOfDocument,
  type DenyRule,
  evaluatePolicy,
  findMatchingGrant,
  type GrantRepository,
  isExternalEffect,
  localDayStart,
  type Notifier,
  type PayloadDocument,
  type PolicyDecision,
  payloadDocument,
  payloadHash,
  type ToolCallResult,
  type ToolDescriptor,
  type Transactor,
  toolNamespace,
  transitionAction,
} from "@openchums/core";
import type {
  Action,
  ActionId,
  ActionState,
  Alert,
  AuditActor,
  Chum,
  ChumId,
  ClientId,
  Clock,
  EffectClass,
  EpochMs,
  Grant,
  IdGen,
  Result,
  SessionId,
  Sha256,
  SkillStatus,
  TaskId,
} from "@openchums/protocol";
import type { Timers } from "../util/index.ts";
import type { GatewayCall, GatewaySession } from "./server.ts";

/** Live control state, read on every call so pauses, revocations and taint apply immediately (§10.7). */
export interface PipelineControl {
  runtimePaused(): boolean;
  chum(chumId: ChumId): Chum | undefined;
  sessionTainted(sessionId: SessionId): boolean;
  /** Status of the skill version the task pinned; undefined when it runs without a skill. */
  skillStatus(taskId: TaskId | undefined): SkillStatus | undefined;
  denyRules(chumId: ChumId): readonly DenyRule[];
  /** What the user authorised this Chum to touch through one namespace (connector or `chum`). */
  scope(chumId: ChumId, namespace: string): AuthorizedScope;
}

export interface ActionPipelineDeps {
  readonly clock: Clock;
  readonly ids: IdGen;
  readonly tx: Transactor;
  readonly actions: ActionRepository;
  readonly grants: GrantRepository;
  readonly alerts: AlertRepository;
  readonly audit: AuditLog;
  readonly artifacts: ArtifactStore;
  readonly control: PipelineControl;
  /**
   * The client serving a namespace for a session: a connector, or the runtime tools for `chum` (which act on the
   * session's own Chum and task). Undefined: unavailable.
   */
  readonly executor: (namespace: string, session: GatewaySession) => ConnectorClient | undefined;
  /** The gateway's own look at the affected resource (e.g. the target file exists). Can only raise the class. */
  readonly observeEffect?: (
    tool: ToolDescriptor,
    content: ActionContent,
    session: GatewaySession,
  ) => Promise<EffectClass | undefined>;
  readonly notifier?: Notifier;
  /** Approval validity after the user approves (§10.4). Default 24 h. */
  readonly approvalTtlMs?: number;
  /** How long an `ask` call waits for a decision before answering "awaiting approval". Default 0. */
  readonly approvalWaitMs?: number;
  readonly timers?: Timers;
}

export interface ApproveInput {
  readonly clientId: ClientId;
  /** The hash the user saw on the approval card (INV-03). */
  readonly payloadHash: Sha256;
  readonly ttlMs?: number;
}

const DAY = 24 * 60 * 60 * 1000;
const OUTCOME_MAX = 4000;

const text = (message: string, isError: boolean, structured?: Record<string, unknown>): ToolCallResult => ({
  content: [{ type: "text", text: message }],
  isError,
  ...(structured ? { structuredContent: structured } : {}),
});

function must<T>(r: Result<T, { message: string }>): T {
  if (!r.ok) throw new Error(r.error.message);
  return r.value;
}

const short = (s: string): string => (s.length > OUTCOME_MAX ? `${s.slice(0, OUTCOME_MAX - 1)}…` : s);

export class ActionPipeline {
  readonly #d: ActionPipelineDeps;
  readonly #waiters = new Map<ActionId, (r: ToolCallResult) => void>();

  constructor(deps: ActionPipelineDeps) {
    this.#d = deps;
  }

  /** The gateway's dispatcher. */
  readonly dispatch = (call: GatewayCall): Promise<ToolCallResult> => this.handle(call);

  async handle(call: GatewayCall): Promise<ToolCallResult> {
    const { session, tool } = call;
    const ns = toolNamespace(tool.name);
    const client = this.#d.executor(ns, session);
    if (!client) {
      return text(`${ns} is unavailable right now; nothing was done.`, true, {
        status: "blocked",
        blockedReason: "connector_unavailable",
      });
    }
    const content = actionContentOf(tool, call.arguments);
    const observed = await this.#d.observeEffect?.(tool, content, session);
    const effect = classifyEffect({ declared: tool.effect, observed });
    const external = isExternalEffect(effect);
    if (external && session.taskId === undefined) {
      return text(
        "External actions run inside a task. Nothing was done; ask the user to make this a task.",
        true,
        { status: "refused" },
      );
    }
    const decision = this.#decide(session, tool, content, effect);
    if (!external) return this.#runInternal(session, tool, content, effect, decision, client);

    const action = this.#record(session, tool, content, effect);
    return this.#advance(action, tool, content, decision, client, true);
  }

  /** The user approves through the Client API (INV-04). Executes the action and returns its final record. */
  async approve(actionId: ActionId, input: ApproveInput): Promise<Action> {
    const now = this.#d.clock.now();
    const action = this.#get(actionId);
    const approved = must(
      approveAction(action, {
        payloadHash: input.payloadHash,
        clientId: input.clientId,
        approvedAt: now,
        expiresAt: (now + (input.ttlMs ?? this.#d.approvalTtlMs ?? DAY)) as EpochMs,
      }),
    );
    this.#d.tx.transaction(() => {
      this.#d.actions.update(approved);
      this.#resolveApprovalAlert(approved);
      this.#auditAction(approved, "action.approve", { kind: "client", id: input.clientId });
    });
    const { content, tool } = this.#load(approved);
    const client = this.#d.executor(toolNamespace(approved.tool), this.#sessionOf(approved));
    const result = client
      ? await this.#execute(approved, tool, content, client, false)
      : this.#unavailable(approved);
    this.#wake(actionId, result);
    return this.#get(actionId);
  }

  /** The user declines (or voids) a pending action through the Client API. */
  deny(actionId: ActionId, clientId: ClientId): Action {
    const action = this.#get(actionId);
    const denied = must(transitionAction(action, "denied", this.#d.clock.now(), "denied by the user"));
    this.#d.tx.transaction(() => {
      this.#d.actions.update(denied);
      this.#resolveApprovalAlert(denied);
      this.#auditAction(denied, "action.deny", { kind: "client", id: clientId });
    });
    this.#wake(
      actionId,
      text("The user declined this action. Nothing was done.", true, { status: "denied" }),
    );
    return denied;
  }

  /**
   * Moves a stalled action forward (resume, connector back, restart):
   * - `proposed` (held while paused, or written just before a crash): policy runs again;
   * - `approved` by the user: executes if the approval is still valid, otherwise the action is voided;
   * - `approved` under a grant: executes only if policy still says `notify`, otherwise it is voided.
   * Every other state is left alone; in particular `in_doubt` is reconciled, never re-executed (INV-08).
   */
  async reconsider(actionId: ActionId): Promise<Action> {
    const action = this.#get(actionId);
    if (action.state !== "proposed" && action.state !== "approved") return action;
    const { content, tool } = this.#load(action);
    const session = this.#sessionOf(action);
    const client = this.#d.executor(toolNamespace(action.tool), session);
    if (!client) return action;
    if (action.state === "approved" && action.approval) {
      const result = await this.#execute(action, tool, content, client, false);
      this.#wake(actionId, result);
      return this.#get(actionId);
    }
    const decision = this.#decide(session, tool, content, action.effectClass);
    if (action.state === "approved") {
      if (decision.mode !== "notify" || decision.grantId !== action.grantId) {
        const voided = must(
          transitionAction(
            action,
            "denied",
            this.#d.clock.now(),
            `grant no longer applies: ${decision.reason}`,
          ),
        );
        this.#d.tx.transaction(() => {
          this.#d.actions.update(voided);
          this.#auditAction(voided, "action.void", { kind: "runtime" });
        });
        return voided;
      }
      await this.#execute(action, tool, content, client, true);
      return this.#get(actionId);
    }
    await this.#advance(action, tool, content, decision, client, false);
    return this.#get(actionId);
  }

  #decide(
    session: GatewaySession,
    tool: ToolDescriptor,
    content: ActionContent,
    effect: EffectClass,
  ): PolicyDecision {
    const c = this.#d.control;
    const now = this.#d.clock.now();
    const chum = c.chum(session.chumId);
    const tainted = c.sessionTainted(session.sessionId);
    const scope = checkScope(
      { account: content.account, destination: content.destination },
      c.scope(session.chumId, toolNamespace(tool.name)),
    );
    let grant: Grant | undefined;
    if (isExternalEffect(effect) && chum) {
      const dayStart = localDayStart(now, chum.timezone);
      grant = findMatchingGrant(
        this.#d.grants.listActive(session.chumId, now),
        {
          chumId: session.chumId,
          tool: tool.name,
          effect,
          account: content.account,
          destination: content.destination,
          filename:
            typeof content.destination === "string" ? content.destination.split("/").at(-1) : undefined,
          params: content.payload as Record<string, unknown>,
          tainted,
          now,
        },
        (g) => this.#d.actions.countExecutedUnderGrant(g.id, dayStart),
      ).grant;
    }
    return evaluatePolicy({
      runtimePaused: c.runtimePaused(),
      chumPaused: chum?.paused ?? true,
      tool: tool.name,
      effect,
      denyRules: c.denyRules(session.chumId),
      scope,
      skillStatus: c.skillStatus(session.taskId),
      tainted,
      grant,
    });
  }

  async #runInternal(
    session: GatewaySession,
    tool: ToolDescriptor,
    content: ActionContent,
    effect: EffectClass,
    decision: PolicyDecision,
    client: ConnectorClient,
  ): Promise<ToolCallResult> {
    if (decision.mode === "hold") {
      return text(`Paused (${decision.reason}); nothing was done.`, true, { status: "held" });
    }
    if (decision.mode === "deny") {
      this.#d.audit.append({
        id: this.#d.ids.next("audit"),
        at: this.#d.clock.now(),
        actor: { kind: "runtime" },
        what: "tool.deny",
        refs: { sessionId: session.sessionId, tool: tool.name, rule: String(decision.rule) },
        hashes: [],
      });
      return text(`Not allowed: ${decision.reason}. Nothing was done.`, true, { status: "denied" });
    }
    try {
      return await client.callTool({
        connector: toolNamespace(tool.name),
        tool: tool.name.slice(toolNamespace(tool.name).length + 1),
        arguments: content.payload as Record<string, unknown>,
        idempotencyKey: actionIdempotencyKey(this.#d.ids.next("action")),
        effect,
      });
    } catch (e) {
      return text(`The ${tool.name} call failed: ${(e as Error).message}`, true, { status: "failed" });
    }
  }

  /** Outbox: the payload artifact and the `proposed` action are written before anything else happens. */
  #record(
    session: GatewaySession,
    tool: ToolDescriptor,
    content: ActionContent,
    effect: EffectClass,
  ): Action {
    const now = this.#d.clock.now();
    const id = this.#d.ids.next("action");
    const hash = payloadHash(content);
    const action: Action = {
      id,
      chumId: session.chumId,
      taskId: session.taskId!,
      sessionId: session.sessionId,
      tool: tool.name,
      effectClass: effect,
      ...(content.account !== undefined ? { account: content.account } : {}),
      ...(content.destination !== undefined ? { destination: short(content.destination) } : {}),
      payloadHash: hash,
      idempotencyKey: actionIdempotencyKey(id),
      state: "proposed",
      tainted: this.#d.control.sessionTainted(session.sessionId),
      createdAt: now,
      updatedAt: now,
    };
    this.#d.tx.transaction(() => {
      const stored = this.#d.artifacts.put(
        session.chumId,
        new TextEncoder().encode(canonicalJson(payloadDocument(content))),
        {
          mediaType: "application/json",
          provenance: { inputs: [], taskId: session.taskId! },
          createdAt: now,
        },
      );
      if (stored.sha256 !== hash) throw new Error("outbox payload hash mismatch");
      this.#d.actions.insert(action);
      this.#auditAction(action, "action.propose", { kind: "chum", id: session.sessionId });
    });
    return action;
  }

  async #advance(
    action: Action,
    tool: ToolDescriptor,
    content: ActionContent,
    decision: PolicyDecision,
    client: ConnectorClient,
    mayWait: boolean,
  ): Promise<ToolCallResult> {
    const now = this.#d.clock.now();
    switch (decision.mode) {
      case "hold":
        return text(`Paused (${decision.reason}); action ${action.id} is held and nothing was done.`, true, {
          status: "held",
          actionId: action.id,
        });
      case "deny": {
        const denied = must(transitionAction(action, "denied", now, `policy: ${decision.reason}`));
        this.#d.tx.transaction(() => {
          this.#d.actions.update(denied);
          this.#auditAction(denied, "action.deny", { kind: "runtime" });
        });
        return text(`Not allowed: ${decision.reason}. Nothing was done.`, true, {
          status: "denied",
          actionId: action.id,
        });
      }
      case "notify": {
        const approved: Action = {
          ...must(transitionAction(action, "approved", now)),
          grantId: decision.grantId!,
        };
        this.#d.actions.update(approved);
        return this.#execute(approved, tool, content, client, true);
      }
      case "allow":
        // Unreachable: policy allows only read/internal, which never get here (INV-02).
        throw new Error(`external action ${action.id} cannot be allowed silently`);
      case "ask":
        break;
    }
    const waiting = must(transitionAction(action, "awaiting_approval", now));
    const alert: Alert = {
      id: this.#d.ids.next("alert"),
      chumId: action.chumId,
      kind: "approval_request",
      actionId: action.id,
      taskId: action.taskId,
      state: "unread",
      title: short(`Approve ${action.tool}${action.destination ? ` → ${action.destination}` : ""}?`).slice(
        0,
        200,
      ),
      body: [
        `Task ${action.taskId} wants to run ${action.tool} (${action.effectClass}).`,
        action.account ? `Account: ${action.account}.` : "",
        `Payload hash: ${action.payloadHash}.`,
        decision.taintFlag ? "Tainted: this session read untrusted content." : "",
        `Why approval is needed: ${decision.reason}.`,
      ]
        .filter(Boolean)
        .join(" "),
      createdAt: now,
    };
    this.#d.tx.transaction(() => {
      this.#d.actions.update(waiting);
      this.#d.alerts.insert(alert);
      this.#auditAction(waiting, "action.request_approval", { kind: "runtime" });
    });
    await this.#notify(alert);

    const pending = text(
      `Waiting for the user's approval of ${action.id}. Nothing has been done yet. Do not retry: the runtime runs it once approved and records the outcome.`,
      false,
      { status: "awaiting_approval", actionId: action.id, payloadHash: action.payloadHash },
    );
    const waitMs = this.#d.approvalWaitMs ?? 0;
    if (!mayWait || waitMs <= 0 || !this.#d.timers) return pending;
    return new Promise<ToolCallResult>((resolve) => {
      const timer = this.#d.timers!.at((now + waitMs) as EpochMs, () => {
        this.#waiters.delete(action.id);
        resolve(pending);
      });
      this.#waiters.set(action.id, (r) => {
        timer.cancel();
        resolve(r);
      });
    });
  }

  async #execute(
    action: Action,
    tool: ToolDescriptor,
    content: ActionContent,
    client: ConnectorClient,
    alertAtExecution: boolean,
  ): Promise<ToolCallResult> {
    const now = this.#d.clock.now();
    if (action.approval) {
      const check = checkApproval(action, content, now);
      if (!check.valid) {
        const to: ActionState = check.why === "expired" ? "expired" : "denied";
        const voided = must(transitionAction(action, to, now, `approval void: ${check.why}`));
        this.#d.tx.transaction(() => {
          this.#d.actions.update(voided);
          this.#auditAction(voided, "action.void", { kind: "runtime" });
        });
        return text(`The approval is void (${check.why}); nothing was done.`, true, {
          status: to,
          actionId: action.id,
        });
      }
    } else if (action.grantId === undefined) {
      throw new Error(`action ${action.id} has neither an approval nor a grant`);
    }

    const executing = must(transitionAction(action, "executing", now));
    let alert: Alert | undefined;
    this.#d.tx.transaction(() => {
      this.#d.actions.update(executing);
      if (alertAtExecution) {
        alert = {
          id: this.#d.ids.next("alert"),
          chumId: action.chumId,
          kind: "action_executed",
          actionId: action.id,
          taskId: action.taskId,
          state: "unread",
          title: short(`Ran ${action.tool}${action.destination ? ` → ${action.destination}` : ""}`).slice(
            0,
            200,
          ),
          body: `Executed under grant ${action.grantId}. Payload hash: ${action.payloadHash}.`,
          createdAt: now,
        };
        this.#d.alerts.insert(alert);
      }
      this.#auditAction(executing, "action.execute", { kind: "runtime" });
    });
    if (alert) await this.#notify(alert);

    let r: ToolCallResult;
    try {
      r = await client.callTool({
        connector: toolNamespace(tool.name),
        tool: tool.name.slice(toolNamespace(tool.name).length + 1),
        arguments: content.payload as Record<string, unknown>,
        idempotencyKey: action.idempotencyKey,
        effect: action.effectClass,
      });
    } catch {
      const at = this.#d.clock.now();
      const doubt = must(
        transitionAction(executing, "in_doubt", at, "outcome unknown: the call did not complete"),
      );
      const a: Alert = {
        id: this.#d.ids.next("alert"),
        chumId: action.chumId,
        kind: "action_in_doubt",
        actionId: action.id,
        taskId: action.taskId,
        state: "unread",
        title: short(`Unsure whether ${action.tool} happened`).slice(0, 200),
        body: "The call did not complete. It will be checked before anything is retried.",
        createdAt: at,
      };
      this.#d.tx.transaction(() => {
        this.#d.actions.update(doubt);
        this.#d.alerts.insert(a);
        this.#auditAction(doubt, "action.in_doubt", { kind: "runtime" });
      });
      await this.#notify(a);
      return text(
        `The outcome of ${action.id} is unknown. Do not retry: the runtime will check whether it happened.`,
        true,
        { status: "in_doubt", actionId: action.id },
      );
    }
    const at = this.#d.clock.now();
    const final = must(
      transitionAction(
        executing,
        r.isError ? "failed" : "succeeded",
        at,
        r.isError ? "the connector reported an error" : "completed",
      ),
    );
    this.#d.tx.transaction(() => {
      this.#d.actions.update(final);
      this.#auditAction(final, r.isError ? "action.fail" : "action.succeed", { kind: "runtime" });
    });
    return r;
  }

  #unavailable(action: Action): ToolCallResult {
    return text(`${toolNamespace(action.tool)} is unavailable; ${action.id} stays approved.`, true, {
      status: "blocked",
      blockedReason: "connector_unavailable",
      actionId: action.id,
    });
  }

  #wake(actionId: ActionId, result: ToolCallResult): void {
    const w = this.#waiters.get(actionId);
    this.#waiters.delete(actionId);
    w?.(result);
  }

  #sessionOf(action: Action): GatewaySession {
    return { sessionId: action.sessionId, chumId: action.chumId, taskId: action.taskId };
  }

  #get(id: ActionId): Action {
    const a = this.#d.actions.get(id);
    if (!a) throw new Error(`no action ${id}`);
    return a;
  }

  /** Reads the outbox payload back (hash-verified) and rebuilds the tool descriptor the action ran under. */
  #load(action: Action): { content: ActionContent; tool: ToolDescriptor } {
    const stored = this.#d.artifacts.get(action.chumId, action.payloadHash);
    if (!stored) throw new Error(`outbox payload for ${action.id} is missing`);
    const doc = JSON.parse(new TextDecoder().decode(stored.bytes)) as PayloadDocument;
    const content = contentOfDocument(doc);
    if (payloadHash(content) !== action.payloadHash)
      throw new Error(`outbox payload for ${action.id} differs`);
    return {
      content,
      tool: {
        name: action.tool,
        description: "",
        inputSchema: { type: "object" },
        effect: action.effectClass,
        ...(action.account !== undefined ? { account: action.account } : {}),
      },
    };
  }

  #resolveApprovalAlert(action: Action): void {
    for (const a of this.#d.alerts.listByChum(action.chumId, ["unread", "seen"])) {
      if (a.actionId === action.id && a.kind === "approval_request") {
        this.#d.alerts.update({ ...a, state: "resolved" });
      }
    }
  }

  #auditAction(action: Action, what: string, actor: AuditActor): void {
    this.#d.audit.append({
      id: this.#d.ids.next("audit"),
      at: this.#d.clock.now(),
      actor,
      what,
      refs: {
        actionId: action.id,
        taskId: action.taskId,
        sessionId: action.sessionId,
        tool: action.tool,
        state: action.state,
      },
      hashes: [action.payloadHash],
    });
  }

  /** Delivery may fail; the alert is already stored and is never lost. */
  async #notify(alert: Alert): Promise<void> {
    try {
      await this.#d.notifier?.notify(alert);
    } catch {
      // Stored alerts are the source of truth; clients pick them up from the event stream.
    }
  }
}
