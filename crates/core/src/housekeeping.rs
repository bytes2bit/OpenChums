//! Maintenance work and retention (SPEC §8.2, §15.4, ADR-0050): when memory consolidation is due, the
//! maintenance task that runs it on its own budget, and when a session's transcript expires. Plain rules;
//! the housekeeping service applies them without any model call (INV-15).
use openchums_protocol::*;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// How long a closed session's transcript is kept (§15.4).
pub const TRANSCRIPT_RETENTION_MS: i64 = 90 * DAY_MS;
/// How often housekeeping looks for due work.
pub const HOUSEKEEPING_INTERVAL_MS: i64 = 60 * 60 * 1000;
/// How many memory records written since the last consolidation make a new one due. A Chum that writes
/// nothing new never consolidates, so an idle Chum performs no inference (INV-15).
pub const CONSOLIDATION_THRESHOLD: u64 = 20;
/// The task input key that marks a maintenance task, and its value for memory consolidation.
pub const MAINTENANCE_KEY: &str = "maintenance";
pub const MEMORY_CONSOLIDATION: &str = "memory";
pub const CONSOLIDATION_TITLE: &str = "Consolidate memory: find duplicate, conflicting or outdated records \
with chum.memory.search and propose one current record per subject with chum.memory.propose, keeping each \
record's label";

/// Whether a task is maintenance work (§7.1): it runs in a `maintenance` session and its usage is
/// reported under the `maintenance` category.
pub fn is_maintenance_task(t: &Task) -> bool {
    t.input.as_ref().and_then(|i| i.get(MAINTENANCE_KEY)).is_some()
}

pub fn session_kind_for_task(t: &Task) -> SessionKind {
    if is_maintenance_task(t) {
        SessionKind::Maintenance
    } else {
        SessionKind::Task
    }
}

pub fn usage_category_for_task(t: &Task) -> UsageCategory {
    if is_maintenance_task(t) {
        UsageCategory::Maintenance
    } else {
        UsageCategory::Execution
    }
}

/// The budget every maintenance task carries: its own, never drawn from execution work (§8.2, §15.2).
pub fn maintenance_budget() -> TaskBudget {
    serde_json::from_value(serde_json::json!({"turns": 6, "tokens": 60000})).expect("maintenance budget")
}

/// Maintenance stays on the base model: consolidation is routine work (§7.5).
pub fn maintenance_route_policy() -> RoutePolicy {
    serde_json::from_value(serde_json::json!({"allowedRoles": ["base"], "maxEscalations": 0}))
        .expect("maintenance route policy")
}

/// The consolidation task for a Chum, or `None` when fewer than [`CONSOLIDATION_THRESHOLD`] records were
/// written since the last one. At most one a local day: the key holds the Chum's date.
pub fn plan_consolidation(chum: &Chum, new_records: u64, id: TaskId, now: EpochMs) -> Option<Task> {
    if new_records < CONSOLIDATION_THRESHOLD {
        return None;
    }
    let day = jiff::Timestamp::from_millisecond(now.get())
        .ok()?
        .to_zoned(chum.timezone.to_jiff())
        .date();
    let mut input = JsonObject::new();
    input.insert(MAINTENANCE_KEY.into(), MEMORY_CONSOLIDATION.into());
    input.insert("newRecords".into(), new_records.into());
    Some(Task {
        id,
        chum_id: chum.id.clone(),
        trigger_id: None,
        parent_id: None,
        idempotency_key: Text::new(format!("maintenance:{MEMORY_CONSOLIDATION}:{}:{day}", chum.id))
            .expect("bounded key"),
        title: Title::new(CONSOLIDATION_TITLE).expect("bounded title"),
        state: TaskState::Queued,
        blocked: None,
        skill_pin: None,
        owner_session_id: None,
        leases: vec![],
        budget: maintenance_budget(),
        route_policy: maintenance_route_policy(),
        input: Some(input),
        outcome: None,
        created_at: now,
        updated_at: now,
    })
}

/// When consolidation last ran for a Chum: the newest maintenance task's creation, if any.
pub fn last_consolidation(tasks: &[Task]) -> Option<EpochMs> {
    tasks
        .iter()
        .filter(|t| is_maintenance_task(t))
        .map(|t| t.created_at)
        .max()
}

/// Whether a session's transcript has passed its retention (§15.4): it ended (closed or archived) at
/// least `retention_ms` ago. Active and parked sessions are never expired.
pub fn transcript_expired(s: &Session, now: EpochMs, retention_ms: i64) -> bool {
    matches!(s.state, SessionState::Closed | SessionState::Archived)
        && s.closed_at
            .is_some_and(|at| at.get() <= now.get().saturating_sub(retention_ms))
}

#[cfg(test)]
#[path = "housekeeping_tests.rs"]
mod tests;
