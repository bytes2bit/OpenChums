//! Archived task.test.ts: 81 separately named state-pairs + six other cases, then regression coverage.
//! Expectations are literal contracts; wrong transitions, lost cleanup, or unauthorized ownership fail them.
use openchums_core::{
    TASK_TRANSITIONS, TERMINAL_TASK_STATES, TaskTransitionEffect::*, TransitionOptions, assign_owner,
    can_transition, hand_off_owner, transition_task,
};
use openchums_protocol::{
    BlockedInfo, BlockedReason, ChumId, EpochMs, ErrorCode, ErrorEnvelope, ModelRole, NonEmpty, NonNegInt,
    RoutePolicy, SessionId, Task, TaskBudget, TaskId, TaskOutcome, TaskState, TaskState::*, Text,
};

fn t0() -> EpochMs {
    EpochMs::new(1_763_337_600_000).unwrap()
}
fn t1() -> EpochMs {
    EpochMs::new(1_763_337_600_123).unwrap()
}
fn a() -> SessionId {
    SessionId::new("ses_00000a").unwrap()
}
fn b() -> SessionId {
    SessionId::new("ses_00000b").unwrap()
}
fn blocked_info() -> BlockedInfo {
    BlockedInfo {
        reason: BlockedReason::LeaseHeld,
        message: NonEmpty::new("Waiting for the SAP window.").unwrap(),
        retry_at: None,
    }
}
fn options(to: TaskState) -> TransitionOptions {
    TransitionOptions {
        at: t0(),
        blocked: (to == Blocked).then(blocked_info),
    }
}
fn make_task(state: TaskState) -> Task {
    Task {
        id: TaskId::new("task_000001").unwrap(),
        chum_id: ChumId::new("chum_000001").unwrap(),
        trigger_id: None,
        parent_id: None,
        idempotency_key: Text::new("k1").unwrap(),
        title: Text::new("Daily report").unwrap(),
        state,
        blocked: (state == Blocked).then(blocked_info),
        skill_pin: None,
        owner_session_id: None,
        leases: vec![],
        budget: TaskBudget {
            tokens: None,
            specialist_calls: None,
            turns: None,
            retries: None,
            wall_clock_ms: None,
        },
        route_policy: RoutePolicy {
            allowed_roles: vec![ModelRole::Base],
            max_escalations: NonNegInt::new(0).unwrap(),
        },
        input: None,
        outcome: None,
        created_at: t0(),
        updated_at: t0(),
    }
}
fn held_task(state: TaskState) -> Task {
    let mut task = make_task(state);
    task.owner_session_id = Some(a());
    task.leases = vec!["report:daily".parse().unwrap()];
    task.outcome = Some(TaskOutcome {
        summary: "Completed earlier output".into(),
        artifacts: vec![],
    });
    task
}
fn assert_error(error: ErrorEnvelope, code: ErrorCode, message: &str) {
    assert_eq!(error.code(), code);
    assert_eq!(error.message(), message);
    assert_eq!(error.blocked_reason(), None);
    assert_eq!(error.retryable(), None);
    assert_eq!(error.retry_after_ms(), None);
    assert_eq!(error.details(), None);
}

#[test]
fn transition_table_equals_documented_legal_set() {
    let expected = vec![
        (Queued, Ready),
        (Queued, Cancelled),
        (Ready, Running),
        (Ready, Blocked),
        (Ready, Cancelled),
        (Running, WaitingInput),
        (Running, WaitingApproval),
        (Running, Blocked),
        (Running, Succeeded),
        (Running, Failed),
        (Running, Cancelled),
        (Running, Ready),
        (WaitingInput, Running),
        (WaitingInput, Cancelled),
        (WaitingApproval, Running),
        (WaitingApproval, Cancelled),
        (Blocked, Ready),
        (Blocked, Running),
        (Blocked, Failed),
        (Blocked, Cancelled),
    ];
    let actual: Vec<_> = TASK_TRANSITIONS
        .iter()
        .flat_map(|(from, tos)| tos.iter().map(move |to| (*from, *to)))
        .collect();
    assert_eq!(actual, expected);
    assert_eq!(TASK_TRANSITIONS.len(), 9);
    assert_eq!(TERMINAL_TASK_STATES, &[Succeeded, Failed, Cancelled]);
}

