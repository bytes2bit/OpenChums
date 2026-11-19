//! Coordinator rules (SPEC §6, §15.2, ADR-0024): which tasks may start, the leases a task needs, and what
//! a finished turn means for its task. Plain code (INV-15); the coordinator never asks a model.
use crate::{
    EventTaskInput, InferenceFailure, TransitionOptions, block_for_inference_failure, transition_task,
};
use openchums_protocol::*;

/// Task input key listing the lease names a task needs before it runs (`file:<path>`, `report:<id>`, …).
pub const LEASES_INPUT_KEY: &str = "leases";
/// How often the coordinator looks for work even when nothing told it to.
pub const COORDINATOR_RESCAN_MS: i64 = 5_000;
/// The first turn of a task session.
pub const TASK_START_PROMPT: &str = "Carry out the task in your brief. When it is finished, or cannot be \
finished, report the outcome with chum.task.update.";
/// The first turn after a task resumes (after a lease wait, a restart or an answered question).
pub const TASK_CONTINUE_PROMPT: &str = "Continue the task in your brief from where it stopped. Check its \
artifacts and actions before repeating any step, and report the outcome with chum.task.update.";
/// Longest outcome summary taken from a session's final message.
pub const MAX_OUTCOME_SUMMARY_CHARS: usize = 4000;

/// Concurrency limits (§15.2). Both count tasks in `running`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoordinatorLimits {
    pub max_running: usize,
    pub max_running_per_chum: usize,
    pub lease_ttl_ms: i64,
}
pub const DEFAULT_COORDINATOR_LIMITS: CoordinatorLimits = CoordinatorLimits {
    max_running: 4,
    max_running_per_chum: 2,
    lease_ttl_ms: crate::DEFAULT_LEASE_TTL_MS,
};

fn invalid(message: String) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::InvalidArgument, message).expect("non-empty message")
}

/// The lease names a task needs, from its input's `leases` list, deduplicated in order.
pub fn task_lease_names(task: &Task) -> Result<Vec<LeaseName>, ErrorEnvelope> {
    let Some(value) = task.input.as_ref().and_then(|i| i.get(LEASES_INPUT_KEY)) else {
        return Ok(vec![]);
    };
    let items = value.as_array().ok_or_else(|| {
        invalid(format!(
            "Task {}: leases must be a list of resource names.",
            task.id
        ))
    })?;
    let mut names: Vec<LeaseName> = vec![];
    for item in items {
        let name = item
            .as_str()
            .and_then(|s| LeaseName::new(s).ok())
            .ok_or_else(|| invalid(format!("Task {}: {item} is not a valid resource name.", task.id)))?;
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names)
}

/// When a batched event task may start (ADR-0019): its window must have closed.
pub fn task_not_before(task: &Task) -> Option<EpochMs> {
    EventTaskInput::from_task(task).and_then(|i| i.not_before)
}

/// Whether a queued task may move to `ready` now: its Chum is not paused and any batch window has closed.
pub fn may_promote(task: &Task, chum_paused: bool, now: EpochMs) -> bool {
    task.state == TaskState::Queued && !chum_paused && task_not_before(task).is_none_or(|at| at <= now)
}

/// Whether a task is waiting for the coordinator to start it: `ready`, or `blocked` on a lease or on the
/// missing engine, which the coordinator retries itself.
pub fn is_startable(task: &Task) -> bool {
    match task.state {
        TaskState::Ready => true,
        // Other blocks (auth, subscription limits, budgets, an unavailable model) wait for the user or a
        // reset rather than being retried on every pass.
        TaskState::Blocked => task
            .blocked
            .as_ref()
            .is_some_and(|b| b.reason == BlockedReason::LeaseHeld || *b == no_engine_block()),
        _ => false,
    }
}

/// A task blocked by the subscription limit may start again once the provider's reset time has passed
/// (§15.2, ADR-0042). Without a reset time it waits for the user.
pub fn limit_has_reset(task: &Task, now: EpochMs) -> bool {
    task.state == TaskState::Blocked
        && task.blocked.as_ref().is_some_and(|b| {
            b.reason == BlockedReason::SubscriptionLimited && b.retry_at.is_some_and(|at| at <= now)
        })
}

/// A rate limit's delay counts from when the turn ended: stamp it on the block.
pub fn with_retry_delay(verdict: TurnVerdict, result: &crate::TurnResult, now: EpochMs) -> TurnVerdict {
    match (verdict, &result.failure) {
        (
            TurnVerdict::Block(mut b),
            Some(InferenceFailureMessage::RateLimited {
                retry_after_ms: Some(ms),
            }),
        ) if b.retry_at.is_none() => {
            b.retry_at = EpochMs::new(now.get().saturating_add(ms.get() as i64)).ok();
            TurnVerdict::Block(b)
        }
        (verdict, _) => verdict,
    }
}

/// The reason a task waits when the runtime has no engine to run it on.
pub fn no_engine_block() -> BlockedInfo {
    BlockedInfo {
        reason: BlockedReason::ModelUnavailable,
        message: NonEmpty::new(
            "No model engine is set up yet, so this task is waiting; it starts once one is.",
        )
        .expect("message"),
        retry_at: None,
    }
}

