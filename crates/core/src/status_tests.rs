use super::*;
use crate::domain_test_helpers::*;
use serde_json::json;
fn session() -> Session {
    decode(
        json!({"id":"ses_000001","chumId":"chum_000001","kind":"learning","state":"active","tainted":false,"continuations":[],"turns":0,"createdAt":0}),
    )
}
#[test]
fn inv_14_headline_priority_tracks_runtime() {
    use ActivityKind::*;
    let mut tasks = vec![];
    for (i, state) in [
        TaskState::Running,
        TaskState::Blocked,
        TaskState::WaitingInput,
        TaskState::WaitingApproval,
    ]
    .iter()
    .enumerate()
    {
        let mut t = task();
        t.id = TaskId::new(format!("task_{:06}", i + 1)).unwrap();
        t.state = *state;
        if *state == TaskState::Blocked {
            t.blocked = Some(decode(
                json!({"reason":"missing_input","message":"Put the files in the folder."}),
            ));
        }
        tasks.push(t);
    }
    for (n, expected) in [
        (4, WaitingApproval),
        (3, WaitingInput),
        (2, Blocked),
        (1, Learning),
    ] {
        assert_eq!(derive_status(false, &tasks[..n], &[session()]).headline, expected);
    }
    assert_eq!(derive_status(false, &tasks[..1], &[]).headline, Working);
    assert_eq!(derive_status(false, &[], &[]).headline, Available);
}
#[test]
fn parked_learning_listed_without_headline() {
    let mut queued = task();
    queued.state = TaskState::Queued;
    let mut done = task();
    done.state = TaskState::Succeeded;
    let mut s = session();
    s.state = SessionState::Parked;
    s.id = SessionId::new("ses_00000p").unwrap();
    let status = derive_status(true, &[queued, done], &[s]);
    assert!(status.paused);
    assert_eq!(status.headline, ActivityKind::Available);
    assert_eq!(
        status.activities,
        vec![Activity {
            kind: ActivityKind::Learning,
            title: "learning session".into(),
            task_id: None,
            session_id: Some(SessionId::new("ses_00000p").unwrap()),
            blocked: None,
            parked: true
        }]
    );
}
#[test]
fn blocked_activity_carries_machine_and_plain_reason() {
    let mut t = task();
    t.state = TaskState::Blocked;
    t.blocked = Some(decode(
        json!({"reason":"lease_held","message":"Waiting for the SAP window."}),
    ));
    assert_eq!(
        derive_status(false, &[t.clone()], &[]).activities[0].blocked,
        t.blocked
    );
}
