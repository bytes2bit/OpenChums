//! Task state machine (SPEC §6.1), retaining the archived implicit transitions.
//!
//! Preconditions can block ready tasks; unblocking returns them to ready. Recovery can requeue running
//! tasks (INV-07), a permanent blocker can fail, and every nonterminal state can cancel (§10.7).
use TaskState::*;
use openchums_protocol::{BlockedInfo, EpochMs, ErrorCode, ErrorEnvelope, SessionId, Task, TaskState};

/// States that cannot transition or acquire an owner.
pub const TERMINAL_TASK_STATES: &[TaskState] = &[Succeeded, Failed, Cancelled];

/// Every task state, for listings that want them all.
pub const ALL_TASK_STATES: [TaskState; 9] = [
    TaskState::Queued,
    TaskState::Ready,
    TaskState::Running,
    TaskState::WaitingInput,
    TaskState::WaitingApproval,
    TaskState::Blocked,
    TaskState::Succeeded,
    TaskState::Failed,
    TaskState::Cancelled,
];

/// All nine states and their allowed successors, in archived order.
pub const TASK_TRANSITIONS: &[(TaskState, &[TaskState])] = &[
    (Queued, &[Ready, Cancelled]),
    (Ready, &[Running, Blocked, Cancelled]),
    (
        Running,
        &[
            WaitingInput,
            WaitingApproval,
            Blocked,
            Succeeded,
            Failed,
            Cancelled,
            Ready,
        ],
    ),
    (WaitingInput, &[Running, Cancelled]),
    (WaitingApproval, &[Running, Cancelled]),
    (Blocked, &[Ready, Running, Failed, Cancelled]),
    (Succeeded, &[]),
    (Failed, &[]),
    (Cancelled, &[]),
];

/// Ordered cleanup instructions for the caller; core performs no runtime effects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskTransitionEffect {
    ReleaseLeases,
    VoidPendingApprovals,
    ReleaseOwner,
}

/// Updated durable state and cleanup required by a successful transition.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskTransition {
    pub task: Task,
    pub effects: Vec<TaskTransitionEffect>,
}

/// Caller-supplied time and a reason required exactly when entering `blocked`.
#[derive(Clone, Debug, PartialEq)]
pub struct TransitionOptions {
    pub at: EpochMs,
    pub blocked: Option<BlockedInfo>,
}

pub fn can_transition(from: TaskState, to: TaskState) -> bool {
    TASK_TRANSITIONS
        .iter()
        .any(|(state, next)| *state == from && next.contains(&to))
}

/// Apply a legal transition without changing the input task. Illegal state changes take precedence
/// over invalid blocker options. Terminal and ready entries release resources; cancellation also
/// voids pending approvals. Completed outputs and all other task fields survive.
pub fn transition_task(
    task: &Task,
    to: TaskState,
    opts: TransitionOptions,
) -> Result<TaskTransition, ErrorEnvelope> {
    if !can_transition(task.state, to) {
        return Err(error(
            ErrorCode::FailedPrecondition,
            format!(
                "task {} cannot move from {} to {}",
                task.id,
                state_name(task.state),
                state_name(to)
            ),
        ));
    }
    if (to == Blocked) != opts.blocked.is_some() {
        return Err(error(
            ErrorCode::InvalidArgument,
            "a blocked reason is required exactly when moving to blocked".into(),
        ));
    }
    let mut next = task.clone();
    next.state = to;
    next.updated_at = opts.at;
    next.blocked = opts.blocked;
    let mut effects = Vec::new();
    if TERMINAL_TASK_STATES.contains(&to) || to == Ready {
        effects.extend([
            TaskTransitionEffect::ReleaseLeases,
            TaskTransitionEffect::ReleaseOwner,
        ]);
        next.owner_session_id = None;
        next.leases.clear();
    }
    if to == Cancelled {
        effects.push(TaskTransitionEffect::VoidPendingApprovals);
    }
    Ok(TaskTransition { task: next, effects })
}

/// INV-09: claim an unowned nonterminal task, or refresh the same owner's assignment. A different
/// session must use explicit handoff. Terminal-state errors take precedence over ownership conflicts.
pub fn assign_owner(task: &Task, session_id: &SessionId, at: EpochMs) -> Result<Task, ErrorEnvelope> {
    if TERMINAL_TASK_STATES.contains(&task.state) {
        return Err(error(
            ErrorCode::FailedPrecondition,
            format!("task {} is {}", task.id, state_name(task.state)),
        ));
    }
    if let Some(owner) = &task.owner_session_id
        && owner != session_id
    {
        return Err(error(
            ErrorCode::Conflict,
            format!("task {} is owned by {}", task.id, owner),
        ));
    }
    let mut next = task.clone();
    next.owner_session_id = Some(session_id.clone());
    next.updated_at = at;
    Ok(next)
}

/// INV-09: move ownership only from the current owner. As in the archive, this checks ownership alone:
/// same-session handoffs and handoffs of already-owned terminal tasks remain permitted.
pub fn hand_off_owner(
    task: &Task,
    from: &SessionId,
    to: &SessionId,
    at: EpochMs,
) -> Result<Task, ErrorEnvelope> {
    if task.owner_session_id.as_ref() != Some(from) {
        return Err(error(
            ErrorCode::Conflict,
            format!("task {} is not owned by {}", task.id, from),
        ));
    }
    let mut next = task.clone();
    next.owner_session_id = Some(to.clone());
    next.updated_at = at;
    Ok(next)
}

fn error(code: ErrorCode, message: String) -> ErrorEnvelope {
    // All callers supply a nonempty fixed phrase, optionally containing validated identifiers.
    ErrorEnvelope::new(code, message).expect("task error messages are nonempty")
}

fn state_name(state: TaskState) -> &'static str {
    match state {
        Queued => "queued",
        Ready => "ready",
        Running => "running",
        WaitingInput => "waiting_input",
        WaitingApproval => "waiting_approval",
        Blocked => "blocked",
        Succeeded => "succeeded",
        Failed => "failed",
        Cancelled => "cancelled",
    }
}
