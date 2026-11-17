//! Scheduled work entering the trigger pipeline (SPEC §6.2, ADR-0022): the task a due schedule or
//! deadline fire creates, and how far the scheduler may look back. Plain code (INV-15).
use crate::DueFire;
use openchums_protocol::*;
use serde::{Deserialize, Serialize};

/// How often the scheduler looks at its triggers even when no fire is due, so new, edited and
/// re-enabled triggers and wall-clock changes are picked up within this bound.
pub const SCHEDULER_RESCAN_MS: i64 = 60_000;

/// The input of a task created by a schedule or deadline trigger. It carries no third-party content, so
/// it is not marked untrusted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduledTaskInput {
    pub trigger_id: TriggerId,
    /// The occurrence this task is for, which may be earlier than its creation after downtime.
    pub fire_at: EpochMs,
}

impl ScheduledTaskInput {
    pub fn from_task(task: &Task) -> Option<Self> {
        serde_json::from_value(serde_json::Value::Object(task.input.clone()?)).ok()
    }
}

/// Create stage: the queued task one due fire creates. Its idempotency key comes from the trigger and the
/// occurrence, so evaluating the same window again, or after a restart, creates nothing new (INV-08).
pub fn plan_fire_task(trigger: &Trigger, fire: &DueFire, id: TaskId, now: EpochMs) -> Task {
    let input = ScheduledTaskInput {
        trigger_id: trigger.id.clone(),
        fire_at: fire.fire_at,
    };
    let input = match serde_json::to_value(input).expect("serializable input") {
        serde_json::Value::Object(o) => o,
        _ => unreachable!("struct serializes to an object"),
    };
    Task {
        id,
        chum_id: trigger.chum_id.clone(),
        trigger_id: Some(trigger.id.clone()),
        parent_id: None,
        idempotency_key: Text::new(fire.idempotency_key.clone()).expect("bounded idempotency key"),
        title: trigger.title.clone(),
        state: TaskState::Queued,
        blocked: None,
        skill_pin: None,
        owner_session_id: None,
        leases: vec![],
        budget: serde_json::from_value(serde_json::json!({})).expect("empty budget"),
        route_policy: serde_json::from_value(serde_json::json!({})).expect("default route policy"),
        input: Some(input),
        outcome: None,
        created_at: now,
        updated_at: now,
    }
}

/// The window `(start, end]` a scheduler tick evaluates for a trigger, or `None` when there is nothing to
/// evaluate. A trigger never evaluated before starts now: occurrences before the scheduler first saw it
/// are not backfilled. A cursor ahead of the clock (the clock moved back) is kept, never moved back, so an
/// occurrence is never evaluated twice (ADR-0022).
pub fn schedule_window(evaluated_until: Option<EpochMs>, now: EpochMs) -> Option<(EpochMs, EpochMs)> {
    match evaluated_until {
        Some(at) if at < now => Some((at, now)),
        _ => None,
    }
}

/// Whether a trigger kind is driven by the scheduler rather than by events.
pub fn is_scheduled(trigger: &Trigger) -> bool {
    matches!(
        trigger.spec,
        TriggerSpec::Schedule { .. } | TriggerSpec::Deadline { .. }
    )
}

#[cfg(test)]
#[path = "schedule_tests.rs"]
mod tests;
