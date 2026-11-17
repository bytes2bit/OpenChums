/**
 * Action lifecycle and approval binding (§10.4, §10.6, INV-03, INV-08).
 *
 *   proposed → awaiting_approval → approved → executing → succeeded | failed | in_doubt
 *                                → denied | expired
 *
 * Decided here (the diagram leaves them implicit):
 * - `proposed → approved` when policy says `notify` (a matching grant) or the user's explicit current instruction
 *   authorises this one action; `proposed → denied` when policy denies.
 * - `approved → denied | expired`: a voided approval (task cancelled, grant revoked) or an approval that expired
 *   before execution.
 * - `in_doubt → succeeded | failed`: reconciliation outcome. Never `in_doubt → executing` (no blind retry).
 *
 * The payload hash covers tool, account, destination and payload. Any change to any of them is a different
 * hash, and an approval only ever covers the hash it was given.
 */
import {
  type AccountRef,
  type Action,
  type ActionId,
  type ActionState,
  type Approval,
  type EpochMs,
  type ErrorEnvelope,
  err,
  errorEnvelope,
  ok,
  type Result,
  type Sha256,
  type ToolName,
} from "@openchums/protocol";
import { hashCanonical } from "./canonical.ts";

export const ACTION_TRANSITIONS: Readonly<Record<ActionState, readonly ActionState[]>> = {
  proposed: ["awaiting_approval", "approved", "denied"],
  awaiting_approval: ["approved", "denied", "expired"],
  approved: ["executing", "denied", "expired"],
  executing: ["succeeded", "failed", "in_doubt"],
  in_doubt: ["succeeded", "failed"],
  succeeded: [],
  failed: [],
  denied: [],
  expired: [],
};

export const TERMINAL_ACTION_STATES: ReadonlySet<ActionState> = new Set([
  "succeeded",
  "failed",
  "denied",
  "expired",
]);

export interface ActionContent {
  readonly tool: ToolName;
  readonly account?: AccountRef | undefined;
  readonly destination?: string | undefined;
  readonly payload: unknown;
}

/** The document an approval binds to. Its canonical JSON is what the outbox stores; its hash is the payload hash. */
export interface PayloadDocument {
  readonly v: 1;
  readonly tool: ToolName;
  readonly account: AccountRef | null;
  readonly destination: string | null;
  readonly payload: unknown;
}

export function payloadDocument(content: ActionContent): PayloadDocument {
  return {
    v: 1,
    tool: content.tool,
    account: content.account ?? null,
    destination: content.destination ?? null,
    payload: content.payload,
  };
}

/** Inverse of `payloadDocument`. */
export function contentOfDocument(doc: PayloadDocument): ActionContent {
  return {
    tool: doc.tool,
    ...(doc.account !== null ? { account: doc.account } : {}),
    ...(doc.destination !== null ? { destination: doc.destination } : {}),
    payload: doc.payload,
  };
}

/** INV-03: the hash an approval binds to. Equal to the SHA-256 of `canonicalJson(payloadDocument(content))`. */
export function payloadHash(content: ActionContent): Sha256 {
  return hashCanonical(payloadDocument(content));
}

/** Idempotency key passed to connectors and providers (INV-08). Stable for the action's whole life. */
export const actionIdempotencyKey = (id: ActionId): string => `openchums-${id}`;

export function canTransitionAction(from: ActionState, to: ActionState): boolean {
  return ACTION_TRANSITIONS[from].includes(to);
}

export function transitionAction(
  action: Action,
  to: ActionState,
  at: EpochMs,
  outcome?: string,
): Result<Action, ErrorEnvelope> {
  if (!canTransitionAction(action.state, to)) {
    return err(
      errorEnvelope("failed_precondition", `action ${action.id} cannot move from ${action.state} to ${to}`),
    );
  }
  const next: Action = { ...action, state: to, updatedAt: at, ...(outcome !== undefined ? { outcome } : {}) };
  if (to === "denied" || to === "expired") {
    const { approval: _void, ...rest } = next;
    return ok(rest);
  }
  return ok(next);
}

/** Records a user approval. It must name the hash of exactly this action's content. */
export function approveAction(action: Action, approval: Approval): Result<Action, ErrorEnvelope> {
  if (action.state !== "awaiting_approval") {
    return err(
      errorEnvelope("failed_precondition", `action ${action.id} is ${action.state}, not awaiting approval`),
    );
  }
  if (approval.payloadHash !== action.payloadHash) {
    return err(errorEnvelope("conflict", "the approval covers different content; it is void (INV-03)"));
  }
  if (approval.expiresAt <= approval.approvedAt) {
    return err(errorEnvelope("invalid_argument", "approval expiry must follow approval time"));
  }
  return ok({ ...action, state: "approved", approval, updatedAt: approval.approvedAt });
}

export type ApprovalCheck =
  | { readonly valid: true }
  | { readonly valid: false; readonly why: "missing" | "content_changed" | "expired" };

/**
 * Checked immediately before execution against the content about to be executed. Any difference voids it.
 * A grant-authorised (`notify`) action has no approval; the gateway checks the grant instead.
 */
export function checkApproval(action: Action, current: ActionContent, now: EpochMs): ApprovalCheck {
  const approval = action.approval;
  if (!approval) return { valid: false, why: "missing" };
  const hash = payloadHash(current);
  if (hash !== approval.payloadHash || hash !== action.payloadHash)
    return { valid: false, why: "content_changed" };
  if (now >= approval.expiresAt) return { valid: false, why: "expired" };
  return { valid: true };
}

/** Restart recovery (§10.6): an action left `executing` becomes `in_doubt`, to be reconciled. */
export function markInDoubt(action: Action, at: EpochMs): Action {
  return action.state === "executing" ? { ...action, state: "in_doubt", updatedAt: at } : action;
}
