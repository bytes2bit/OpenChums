//! Runtime-derived activity and headline (§12.3, INV-14).
use openchums_protocol::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityKind {
    Working,
    Learning,
    WaitingInput,
    WaitingApproval,
    Blocked,
    Available,
}
pub const HEADLINE_PRIORITY: &[ActivityKind] = &[
    ActivityKind::WaitingApproval,
    ActivityKind::WaitingInput,
    ActivityKind::Blocked,
    ActivityKind::Learning,
    ActivityKind::Working,
    ActivityKind::Available,
];
#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    pub kind: ActivityKind,
    pub title: String,
    pub task_id: Option<TaskId>,
    pub session_id: Option<SessionId>,
    pub blocked: Option<BlockedInfo>,
    pub parked: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ChumStatus {
    pub paused: bool,
    pub activities: Vec<Activity>,
    pub headline: ActivityKind,
}
pub fn derive_status(paused: bool, tasks: &[Task], sessions: &[Session]) -> ChumStatus {
    derive_status_with_title(paused, tasks, sessions, |s| {
        format!("{} session", crate::enum_name(&s.kind))
    })
}
pub fn derive_status_with_title(
    paused: bool,
    tasks: &[Task],
    sessions: &[Session],
    title: impl Fn(&Session) -> String,
) -> ChumStatus {
    use ActivityKind::*;
    let mut activities = vec![];
    for t in tasks {
        let kind = match t.state {
            TaskState::Running => Working,
            TaskState::WaitingInput => WaitingInput,
            TaskState::WaitingApproval => WaitingApproval,
            TaskState::Blocked => Blocked,
            _ => continue,
        };
        activities.push(Activity {
            kind,
            title: t.title.to_string(),
            task_id: Some(t.id.clone()),
            session_id: t.owner_session_id.clone(),
            blocked: t.blocked.clone(),
            parked: false,
        });
    }
    for s in sessions {
        if s.kind == SessionKind::Learning && matches!(s.state, SessionState::Active | SessionState::Parked) {
            activities.push(Activity {
                kind: Learning,
                title: title(s),
                task_id: None,
                session_id: Some(s.id.clone()),
                blocked: None,
                parked: s.state == SessionState::Parked,
            });
        }
    }
    let headline = *HEADLINE_PRIORITY
        .iter()
        .find(|h| **h == Available || activities.iter().any(|a| !a.parked && a.kind == **h))
        .expect("available");
    let rank = |k| HEADLINE_PRIORITY.iter().position(|x| *x == k).expect("kind");
    activities.sort_by(|a, b| {
        rank(a.kind)
            .cmp(&rank(b.kind))
            .then_with(|| crate::canonical::utf16_cmp(&a.title, &b.title))
    });
    ChumStatus {
        paused,
        activities,
        headline,
    }
}
#[cfg(test)]
#[path = "status_tests.rs"]
mod tests;