macro_rules! state_pair {
    ($name:ident, $from:ident, $to:ident, $legal:literal) => {
        #[test]
        fn $name() {
            assert_eq!(can_transition($from, $to), $legal);
            let task = make_task($from);
            let result = transition_task(&task, $to, options($to));
            assert_eq!(result.is_ok(), $legal);
            if let Ok(result) = result {
                assert_eq!(result.task.state, $to);
                result.task.validate().unwrap();
            }
        }
    };
}
state_pair!(rejects_queued_to_queued, Queued, Queued, false);
state_pair!(allows_queued_to_ready, Queued, Ready, true);
state_pair!(rejects_queued_to_running, Queued, Running, false);
state_pair!(rejects_queued_to_waiting_input, Queued, WaitingInput, false);
state_pair!(rejects_queued_to_waiting_approval, Queued, WaitingApproval, false);
state_pair!(rejects_queued_to_blocked, Queued, Blocked, false);
state_pair!(rejects_queued_to_succeeded, Queued, Succeeded, false);
state_pair!(rejects_queued_to_failed, Queued, Failed, false);
state_pair!(allows_queued_to_cancelled, Queued, Cancelled, true);
state_pair!(rejects_ready_to_queued, Ready, Queued, false);
state_pair!(rejects_ready_to_ready, Ready, Ready, false);
state_pair!(allows_ready_to_running, Ready, Running, true);
state_pair!(rejects_ready_to_waiting_input, Ready, WaitingInput, false);
state_pair!(rejects_ready_to_waiting_approval, Ready, WaitingApproval, false);
state_pair!(allows_ready_to_blocked, Ready, Blocked, true);
state_pair!(rejects_ready_to_succeeded, Ready, Succeeded, false);
state_pair!(rejects_ready_to_failed, Ready, Failed, false);
state_pair!(allows_ready_to_cancelled, Ready, Cancelled, true);
state_pair!(rejects_running_to_queued, Running, Queued, false);
state_pair!(allows_running_to_ready, Running, Ready, true);
state_pair!(rejects_running_to_running, Running, Running, false);
state_pair!(allows_running_to_waiting_input, Running, WaitingInput, true);
state_pair!(allows_running_to_waiting_approval, Running, WaitingApproval, true);
state_pair!(allows_running_to_blocked, Running, Blocked, true);
state_pair!(allows_running_to_succeeded, Running, Succeeded, true);
state_pair!(allows_running_to_failed, Running, Failed, true);
state_pair!(allows_running_to_cancelled, Running, Cancelled, true);
state_pair!(rejects_waiting_input_to_queued, WaitingInput, Queued, false);
state_pair!(rejects_waiting_input_to_ready, WaitingInput, Ready, false);
state_pair!(allows_waiting_input_to_running, WaitingInput, Running, true);
state_pair!(
    rejects_waiting_input_to_waiting_input,
    WaitingInput,
    WaitingInput,
    false
);
state_pair!(
    rejects_waiting_input_to_waiting_approval,
    WaitingInput,
    WaitingApproval,
    false
);
state_pair!(rejects_waiting_input_to_blocked, WaitingInput, Blocked, false);
state_pair!(rejects_waiting_input_to_succeeded, WaitingInput, Succeeded, false);
state_pair!(rejects_waiting_input_to_failed, WaitingInput, Failed, false);
state_pair!(allows_waiting_input_to_cancelled, WaitingInput, Cancelled, true);
state_pair!(rejects_waiting_approval_to_queued, WaitingApproval, Queued, false);
state_pair!(rejects_waiting_approval_to_ready, WaitingApproval, Ready, false);
state_pair!(allows_waiting_approval_to_running, WaitingApproval, Running, true);
state_pair!(
    rejects_waiting_approval_to_waiting_input,
    WaitingApproval,
    WaitingInput,
    false
);
state_pair!(
    rejects_waiting_approval_to_waiting_approval,
    WaitingApproval,
    WaitingApproval,
    false
);
state_pair!(
    rejects_waiting_approval_to_blocked,
    WaitingApproval,
    Blocked,
    false
);
state_pair!(
    rejects_waiting_approval_to_succeeded,
    WaitingApproval,
    Succeeded,
    false
);
state_pair!(rejects_waiting_approval_to_failed, WaitingApproval, Failed, false);
state_pair!(
    allows_waiting_approval_to_cancelled,
    WaitingApproval,
    Cancelled,
    true
);
state_pair!(rejects_blocked_to_queued, Blocked, Queued, false);
state_pair!(allows_blocked_to_ready, Blocked, Ready, true);
state_pair!(allows_blocked_to_running, Blocked, Running, true);
state_pair!(rejects_blocked_to_waiting_input, Blocked, WaitingInput, false);
state_pair!(
    rejects_blocked_to_waiting_approval,
    Blocked,
    WaitingApproval,
    false
);
state_pair!(rejects_blocked_to_blocked, Blocked, Blocked, false);
state_pair!(rejects_blocked_to_succeeded, Blocked, Succeeded, false);
state_pair!(allows_blocked_to_failed, Blocked, Failed, true);
state_pair!(allows_blocked_to_cancelled, Blocked, Cancelled, true);
state_pair!(rejects_succeeded_to_queued, Succeeded, Queued, false);
state_pair!(rejects_succeeded_to_ready, Succeeded, Ready, false);
state_pair!(rejects_succeeded_to_running, Succeeded, Running, false);
state_pair!(rejects_succeeded_to_waiting_input, Succeeded, WaitingInput, false);
state_pair!(
    rejects_succeeded_to_waiting_approval,
    Succeeded,
    WaitingApproval,
    false
);
state_pair!(rejects_succeeded_to_blocked, Succeeded, Blocked, false);
state_pair!(rejects_succeeded_to_succeeded, Succeeded, Succeeded, false);
state_pair!(rejects_succeeded_to_failed, Succeeded, Failed, false);
state_pair!(rejects_succeeded_to_cancelled, Succeeded, Cancelled, false);
state_pair!(rejects_failed_to_queued, Failed, Queued, false);
state_pair!(rejects_failed_to_ready, Failed, Ready, false);
state_pair!(rejects_failed_to_running, Failed, Running, false);
state_pair!(rejects_failed_to_waiting_input, Failed, WaitingInput, false);
state_pair!(rejects_failed_to_waiting_approval, Failed, WaitingApproval, false);
state_pair!(rejects_failed_to_blocked, Failed, Blocked, false);
state_pair!(rejects_failed_to_succeeded, Failed, Succeeded, false);
state_pair!(rejects_failed_to_failed, Failed, Failed, false);
state_pair!(rejects_failed_to_cancelled, Failed, Cancelled, false);
state_pair!(rejects_cancelled_to_queued, Cancelled, Queued, false);
state_pair!(rejects_cancelled_to_ready, Cancelled, Ready, false);
state_pair!(rejects_cancelled_to_running, Cancelled, Running, false);
state_pair!(rejects_cancelled_to_waiting_input, Cancelled, WaitingInput, false);
state_pair!(
    rejects_cancelled_to_waiting_approval,
    Cancelled,
    WaitingApproval,
    false
);
state_pair!(rejects_cancelled_to_blocked, Cancelled, Blocked, false);
state_pair!(rejects_cancelled_to_succeeded, Cancelled, Succeeded, false);
state_pair!(rejects_cancelled_to_failed, Cancelled, Failed, false);
state_pair!(rejects_cancelled_to_cancelled, Cancelled, Cancelled, false);

