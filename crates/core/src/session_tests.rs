use super::*;
use crate::DEFAULT_CONTEXT_BUDGETS;
use serde_json::{Value, json};

fn at(n: i64) -> EpochMs {
    EpochMs::new(n).unwrap()
}
fn chum() -> Chum {
    serde_json::from_value(
        json!({"id":"chum_000001","name":"Ledger","timezone":"Europe/Paris",
        "locale":"fr-FR","paused":false,"createdAt":0}),
    )
    .unwrap()
}
fn task(input: Value) -> Task {
    serde_json::from_value(
        json!({"id":"task_000001","chumId":"chum_000001","idempotencyKey":"k1",
        "title":"Reconcile March statements","state":"running","leases":[],"budget":{},"routePolicy":{},
        "input":input,"createdAt":0,"updatedAt":0}),
    )
    .unwrap()
}
fn sid(n: u32) -> SessionId {
    SessionId::new(format!("ses_{n:06}")).unwrap()
}
fn session(state: SessionState) -> Session {
    let mut s = plan_session(sid(1), &chum().id, SessionKind::Conversation, None, None, at(5));
    s.state = state;
    s
}

#[test]
fn only_the_listed_session_moves_are_allowed_and_closing_is_stamped() {
    let all = [Active, Parked, Closed, Archived];
    for from in all {
        for to in all {
            let ok = transition_session(&session(from), to, at(9)).is_ok();
            assert_eq!(
                ok,
                SESSION_TRANSITIONS.contains(&(from, to)),
                "{from:?} -> {to:?}"
            );
        }
    }
    let closed = transition_session(&session(Active), Closed, at(9)).unwrap();
    assert_eq!(closed.closed_at, Some(at(9)));
    assert_eq!(
        transition_session(&session(Active), Parked, at(9))
            .unwrap()
            .closed_at,
        None
    );
}

#[test]
fn a_session_starts_tainted_for_untrusted_input_and_inherits_taint_on_rotation() {
    let clean = task(json!({"triggerId":"trg_000001","fireAt":1}));
    let untrusted = task(json!({"triggerId":"trg_000001","untrusted":true,"events":[]}));
    let c = chum();
    let s = plan_session(sid(1), &c.id, SessionKind::Task, Some(&clean), None, at(1));
    assert!(!s.tainted);
    assert_eq!((s.state, s.task_id.clone()), (Active, Some(clean.id.clone())));
    assert!(plan_session(sid(2), &c.id, SessionKind::Task, Some(&untrusted), None, at(1)).tainted);
    let mut prev = s.clone();
    prev.tainted = true;
    let next = plan_session(sid(3), &c.id, SessionKind::Task, Some(&clean), Some(&prev), at(2));
    assert!(next.tainted);
    assert_eq!(next.previous_session_id, Some(prev.id));
}

#[test]
fn a_session_rotates_at_its_turn_or_token_limit_only_while_active() {
    let limits = ContinuationLimits {
        max_turns: 3,
        max_tokens: 1000,
    };
    let mut s = session(Active);
    s.turns = NonNegInt::new(2).unwrap();
    assert!(!needs_rotation(&s, 999, limits));
    assert!(needs_rotation(&s, 1000, limits));
    s.turns = NonNegInt::new(3).unwrap();
    assert!(needs_rotation(&s, 0, limits));
    s.state = Parked;
    assert!(!needs_rotation(&s, 5000, limits));
}

#[test]
fn a_handoff_note_is_read_from_the_reply_and_bounded() {
    let reply = "Here it is:\n{\"goal\":\"Reconcile March\",\"state\":\"3 of 5 statements matched\",\
        \"decisions\":[\"Use the bank's CSV\",\" \"],\"openQuestions\":[\"Is the 12 March fee expected?\"]}\nDone.";
    let note = parse_handoff_note(reply).unwrap();
    assert_eq!(note.goal, "Reconcile March");
    assert_eq!(note.state, "3 of 5 statements matched");
    assert_eq!(note.decisions, ["Use the bank's CSV"]);
    assert_eq!(note.open_questions, ["Is the 12 March fee expected?"]);
    assert_eq!(parse_handoff_note("I have nothing to add."), None);
    assert_eq!(parse_handoff_note("{\"goal\":\"\",\"state\":\" \"}"), None);
    assert_eq!(parse_handoff_note("{not json}"), None);
    let long = json!({"goal":"g","state":"x".repeat(9000),"decisions":vec!["d"; 50]}).to_string();
    let note = parse_handoff_note(&long).unwrap();
    assert_eq!(note.state.chars().count(), 4000);
    assert_eq!(note.decisions.len(), 20);
}

#[test]
fn the_runtime_writes_a_note_from_the_task_when_the_session_gives_none() {
    let t = task(json!({}));
    let note = fallback_handoff_note(Some(&t));
    assert_eq!(note.goal, "Reconcile March statements");
    assert!(note.state.contains("running"), "{}", note.state);
    assert!(
        fallback_handoff_note(None)
            .state
            .contains("without a handoff note")
    );
}

#[test]
fn the_start_up_packet_carries_identity_task_and_handoff() {
    let c = chum();
    let t = task(json!({}));
    let s = plan_session(sid(2), &c.id, SessionKind::Task, Some(&t), None, at(1));
    let note = HandoffNote {
        goal: "Reconcile March".into(),
        state: "3 of 5 statements matched".into(),
        decisions: vec!["Use the bank's CSV".into()],
        open_questions: vec![],
    };
    let packet = session_context_packet(
        &SessionContext {
            session: &s,
            chum: &c,
            responsibilities: &[],
            task: Some(&t),
            handoff: Some(&note),
            now: at(1_794_895_200_000),
        },
        DEFAULT_CONTEXT_BUDGETS,
    );
    assert!(packet.prefix.contains(SESSION_INSTRUCTIONS));
    assert!(packet.prefix.contains("Ledger"), "{}", packet.prefix);
    assert!(packet.suffix.contains("Reconcile March statements"));
    assert!(packet.suffix.contains("3 of 5 statements matched"));
    assert!(packet.suffix.contains("Use the bank's CSV"));
    assert!(
        packet.suffix.contains("2026-11-17T07:00:00+01:00"),
        "{}",
        packet.suffix
    );
    // A conversation rotated without a task still carries the note.
    let conv = plan_session(sid(3), &c.id, SessionKind::Conversation, None, None, at(1));
    let packet = session_context_packet(
        &SessionContext {
            session: &conv,
            chum: &c,
            responsibilities: &[],
            task: None,
            handoff: Some(&note),
            now: at(1),
        },
        DEFAULT_CONTEXT_BUDGETS,
    );
    assert!(packet.suffix.contains("3 of 5 statements matched"));
}
