//! Session lifecycle rules (SPEC §7.1, §7.2, ADR-0023): the allowed state moves, how a session record
//! starts (including taint), when it rotates, the handoff note, and the start-up context packet.
use crate::{
    APPROX_TOKEN_ESTIMATOR, ContextBudgets, ContextIdentity, ContextInputs, ContextInstructions,
    ContextPacket, ContextPolicy, ContextResponsibility, ContextTask, ContinuationLimits, assemble_context,
    enum_name, task_has_untrusted_input,
};
use openchums_protocol::*;
use serde::Deserialize;

use SessionState::*;

/// Every allowed session state move. Closed sessions are kept for history until archived; nothing leaves
/// `archived`.
pub const SESSION_TRANSITIONS: &[(SessionState, SessionState)] = &[
    (Active, Parked),
    (Parked, Active),
    (Active, Closed),
    (Parked, Closed),
    (Closed, Archived),
];

/// Version of [`SESSION_INSTRUCTIONS`]; part of the stable prefix (§7.6).
pub const SESSION_INSTRUCTIONS_VERSION: &str = "session-instructions/1";
/// The fixed instructions every session starts with until full context assembly lands (S-090).
pub const SESSION_INSTRUCTIONS: &str = "You are a Chum, a persistent personal assistant working for one user. \
The runtime owns your tasks, memory and permissions. Act only through the tools you are given; external \
actions may wait for the user's approval. Say plainly what you did and what is left.";

/// The turn that asks a session for its handoff note before it is closed for rotation (§7.2).
pub const HANDOFF_REQUEST: &str = "This session is about to be replaced by a fresh one that continues your \
work. Reply with only a JSON object with the keys goal (string), state (string: what is done and what is \
in progress), decisions (array of strings) and openQuestions (array of strings). Do not call any tool.";

pub fn can_transition_session(from: SessionState, to: SessionState) -> bool {
    SESSION_TRANSITIONS.contains(&(from, to))
}

/// Move a session to `to`, stamping `closedAt` when it closes.
pub fn transition_session(
    session: &Session,
    to: SessionState,
    at: EpochMs,
) -> Result<Session, ErrorEnvelope> {
    if !can_transition_session(session.state, to) {
        return Err(ErrorEnvelope::new(
            ErrorCode::FailedPrecondition,
            format!(
                "Session {} is {} and cannot become {}.",
                session.id,
                enum_name(&session.state),
                enum_name(&to)
            ),
        )
        .expect("non-empty message"));
    }
    let mut next = session.clone();
    next.state = to;
    if to == Closed {
        next.closed_at = Some(at);
    }
    Ok(next)
}

/// A new `active` session record. It starts tainted when its task's input is third-party content, and a
/// rotated session inherits its predecessor's taint (§10.5, ADR-0016), so rotation never launders taint.
pub fn plan_session(
    id: SessionId,
    chum_id: &ChumId,
    kind: SessionKind,
    task: Option<&Task>,
    previous: Option<&Session>,
    now: EpochMs,
) -> Session {
    Session {
        id,
        chum_id: chum_id.clone(),
        kind,
        task_id: task.map(|t| t.id.clone()),
        state: Active,
        tainted: task.is_some_and(task_has_untrusted_input) || previous.is_some_and(|p| p.tainted),
        engine_ref: None,
        continuations: vec![],
        prefix_version_id: None,
        previous_session_id: previous.map(|p| p.id.clone()),
        handoff: None,
        turns: NonNegInt::new(0).expect("zero"),
        created_at: now,
        closed_at: None,
    }
}