#[test]
fn blocked_requires_reasons_and_leaving_blocked_clears_them() {
    assert!(
        transition_task(
            &make_task(Running),
            Blocked,
            TransitionOptions {
                at: t0(),
                blocked: None
            }
        )
        .is_err()
    );
    assert!(
        transition_task(
            &make_task(Running),
            Failed,
            TransitionOptions {
                at: t0(),
                blocked: Some(blocked_info())
            }
        )
        .is_err()
    );
    let result = transition_task(&make_task(Blocked), Running, options(Running)).unwrap();
    assert_eq!(result.task.blocked, None);
}

#[test]
fn cancellation_releases_leases_owner_and_voids_pending_approvals() {
    let result = transition_task(&held_task(WaitingApproval), Cancelled, options(Cancelled)).unwrap();
    assert_eq!(
        result.effects,
        vec![ReleaseLeases, ReleaseOwner, VoidPendingApprovals]
    );
    assert!(result.task.leases.is_empty());
    assert_eq!(result.task.owner_session_id, None);
}

#[test]
fn inv_09_second_session_cannot_take_an_owned_task() {
    let task = assign_owner(&make_task(Running), &a(), t0()).unwrap();
    assert!(assign_owner(&task, &a(), t0()).is_ok());
    assert_eq!(
        assign_owner(&task, &b(), t0()).unwrap_err().code(),
        ErrorCode::Conflict
    );
}

