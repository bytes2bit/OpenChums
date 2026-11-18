//! Pure action lifecycle and approval binding (§10.4, §10.6, INV-03, INV-08).
use ActionState::*;
use openchums_protocol::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionContent {
    pub tool: ToolName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    pub payload: Value,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PayloadDocument {
    pub v: u8,
    pub tool: ToolName,
    pub account: Option<AccountRef>,
    pub destination: Option<String>,
    pub payload: Value,
}
pub fn payload_document(c: &ActionContent) -> PayloadDocument {
    PayloadDocument {
        v: 1,
        tool: c.tool.clone(),
        account: c.account.clone(),
        destination: c.destination.clone(),
        payload: c.payload.clone(),
    }
}
pub fn content_of_document(d: &PayloadDocument) -> ActionContent {
    ActionContent {
        tool: d.tool.clone(),
        account: d.account.clone(),
        destination: d.destination.clone(),
        payload: d.payload.clone(),
    }
}
pub fn payload_hash(c: &ActionContent) -> Sha256 {
    crate::hash_canonical(&serde_json::to_value(payload_document(c)).expect("payload document"))
}
pub fn action_idempotency_key(id: &ActionId) -> String {
    format!("openchums-{id}")
}
pub const ACTION_TRANSITIONS: &[(ActionState, &[ActionState])] = &[
    (Proposed, &[AwaitingApproval, Approved, Denied]),
    (AwaitingApproval, &[Approved, Denied, Expired]),
    (Approved, &[Executing, Denied, Expired]),
    (Executing, &[Succeeded, Failed, InDoubt]),
    (InDoubt, &[Succeeded, Failed]),
    (Succeeded, &[]),
    (Failed, &[]),
    (Denied, &[]),
    (Expired, &[]),
];
pub const TERMINAL_ACTION_STATES: &[ActionState] = &[Succeeded, Failed, Denied, Expired];
pub fn can_transition_action(from: ActionState, to: ActionState) -> bool {
    ACTION_TRANSITIONS
        .iter()
        .any(|(f, t)| *f == from && t.contains(&to))
}
pub fn transition_action(
    action: &Action,
    to: ActionState,
    at: EpochMs,
    outcome: Option<String>,
) -> Result<Action, ErrorEnvelope> {
    if !can_transition_action(action.state, to) {
        return Err(ErrorEnvelope::new(
            ErrorCode::FailedPrecondition,
            format!(
                "action {} cannot move from {} to {}",
                action.id,
                crate::enum_name(&action.state),
                crate::enum_name(&to)
            ),
        )
        .expect("error"));
    }
    let mut next = action.clone();
    next.state = to;
    next.updated_at = at;
    if let Some(o) = outcome {
        next.outcome =
            Some(Text::new(o).map_err(|e| {
                ErrorEnvelope::new(ErrorCode::InvalidArgument, e.to_string()).expect("error")
            })?);
    }
    if matches!(to, Denied | Expired) {
        next.approval = None;
    }
    Ok(next)
}
pub fn approve_action(action: &Action, approval: &Approval) -> Result<Action, ErrorEnvelope> {
    let fail = |code, msg| Err(ErrorEnvelope::new(code, msg).expect("error"));
    if action.state != AwaitingApproval {
        return fail(
            ErrorCode::FailedPrecondition,
            format!(
                "action {} is {}, not awaiting approval",
                action.id,
                crate::enum_name(&action.state)
            ),
        );
    }
    if approval.payload_hash != action.payload_hash {
        return fail(
            ErrorCode::Conflict,
            "the approval covers different content; it is void (INV-03)".into(),
        );
    }
    if approval.expires_at <= approval.approved_at {
        return fail(
            ErrorCode::InvalidArgument,
            "approval expiry must follow approval time".into(),
        );
    }
    let mut next = action.clone();
    next.state = Approved;
    next.approval = Some(approval.clone());
    next.updated_at = approval.approved_at;
    Ok(next)
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalCheck {
    Valid,
    Missing,
    ContentChanged,
    Expired,
}
pub fn check_approval(action: &Action, current: &ActionContent, now: EpochMs) -> ApprovalCheck {
    let Some(a) = &action.approval else {
        return ApprovalCheck::Missing;
    };
    let hash = payload_hash(current);
    if hash != a.payload_hash || hash != action.payload_hash {
        ApprovalCheck::ContentChanged
    } else if now >= a.expires_at {
        ApprovalCheck::Expired
    } else {
        ApprovalCheck::Valid
    }
}
pub fn mark_in_doubt(action: &Action, at: EpochMs) -> Action {
    let mut a = action.clone();
    if a.state == Executing {
        a.state = InDoubt;
        a.updated_at = at;
    }
    a
}
#[cfg(test)]
#[path = "action_tests.rs"]
mod tests;

/// Every action state, for listings that want them all.
pub const ALL_ACTION_STATES: [ActionState; 9] = [
    ActionState::Proposed,
    ActionState::AwaitingApproval,
    ActionState::Approved,
    ActionState::Executing,
    ActionState::Succeeded,
    ActionState::Failed,
    ActionState::InDoubt,
    ActionState::Denied,
    ActionState::Expired,
];