/// Whether a session has reached its turn or token limit and should rotate (§7.2). `last_input_tokens`
/// is the input size the engine reported for the latest turn, which is the session's current context.
pub fn needs_rotation(session: &Session, last_input_tokens: u64, limits: ContinuationLimits) -> bool {
    session.state == Active
        && (session.turns.get() >= limits.max_turns || last_input_tokens >= limits.max_tokens)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HandoffReply {
    goal: String,
    state: String,
    #[serde(default)]
    decisions: Vec<String>,
    #[serde(default)]
    open_questions: Vec<String>,
}

const MAX_HANDOFF_FIELD: usize = 4000;
const MAX_HANDOFF_ITEMS: usize = 20;

fn clip(s: String) -> String {
    match s.char_indices().nth(MAX_HANDOFF_FIELD) {
        Some((i, _)) => s[..i].to_owned(),
        None => s,
    }
}

/// The handoff note in a session's reply to [`HANDOFF_REQUEST`]: the first JSON object in the text, with
/// fields clipped to bounded sizes. `None` when the reply holds no usable note.
pub fn parse_handoff_note(text: &str) -> Option<HandoffNote> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    let reply: HandoffReply = serde_json::from_str(text.get(start..=end)?).ok()?;
    if reply.goal.trim().is_empty() && reply.state.trim().is_empty() {
        return None;
    }
    let list = |v: Vec<String>| {
        v.into_iter()
            .filter(|s| !s.trim().is_empty())
            .take(MAX_HANDOFF_ITEMS)
            .map(clip)
            .collect()
    };
    Some(HandoffNote {
        goal: clip(reply.goal),
        state: clip(reply.state),
        decisions: list(reply.decisions),
        open_questions: list(reply.open_questions),
    })
}

/// The note the runtime writes itself when a session gives none: it says what the runtime knows, so the
/// next session continues from the task record rather than from nothing (INV-07).
pub fn fallback_handoff_note(task: Option<&Task>) -> HandoffNote {
    let (goal, state) = match task {
        Some(t) => (
            t.title.to_string(),
            format!(
                "The task is {}. The previous session ended without a handoff note; check the task's \
                 artifacts and actions before repeating any step.",
                enum_name(&t.state)
            ),
        ),
        None => (
            "Continue the conversation with the user.".into(),
            "The previous session ended without a handoff note.".into(),
        ),
    };
    HandoffNote {
        goal,
        state,
        decisions: vec![],
        open_questions: vec![],
    }
}

/// What a session's start-up context is built from.
pub struct SessionContext<'a> {
    pub session: &'a Session,
    pub chum: &'a Chum,
    pub responsibilities: &'a [Responsibility],
    pub task: Option<&'a Task>,
    /// The note of the session this one replaces.
    pub handoff: Option<&'a HandoffNote>,
    pub now: EpochMs,
}

/// The context packet a session starts from (§7.4): identity, responsibilities and the task brief with
/// the handoff note. Policy, skills, memories and dialogue join with full context assembly (S-090).
pub fn session_context_packet(c: &SessionContext<'_>, budgets: ContextBudgets) -> ContextPacket {
    let task = c.task.map(|t| ContextTask {
        objective: t.title.to_string(),
        state: enum_name(&t.state),
        scope: None,
        blockers: t.blocked.iter().map(|b| b.message.to_string()).collect(),
        budget: None,
        handoff: c.handoff.cloned(),
        inputs: vec![],
    });
    let task = task.or_else(|| {
        c.handoff.map(|h| ContextTask {
            objective: h.goal.clone(),
            state: "continuing".into(),
            scope: None,
            blockers: vec![],
            budget: None,
            handoff: Some(h.clone()),
            inputs: vec![],
        })
    });
    let inputs = ContextInputs {
        session_kind: c.session.kind,
        instructions: ContextInstructions {
            version: SESSION_INSTRUCTIONS_VERSION.into(),
            text: SESSION_INSTRUCTIONS.into(),
        },
        tool_schemas: vec![],
        identity: ContextIdentity {
            chum_name: c.chum.name.to_string(),
            profile: String::new(),
            preferences: vec![],
            responsibilities: c
                .responsibilities
                .iter()
                .map(|r| ContextResponsibility {
                    title: r.title.to_string(),
                    description: r.description.to_string(),
                })
                .collect(),
        },
        policy: ContextPolicy {
            allowed: vec![],
            requires_approval: vec![],
        },
        skills: vec![],
        skill_pins: c.task.and_then(|t| t.skill_pin.clone()).into_iter().collect(),
        task,
        now: local_time(c.now, &c.chum.timezone),
        memories: vec![],
        dialogue: vec![],
    };
    assemble_context(&inputs, budgets, &APPROX_TOKEN_ESTIMATOR)
}

/// The current time in the Chum's own time zone, as the session should read it.
fn local_time(at: EpochMs, tz: &TimeZone) -> String {
    jiff::Timestamp::from_millisecond(at.get())
        .map(|t| t.to_zoned(tz.to_jiff()).to_string())
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