#[test]
fn inv_09_ownership_moves_only_by_explicit_handoff_from_current_owner() {
    let task = held_task(Running);
    assert!(hand_off_owner(&task, &b(), &a(), t0()).is_err());
    assert_eq!(
        hand_off_owner(&task, &a(), &b(), t0()).unwrap().owner_session_id,
        Some(b())
    );
}

#[test]
fn inv_09_terminal_tasks_take_no_owner() {
    assert!(assign_owner(&make_task(Succeeded), &a(), t0()).is_err());
}

// Supplemental coverage: each test catches a missing branch, mutation, cleanup instruction, or error precedence.
#[test]
fn transition_updates_timestamp_and_preserves_other_task_fields() {
    let task = held_task(Running);
    let result = transition_task(
        &task,
        WaitingInput,
        TransitionOptions {
            at: t1(),
            blocked: None,
        },
    )
    .unwrap();
    let mut expected = task.clone();
    expected.state = WaitingInput;
    expected.updated_at = t1();
    assert_eq!(result.task, expected);
    assert_eq!(task.updated_at, t0());
    assert_eq!(task.state, Running);
}

#[test]
fn requeue_releases_leases_and_owner_for_every_ready_entry() {
    for from in [Queued, Running, Blocked] {
        let task = held_task(from);
        let result = transition_task(
            &task,
            Ready,
            TransitionOptions {
                at: t1(),
                blocked: None,
            },
        )
        .unwrap();
        assert_eq!(result.effects, vec![ReleaseLeases, ReleaseOwner]);
        let mut expected = task.clone();
        expected.state = Ready;
        expected.updated_at = t1();
        expected.owner_session_id = None;
        expected.leases.clear();
        expected.blocked = None;
        assert_eq!(result.task, expected);
        assert_eq!(task.owner_session_id, Some(a()));
        assert_eq!(task.leases.len(), 1);
    }
}

#[test]
fn success_releases_leases_and_owner_and_keeps_completed_output() {
    let task = held_task(Running);
    let result = transition_task(&task, Succeeded, options(Succeeded)).unwrap();
    let mut expected = task.clone();
    expected.state = Succeeded;
    expected.owner_session_id = None;
    expected.leases.clear();
    assert_eq!(result.task, expected);
    assert_eq!(result.effects, vec![ReleaseLeases, ReleaseOwner]);
}

#[test]
fn failure_releases_leases_owner_and_keeps_completed_output() {
    for from in [Running, Blocked] {
        let task = held_task(from);
        let result = transition_task(&task, Failed, options(Failed)).unwrap();
        let mut expected = task.clone();
        expected.state = Failed;
        expected.blocked = None;
        expected.owner_session_id = None;
        expected.leases.clear();
        assert_eq!(result.task, expected);
        assert_eq!(result.effects, vec![ReleaseLeases, ReleaseOwner]);
    }
}

#[test]
fn waiting_and_blocked_transitions_retain_resources_without_cleanup() {
    for to in [WaitingInput, WaitingApproval, Blocked] {
        let task = held_task(Running);
        let result = transition_task(&task, to, options(to)).unwrap();
        assert!(result.effects.is_empty());
        let mut expected = task.clone();
        expected.state = to;
        expected.blocked = (to == Blocked).then(blocked_info);
        assert_eq!(result.task, expected);
    }
}

#[test]
fn entering_blocked_keeps_supplied_machine_and_plain_reasons() {
    let reason = BlockedInfo {
        reason: BlockedReason::AuthRequired,
        message: NonEmpty::new("Please sign in again.").unwrap(),
        retry_at: None,
    };
    let result = transition_task(
        &make_task(Ready),
        Blocked,
        TransitionOptions {
            at: t1(),
            blocked: Some(reason.clone()),
        },
    )
    .unwrap();
    assert_eq!(result.task.blocked, Some(reason));
    assert_eq!(result.task.updated_at, t1());
}

