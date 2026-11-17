/**
 * Task state machine (§6.1).
 *
 *   queued → ready → running ⇄ waiting_input | waiting_approval | blocked
 *                    running → succeeded | failed | cancelled
 *
 * Additions the diagram leaves implicit, decided here:
 * - `ready → blocked` and `blocked → ready`: preconditions (a held lease, an unavailable connector) can block a
 *   task before it starts, and an unblocked task re-enters the ready queue.
 * - `running → ready`: restart recovery requeues a task whose engine session died (E5, INV-07).
 * - `blocked → failed`: a blocker that can never clear ends the task.
 * - `cancelled` is reachable from every non-terminal state (§10.7); it releases leases and voids approvals.
 */
import {
  type BlockedInfo,
  type EpochMs,
  type ErrorEnvelope,
  err,
  errorEnvelope,
  ok,
  type Result,
  type SessionId,
  type Task,
  type TaskState,
} from "@openchums/protocol";

export const TERMINAL_TASK_STATES: ReadonlySet<TaskState> = new Set(["succeeded", "failed", "cancelled"]);

export const TASK_TRANSITIONS: Readonly<Record<TaskState, readonly TaskState[]>> = {
  queued: ["ready", "cancelled"],
  ready: ["running", "blocked", "cancelled"],
  running: ["waiting_input", "waiting_approval", "blocked", "succeeded", "failed", "cancelled", "ready"],
  waiting_input: ["running", "cancelled"],
  waiting_approval: ["running", "cancelled"],
  blocked: ["ready", "running", "failed", "cancelled"],
  succeeded: [],
  failed: [],
  cancelled: [],
};

export function canTransition(from: TaskState, to: TaskState): boolean {
  return TASK_TRANSITIONS[from].includes(to);
}

/** Side effects the caller must perform because of a transition. */
export type TaskTransitionEffect = "release_leases" | "void_pending_approvals" | "release_owner";

export interface TaskTransition {
  readonly task: Task;
  readonly effects: readonly TaskTransitionEffect[];
}

export interface TransitionOptions {
  readonly at: EpochMs;
  /** Required exactly when moving to `blocked`. */
  readonly blocked?: BlockedInfo;
}

export function transitionTask(
  task: Task,
  to: TaskState,
  opts: TransitionOptions,
): Result<TaskTransition, ErrorEnvelope> {
  if (!canTransition(task.state, to)) {
    return err(
      errorEnvelope("failed_precondition", `task ${task.id} cannot move from ${task.state} to ${to}`),
    );
  }
  if ((to === "blocked") !== (opts.blocked !== undefined)) {
    return err(
      errorEnvelope("invalid_argument", "a blocked reason is required exactly when moving to blocked"),
    );
  }
  const { blocked: _previous, ...rest } = task;
  const next: Task = {
    ...rest,
    state: to,
    updatedAt: opts.at,
    ...(opts.blocked ? { blocked: opts.blocked } : {}),
  };
  const effects: TaskTransitionEffect[] = [];
  if (TERMINAL_TASK_STATES.has(to) || to === "ready") {
    // Terminal tasks and requeued tasks hold nothing; the next run re-acquires.
    effects.push("release_leases", "release_owner");
  }
  if (to === "cancelled") effects.push("void_pending_approvals");
  if (effects.includes("release_owner")) {
    const { ownerSessionId: _owner, ...unowned } = next;
    return ok({ task: { ...unowned, leases: [] }, effects });
  }
  return ok({ task: next, effects });
}

/** INV-09: a task has exactly one owner session at a time. */
export function assignOwner(task: Task, sessionId: SessionId, at: EpochMs): Result<Task, ErrorEnvelope> {
  if (TERMINAL_TASK_STATES.has(task.state)) {
    return err(errorEnvelope("failed_precondition", `task ${task.id} is ${task.state}`));
  }
  if (task.ownerSessionId !== undefined && task.ownerSessionId !== sessionId) {
    return err(errorEnvelope("conflict", `task ${task.id} is owned by ${task.ownerSessionId}`));
  }
  return ok({ ...task, ownerSessionId: sessionId, updatedAt: at });
}

/** Explicit handoff between sessions (rotation, specialist child work): the only way ownership moves. */
export function handOffOwner(
  task: Task,
  from: SessionId,
  to: SessionId,
  at: EpochMs,
): Result<Task, ErrorEnvelope> {
  if (task.ownerSessionId !== from) {
    return err(errorEnvelope("conflict", `task ${task.id} is not owned by ${from}`));
  }
  return ok({ ...task, ownerSessionId: to, updatedAt: at });
}
