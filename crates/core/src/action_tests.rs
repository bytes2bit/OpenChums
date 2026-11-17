use super::*;
use crate::domain_test_helpers::*;
use serde_json::json;
#[test]
fn action_proposed_to_proposed() {
    let mut a = action();
    a.state = Proposed;
    let r = transition_action(&a, Proposed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Proposed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Proposed);
    }
}
#[test]
fn action_proposed_to_awaiting_approval() {
    let mut a = action();
    a.state = Proposed;
    let r = transition_action(&a, AwaitingApproval, at(7), None);
    assert!(r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, AwaitingApproval);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Proposed);
    }
}
#[test]
fn action_proposed_to_approved() {
    let mut a = action();
    a.state = Proposed;
    let r = transition_action(&a, Approved, at(7), None);
    assert!(r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Approved);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Proposed);
    }
}
#[test]
fn action_proposed_to_executing() {
    let mut a = action();
    a.state = Proposed;
    let r = transition_action(&a, Executing, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Executing);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Proposed);
    }
}
#[test]
fn action_proposed_to_succeeded() {
    let mut a = action();
    a.state = Proposed;
    let r = transition_action(&a, Succeeded, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Succeeded);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Proposed);
    }
}
#[test]
fn action_proposed_to_failed() {
    let mut a = action();
    a.state = Proposed;
    let r = transition_action(&a, Failed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Failed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Proposed);
    }
}
#[test]
fn action_proposed_to_in_doubt() {
    let mut a = action();
    a.state = Proposed;
    let r = transition_action(&a, InDoubt, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, InDoubt);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Proposed);
    }
}
#[test]
fn action_proposed_to_denied() {
    let mut a = action();
    a.state = Proposed;
    let r = transition_action(&a, Denied, at(7), None);
    assert!(r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Denied);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Proposed);
    }
}
#[test]
fn action_proposed_to_expired() {
    let mut a = action();
    a.state = Proposed;
    let r = transition_action(&a, Expired, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Expired);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Proposed);
    }
}
#[test]
fn action_awaiting_approval_to_proposed() {
    let mut a = action();
    a.state = AwaitingApproval;
    let r = transition_action(&a, Proposed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Proposed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, AwaitingApproval);
    }
}
#[test]
fn action_awaiting_approval_to_awaiting_approval() {
    let mut a = action();
    a.state = AwaitingApproval;
    let r = transition_action(&a, AwaitingApproval, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, AwaitingApproval);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, AwaitingApproval);
    }
}
#[test]
fn action_awaiting_approval_to_approved() {
    let mut a = action();
    a.state = AwaitingApproval;
    let r = transition_action(&a, Approved, at(7), None);
    assert!(r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Approved);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, AwaitingApproval);
    }
}
#[test]
fn action_awaiting_approval_to_executing() {
    let mut a = action();
    a.state = AwaitingApproval;
    let r = transition_action(&a, Executing, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Executing);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, AwaitingApproval);
    }
}
#[test]
fn action_awaiting_approval_to_succeeded() {
    let mut a = action();
    a.state = AwaitingApproval;
    let r = transition_action(&a, Succeeded, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Succeeded);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, AwaitingApproval);
    }
}
#[test]
fn action_awaiting_approval_to_failed() {
    let mut a = action();
    a.state = AwaitingApproval;
    let r = transition_action(&a, Failed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Failed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, AwaitingApproval);
    }
}
#[test]
fn action_awaiting_approval_to_in_doubt() {
    let mut a = action();
    a.state = AwaitingApproval;
    let r = transition_action(&a, InDoubt, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, InDoubt);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, AwaitingApproval);
    }
}
#[test]
fn action_awaiting_approval_to_denied() {
    let mut a = action();
    a.state = AwaitingApproval;
    let r = transition_action(&a, Denied, at(7), None);
    assert!(r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Denied);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, AwaitingApproval);
    }
}
#[test]
fn action_awaiting_approval_to_expired() {
    let mut a = action();
    a.state = AwaitingApproval;
    let r = transition_action(&a, Expired, at(7), None);
    assert!(r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Expired);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, AwaitingApproval);
    }
}
#[test]
fn action_approved_to_proposed() {
    let mut a = action();
    a.state = Approved;
    let r = transition_action(&a, Proposed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Proposed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Approved);
    }
}
#[test]
fn action_approved_to_awaiting_approval() {
    let mut a = action();
    a.state = Approved;
    let r = transition_action(&a, AwaitingApproval, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, AwaitingApproval);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Approved);
    }
}
#[test]
fn action_approved_to_approved() {
    let mut a = action();
    a.state = Approved;
    let r = transition_action(&a, Approved, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Approved);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Approved);
    }
}
#[test]
fn action_approved_to_executing() {
    let mut a = action();
    a.state = Approved;
    let r = transition_action(&a, Executing, at(7), None);
    assert!(r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Executing);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Approved);
    }
}
#[test]
fn action_approved_to_succeeded() {
    let mut a = action();
    a.state = Approved;
    let r = transition_action(&a, Succeeded, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Succeeded);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Approved);
    }
}
#[test]
fn action_approved_to_failed() {
    let mut a = action();
    a.state = Approved;
    let r = transition_action(&a, Failed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Failed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Approved);
    }
}
#[test]
fn action_approved_to_in_doubt() {
    let mut a = action();
    a.state = Approved;
    let r = transition_action(&a, InDoubt, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, InDoubt);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Approved);
    }
}
#[test]
fn action_approved_to_denied() {
    let mut a = action();
    a.state = Approved;
    let r = transition_action(&a, Denied, at(7), None);
    assert!(r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Denied);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Approved);
    }
}
#[test]
fn action_approved_to_expired() {
    let mut a = action();
    a.state = Approved;
    let r = transition_action(&a, Expired, at(7), None);
    assert!(r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Expired);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Approved);
    }
}
#[test]
fn action_executing_to_proposed() {
    let mut a = action();
    a.state = Executing;
    let r = transition_action(&a, Proposed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Proposed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Executing);
    }
}
#[test]
fn action_executing_to_awaiting_approval() {
    let mut a = action();
    a.state = Executing;
    let r = transition_action(&a, AwaitingApproval, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, AwaitingApproval);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Executing);
    }
}
#[test]
fn action_executing_to_approved() {
    let mut a = action();
    a.state = Executing;
    let r = transition_action(&a, Approved, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Approved);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Executing);
    }
}
#[test]
fn action_executing_to_executing() {
    let mut a = action();
    a.state = Executing;
    let r = transition_action(&a, Executing, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Executing);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Executing);
    }
}
#[test]
fn action_executing_to_succeeded() {
    let mut a = action();
    a.state = Executing;
    let r = transition_action(&a, Succeeded, at(7), None);
    assert!(r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Succeeded);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Executing);
    }
}
#[test]
fn action_executing_to_failed() {
    let mut a = action();
    a.state = Executing;
    let r = transition_action(&a, Failed, at(7), None);
    assert!(r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Failed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Executing);
    }
}
#[test]
fn action_executing_to_in_doubt() {
    let mut a = action();
    a.state = Executing;
    let r = transition_action(&a, InDoubt, at(7), None);
    assert!(r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, InDoubt);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Executing);
    }
}
#[test]
fn action_executing_to_denied() {
    let mut a = action();
    a.state = Executing;
    let r = transition_action(&a, Denied, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Denied);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Executing);
    }
}
#[test]
fn action_executing_to_expired() {
    let mut a = action();
    a.state = Executing;
    let r = transition_action(&a, Expired, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Expired);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Executing);
    }
}
#[test]
fn action_succeeded_to_proposed() {
    let mut a = action();
    a.state = Succeeded;
    let r = transition_action(&a, Proposed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Proposed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Succeeded);
    }
}
#[test]
fn action_succeeded_to_awaiting_approval() {
    let mut a = action();
    a.state = Succeeded;
    let r = transition_action(&a, AwaitingApproval, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, AwaitingApproval);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Succeeded);
    }
}
#[test]
fn action_succeeded_to_approved() {
    let mut a = action();
    a.state = Succeeded;
    let r = transition_action(&a, Approved, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Approved);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Succeeded);
    }
}
#[test]
fn action_succeeded_to_executing() {
    let mut a = action();
    a.state = Succeeded;
    let r = transition_action(&a, Executing, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Executing);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Succeeded);
    }
}
#[test]
fn action_succeeded_to_succeeded() {
    let mut a = action();
    a.state = Succeeded;
    let r = transition_action(&a, Succeeded, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Succeeded);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Succeeded);
    }
}
#[test]
fn action_succeeded_to_failed() {
    let mut a = action();
    a.state = Succeeded;
    let r = transition_action(&a, Failed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Failed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Succeeded);
    }
}
#[test]
fn action_succeeded_to_in_doubt() {
    let mut a = action();
    a.state = Succeeded;
    let r = transition_action(&a, InDoubt, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, InDoubt);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Succeeded);
    }
}
#[test]
fn action_succeeded_to_denied() {
    let mut a = action();
    a.state = Succeeded;
    let r = transition_action(&a, Denied, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Denied);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Succeeded);
    }
}
#[test]
fn action_succeeded_to_expired() {
    let mut a = action();
    a.state = Succeeded;
    let r = transition_action(&a, Expired, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Expired);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Succeeded);
    }
}
#[test]
fn action_failed_to_proposed() {
    let mut a = action();
    a.state = Failed;
    let r = transition_action(&a, Proposed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Proposed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Failed);
    }
}
#[test]
fn action_failed_to_awaiting_approval() {
    let mut a = action();
    a.state = Failed;
    let r = transition_action(&a, AwaitingApproval, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, AwaitingApproval);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Failed);
    }
}
#[test]
fn action_failed_to_approved() {
    let mut a = action();
    a.state = Failed;
    let r = transition_action(&a, Approved, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Approved);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Failed);
    }
}
#[test]
fn action_failed_to_executing() {
    let mut a = action();
    a.state = Failed;
    let r = transition_action(&a, Executing, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Executing);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Failed);
    }
}
#[test]
fn action_failed_to_succeeded() {
    let mut a = action();
    a.state = Failed;
    let r = transition_action(&a, Succeeded, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Succeeded);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Failed);
    }
}
#[test]
fn action_failed_to_failed() {
    let mut a = action();
    a.state = Failed;
    let r = transition_action(&a, Failed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Failed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Failed);
    }
}
#[test]
fn action_failed_to_in_doubt() {
    let mut a = action();
    a.state = Failed;
    let r = transition_action(&a, InDoubt, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, InDoubt);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Failed);
    }
}
#[test]
fn action_failed_to_denied() {
    let mut a = action();
    a.state = Failed;
    let r = transition_action(&a, Denied, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Denied);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Failed);
    }
}
#[test]
fn action_failed_to_expired() {
    let mut a = action();
    a.state = Failed;
    let r = transition_action(&a, Expired, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Expired);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Failed);
    }
}
#[test]
fn action_in_doubt_to_proposed() {
    let mut a = action();
    a.state = InDoubt;
    let r = transition_action(&a, Proposed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Proposed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, InDoubt);
    }
}
#[test]
fn action_in_doubt_to_awaiting_approval() {
    let mut a = action();
    a.state = InDoubt;
    let r = transition_action(&a, AwaitingApproval, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, AwaitingApproval);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, InDoubt);
    }
}
#[test]
fn action_in_doubt_to_approved() {
    let mut a = action();
    a.state = InDoubt;
    let r = transition_action(&a, Approved, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Approved);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, InDoubt);
    }
}
#[test]
fn action_in_doubt_to_executing() {
    let mut a = action();
    a.state = InDoubt;
    let r = transition_action(&a, Executing, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Executing);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, InDoubt);
    }
}
#[test]
fn action_in_doubt_to_succeeded() {
    let mut a = action();
    a.state = InDoubt;
    let r = transition_action(&a, Succeeded, at(7), None);
    assert!(r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Succeeded);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, InDoubt);
    }
}
#[test]
fn action_in_doubt_to_failed() {
    let mut a = action();
    a.state = InDoubt;
    let r = transition_action(&a, Failed, at(7), None);
    assert!(r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Failed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, InDoubt);
    }
}
#[test]
fn action_in_doubt_to_in_doubt() {
    let mut a = action();
    a.state = InDoubt;
    let r = transition_action(&a, InDoubt, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, InDoubt);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, InDoubt);
    }
}
#[test]
fn action_in_doubt_to_denied() {
    let mut a = action();
    a.state = InDoubt;
    let r = transition_action(&a, Denied, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Denied);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, InDoubt);
    }
}
#[test]
fn action_in_doubt_to_expired() {
    let mut a = action();
    a.state = InDoubt;
    let r = transition_action(&a, Expired, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Expired);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, InDoubt);
    }
}
#[test]
fn action_denied_to_proposed() {
    let mut a = action();
    a.state = Denied;
    let r = transition_action(&a, Proposed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Proposed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Denied);
    }
}
#[test]
fn action_denied_to_awaiting_approval() {
    let mut a = action();
    a.state = Denied;
    let r = transition_action(&a, AwaitingApproval, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, AwaitingApproval);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Denied);
    }
}
#[test]
fn action_denied_to_approved() {
    let mut a = action();
    a.state = Denied;
    let r = transition_action(&a, Approved, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Approved);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Denied);
    }
}
#[test]
fn action_denied_to_executing() {
    let mut a = action();
    a.state = Denied;
    let r = transition_action(&a, Executing, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Executing);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Denied);
    }
}
#[test]
fn action_denied_to_succeeded() {
    let mut a = action();
    a.state = Denied;
    let r = transition_action(&a, Succeeded, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Succeeded);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Denied);
    }
}
#[test]
fn action_denied_to_failed() {
    let mut a = action();
    a.state = Denied;
    let r = transition_action(&a, Failed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Failed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Denied);
    }
}
#[test]
fn action_denied_to_in_doubt() {
    let mut a = action();
    a.state = Denied;
    let r = transition_action(&a, InDoubt, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, InDoubt);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Denied);
    }
}
#[test]
fn action_denied_to_denied() {
    let mut a = action();
    a.state = Denied;
    let r = transition_action(&a, Denied, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Denied);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Denied);
    }
}
#[test]
fn action_denied_to_expired() {
    let mut a = action();
    a.state = Denied;
    let r = transition_action(&a, Expired, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Expired);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Denied);
    }
}
#[test]
fn action_expired_to_proposed() {
    let mut a = action();
    a.state = Expired;
    let r = transition_action(&a, Proposed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Proposed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Expired);
    }
}
#[test]
fn action_expired_to_awaiting_approval() {
    let mut a = action();
    a.state = Expired;
    let r = transition_action(&a, AwaitingApproval, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, AwaitingApproval);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Expired);
    }
}
#[test]
fn action_expired_to_approved() {
    let mut a = action();
    a.state = Expired;
    let r = transition_action(&a, Approved, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Approved);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Expired);
    }
}
#[test]
fn action_expired_to_executing() {
    let mut a = action();
    a.state = Expired;
    let r = transition_action(&a, Executing, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Executing);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Expired);
    }
}
#[test]
fn action_expired_to_succeeded() {
    let mut a = action();
    a.state = Expired;
    let r = transition_action(&a, Succeeded, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Succeeded);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Expired);
    }
}
#[test]
fn action_expired_to_failed() {
    let mut a = action();
    a.state = Expired;
    let r = transition_action(&a, Failed, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Failed);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Expired);
    }
}
#[test]
fn action_expired_to_in_doubt() {
    let mut a = action();
    a.state = Expired;
    let r = transition_action(&a, InDoubt, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, InDoubt);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Expired);
    }
}
#[test]
fn action_expired_to_denied() {
    let mut a = action();
    a.state = Expired;
    let r = transition_action(&a, Denied, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Denied);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Expired);
    }
}
#[test]
fn action_expired_to_expired() {
    let mut a = action();
    a.state = Expired;
    let r = transition_action(&a, Expired, at(7), None);
    assert!(!r.is_ok());
    if let Ok(next) = r {
        assert_eq!(next.state, Expired);
        assert_eq!(next.updated_at, at(7));
        assert_eq!(a.state, Expired);
    }
}
#[test]
fn inv_03_changed_tool_voids_approval() {
    let mut c = content();
    c.tool = ToolName::new("mail.draft").unwrap();
    assert_ne!(payload_hash(&c), payload_hash(&content()));
    let a = approve_action(&action(), &approval()).unwrap();
    assert_eq!(check_approval(&a, &content(), at(0)), ApprovalCheck::Valid);
    assert_eq!(check_approval(&a, &c, at(0)), ApprovalCheck::ContentChanged);
}
#[test]
fn inv_03_changed_account_voids_approval() {
    let mut c = content();
    c.account = Some(AccountRef::new("acct:mail:personal").unwrap());
    assert_ne!(payload_hash(&c), payload_hash(&content()));
    let a = approve_action(&action(), &approval()).unwrap();
    assert_eq!(check_approval(&a, &content(), at(0)), ApprovalCheck::Valid);
    assert_eq!(check_approval(&a, &c, at(0)), ApprovalCheck::ContentChanged);
}
#[test]
fn inv_03_changed_destination_voids_approval() {
    let mut c = content();
    c.destination = Some("everyone@example.test".into());
    assert_ne!(payload_hash(&c), payload_hash(&content()));
    let a = approve_action(&action(), &approval()).unwrap();
    assert_eq!(check_approval(&a, &content(), at(0)), ApprovalCheck::Valid);
    assert_eq!(check_approval(&a, &c, at(0)), ApprovalCheck::ContentChanged);
}
#[test]
fn inv_03_changed_payload_field_voids_approval() {
    let mut c = content();
    c.payload["body"] = json!("Attached!");
    assert_ne!(payload_hash(&c), payload_hash(&content()));
    let a = approve_action(&action(), &approval()).unwrap();
    assert_eq!(check_approval(&a, &content(), at(0)), ApprovalCheck::Valid);
    assert_eq!(check_approval(&a, &c, at(0)), ApprovalCheck::ContentChanged);
}
#[test]
fn inv_03_changed_nested_payload_voids_approval() {
    let mut c = content();
    c.payload["attachments"][0]["sha256"] = json!("b".repeat(64));
    assert_ne!(payload_hash(&c), payload_hash(&content()));
    let a = approve_action(&action(), &approval()).unwrap();
    assert_eq!(check_approval(&a, &content(), at(0)), ApprovalCheck::Valid);
    assert_eq!(check_approval(&a, &c, at(0)), ApprovalCheck::ContentChanged);
}
#[test]
fn inv_03_changed_added_field_voids_approval() {
    let mut c = content();
    c.payload["bcc"] = json!("x@example.test");
    assert_ne!(payload_hash(&c), payload_hash(&content()));
    let a = approve_action(&action(), &approval()).unwrap();
    assert_eq!(check_approval(&a, &content(), at(0)), ApprovalCheck::Valid);
    assert_eq!(check_approval(&a, &c, at(0)), ApprovalCheck::ContentChanged);
}
#[test]
fn inv_03_foreign_hash_rejected() {
    let mut p = approval();
    p.payload_hash = Sha256::new("b".repeat(64)).unwrap();
    assert_eq!(
        approve_action(&action(), &p).unwrap_err().code(),
        ErrorCode::Conflict
    );
}
#[test]
fn inv_03_missing_and_expired_approvals() {
    let a = approve_action(&action(), &approval()).unwrap();
    assert_eq!(
        check_approval(&a, &content(), at(86400000)),
        ApprovalCheck::Expired
    );
    assert_eq!(
        check_approval(&action(), &content(), at(0)),
        ApprovalCheck::Missing
    );
}
#[test]
fn denial_and_expiry_drop_approval() {
    let a = approve_action(&action(), &approval()).unwrap();
    for to in [Denied, Expired] {
        let n = transition_action(&a, to, at(3), Some("voided: task cancelled".into())).unwrap();
        assert!(n.approval.is_none());
        assert_eq!(n.outcome.unwrap().as_str(), "voided: task cancelled");
    }
}
#[test]
fn inv_08_recovery_never_blindly_retries() {
    let mut a = action();
    a.state = Executing;
    let d = mark_in_doubt(&a, at(8));
    assert_eq!(d.state, InDoubt);
    assert!(transition_action(&d, Executing, at(9), None).is_err());
    a.state = Approved;
    assert_eq!(mark_in_doubt(&a, at(10)), a);
}
#[test]
fn approval_rejects_wrong_state_and_invalid_expiry() {
    let mut a = action();
    a.state = Proposed;
    assert!(approve_action(&a, &approval()).is_err());
    let mut p = approval();
    p.expires_at = p.approved_at;
    assert_eq!(
        approve_action(&action(), &p).unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(action_idempotency_key(&a.id), "openchums-act_000001");
}
