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

#[test]
fn a_pending_approval_holds_the_task_instead_of_finishing_it() {
    let running = task("running", json!({}));
    let done = result(TurnStatus::Completed, "Asked to send it.", None);
    assert_eq!(
        task_turn_verdict(&running, &done, true),
        TurnVerdict::AwaitApproval
    );
    assert!(matches!(
        task_turn_verdict(&running, &done, false),
        TurnVerdict::Succeed(_)
    ));
    assert_eq!(
        task_turn_verdict(&running, &result(TurnStatus::Interrupted, "", None), true),
        TurnVerdict::AwaitApproval
    );
    let waiting = apply_verdict(&running, &TurnVerdict::AwaitApproval, at(5))
        .unwrap()
        .unwrap();
    assert_eq!(waiting.state, TaskState::WaitingApproval);
    assert!(waiting.outcome.is_none());
    // A task the session already moved keeps its state.
    assert_eq!(
        task_turn_verdict(&task("failed", json!({})), &done, true),
        TurnVerdict::Keep
    );
    assert_eq!(
        task_turn_verdict(&task("waiting_input", json!({})), &done, false),
        TurnVerdict::Keep
    );
    // S-102e: a turn that reported waiting for input and then proposed an action waits for the
    // approval, which resumes it; an answer never would.
    let asked = task("waiting_input", json!({}));
    assert_eq!(task_turn_verdict(&asked, &done, true), TurnVerdict::AwaitApproval);
    let next = apply_verdict(&asked, &TurnVerdict::AwaitApproval, at(6))
        .unwrap()
        .unwrap();
    assert_eq!(next.state, TaskState::WaitingApproval);
    assert!(next.outcome.is_none());
}

#[test]
fn decided_actions_are_reported_newest_first_and_bounded() {
    let mut a = crate::domain_test_helpers::action();
    assert_eq!(
        decided_actions_note(std::slice::from_ref(&a), &Default::default()),
        None
    );
    a.state = ActionState::Denied;
    a.outcome = Some(Text::new("denied by the user").unwrap());
    let note = decided_actions_note(std::slice::from_ref(&a), &Default::default()).unwrap();
    assert_eq!(
        note,
        "What became of your actions:\n- act_000001 mail.send \u{2192} boss@example.test: denied (denied by the user)"
    );
    let many: Vec<Action> = (0..30)
        .map(|i| {
            let mut x = a.clone();
            x.id = ActionId::new(format!("act_{i:06}")).unwrap();
            x.updated_at = at(i);
            x
        })
        .collect();
    let note = decided_actions_note(&many, &Default::default()).unwrap();
    assert_eq!(note.lines().count(), 1 + MAX_DECIDED_ACTIONS_IN_PROMPT);
    assert!(note.lines().nth(1).unwrap().contains("act_000029"));
}

#[test]
fn s_102c_an_executed_action_shows_its_connectors_result_bounded_with_its_artifact() {
    let mut a = crate::domain_test_helpers::action();
    a.tool = ToolName::new("mail.draft.create").unwrap();
    a.state = ActionState::Succeeded;
    a.outcome = Some(Text::new("completed").unwrap());
    let hash = Sha256::new("c".repeat(64)).unwrap();
    a.result_hash = Some(hash.clone());
    let results = std::collections::BTreeMap::from([(
        hash.clone(),
        "Created the draft. The draft ID is d-7f3a.".to_owned(),
    )]);
    let note = decided_actions_note(std::slice::from_ref(&a), &results).unwrap();
    assert_eq!(
        note,
        "What became of your actions:\n- act_000001 mail.draft.create \u{2192} boss@example.test: succeeded (completed)\n  Result: Created the draft. The draft ID is d-7f3a."
    );
    // No stored result: the line is as before.
    assert!(
        !decided_actions_note(std::slice::from_ref(&a), &Default::default())
            .unwrap()
            .contains("Result")
    );
    // A long result is cut on a character and names the artifact holding all of it.
    let long = std::collections::BTreeMap::from([(hash.clone(), "é".repeat(5000))]);
    let note = decided_actions_note(std::slice::from_ref(&a), &long).unwrap();
    let shown = note.split("Result: ").nth(1).unwrap();
    assert_eq!(
        shown.chars().filter(|c| *c == 'é').count(),
        MAX_ACTION_RESULT_UNITS
    );
    assert!(
        shown.ends_with(&format!("[…cut; the whole result is artifact {hash}]")),
        "{shown}"
    );
}

#[test]
fn s_102c_a_stored_result_reads_like_the_bridge_shows_a_tool_result() {
    let r = |content: Value, structured: Option<Value>| crate::ToolCallResult {
        content: content.as_array().unwrap().clone(),
        is_error: false,
        structured_content: structured,
    };
    assert_eq!(
        action_result_text(&r(json!([{"type":"text","text":"Draft d-1 created."}]), None)),
        "Draft d-1 created."
    );
    assert_eq!(
        action_result_text(&r(json!([]), Some(json!({"draftId":"d-1"})))),
        r#"{"draftId":"d-1"}"#
    );
    assert_eq!(
        action_result_text(&r(
            json!([{"type":"text","text":"{\"draftId\": \"d-1\"}"}]),
            Some(json!({"draftId":"d-1"}))
        )),
        r#"{"draftId":"d-1"}"#
    );
    assert_eq!(
        action_result_text(&r(
            json!([{"type":"text","text":"Created."}]),
            Some(json!({"draftId":"d-1"}))
        )),
        "Created.\n{\"draftId\":\"d-1\"}"
    );
}

#[test]
fn s_102h_a_decision_made_while_the_turn_ran_is_unseen_but_answers_in_the_call_are_seen() {
    let mut proposed = crate::domain_test_helpers::action();
    proposed.state = ActionState::AwaitingApproval;
    let id = proposed.id.clone();
    let mut sent = proposed.clone();
    sent.state = ActionState::Succeeded;
    sent.outcome = Some(Text::new("completed").unwrap());
    // Proposed by this turn and approved before it ended.
    assert!(decided_unseen_during_turn(&[], std::slice::from_ref(&sent)));
    // Waiting when the turn started and decided since.
    assert!(decided_unseen_during_turn(
        &[(id.clone(), ActionState::AwaitingApproval)],
        std::slice::from_ref(&sent)
    ));
    // Still waiting: nothing decided.
    assert!(!decided_unseen_during_turn(&[], std::slice::from_ref(&proposed)));
    // Decided before the turn started: the turn's prompt said so.
    assert!(!decided_unseen_during_turn(
        &[(id.clone(), ActionState::Succeeded)],
        std::slice::from_ref(&sent)
    ));
    // Run under a grant, or denied by policy, inside the call: the call's result said so.
    let mut granted = sent.clone();
    granted.grant_id = Some(GrantId::new("grant_000001").unwrap());
    assert!(!decided_unseen_during_turn(&[], &[granted]));
    let mut refused = sent.clone();
    refused.state = ActionState::Denied;
    refused.outcome = Some(Text::new("policy: denied by rule").unwrap());
    assert!(!decided_unseen_during_turn(&[], &[refused.clone()]));
    // The user's denial during the turn is a decision it did not see.
    refused.outcome = Some(Text::new("denied by the user").unwrap());
    assert!(decided_unseen_during_turn(&[], &[refused]));
}
