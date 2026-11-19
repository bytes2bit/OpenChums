//! Attended skill tasks started from a conversation (§14.1, §9.2, ADR-0055): the Chum names a skill for
//! work the user asked for, and the runtime pins the newest version that may run while the user
//! watches and queues the task. Plain logic; `services::TaskStarter` reads and writes the store.
use crate::*;
use openchums_protocol::*;
use serde_json::json;

/// The task input key holding the user's request, shown as the task's scope in its brief.
pub const TASK_REQUEST_KEY: &str = "request";
/// The task input key naming the session the task was started from.
pub const TASK_FROM_SESSION_KEY: &str = "fromSession";

/// What `chum.task.start` asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskStartRequest {
    pub skill: String,
    pub title: String,
    /// The user's request, in the Chum's words.
    pub request: String,
}

/// The request a task carries in its input, if any.
pub fn task_request(task: &Task) -> Option<&str> {
    task.input
        .as_ref()
        .and_then(|i| i.get(TASK_REQUEST_KEY))
        .and_then(serde_json::Value::as_str)
}

/// The task `session` starts for `req`, pinned to the newest of `versions` (the Chum's versions of the
/// named skill) that may run attended; the plain-language reason when it may not start one.
pub fn plan_attended_task(
    session: &Session,
    versions: &[SkillVersion],
    req: &TaskStartRequest,
    id: TaskId,
    now: EpochMs,
) -> Result<Task, String> {
    if session.task_id.is_some() {
        return Err("This session already works on a task; only a conversation starts new ones.".into());
    }
    if session.state != SessionState::Active {
        return Err("This session is not active.".into());
    }
    let Some(newest) = versions
        .iter()
        .filter(|v| v.chum_id == session.chum_id && v.name.as_str() == req.skill)
        .max_by_key(|v| v.version.get())
    else {
        return Err(format!("You have no skill named \"{}\".", req.skill));
    };
    let runnable = versions
        .iter()
        .filter(|v| v.chum_id == session.chum_id && v.name.as_str() == req.skill)
        .filter(|v| may_run(v, &RunMode::Attended).is_ok())
        .max_by_key(|v| v.version.get());
    let Some(skill) = runnable else {
        let why = may_run(newest, &RunMode::Attended)
            .err()
            .map(|e| e.message().to_owned())
            .unwrap_or_default();
        return Err(format!("{} cannot run for the user now: {why}.", req.skill));
    };
    let title =
        Title::new(req.title.trim()).map_err(|_| "The title must be 1 to 200 characters.".to_owned())?;
    let request = req.request.trim();
    if request.is_empty() || request.encode_utf16().count() > 2000 {
        return Err("The request must be 1 to 2,000 characters.".into());
    }
    serde_json::from_value(json!({
        "id": id,
        "chumId": session.chum_id,
        "idempotencyKey": format!("conversation:{}:{}", session.id, id),
        "title": title,
        "state": "queued",
        "skillPin": {"name": skill.name, "version": skill.version},
        "leases": [],
        "budget": {},
        "routePolicy": {},
        "input": {
            TASK_REQUEST_KEY: request,
            TASK_FROM_SESSION_KEY: session.id,
            UNTRUSTED_INPUT_KEY: session.tainted,
        },
        "createdAt": now,
        "updatedAt": now,
    }))
    .map_err(|_| "The task could not be planned.".to_owned())
}

#[cfg(test)]
#[path = "attended_tests.rs"]
mod tests;