#[test]
fn illegal_transition_error_precedes_invalid_blocked_options() {
    for (from, to, to_name) in [(Queued, Blocked, "blocked"), (Queued, Failed, "failed")] {
        let blocked = (to == Failed).then(blocked_info);
        let error =
            transition_task(&make_task(from), to, TransitionOptions { at: t1(), blocked }).unwrap_err();
        assert_error(
            error,
            ErrorCode::FailedPrecondition,
            &format!("task task_000001 cannot move from queued to {to_name}"),
        );
    }
}

#[test]
fn blocked_options_errors_have_archived_envelope() {
    for (to, blocked) in [(Blocked, None), (Failed, Some(blocked_info()))] {
        let error =
            transition_task(&make_task(Running), to, TransitionOptions { at: t1(), blocked }).unwrap_err();
        assert_error(
            error,
            ErrorCode::InvalidArgument,
            "a blocked reason is required exactly when moving to blocked",
        );
    }
}

#[test]
fn rejected_transition_preserves_caller_task() {
    let task = held_task(Blocked);
    let before = task.clone();
    assert!(transition_task(&task, Succeeded, options(Succeeded)).is_err());
    assert_eq!(task, before);
}

#[test]
fn inv_09_assignment_and_same_owner_refresh_preserve_task_and_update_timestamp() {
    for state in [Queued, Ready, Running, WaitingInput, WaitingApproval, Blocked] {
        for owner in [None, Some(a())] {
            let mut task = held_task(state);
            task.owner_session_id = owner;
            let result = assign_owner(&task, &a(), t1()).unwrap();
            let mut expected = task.clone();
            expected.owner_session_id = Some(a());
            expected.updated_at = t1();
            assert_eq!(result, expected);
            assert_eq!(task.updated_at, t0());
        }
    }
}

#[test]
fn inv_09_terminal_assignment_error_precedes_existing_owner_conflict() {
    for (state, state_name) in [
        (Succeeded, "succeeded"),
        (Failed, "failed"),
        (Cancelled, "cancelled"),
    ] {
        for task in [make_task(state), held_task(state)] {
            assert_error(
                assign_owner(&task, &b(), t1()).unwrap_err(),
                ErrorCode::FailedPrecondition,
                &format!("task task_000001 is {state_name}"),
            );
        }
    }
}

#[test]
fn inv_09_owner_conflict_has_archived_error_and_preserves_task() {
    let task = held_task(Running);
    let before = task.clone();
    assert_error(
        assign_owner(&task, &b(), t1()).unwrap_err(),
        ErrorCode::Conflict,
        "task task_000001 is owned by ses_00000a",
    );
    assert_eq!(task, before);
}

#[test]
fn inv_09_handoff_rejects_absent_or_wrong_owner_with_archived_error() {
    for task in [make_task(Running), held_task(Running)] {
        let before = task.clone();
        assert_error(
            hand_off_owner(&task, &b(), &a(), t1()).unwrap_err(),
            ErrorCode::Conflict,
            "task task_000001 is not owned by ses_00000b",
        );
        assert_eq!(task, before);
    }
}

#[test]
fn inv_09_handoff_to_same_owner_refreshes_timestamp() {
    let task = held_task(Running);
    let result = hand_off_owner(&task, &a(), &a(), t1()).unwrap();
    let mut expected = task.clone();
    expected.updated_at = t1();
    assert_eq!(result, expected);
}

#[test]
fn inv_09_handoff_preserves_archived_terminal_behavior() {
    for state in [Succeeded, Failed, Cancelled] {
        let task = held_task(state);
        let result = hand_off_owner(&task, &a(), &b(), t1()).unwrap();
        let mut expected = task.clone();
        expected.owner_session_id = Some(b());
        expected.updated_at = t1();
        assert_eq!(result, expected);
    }
}

#[test]
fn inv_09_handoff_preserves_other_fields_and_caller_task() {
    let task = held_task(Blocked);
    let result = hand_off_owner(&task, &a(), &b(), t1()).unwrap();
    let mut expected = task.clone();
    expected.owner_session_id = Some(b());
    expected.updated_at = t1();
    assert_eq!(result, expected);
    assert_eq!(task.owner_session_id, Some(a()));
    assert_eq!(task.updated_at, t0());
}