/// What a finished turn means for its task, decided from the task as the turn left it.
#[derive(Clone, Debug, PartialEq)]
pub enum TurnVerdict {
    /// The session moved the task itself (`chum.task.update`, an approval wait…): leave it.
    Keep,
    Succeed(TaskOutcome),
    Fail(String),
    Block(BlockedInfo),
    /// The turn was interrupted: put the task back to `ready`.
    Requeue,
    /// The task has actions waiting for the user's approval: it waits in `waiting_approval` (§6.1, §10.4).
    AwaitApproval,
}

/// The verdict for a turn, given whether the task still has actions waiting for approval. A turn that ended
/// (or was interrupted) while an approval is pending leaves the task waiting for it, never `succeeded`.
/// So does a turn that reported `waiting_input` and then proposed an action: approvals, not an answer,
/// resume it (S-102e; ADR-0055).
pub fn task_turn_verdict(task: &Task, result: &crate::TurnResult, awaiting_approval: bool) -> TurnVerdict {
    if matches!(task.state, TaskState::Running | TaskState::WaitingInput)
        && awaiting_approval
        && matches!(result.status, TurnStatus::Completed | TurnStatus::Interrupted)
    {
        return TurnVerdict::AwaitApproval;
    }
    turn_verdict(task, result)
}

/// Whether one of the task's actions was decided during a turn without that turn seeing the decision
/// (S-102h): it waited for the user when the turn started, or the turn proposed it, and it is decided
/// now. A turn sees only "waiting for approval" for such an action, so the task must resume to learn
/// the outcome. Executions under a grant and in-call policy denials answer the call itself and do not
/// count, so a resumed task never loops on them. `before` holds the task's actions and states when the
/// turn started.
pub fn decided_unseen_during_turn(before: &[(ActionId, ActionState)], now: &[Action]) -> bool {
    const AWAITING: [ActionState; 2] = [ActionState::Proposed, ActionState::AwaitingApproval];
    now.iter().any(|a| {
        let was = before.iter().find(|(id, _)| *id == a.id).map(|(_, s)| *s);
        let open_at_start = was.is_none_or(|s| AWAITING.contains(&s));
        let answered_in_call = a.grant_id.is_some()
            || a.outcome
                .as_ref()
                .is_some_and(|o| o.as_str().starts_with("policy:"));
        open_at_start && !AWAITING.contains(&a.state) && !answered_in_call
    })
}

/// The most decided actions a resumed task is told about.
pub const MAX_DECIDED_ACTIONS_IN_PROMPT: usize = 20;
/// The most of one action's stored result a resumed task reads inline, in UTF-16 code units. The rest
/// stays in the result artifact, which the note names.
pub const MAX_ACTION_RESULT_UNITS: usize = 2000;

/// An executed action's stored connector result (a [`crate::ToolCallResult`] as JSON) as the model
/// reads it: the text blocks, and the structured result when it adds something, as the bridge shows
/// a tool result (ADR-0038). Non-text blocks appear as their JSON.
pub fn action_result_text(stored: &crate::ToolCallResult) -> String {
    let text = stored
        .content
        .iter()
        .map(|b| match b.get("text").and_then(serde_json::Value::as_str) {
            Some(t) if b["type"] == "text" => t.to_owned(),
            _ => b.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    match &stored.structured_content {
        None => text,
        Some(v) if text.is_empty() => v.to_string(),
        Some(v) if serde_json::from_str::<serde_json::Value>(&text).is_ok_and(|t| t == *v) => v.to_string(),
        Some(v) => format!("{text}\n{v}"),
    }
}

/// `text` cut to [`MAX_ACTION_RESULT_UNITS`] on a character boundary; whether it was cut.
fn bounded_result(text: &str) -> (String, bool) {
    let mut units = 0;
    let kept: String = text
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= MAX_ACTION_RESULT_UNITS
        })
        .collect();
    let cut = kept.len() < text.len();
    (kept, cut)
}

/// What became of a task's actions that are no longer waiting for the user, newest first, at most
/// [`MAX_DECIDED_ACTIONS_IN_PROMPT`]; `None` when there are none. An action that ran shows its
/// connector's result from `results` (keyed by the action's result hash), so the task can use what
/// the connector returned, such as the ID of a draft it created (S-102c).
pub fn decided_actions_note(
    actions: &[Action],
    results: &std::collections::BTreeMap<Sha256, String>,
) -> Option<String> {
    let mut decided: Vec<&Action> = actions
        .iter()
        .filter(|a| !matches!(a.state, ActionState::Proposed | ActionState::AwaitingApproval))
        .collect();
    if decided.is_empty() {
        return None;
    }
    decided.sort_by(|a, b| (b.updated_at, b.id.as_str()).cmp(&(a.updated_at, a.id.as_str())));
    decided.truncate(MAX_DECIDED_ACTIONS_IN_PROMPT);
    let lines: Vec<String> = decided
        .iter()
        .map(|a| {
            format!(
                "- {} {}{}: {}{}",
                a.id,
                a.tool,
                a.destination
                    .as_ref()
                    .map(|d| format!(" \u{2192} {d}"))
                    .unwrap_or_default(),
                crate::enum_name(&a.state),
                a.outcome.as_ref().map(|o| format!(" ({o})")).unwrap_or_default()
            ) + &a
                .result_hash
                .as_ref()
                .and_then(|h| Some((h, results.get(h)?)))
                .map(|(h, text)| {
                    let (shown, cut) = bounded_result(text);
                    let more = if cut {
                        format!(" […cut; the whole result is artifact {h}]")
                    } else {
                        String::new()
                    };
                    format!("\n  Result: {shown}{more}")
                })
                .unwrap_or_default()
        })
        .collect();
    Some(format!("What became of your actions:\n{}", lines.join("\n")))
}

