use super::*;
use crate::{due_fires, task_has_untrusted_input};
use serde_json::json;

fn at(n: i64) -> EpochMs {
    EpochMs::new(n).unwrap()
}
fn trigger() -> Trigger {
    serde_json::from_value(
        json!({"id":"trg_000001","chumId":"chum_000001","title":"Morning report",
        "spec":{"kind":"schedule","cron":"30 7 * * *"}}),
    )
    .unwrap()
}
fn paris() -> TimeZone {
    serde_json::from_value(json!("Europe/Paris")).unwrap()
}
// 2026-11-17T06:00:00Z is 07:00 in Paris; the 07:30 fire is 06:30Z.
const SIX_Z: i64 = 1_794_895_200_000;

#[test]
fn a_due_fire_plans_one_queued_trusted_task_keyed_by_trigger_and_occurrence() {
    let t = trigger();
    let fires = due_fires(&t, &paris(), at(SIX_Z), at(SIX_Z + 3_600_000), None).unwrap();
    assert_eq!(fires.len(), 1);
    let task = plan_fire_task(
        &t,
        &fires[0],
        TaskId::new("task_000001").unwrap(),
        at(SIX_Z + 3_600_000),
    );
    assert_eq!(task.state, TaskState::Queued);
    assert_eq!(task.chum_id, t.chum_id);
    assert_eq!(task.trigger_id.as_ref(), Some(&t.id));
    assert_eq!(task.title, t.title);
    assert_eq!(
        task.idempotency_key.as_str(),
        format!("sched:trg_000001:{}", SIX_Z + 1_800_000)
    );
    let input = ScheduledTaskInput::from_task(&task).unwrap();
    assert_eq!(input.fire_at, at(SIX_Z + 1_800_000));
    assert!(!task_has_untrusted_input(&task));
}

#[test]
fn the_window_starts_at_the_cursor_and_never_moves_back() {
    assert_eq!(schedule_window(None, at(10)), None);
    assert_eq!(schedule_window(Some(at(4)), at(10)), Some((at(4), at(10))));
    assert_eq!(schedule_window(Some(at(10)), at(10)), None);
    assert_eq!(schedule_window(Some(at(12)), at(10)), None);
}

#[test]
fn only_schedule_and_deadline_triggers_are_scheduled() {
    assert!(is_scheduled(&trigger()));
    let deadline: Trigger = serde_json::from_value(json!({"id":"trg_000002","chumId":"chum_000001",
        "title":"Filing","spec":{"kind":"deadline","at":SIX_Z,"leadMs":0}}))
    .unwrap();
    assert!(is_scheduled(&deadline));
    let event: Trigger = serde_json::from_value(json!({"id":"trg_000003","chumId":"chum_000001",
        "title":"Inbox","spec":{"kind":"event","source":"mail","eventType":"message.received"}}))
    .unwrap();
    assert!(!is_scheduled(&event));
}
