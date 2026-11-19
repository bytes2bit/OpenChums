//! Attended skill tasks started from a conversation (`chum.task.start`, §14.1, ADR-0055): the runtime
//! pins the skill, queues the task, audits the start and wakes the coordinator. Plain code (INV-15).
use openchums_core::*;
use openchums_protocol::*;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};

/// The user messages each running turn answers, by session (S-102b). The conversation service records
/// them before it sends a turn and forgets them when the turn ends, so `chum.task.start` attaches the
/// words of the turn that called it. A message that arrives while the turn runs waits for the next turn
/// and is never recorded for this one.
#[derive(Default)]
pub struct TurnMessages {
    by_session: Mutex<HashMap<SessionId, Vec<Message>>>,
}

impl TurnMessages {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// The turn about to run in `session` answers `messages`.
    pub fn begin(&self, session: &SessionId, messages: &[Message]) {
        self.by_session
            .lock()
            .expect("turn messages")
            .insert(session.clone(), messages.to_vec());
    }

    /// The turn in `session` ended.
    pub fn end(&self, session: &SessionId) {
        self.by_session.lock().expect("turn messages").remove(session);
    }

    /// The messages the running turn in `session` answers; none when no turn runs there.
    pub fn answered(&self, session: &SessionId) -> Vec<Message> {
        self.by_session
            .lock()
            .expect("turn messages")
            .get(session)
            .cloned()
            .unwrap_or_default()
    }
}

pub struct TaskStarterDeps {
    pub tx: Arc<dyn Transactor>,
    pub sessions: Arc<dyn SessionRepository>,
    pub tasks: Arc<dyn TaskRepository>,
    pub skills: Arc<dyn SkillStore>,
    pub audit: Arc<dyn AuditLog>,
    pub ids: Arc<dyn IdGen>,
    pub clock: Arc<dyn Clock>,
    /// The user messages each running conversation turn answers.
    pub turn_messages: Arc<TurnMessages>,
    /// Run a coordinator pass: the new task can start.
    pub wake: Arc<dyn Fn() + Send + Sync>,
}

pub struct TaskStarter {
    d: TaskStarterDeps,
}

fn internal(message: &str) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::Internal, message).expect("static error")
}

fn bounded(value: &str) -> Text<0, 512> {
    let mut end = value.len().min(512);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    Text::new(&value[..end]).expect("bounded text")
}

impl TaskStarter {
    pub fn new(d: TaskStarterDeps) -> Arc<Self> {
        Arc::new(Self { d })
    }
}

impl TaskStarts for TaskStarter {
    fn start(&self, session: &SessionId, mut request: TaskStartRequest) -> PortResult<Result<Task, String>> {
        // The user's own words come from the runtime's record of the calling turn, never from the model.
        request.user_words = self.d.turn_messages.answered(session);
        let mut out = None;
        self.d.tx.transaction(&mut || {
            let Some(s) = self.d.sessions.get(session)? else {
                out = Some(Err("Your session was not found.".to_owned()));
                return Ok(());
            };
            let versions = self.d.skills.list(&s.chum_id, Some(&request.skill))?;
            let id = self
                .d
                .ids
                .next::<TaskId>()
                .map_err(|_| internal("A task id could not be generated."))?;
            let task = match plan_attended_task(&s, &versions, &request, id, self.d.clock.now()) {
                Ok(t) => t,
                Err(why) => {
                    out = Some(Err(why));
                    return Ok(());
                }
            };
            self.d.tasks.insert_if_new(&task)?;
            let pin = task.skill_pin.as_ref().expect("an attended task is pinned");
            let refs = BTreeMap::from([
                ("session".to_owned(), bounded(session.as_str())),
                ("task".to_owned(), bounded(task.id.as_str())),
                (
                    "skill".to_owned(),
                    bounded(&format!("{}@{}", pin.name, pin.version.get())),
                ),
            ]);
            self.d.audit.append(&AuditEntry {
                id: self
                    .d
                    .ids
                    .next()
                    .map_err(|_| internal("An audit id could not be generated."))?,
                at: self.d.clock.now(),
                actor: AuditActor {
                    kind: AuditActorKind::Runtime,
                    id: None,
                },
                what: AuditVerb::new("task.start").map_err(|_| internal("audit verb"))?,
                refs,
                hashes: vec![],
            })?;
            out = Some(Ok(task));
            Ok(())
        })?;
        let started = out.expect("decided in the transaction");
        if started.is_ok() {
            (self.d.wake)();
        }
        Ok(started)
    }
}