/// The runtime's reading of an engine's failure report; `None` for a plain engine error.
pub fn inference_failure(f: &InferenceFailureMessage) -> Option<InferenceFailure> {
    Some(match f {
        InferenceFailureMessage::AuthRequired { detail } => InferenceFailure::AuthRequired {
            detail: detail.clone(),
        },
        InferenceFailureMessage::ModelNotEntitled { model } => {
            InferenceFailure::ModelNotEntitled { model: model.clone() }
        }
        InferenceFailureMessage::EffortUnsupported { model, effort } => InferenceFailure::EffortUnsupported {
            model: model.clone(),
            effort: effort.clone(),
        },
        InferenceFailureMessage::UsageLimit { resets_at } => InferenceFailure::UsageLimit {
            resets_at: resets_at.and_then(|n| EpochMs::new(n.get() as i64).ok()),
        },
        InferenceFailureMessage::RateLimited { retry_after_ms } => InferenceFailure::RateLimited {
            retry_after_ms: retry_after_ms.map(|n| n.get()),
        },
        InferenceFailureMessage::EngineError { .. } => return None,
    })
}

/// The verdict for a turn of a task that is still `running`. A completed turn whose session did not
/// report an outcome succeeds with the session's final message as its summary (ADR-0024).
pub fn turn_verdict(task: &Task, result: &crate::TurnResult) -> TurnVerdict {
    if task.state != TaskState::Running {
        return TurnVerdict::Keep;
    }
    match result.status {
        TurnStatus::Completed => {
            let text = result.text.trim();
            let summary = match text.char_indices().nth(MAX_OUTCOME_SUMMARY_CHARS) {
                Some((i, _)) => text[..i].to_owned(),
                None => text.to_owned(),
            };
            TurnVerdict::Succeed(TaskOutcome {
                summary: if summary.is_empty() {
                    "The task finished without a summary.".into()
                } else {
                    summary
                },
                artifacts: vec![],
            })
        }
        TurnStatus::Interrupted => TurnVerdict::Requeue,
        TurnStatus::Failed => match result.failure.as_ref().and_then(inference_failure) {
            Some(f) => TurnVerdict::Block(block_for_inference_failure(&f).blocked),
            None => TurnVerdict::Fail(match &result.failure {
                Some(InferenceFailureMessage::EngineError { message }) if !message.trim().is_empty() => {
                    format!("The model engine failed: {message}")
                }
                _ => "The model engine failed while working on this task.".into(),
            }),
        },
    }
}

/// Apply a verdict: the task as it should be stored, or `None` for [`TurnVerdict::Keep`].
pub fn apply_verdict(task: &Task, verdict: &TurnVerdict, at: EpochMs) -> Result<Option<Task>, ErrorEnvelope> {
    let (to, blocked) = match verdict {
        TurnVerdict::Keep => return Ok(None),
        TurnVerdict::Succeed(_) => (TaskState::Succeeded, None),
        TurnVerdict::Fail(_) => (TaskState::Failed, None),
        TurnVerdict::Block(b) => (TaskState::Blocked, Some(b.clone())),
        TurnVerdict::Requeue => (TaskState::Ready, None),
        TurnVerdict::AwaitApproval => (TaskState::WaitingApproval, None),
    };
    // A task the turn left waiting for input goes back through `running` (§6.1 has no direct move).
    let from = if task.state == TaskState::WaitingInput && to == TaskState::WaitingApproval {
        transition_task(task, TaskState::Running, TransitionOptions { at, blocked: None })?.task
    } else {
        task.clone()
    };
    let mut next = transition_task(&from, to, TransitionOptions { at, blocked })?.task;
    match verdict {
        TurnVerdict::Succeed(o) => next.outcome = Some(o.clone()),
        TurnVerdict::Fail(m) => {
            next.outcome = Some(TaskOutcome {
                summary: m.clone(),
                artifacts: vec![],
            })
        }
        _ => {}
    }
    // Leases are held only while a task runs (ADR-0024).
    next.leases.clear();
    Ok(Some(next))
}

#[cfg(test)]
#[path = "coordinator_tests.rs"]
mod tests;
