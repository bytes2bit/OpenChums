use super::*;
use crate::domain_test_helpers::*;
use serde_json::json;

fn chum() -> Chum {
    decode(
        json!({"id":"chum_000001","name":"Ledger","timezone":"Europe/Paris","locale":"fr-FR",
        "paused":false,"createdAt":0}),
    )
}
fn at(ms: i64) -> EpochMs {
    EpochMs::new(ms).unwrap()
}
fn id(n: u32) -> TaskId {
    TaskId::new(format!("task_{n:06}")).unwrap()
}

#[test]
fn inv_15_consolidation_is_due_only_after_enough_new_records_and_once_a_day() {
    let c = chum();
    assert_eq!(
        plan_consolidation(&c, CONSOLIDATION_THRESHOLD - 1, id(1), at(0)),
        None
    );
    let t = plan_consolidation(&c, CONSOLIDATION_THRESHOLD, id(1), at(1_794_895_200_000)).unwrap();
    assert!(is_maintenance_task(&t));
    assert_eq!(t.state, TaskState::Queued);
    assert_eq!(t.budget, maintenance_budget());
    assert_eq!(
        t.idempotency_key.as_str(),
        "maintenance:memory:chum_000001:2026-11-17"
    );
    // Later the same local day: the same key, so the store keeps one task.
    let later = plan_consolidation(&c, 50, id(2), at(1_794_895_200_000 + 15 * 3_600_000)).unwrap();
    assert_eq!(later.idempotency_key, t.idempotency_key);
    // The day is the Chum's: 23:30 UTC is already tomorrow in Paris.
    let paris_tomorrow = plan_consolidation(&c, 50, id(3), at(1_794_958_200_000)).unwrap();
    assert_eq!(
        paris_tomorrow.idempotency_key.as_str(),
        "maintenance:memory:chum_000001:2026-11-18"
    );
}

#[test]
fn maintenance_tasks_run_in_maintenance_sessions_on_their_own_category_and_budget() {
    let plain = task();
    assert!(!is_maintenance_task(&plain));
    assert_eq!(session_kind_for_task(&plain), SessionKind::Task);
    assert_eq!(usage_category_for_task(&plain), UsageCategory::Execution);
    let m = plan_consolidation(&chum(), 25, id(1), at(5)).unwrap();
    assert_eq!(session_kind_for_task(&m), SessionKind::Maintenance);
    assert_eq!(usage_category_for_task(&m), UsageCategory::Maintenance);
    assert_eq!(m.route_policy, maintenance_route_policy());
    assert_eq!(m.route_policy.allowed_roles, [ModelRole::Base]);
    assert!(m.budget.tokens.is_some() && m.budget.turns.is_some());
    assert_eq!(last_consolidation(&[plain.clone(), m.clone()]), Some(at(5)));
    assert_eq!(last_consolidation(&[plain]), None);
}

#[test]
fn a_transcript_expires_only_after_its_session_ended_and_the_retention_passed() {
    let mut s: Session = decode(
        json!({"id":"ses_000001","chumId":"chum_000001","kind":"conversation",
        "state":"active","tainted":false,"continuations":[],"turns":0,"createdAt":0}),
    );
    let now = at(TRANSCRIPT_RETENTION_MS + 10);
    assert!(!transcript_expired(&s, now, TRANSCRIPT_RETENTION_MS));
    // A live session is never expired, whatever its record says about an earlier end.
    s.closed_at = Some(at(0));
    assert!(!transcript_expired(&s, now, TRANSCRIPT_RETENTION_MS));
    s.state = SessionState::Parked;
    assert!(!transcript_expired(&s, now, TRANSCRIPT_RETENTION_MS));
    s.state = SessionState::Closed;
    s.closed_at = Some(at(11));
    assert!(!transcript_expired(&s, now, TRANSCRIPT_RETENTION_MS));
    s.closed_at = Some(at(10));
    assert!(transcript_expired(&s, now, TRANSCRIPT_RETENTION_MS));
    s.state = SessionState::Archived;
    assert!(transcript_expired(&s, now, TRANSCRIPT_RETENTION_MS));
}
