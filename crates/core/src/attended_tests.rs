use super::*;

fn session(task: Option<&str>, tainted: bool) -> Session {
    let chum = ChumId::new("chum_000001").unwrap();
    let mut s = plan_session(
        SessionId::new("ses_000001").unwrap(),
        &chum,
        SessionKind::Conversation,
        None,
        None,
        EpochMs::new(1).unwrap(),
    );
    s.task_id = task.map(|t| TaskId::new(t).unwrap());
    s.tainted = tainted;
    s
}

fn version(n: u64, status: &str) -> SkillVersion {
    serde_json::from_value(
        json!({"chumId": "chum_000001", "name": "quantity-report", "version": n,
        "contentHash": sha256_hex(n.to_string()), "status": status, "createdAt": 1,
        "meta": {"description": "d", "inputs": [], "outputs": [], "checks": [], "neededTools": [],
            "statusHistory": [], "provenance": []}}),
    )
    .unwrap()
}

fn req() -> TaskStartRequest {
    TaskStartRequest {
        skill: "quantity-report".into(),
        title: "Today's quantity report".into(),
        request: "Let's do today's quantity report.".into(),
    }
}

fn plan(s: &Session, v: &[SkillVersion]) -> Result<Task, String> {
    plan_attended_task(
        s,
        v,
        &req(),
        TaskId::new("task_000009").unwrap(),
        EpochMs::new(5).unwrap(),
    )
}

#[test]
fn a_conversation_starts_an_attended_task_pinned_to_the_newest_runnable_version() {
    let versions = [
        version(1, "verified"),
        version(2, "provisional"),
        version(3, "draft"),
    ];
    let t = plan(&session(None, false), &versions).unwrap();
    assert_eq!(t.state, TaskState::Queued);
    assert_eq!(t.skill_pin.as_ref().unwrap().version.get(), 2);
    // No trigger: its runs are attended, so a provisional version may run (§9.2).
    assert!(t.trigger_id.is_none());
    assert_eq!(task_request(&t), Some("Let's do today's quantity report."));
    assert_eq!(t.input.as_ref().unwrap()[TASK_FROM_SESSION_KEY], "ses_000001");
    assert!(!task_has_untrusted_input(&t));
}

#[test]
fn a_task_started_from_a_tainted_session_starts_tainted() {
    let t = plan(&session(None, true), &[version(1, "verified")]).unwrap();
    assert!(task_has_untrusted_input(&t));
}

#[test]
fn tasks_do_not_start_tasks_and_unrunnable_or_unknown_skills_are_refused() {
    let e = plan(&session(Some("task_000001"), false), &[version(1, "verified")]).unwrap_err();
    assert!(e.contains("only a conversation"), "{e}");
    assert_eq!(
        plan(&session(None, false), &[]).unwrap_err(),
        "You have no skill named \"quantity-report\"."
    );
    let e = plan(
        &session(None, false),
        &[version(1, "draft"), version(2, "retired")],
    )
    .unwrap_err();
    assert!(
        e.starts_with("quantity-report cannot run for the user now:"),
        "{e}"
    );
    assert!(e.contains("retired"), "{e}");
}
