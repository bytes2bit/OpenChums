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
        user_words: vec![],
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

fn message(id: &str, chum: &str, session: &str, seq: u64, role: MessageRole, text: &str) -> Message {
    serde_json::from_value(json!({"id": id, "chumId": chum, "sessionId": session, "seq": seq,
        "role": role, "content": {"text": text}, "createdAt": seq}))
    .unwrap()
}

const ASKED: &str = "Let's do the daily quantity report for 2026-11-17. The movements CSV is at \
/srv/in/movements.csv. Save it to /srv/out/quantity-2026-11-17.csv and email it to boss@example.test.";

#[test]
fn s_102b_the_task_carries_the_users_own_words_even_when_the_summary_omits_them() {
    let s = session(None, false);
    let mut r = req();
    r.request = "Prepare and send the daily quantity report.".into();
    r.user_words = vec![
        message(
            "msg_000002",
            "chum_000001",
            "ses_000001",
            2,
            MessageRole::User,
            ASKED,
        ),
        // Not the user's own words in this session of this Chum: never carried.
        message(
            "msg_000003",
            "chum_000001",
            "ses_000001",
            3,
            MessageRole::Chum,
            "On it.",
        ),
        message(
            "msg_000004",
            "chum_000001",
            "ses_000002",
            4,
            MessageRole::User,
            "Other session.",
        ),
        message(
            "msg_000005",
            "chum_000002",
            "ses_000001",
            5,
            MessageRole::User,
            "Other Chum.",
        ),
    ];
    let t = plan_attended_task(
        &s,
        &[version(1, "provisional")],
        &r,
        TaskId::new("task_000009").unwrap(),
        EpochMs::new(5).unwrap(),
    )
    .unwrap();
    assert_eq!(
        task_user_words(&t),
        [TaskUserWords {
            message_id: "msg_000002".into(),
            text: ASKED.into()
        }]
    );
    // The summary stays the scope; the exact words come with it.
    assert_eq!(
        task_request(&t),
        Some("Prepare and send the daily quantity report.")
    );
    // A task started without them stores none, as before.
    assert!(
        plan(&s, &[version(1, "provisional")])
            .unwrap()
            .input
            .unwrap()
            .get(TASK_USER_WORDS_KEY)
            .is_none()
    );
}

#[test]
fn s_102b_carried_words_are_bounded_newest_first_and_cut_on_a_character() {
    let s = session(None, false);
    let mut r = req();
    r.user_words = (1..=10)
        .map(|n| {
            let text = if n == 10 {
                "é".repeat(5000)
            } else {
                format!("message {n}")
            };
            message(
                &format!("msg_{n:06}"),
                "chum_000001",
                "ses_000001",
                n,
                MessageRole::User,
                &text,
            )
        })
        .collect();
    let t = plan_attended_task(
        &s,
        &[version(1, "provisional")],
        &r,
        TaskId::new("task_000009").unwrap(),
        EpochMs::new(5).unwrap(),
    )
    .unwrap();
    let words = task_user_words(&t);
    assert_eq!(words.len(), MAX_TASK_USER_WORDS);
    assert_eq!(words[0].text, "message 3");
    assert_eq!(words[7].text.encode_utf16().count(), MAX_TASK_USER_WORD_UNITS);
}

#[test]
fn s_102k_a_conversation_task_that_ends_gets_one_note_with_its_outcome() {
    let started = plan(&session(None, false), &[version(1, "verified")]).unwrap();
    let mut running = started.clone();
    running.state = TaskState::Running;
    let ended = |state: TaskState, summary: Option<&str>| {
        let mut t = running.clone();
        t.state = state;
        t.outcome = summary.map(|s| TaskOutcome {
            summary: s.into(),
            artifacts: vec![],
        });
        t
    };
    let failed = ended(
        TaskState::Failed,
        Some("The check \"period\" failed: line 2 is dated 2026-11-17, but the report is for 2026-11-18."),
    );
    assert_eq!(
        task_outcome_note(&running, &failed).as_deref(),
        Some(
            "The task \"Today's quantity report\" stopped: The check \"period\" failed: line 2 is dated \
             2026-11-17, but the report is for 2026-11-18."
        )
    );
    assert_eq!(
        task_outcome_note(&running, &ended(TaskState::Succeeded, Some(" Sent. "))).as_deref(),
        Some("The task \"Today's quantity report\" is done: Sent.")
    );
    assert_eq!(
        task_outcome_note(&running, &ended(TaskState::Succeeded, None)).as_deref(),
        Some("The task \"Today's quantity report\" is done.")
    );
    assert_eq!(
        task_outcome_note(&running, &ended(TaskState::Cancelled, None)).as_deref(),
        Some("The task \"Today's quantity report\" was cancelled.")
    );
    // Not while it still works, not twice, and not for work no conversation started.
    assert_eq!(
        task_outcome_note(&running, &ended(TaskState::WaitingApproval, None)),
        None
    );
    assert_eq!(task_outcome_note(&failed, &failed), None);
    let mut scheduled = running.clone();
    scheduled.input = None;
    let mut scheduled_failed = failed.clone();
    scheduled_failed.input = None;
    assert_eq!(task_outcome_note(&scheduled, &scheduled_failed), None);
}
