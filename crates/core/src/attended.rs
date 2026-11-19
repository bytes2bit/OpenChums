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
/// The task input key holding the user's own messages that the starting turn answered, verbatim
/// (S-102b): `[{"messageId", "text"}]`.
pub const TASK_USER_WORDS_KEY: &str = "userWords";
/// The most user messages a task carries from the turn that started it (the newest are kept).
pub const MAX_TASK_USER_WORDS: usize = 8;
/// The longest a carried user message may be, in UTF-16 code units; longer ones are cut.
pub const MAX_TASK_USER_WORD_UNITS: usize = 4000;

/// What `chum.task.start` asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskStartRequest {
    pub skill: String,
    pub title: String,
    /// The user's request, in the Chum's words.
    pub request: String,
    /// The user's messages that the calling turn answers, as the runtime delivered them. The model
    /// never supplies these: the runtime records which messages each turn delivers.
    pub user_words: Vec<Message>,
}

/// One user message a task carries, attributed by its message ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskUserWords {
    pub message_id: String,
    pub text: String,
}

/// The user's own words a task carries from the turn that started it, oldest first.
pub fn task_user_words(task: &Task) -> Vec<TaskUserWords> {
    task.input
        .as_ref()
        .and_then(|i| i.get(TASK_USER_WORDS_KEY))
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|w| {
            Some(TaskUserWords {
                message_id: w.get("messageId")?.as_str()?.to_owned(),
                text: w.get("text")?.as_str()?.to_owned(),
            })
        })
        .collect()
}

/// The user's messages in `session`, newest [`MAX_TASK_USER_WORDS`], each cut to
/// [`MAX_TASK_USER_WORD_UNITS`]. Anything that is not the user's own message in this session of this
/// Chum is left out, so another session's or another Chum's words never reach the task.
fn carried_user_words(session: &Session, messages: &[Message]) -> Vec<serde_json::Value> {
    let mut own: Vec<&Message> = messages
        .iter()
        .filter(|m| m.role == MessageRole::User && m.chum_id == session.chum_id && m.session_id == session.id)
        .collect();
    own.sort_by_key(|m| m.seq.get());
    let skip = own.len().saturating_sub(MAX_TASK_USER_WORDS);
    own[skip..]
        .iter()
        .map(|m| {
            let mut units = 0;
            let text: String = message_text(m)
                .chars()
                .take_while(|c| {
                    units += c.len_utf16();
                    units <= MAX_TASK_USER_WORD_UNITS
                })
                .collect();
            json!({"messageId": m.id, "text": text})
        })
        .collect()
}

/// What the runtime tells the user when an attended task that a conversation started ends (S-102k): the
/// task's title and its outcome, as a note of its own in shared history. Written by the runtime from the
/// stored outcome, with no model call (INV-15). `None` unless `after` ends the task `before` was still
/// working on, and the task came from a conversation.
pub fn task_outcome_note(before: &Task, after: &Task) -> Option<String> {
    if TERMINAL_TASK_STATES.contains(&before.state) || !TERMINAL_TASK_STATES.contains(&after.state) {
        return None;
    }
    after.input.as_ref()?.get(TASK_FROM_SESSION_KEY)?;
    let title = after.title.as_str();
    let summary = after
        .outcome
        .as_ref()
        .map(|o| o.summary.trim())
        .filter(|s| !s.is_empty());
    Some(match (after.state, summary) {
        (TaskState::Succeeded, Some(s)) => format!("The task \"{title}\" is done: {s}"),
        (TaskState::Succeeded, None) => format!("The task \"{title}\" is done."),
        (TaskState::Failed, Some(s)) => format!("The task \"{title}\" stopped: {s}"),
        (TaskState::Failed, None) => format!("The task \"{title}\" stopped."),
        _ => format!("The task \"{title}\" was cancelled."),
    })
}

const TASK_CORRECTIONS_KEY: &str = "corrections";
const CORRECTION_RESUME_KEY: &str = "resumeAfterCorrection";
const MAX_TASK_CORRECTIONS: usize = 8;

/// The user's task-only exceptions, separate from the version's instructions.
pub fn task_corrections(task: &Task) -> Vec<TaskUserWords> {
    task.input
        .as_ref()
        .and_then(|i| i.get(TASK_CORRECTIONS_KEY))
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|w| {
            Some(TaskUserWords {
                message_id: w.get("messageId")?.as_str()?.to_owned(),
                text: w.get("text")?.as_str()?.to_owned(),
            })
        })
        .collect()
}

pub fn add_task_correction(task: &mut Task, message: &Message, now: EpochMs) -> PortResult<()> {
    let input = task.input.get_or_insert_with(JsonObject::new);
    let corrections = input
        .entry(TASK_CORRECTIONS_KEY.to_owned())
        .or_insert_with(|| json!([]));
    let Some(corrections) = corrections.as_array_mut() else {
        return Err(
            ErrorEnvelope::new(ErrorCode::Conflict, "The task's corrections could not be read.")
                .expect("plain message"),
        );
    };
    if corrections.len() >= MAX_TASK_CORRECTIONS {
        return Err(ErrorEnvelope::new(
            ErrorCode::ResourceExhausted,
            "This task already has eight corrections.",
        )
        .expect("plain message"));
    }
    corrections.push(json!({"messageId": message.id, "text": message_text(message)}));
    if task.state == TaskState::WaitingInput {
        input.insert(CORRECTION_RESUME_KEY.into(), json!(true));
    }
    task.updated_at = now;
    Ok(())
}

pub fn waits_to_resume_after_correction(task: &Task) -> bool {
    task.state == TaskState::WaitingInput
        && task
            .input
            .as_ref()
            .and_then(|i| i.get(CORRECTION_RESUME_KEY))
            .and_then(serde_json::Value::as_bool)
            == Some(true)
}

pub fn clear_correction_resume(task: &mut Task) {
    if let Some(input) = &mut task.input {
        input.remove(CORRECTION_RESUME_KEY);
    }
}

pub fn task_correction_note(task: &Task) -> Option<String> {
    let corrections = task_corrections(task);
    (!corrections.is_empty()).then(|| {
        format!(
            "User corrections for this task only:\n{}",
            corrections
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        )
    })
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
    let mut input = json!({
        TASK_REQUEST_KEY: request,
        TASK_FROM_SESSION_KEY: session.id,
        UNTRUSTED_INPUT_KEY: session.tainted,
    });
    let words = carried_user_words(session, &req.user_words);
    if !words.is_empty() {
        input[TASK_USER_WORDS_KEY] = json!(words);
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
        "input": input,
        "createdAt": now,
        "updatedAt": now,
    }))
    .map_err(|_| "The task could not be planned.".to_owned())
}

#[cfg(test)]
#[path = "attended_tests.rs"]
mod tests;
