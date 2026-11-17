use super::*;
use crate::TurnResult;
use serde_json::{Value, json};

fn at(n: i64) -> EpochMs {
    EpochMs::new(n).unwrap()
}
fn task(state: &str, over: Value) -> Task {
    let mut v = json!({"id":"task_000001","chumId":"chum_000001","idempotencyKey":"k","title":"Export",
        "state":state,"leases":[],"budget":{},"routePolicy":{},"createdAt":0,"updatedAt":0});
    v.as_object_mut()
        .unwrap()
        .extend(over.as_object().unwrap().clone());
    serde_json::from_value(v).unwrap()
}
fn result(status: TurnStatus, text: &str, failure: Option<Value>) -> TurnResult {
    TurnResult {
        text: text.into(),
        tool_activity: vec![],
        usage: vec![],
        approvals: vec![],
        status,
        failure: failure.map(|f| serde_json::from_value(f).unwrap()),
        continuation_ref: None,
    }
}

#[test]
fn lease_names_come_from_the_input_deduplicated_and_validated() {
    assert!(task_lease_names(&task("ready", json!({}))).unwrap().is_empty());
    let t = task(
        "ready",
        json!({"input":{"leases":["sap:main","report:march","sap:main"]}}),
    );
    let names: Vec<String> = task_lease_names(&t)
        .unwrap()
        .iter()
        .map(|n| n.to_string())
        .collect();
    assert_eq!(names, ["sap:main", "report:march"]);
    assert!(task_lease_names(&task("ready", json!({"input":{"leases":"sap:main"}}))).is_err());
    assert!(task_lease_names(&task("ready", json!({"input":{"leases":[7]}}))).is_err());
}

#[test]
fn queued_tasks_wait_for_their_chum_and_batch_window() {
    let plain = task("queued", json!({}));
    assert!(may_promote(&plain, false, at(1)));
    assert!(!may_promote(&plain, true, at(1)));
    assert!(!may_promote(&task("ready", json!({})), false, at(1)));
    let batched = task(
        "queued",
        json!({"input":{"triggerId":"trg_000001","untrusted":true,"events":[],"notBefore":100}}),
    );
    assert_eq!(task_not_before(&batched), Some(at(100)));
    assert!(!may_promote(&batched, false, at(99)));
    assert!(may_promote(&batched, false, at(100)));
}

#[test]
fn only_ready_tasks_and_lease_or_engine_waits_are_retried() {
    assert!(is_startable(&task("ready", json!({}))));
    assert!(!is_startable(&task("queued", json!({}))));
    assert!(!is_startable(&task("running", json!({}))));
    let blocked =
        |reason: &str, message: &str| task("blocked", json!({"blocked":{"reason":reason,"message":message}}));
    assert!(is_startable(&blocked(
        "lease_held",
        "Waiting for the SAP window."
    )));
    assert!(is_startable(&blocked(
        "model_unavailable",
        no_engine_block().message.as_str()
    )));
    assert!(!is_startable(&blocked(
        "model_unavailable",
        "gpt-x is not available to this account."
    )));
    assert!(!is_startable(&blocked("budget_exhausted", "Out of turns.")));
}

#[test]
fn a_turn_outcome_maps_to_the_task_state() {
    let running = task(
        "running",
        json!({"leases":["sap:main"],"ownerSessionId":"ses_000001"}),
    );
    let done = turn_verdict(
        &running,
        &result(TurnStatus::Completed, "  Exported 5 files. ", None),
    );
    assert_eq!(
        done,
        TurnVerdict::Succeed(TaskOutcome {
            summary: "Exported 5 files.".into(),
            artifacts: vec![]
        })
    );
    let next = apply_verdict(&running, &done, at(9)).unwrap().unwrap();
    assert_eq!(next.state, TaskState::Succeeded);
    assert!(next.leases.is_empty() && next.owner_session_id.is_none());

    let empty = turn_verdict(&running, &result(TurnStatus::Completed, " ", None));
    assert!(matches!(empty, TurnVerdict::Succeed(o) if o.summary.contains("without a summary")));
    assert_eq!(
        turn_verdict(&running, &result(TurnStatus::Interrupted, "", None)),
        TurnVerdict::Requeue
    );
    let limited = turn_verdict(
        &running,
        &result(TurnStatus::Failed, "", Some(json!({"kind":"usage_limit"}))),
    );
    let TurnVerdict::Block(b) = &limited else {
        panic!("{limited:?}")
    };
    assert_eq!(b.reason, BlockedReason::SubscriptionLimited);
    let blocked = apply_verdict(&running, &limited, at(9)).unwrap().unwrap();
    assert!(blocked.leases.is_empty(), "leases are held only while running");
    assert_eq!(blocked.owner_session_id, running.owner_session_id);
    let broken = turn_verdict(
        &running,
        &result(
            TurnStatus::Failed,
            "",
            Some(json!({"kind":"engine_error","message":"stream reset"})),
        ),
    );
    assert_eq!(
        broken,
        TurnVerdict::Fail("The model engine failed: stream reset".into())
    );
    let failed = apply_verdict(&running, &broken, at(9)).unwrap().unwrap();
    assert_eq!(
        failed.outcome.unwrap().summary,
        "The model engine failed: stream reset"
    );

    // A task the session already moved is left alone.
    let asked = task("waiting_input", json!({}));
    assert_eq!(
        turn_verdict(&asked, &result(TurnStatus::Completed, "Which sheet?", None)),
        TurnVerdict::Keep
    );
    assert_eq!(apply_verdict(&asked, &TurnVerdict::Keep, at(9)).unwrap(), None);
}
