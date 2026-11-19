//! Conversations (SPEC §7.3, ADR-0028): the user's messages, routed by rules to the Chum's foreground
//! session. Status questions are answered from the store, a change of subject parks the learning session
//! in the foreground and resuming a lesson brings it back, and an answer to a task's question resumes the
//! task. An isolated base-model sample can suggest offering a lesson, but only the user starts it.
//! Sessions are records first: an engine session is
//! started for one only when a turn runs, and rebuilt from the store after a park or a restart (INV-07).
use crate::{SessionManager, SessionTurn, Spawner};
use openchums_core::*;
use openchums_protocol::*;
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, Mutex},
};

/// The most messages `conversation.history` returns at once.
pub const MAX_HISTORY_MESSAGES: usize = 500;

#[derive(Clone)]
pub struct ConversationDeps {
    pub tx: Arc<dyn Transactor>,
    pub chums: Arc<dyn ChumRepository>,
    pub briefing_chums: HashSet<ChumId>,
    pub tasks: Arc<dyn TaskRepository>,
    pub sessions: Arc<dyn SessionRepository>,
    pub messages: Arc<dyn MessageRepository>,
    pub memories: Arc<dyn MemoryRepository>,
    pub revisions: Option<Arc<dyn SkillRevisions>>,
    pub usage: Arc<dyn UsageRepository>,
    pub audit: Arc<dyn AuditLog>,
    /// None when no engine is configured: messages are stored and wait with `model_unavailable`.
    pub manager: Option<Arc<SessionManager>>,
    pub ids: Arc<dyn IdGen>,
    pub clock: Arc<dyn Clock>,
    pub spawn: Spawner,
    /// A task can run again (an answered question): run a coordinator pass.
    pub wake: Arc<dyn Fn() + Send + Sync>,
    /// Where each running turn's answered user messages are recorded, for `chum.task.start` (S-102b).
    pub turn_messages: Arc<crate::TurnMessages>,
}

pub struct Conversations {
    d: ConversationDeps,
    /// Sessions with a delivery loop running in this process; one turn at a time per session.
    delivering: Mutex<HashSet<SessionId>>,
}

fn err(code: ErrorCode, message: impl Into<String>) -> ErrorEnvelope {
    ErrorEnvelope::new(code, message.into()).expect("non-empty message")
}

fn actor(client: &ClientId) -> AuditActor {
    AuditActor {
        kind: AuditActorKind::Client,
        id: Some(Text::new(client.as_str()).expect("client ids fit")),
    }
}

/// The usage records of one turn, normalized (§15.2).
/// One turn may send several model requests (a tool call, then the answer), each reporting usage.
/// Usage is recorded per turn (§5), so the turn's reports are summed: a counter is reported only if
/// every request reported it; otherwise it is unavailable rather than undercounted (E4).
pub fn merge_turn_usage(reports: &[TurnUsage]) -> Option<TurnUsage> {
    let first = reports.first()?;
    let sum = |field: fn(&RawUsage) -> Option<NonNegInt>| {
        reports
            .iter()
            .try_fold(0u64, |total, r| {
                field(&r.usage).map(|n| total.saturating_add(n.get()))
            })
            .and_then(|total| NonNegInt::new(total).ok())
    };
    Some(TurnUsage {
        model: first.model.clone(),
        // The provider's latest word for the turn: the last request that reported it.
        served_model: reports.iter().rev().find_map(|r| r.served_model.clone()),
        quota: reports.iter().rev().find_map(|r| r.quota.clone()),
        usage: RawUsage {
            input_tokens: sum(|u| u.input_tokens),
            cached_input_tokens: sum(|u| u.cached_input_tokens),
            cache_write_tokens: sum(|u| u.cache_write_tokens),
            output_tokens: sum(|u| u.output_tokens),
            reasoning_tokens: sum(|u| u.reasoning_tokens),
        },
    })
}

pub fn turn_usage_records(
    turn: &SessionTurn,
    session: &SessionId,
    chum: &ChumId,
    task: Option<&Task>,
    category: UsageCategory,
    now: EpochMs,
) -> Vec<UsageRecord> {
    merge_turn_usage(&turn.result.usage)
        .iter()
        .map(|u| {
            let n = normalize_provider_usage(&ProviderUsage {
                input_tokens: u.usage.input_tokens.map(|v| v.get()),
                cached_input_tokens: u.usage.cached_input_tokens.map(|v| v.get()),
                cache_write_tokens: u.usage.cache_write_tokens.map(|v| v.get()),
                output_tokens: u.usage.output_tokens.map(|v| v.get()),
                reasoning_tokens: u.usage.reasoning_tokens.map(|v| v.get()),
            });
            UsageRecord {
                turn_id: turn.turn_id.clone(),
                session_id: session.clone(),
                chum_id: chum.clone(),
                task_id: task.map(|t| t.id.clone()),
                routine_id: task.and_then(|t| t.trigger_id.clone()),
                category,
                family: u.model.family,
                model_id: u.model.model_id.clone(),
                served_model_id: u.served_model.as_deref().and_then(|m| NonEmpty::new(m).ok()),
                effort: u.model.effort.clone(),
                input_tokens: n.input_tokens,
                output_tokens: n.output_tokens,
                cache_read_tokens: n.cache_read_tokens,
                cache_write_tokens: n.cache_write_tokens,
                reasoning_tokens: n.reasoning_tokens,
                quota_snapshot: u.quota.as_ref().and_then(|q| match serde_json::to_value(q) {
                    Ok(serde_json::Value::Object(o)) => Some(o),
                    _ => None,
                }),
                continuation_key: turn.cache.as_ref().map(|c| c.key.clone()),
                cache_boundary: turn.cache.as_ref().and_then(|c| c.boundary),
                recorded_at: now,
            }
        })
        .collect()
}

/// What a routing decision stored, before any turn runs.
struct Routed {
    message: Message,
    route: ConversationRoute,
    session: SessionId,
    reply: Option<Message>,
    parked: Option<SessionId>,
    deliver: bool,
}

impl Conversations {
    pub fn new(d: ConversationDeps) -> Arc<Self> {
        Arc::new(Self {
            d,
            delivering: Mutex::new(HashSet::new()),
        })
    }

    fn chum(&self, id: &ChumId) -> PortResult<Chum> {
        self.d
            .chums
            .get(id)?
            .ok_or_else(|| err(ErrorCode::NotFound, format!("Chum {id} does not exist.")))
    }

    fn session(&self, id: &SessionId) -> PortResult<Session> {
        self.d
            .sessions
            .get(id)?
            .ok_or_else(|| err(ErrorCode::NotFound, format!("Session {id} does not exist.")))
    }

    fn append(
        &self,
        chum: &ChumId,
        session: &SessionId,
        role: MessageRole,
        text: &str,
        client: Option<&ClientId>,
    ) -> PortResult<Message> {
        self.d.messages.append(&Message {
            id: self
                .d
                .ids
                .next()
                .map_err(|_| err(ErrorCode::Internal, "A message id could not be generated."))?,
            chum_id: chum.clone(),
            seq: PositiveInt::new(1).expect("placeholder; the store assigns it"),
            session_id: session.clone(),
            role,
            content: MessageContent::Text {
                text: message_body(text),
            },
            client_id: client.cloned(),
            created_at: self.d.clock.now(),
        })
    }

    /// The foreground session when it is active.
    fn foreground(&self, chum: &ChumId) -> PortResult<Option<Session>> {
        Ok(match self.d.sessions.get_foreground(chum)? {
            Some(id) => self
                .d
                .sessions
                .get(&id)?
                .filter(|s| s.state == SessionState::Active),
            None => None,
        })
    }

    /// The Chum's newest active conversation session, or a new one (a record only; its engine session
    /// starts with its first turn).
    fn conversation_session(&self, chum: &ChumId) -> PortResult<Session> {
        let mut active: Vec<Session> = self
            .d
            .sessions
            .list_by_chum(chum)?
            .into_iter()
            .filter(|s| s.kind == SessionKind::Conversation && s.state == SessionState::Active)
            .collect();
        active.sort_by(|a, b| (a.created_at, a.id.as_str()).cmp(&(b.created_at, b.id.as_str())));
        if let Some(s) = active.pop() {
            return Ok(s);
        }
        self.new_session(chum, SessionKind::Conversation)
    }

    fn new_session(&self, chum: &ChumId, kind: SessionKind) -> PortResult<Session> {
        let id = self
            .d
            .ids
            .next::<SessionId>()
            .map_err(|_| err(ErrorCode::Internal, "A session id could not be generated."))?;
        let s = plan_session(id, chum, kind, None, None, self.d.clock.now());
        self.d.sessions.insert(&s)?;
        Ok(s)
    }

    /// The foreground session, or the conversation session made the foreground.
    fn foreground_or_conversation(&self, chum: &ChumId) -> PortResult<Session> {
        if let Some(s) = self.foreground(chum)? {
            return Ok(s);
        }
        let s = self.conversation_session(chum)?;
        self.d.sessions.set_foreground(chum, Some(&s.id))?;
        Ok(s)
    }

    fn set_state(&self, s: &Session, to: SessionState) -> PortResult<Session> {
        let next = transition_session(s, to, self.d.clock.now())?;
        self.d.sessions.update(&next)?;
        Ok(next)
    }

    fn texts(&self, session: &SessionId) -> PortResult<Vec<Message>> {
        self.d.messages.list_by_session(session)
    }

    /// A lesson's title: the original teaching message or the explicit request that opened it.
    fn lesson_title(&self, s: &Session) -> PortResult<String> {
        let messages = self.texts(&s.id)?;
        let first = messages.iter().find_map(|m| match m.role {
            MessageRole::User => Some(message_text(m)),
            MessageRole::System => message_text(m)
                .strip_prefix(LESSON_SOURCE_PREFIX)
                .map(str::to_owned),
            MessageRole::Chum => None,
        });
        Ok(lesson_title(first.as_deref()))
    }

    fn parked_lessons(&self, chum: &ChumId) -> PortResult<Vec<Session>> {
        let mut parked: Vec<Session> = self
            .d
            .sessions
            .list_by_chum(chum)?
            .into_iter()
            .filter(|s| s.kind == SessionKind::Learning && s.state == SessionState::Parked)
            .collect();
        parked.sort_by(|a, b| (a.created_at, a.id.as_str()).cmp(&(b.created_at, b.id.as_str())));
        Ok(parked)
    }

    /// The Chum's status from the store, with lessons titled by their first message (§12.3).
    pub fn status(&self, chum: &Chum) -> PortResult<ChumStatus> {
        let tasks = self.d.tasks.list_by_state(
            &[
                TaskState::Running,
                TaskState::WaitingInput,
                TaskState::WaitingApproval,
                TaskState::Blocked,
            ],
            Some(&chum.id),
        )?;
        let sessions = self.d.sessions.list_by_chum(&chum.id)?;
        let mut titles = BTreeMap::new();
        for s in sessions.iter().filter(|s| s.kind == SessionKind::Learning) {
            titles.insert(s.id.clone(), self.lesson_title(s)?);
        }
        Ok(derive_status_with_title(chum.paused, &tasks, &sessions, |s| {
            titles
                .get(&s.id)
                .cloned()
                .unwrap_or_else(|| "learning session".into())
        }))
    }

    /// Route and store a user message (§7.3). Everything the routing changes is written in one
    /// transaction; a turn, when one is due, runs afterwards and its reply arrives as a message.
    pub async fn send(
        self: &Arc<Self>,
        client: &ClientId,
        p: &ConversationSendParams,
    ) -> PortResult<ConversationSent> {
        let chum = self.chum(&p.chum_id)?;
        let text = p.text.to_string();
        if let Some(task) = &p.task_id {
            if (correction_scope(&text).is_some() || text.to_ascii_lowercase().starts_with("correction:"))
                && let Ok(text) = Text::new(&text)
            {
                return self
                    .correct(
                        client,
                        &ConversationCorrectParams {
                            chum_id: chum.id,
                            target: CorrectionTarget::Task {
                                task_id: task.clone(),
                            },
                            text,
                            scope: None,
                        },
                    )
                    .await;
            }
            return self.answer_task(client, &chum, task, &text);
        }
        let intent = classify_message(&text);
        let mut routed = None;
        let mut briefing_queued = false;
        self.d.tx.transaction(&mut || {
            routed = Some(self.route(client, &chum, &intent, &text)?);
            briefing_queued = self.queue_briefing(&chum)?;
            Ok(())
        })?;
        let r = routed.expect("routed in the transaction");
        if let Some(parked) = &r.parked {
            self.detach(parked).await;
        }
        let blocked = (r.deliver && self.d.manager.is_none()).then(no_engine_block);
        if r.deliver {
            self.deliver(r.session.clone());
        }
        if briefing_queued {
            (self.d.wake)();
        }
        Ok(ConversationSent {
            message: r.message,
            route: r.route,
            session_id: r.session,
            reply: r.reply,
            parked_session_id: r.parked,
            blocked,
        })
    }

    /// Called within the contact transaction so concurrent clients share one task per local day.
    fn queue_briefing(&self, chum: &Chum) -> PortResult<bool> {
        if !self.d.briefing_chums.contains(&chum.id) {
            return Ok(false);
        }
        let now = self.d.clock.now();
        let Some(day) = briefing_day(chum, now) else {
            return Ok(false);
        };
        let key = briefing_key(&chum.id, day);
        if self.d.tasks.get_by_idempotency_key(&key)?.is_some() {
            return Ok(false);
        }
        let work = self.d.tasks.list_by_state(
            &[
                TaskState::Queued,
                TaskState::Ready,
                TaskState::Running,
                TaskState::WaitingInput,
                TaskState::WaitingApproval,
                TaskState::Blocked,
            ],
            Some(&chum.id),
        )?;
        let id = self
            .d
            .ids
            .next()
            .map_err(|_| err(ErrorCode::Internal, "A briefing task id could not be generated."))?;
        Ok(self
            .d
            .tasks
            .insert_if_new(&plan_briefing(chum, id, now, day, &work))?
            .created)
    }

    fn route(
        &self,
        client: &ClientId,
        chum: &Chum,
        intent: &MessageIntent,
        text: &str,
    ) -> PortResult<Routed> {
        let fg = self.foreground(&chum.id)?;
        let learning = fg.clone().filter(|s| s.kind == SessionKind::Learning);
        let user = |s: &SessionId| self.append(&chum.id, s, MessageRole::User, text, Some(client));
        let answered = |s: &Session, reply: String| -> PortResult<Routed> {
            let message = user(&s.id)?;
            let reply = self.append(&chum.id, &s.id, MessageRole::Chum, &reply, None)?;
            Ok(Routed {
                message,
                route: ConversationRoute::Answered,
                session: s.id.clone(),
                reply: Some(reply),
                parked: None,
                deliver: false,
            })
        };
        match (intent, &learning) {
            (MessageIntent::StartLesson, _) => {
                self.start_lesson(client, &chum.id, learning.as_ref(), None, user)
            }
            (MessageIntent::LessonOfferReply { accept }, None) => {
                if let Some(s) = fg.as_ref().filter(|s| s.kind == SessionKind::Conversation)
                    && let [.., source, offer] = self.texts(&s.id)?.as_slice()
                    && source.role == MessageRole::User
                    && offer.role == MessageRole::System
                    && message_text(offer) == LESSON_OFFER
                {
                    return if *accept {
                        self.start_lesson(client, &chum.id, None, Some(&message_text(source)), user)
                    } else {
                        answered(s, "Okay. We can keep talking here.".into())
                    };
                }
                self.ordinary(chum, user)
            }
            (MessageIntent::StatusQuery, _) => {
                let s = self.foreground_or_conversation(&chum.id)?;
                answered(&s, status_answer(&self.status(chum)?))
            }
            (MessageIntent::PauseLesson, Some(lesson)) => {
                let title = self.lesson_title(lesson)?;
                let conv = self.park_into_conversation(client, lesson)?;
                let mut r = answered(&conv, lesson_parked_answer(&title))?;
                r.parked = Some(lesson.id.clone());
                Ok(r)
            }
            (MessageIntent::TopicChange, Some(lesson)) => {
                let conv = self.park_into_conversation(client, lesson)?;
                Ok(Routed {
                    message: user(&conv.id)?,
                    route: ConversationRoute::Parked,
                    session: conv.id,
                    reply: None,
                    parked: Some(lesson.id.clone()),
                    deliver: true,
                })
            }
            (MessageIntent::ResumeLesson { topic }, _) => {
                let parked = self.parked_lessons(&chum.id)?;
                if parked.is_empty() {
                    return self.ordinary(chum, user);
                }
                let mut lessons = vec![];
                for s in &parked {
                    let mut text: Vec<String> = self.texts(&s.id)?.iter().map(message_text).collect();
                    if let Some(h) = &s.handoff {
                        text.push(h.goal.clone());
                    }
                    lessons.push((s.id.clone(), text.join("\n")));
                }
                match match_lesson(topic, &lessons) {
                    LessonMatch::One(id) => {
                        let (session, parked) = self.resume_into_foreground(client, &chum.id, &id)?;
                        Ok(Routed {
                            message: user(&session.id)?,
                            route: ConversationRoute::Resumed,
                            session: session.id,
                            reply: None,
                            parked,
                            deliver: true,
                        })
                    }
                    LessonMatch::None | LessonMatch::Ambiguous(_) => {
                        let titles = parked
                            .iter()
                            .map(|s| self.lesson_title(s))
                            .collect::<PortResult<Vec<_>>>()?;
                        let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
                        let s = self.foreground_or_conversation(&chum.id)?;
                        answered(&s, lesson_choice_answer(&titles))
                    }
                }
            }
            _ => self.ordinary(chum, user),
        }
    }

    /// Starts a lesson within the routing transaction, leaving its first turn for delivery.
    fn start_lesson(
        &self,
        client: &ClientId,
        chum: &ChumId,
        previous: Option<&Session>,
        source: Option<&str>,
        user: impl Fn(&SessionId) -> PortResult<Message>,
    ) -> PortResult<Routed> {
        if let Some(s) = previous {
            self.park_lesson(client, s)?;
        }
        let s = self.new_session(chum, SessionKind::Learning)?;
        self.d.sessions.set_foreground(chum, Some(&s.id))?;
        self.audit(client, "conversation.learn", &s.id)?;
        if let Some(source) = source {
            self.append(
                chum,
                &s.id,
                MessageRole::System,
                &format!("{LESSON_SOURCE_PREFIX}{source}"),
                None,
            )?;
        }
        Ok(Routed {
            message: user(&s.id)?,
            route: ConversationRoute::Session,
            session: s.id,
            reply: None,
            parked: previous.map(|s| s.id.clone()),
            deliver: true,
        })
    }

    fn ordinary(&self, chum: &Chum, user: impl Fn(&SessionId) -> PortResult<Message>) -> PortResult<Routed> {
        let s = self.foreground_or_conversation(&chum.id)?;
        Ok(Routed {
            message: user(&s.id)?,
            route: ConversationRoute::Session,
            session: s.id,
            reply: None,
            parked: None,
            deliver: true,
        })
    }

    /// Park a learning session and make the conversation session the foreground one (§7.3).
    fn park_into_conversation(&self, client: &ClientId, lesson: &Session) -> PortResult<Session> {
        self.park_lesson(client, lesson)?;
        let conv = self.conversation_session(&lesson.chum_id)?;
        self.d.sessions.set_foreground(&lesson.chum_id, Some(&conv.id))?;
        Ok(conv)
    }

    fn park_lesson(&self, client: &ClientId, lesson: &Session) -> PortResult<()> {
        self.set_state(lesson, SessionState::Parked)?;
        self.audit(client, "conversation.park", &lesson.id)
    }

    /// Resume a parked session into the foreground, parking a learning session it replaces there.
    fn resume_into_foreground(
        &self,
        client: &ClientId,
        chum: &ChumId,
        id: &SessionId,
    ) -> PortResult<(Session, Option<SessionId>)> {
        let s = self.session(id)?;
        if &s.chum_id != chum {
            return Err(err(
                ErrorCode::InvalidArgument,
                "The session belongs to another Chum.",
            ));
        }
        if s.state != SessionState::Parked {
            return Err(err(
                ErrorCode::FailedPrecondition,
                format!("Session {id} is not parked."),
            ));
        }
        let mut parked = None;
        if let Some(fg) = self.foreground(chum)?
            && fg.kind == SessionKind::Learning
            && &fg.id != id
        {
            self.park_lesson(client, &fg)?;
            parked = Some(fg.id);
        }
        let active = self.set_state(&s, SessionState::Active)?;
        self.d.sessions.set_foreground(chum, Some(id))?;
        self.audit(client, "conversation.resume", id)?;
        Ok((active, parked))
    }

    fn audit(&self, client: &ClientId, what: &str, session: &SessionId) -> PortResult<()> {
        self.d.audit.append(&AuditEntry {
            id: self
                .d
                .ids
                .next()
                .map_err(|_| err(ErrorCode::Internal, "An audit id could not be generated."))?,
            at: self.d.clock.now(),
            actor: actor(client),
            what: AuditVerb::new(what).map_err(|_| err(ErrorCode::Internal, "invalid audit verb"))?,
            refs: [(
                "session".to_owned(),
                Text::new(session.as_str()).expect("session ids fit"),
            )]
            .into_iter()
            .collect(),
            hashes: vec![],
        })
    }

    /// Resume a parked session and make it the foreground session (`conversation.resume`).
    pub async fn resume(
        self: &Arc<Self>,
        client: &ClientId,
        p: &ConversationResumeParams,
    ) -> PortResult<ConversationResumed> {
        self.chum(&p.chum_id)?;
        let mut out = None;
        self.d.tx.transaction(&mut || {
            out = Some(self.resume_into_foreground(client, &p.chum_id, &p.session_id)?);
            Ok(())
        })?;
        let (session, parked) = out.expect("resumed in the transaction");
        if let Some(id) = &parked {
            self.detach(id).await;
        }
        // Messages it was sent before it was parked get their answer now.
        self.deliver(session.id.clone());
        Ok(ConversationResumed {
            session,
            parked_session_id: parked,
        })
    }

    /// The answer to a task's question: stored in the task's session, and the task runs again (§6.1).
    fn answer_task(
        &self,
        client: &ClientId,
        chum: &Chum,
        id: &TaskId,
        text: &str,
    ) -> PortResult<ConversationSent> {
        let mut out = None;
        self.d.tx.transaction(&mut || {
            let task = self
                .d
                .tasks
                .get(id)?
                .filter(|t| t.chum_id == chum.id)
                .ok_or_else(|| err(ErrorCode::NotFound, format!("Task {id} does not exist.")))?;
            if task.state != TaskState::WaitingInput {
                return Err(err(
                    ErrorCode::FailedPrecondition,
                    format!("Task {id} is not waiting for an answer."),
                ));
            }
            let session = task.owner_session_id.clone().ok_or_else(|| {
                err(
                    ErrorCode::FailedPrecondition,
                    format!("Task {id} has no session to answer."),
                )
            })?;
            let message = self.append(&chum.id, &session, MessageRole::User, text, Some(client))?;
            let next = transition_task(
                &task,
                TaskState::Running,
                TransitionOptions {
                    at: self.d.clock.now(),
                    blocked: None,
                },
            )?
            .task;
            self.d.tasks.update(&next)?;
            self.queue_briefing(chum)?;
            out = Some((message, session));
            Ok(())
        })?;
        let (message, session) = out.expect("answered in the transaction");
        (self.d.wake)();
        Ok(ConversationSent {
            message,
            route: ConversationRoute::Task,
            session_id: session,
            reply: None,
            parked_session_id: None,
            blocked: self.d.manager.is_none().then(no_engine_block),
        })
    }

    /// Apply a targeted user correction without asking the model to assign its scope (D-16).
    pub async fn correct(
        self: &Arc<Self>,
        client: &ClientId,
        p: &ConversationCorrectParams,
    ) -> PortResult<ConversationSent> {
        let chum = self.chum(&p.chum_id)?;
        let signaled = correction_scope(p.text.as_str());
        if let (Some(chosen), Some(signaled)) = (p.scope, signaled)
            && chosen != signaled
        {
            return Err(err(
                ErrorCode::InvalidArgument,
                "The selected scope conflicts with the correction's wording.",
            ));
        }
        let scope = p.scope.or(signaled);
        let mut result = None;
        self.d.tx.transaction(&mut || {
            let task = match &p.target {
                CorrectionTarget::Task { task_id } => Some(self.d.tasks.get(task_id)?
                    .filter(|t| t.chum_id == chum.id)
                    .ok_or_else(|| err(ErrorCode::NotFound, "The correction's task was not found."))?),
                _ => None,
            };
            let routed = match (&p.target, scope) {
                (CorrectionTarget::Preference { subject_key }, None | Some(CorrectionScope::Standing)) => {
                    let routed = self.correction_reply(client, p, "I'll remember that preference.")?;
                    self.remember_preference(client, &routed.message, subject_key, &p.text)?;
                    routed
                }
                (_, None) => self.correction_reply(client, p, "Should that apply this time only, or every time?")?,
                (CorrectionTarget::Task { .. }, Some(CorrectionScope::Once)) => {
                    self.correct_task_once(client, p, task.expect("task target was read"))?
                }
                (_, Some(CorrectionScope::Once)) => {
                    return Err(err(ErrorCode::InvalidArgument, "Select the current task for a one-time correction."));
                }
                (target, Some(CorrectionScope::Standing)) => {
                    let pin = match target {
                        CorrectionTarget::Skill { skill } => Some(skill),
                        _ => task.as_ref().and_then(|t| t.skill_pin.as_ref()),
                    }.ok_or_else(|| err(ErrorCode::FailedPrecondition, "Select a skill or a task pinned to a skill."))?;
                    let revisions = self.d.revisions.as_ref().ok_or_else(|| {
                        err(ErrorCode::Unavailable, "Skill revision is unavailable.")
                    })?;
                    let previous = self.foreground(&chum.id)?.filter(|s| s.kind == SessionKind::Learning);
                    let source = format!("Revise the skill {}@{} using the user's standing correction. Read the copied draft with chum.skill.read_draft before changing its rules.", pin.name, pin.version.get());
                    let lesson = self.start_lesson(client, &chum.id, previous.as_ref(), Some(&source), |id| {
                        self.append(&chum.id, id, MessageRole::User, p.text.as_str(), Some(client))
                    })?;
                    revisions.revise(&lesson.session, pin, &lesson.message)?;
                    lesson
                }
            };
            result = Some(routed);
            Ok(())
        })?;
        let routed = result.expect("correction committed");
        if let Some(parked) = &routed.parked {
            self.detach(parked).await;
        }
        if routed.deliver {
            self.deliver(routed.session.clone());
        }
        if routed.route == ConversationRoute::Task {
            (self.d.wake)();
        }
        Ok(ConversationSent {
            message: routed.message,
            route: routed.route,
            session_id: routed.session,
            reply: routed.reply,
            parked_session_id: routed.parked,
            blocked: (routed.deliver && self.d.manager.is_none()).then(no_engine_block),
        })
    }

    fn correction_reply(
        &self,
        client: &ClientId,
        p: &ConversationCorrectParams,
        reply: &str,
    ) -> PortResult<Routed> {
        let conversation = self.conversation_session(&p.chum_id)?;
        let message = self.append(
            &p.chum_id,
            &conversation.id,
            MessageRole::User,
            p.text.as_str(),
            Some(client),
        )?;
        let reply = self.append(&p.chum_id, &conversation.id, MessageRole::System, reply, None)?;
        Ok(Routed {
            message,
            route: ConversationRoute::Answered,
            session: conversation.id,
            reply: Some(reply),
            parked: None,
            deliver: false,
        })
    }

    fn correct_task_once(
        &self,
        client: &ClientId,
        p: &ConversationCorrectParams,
        mut task: Task,
    ) -> PortResult<Routed> {
        if !matches!(
            task.state,
            TaskState::Queued | TaskState::Ready | TaskState::WaitingInput
        ) {
            return Err(err(
                ErrorCode::FailedPrecondition,
                "This task cannot take a correction while running, awaiting approval, blocked, or finished.",
            ));
        }
        let waiting = task.state == TaskState::WaitingInput;
        let session = match (&task.owner_session_id, waiting) {
            (Some(id), true) => id.clone(),
            (_, true) => {
                return Err(err(
                    ErrorCode::FailedPrecondition,
                    "This task has no session to answer.",
                ));
            }
            _ => self.conversation_session(&p.chum_id)?.id,
        };
        let message = self.append(
            &p.chum_id,
            &session,
            MessageRole::User,
            p.text.as_str(),
            Some(client),
        )?;
        let now = self.d.clock.now();
        add_task_correction(&mut task, &message, now)?;
        if waiting {
            task = transition_task(
                &task,
                TaskState::Running,
                TransitionOptions {
                    at: now,
                    blocked: None,
                },
            )?
            .task;
        }
        self.d.tasks.update(&task)?;
        self.audit(client, "conversation.correct_once", &session)?;
        let reply = if waiting {
            None
        } else {
            Some(self.append(
                &p.chum_id,
                &session,
                MessageRole::System,
                "I'll apply that only to this task.",
                None,
            )?)
        };
        Ok(Routed {
            message,
            route: ConversationRoute::Task,
            session,
            reply,
            parked: None,
            deliver: false,
        })
    }

    fn remember_preference(
        &self,
        client: &ClientId,
        message: &Message,
        subject: &SubjectKey,
        statement: &Text<1, 1000>,
    ) -> PortResult<()> {
        let proposal = MemoryProposal {
            kind: MemoryKind::Preference,
            subject_key: subject.clone(),
            statement: statement.clone(),
            epistemic: EpistemicLabel::UserStated,
            provenance: vec![ProvenanceRef {
                kind: ProvenanceKind::Message,
                r#ref: Text::new(message.id.as_str()).expect("message id fits"),
            }],
            scope: MemoryScope::new("chum").expect("Chum scope"),
        };
        let source = ProposalSource {
            tainted: false,
            user_message_ids: [message.id.to_string()].into_iter().collect(),
        };
        let current = self.d.memories.active_for(&message.chum_id, subject.as_str())?;
        if current.as_ref().is_some_and(|m| m.kind != MemoryKind::Preference) {
            return Err(err(
                ErrorCode::Conflict,
                "This subject is already used for a different kind of memory.",
            ));
        }
        let id = self
            .d
            .ids
            .next()
            .map_err(|_| err(ErrorCode::Internal, "A memory id could not be generated."))?;
        let write = plan_memory_write(
            &message.chum_id,
            current.as_ref(),
            &proposal,
            &source,
            id,
            self.d.clock.now(),
        )?;
        self.d.memories.apply(&write)?;
        self.audit(client, "conversation.remember_preference", &message.session_id)
    }

    /// The user's correction of a memory (§8, INV-11): stored as their message in the conversation, then
    /// written as a `user_stated` record with that message as provenance, superseding the old one. The
    /// session reads the message with the user's next one; no turn runs for it.
    pub fn correct_memory(&self, client: &ClientId, p: &MemoryCorrectParams) -> PortResult<MemoryRecord> {
        let mut out = None;
        self.d.tx.transaction(&mut || {
            let old = self.d.memories.get(&p.memory_id)?.ok_or_else(|| {
                err(
                    ErrorCode::NotFound,
                    format!("Memory {} does not exist.", p.memory_id),
                )
            })?;
            if old.superseded_by.is_some() {
                return Err(err(
                    ErrorCode::FailedPrecondition,
                    format!(
                        "Memory {} was already replaced; correct the current one.",
                        p.memory_id
                    ),
                ));
            }
            let chum = self.chum(&old.chum_id)?;
            let s = self.foreground_or_conversation(&chum.id)?;
            let note = format!(
                "Correction to what you remember about {}: {}",
                old.subject_key, p.statement
            );
            let message = self.append(&chum.id, &s.id, MessageRole::User, &note, Some(client))?;
            let proposal = MemoryProposal {
                kind: old.kind,
                subject_key: old.subject_key.clone(),
                statement: p.statement.clone(),
                epistemic: EpistemicLabel::UserStated,
                provenance: vec![ProvenanceRef {
                    kind: ProvenanceKind::Message,
                    r#ref: Text::new(message.id.as_str()).expect("message ids fit"),
                }],
                scope: old.scope.clone(),
            };
            let source = ProposalSource {
                tainted: false,
                user_message_ids: [message.id.to_string()].into_iter().collect(),
            };
            let active = self.d.memories.active_for(&chum.id, old.subject_key.as_str())?;
            let id = self
                .d
                .ids
                .next()
                .map_err(|_| err(ErrorCode::Internal, "A memory id could not be generated."))?;
            let write = plan_memory_write(
                &chum.id,
                active.as_ref(),
                &proposal,
                &source,
                id,
                self.d.clock.now(),
            )?;
            self.d.memories.apply(&write)?;
            self.d.audit.append(&AuditEntry {
                id: self
                    .d
                    .ids
                    .next()
                    .map_err(|_| err(ErrorCode::Internal, "An audit id could not be generated."))?,
                at: self.d.clock.now(),
                actor: actor(client),
                what: AuditVerb::new("memory.correct").expect("valid verb"),
                refs: [
                    (
                        "memory".to_owned(),
                        Text::new(p.memory_id.as_str()).expect("fits"),
                    ),
                    (
                        "by".to_owned(),
                        Text::new(write.record().id.as_str()).expect("fits"),
                    ),
                ]
                .into_iter()
                .collect(),
                hashes: vec![],
            })?;
            out = Some(write.record().clone());
            Ok(())
        })?;
        Ok(out.expect("corrected in the transaction"))
    }

    /// A Chum's messages across its sessions, oldest first.
    pub fn history(&self, p: &ConversationHistoryParams) -> PortResult<ConversationHistory> {
        self.chum(&p.chum_id)?;
        let limit = p.limit.map_or(MAX_HISTORY_MESSAGES, |l| {
            (l.get() as usize).min(MAX_HISTORY_MESSAGES)
        });
        Ok(ConversationHistory {
            messages: self
                .d
                .messages
                .list_by_chum(&p.chum_id, p.after_seq.map(|s| s.get()), Some(limit))?,
            foreground_session_id: self.d.sessions.get_foreground(&p.chum_id)?,
        })
    }

    /// Closes the lesson and records its publication notice inside the caller's transaction.
    pub fn finish_published_lesson(&self, id: &SessionId, skill: &SkillVersion) -> PortResult<()> {
        let session = self.session(id)?;
        self.set_state(&session, SessionState::Closed)?;
        self.d.sessions.set_foreground(&session.chum_id, None)?;
        self.append(&session.chum_id, id, MessageRole::System,
            &format!("Published {}@{} as provisional. It can run while you are present. Verify it to enable unattended runs.", skill.name, skill.version.get()), None)?;
        Ok(())
    }

    pub async fn detach_finished_lesson(&self, id: &SessionId) {
        self.detach(id).await;
    }

    /// Stop a parked session's engine session unless a turn of it is still running (that turn's loop
    /// stops it when the turn ends).
    async fn detach(&self, id: &SessionId) {
        if let Some(m) = &self.d.manager
            && !self.delivering.lock().expect("delivering").contains(id)
        {
            m.detach(id).await;
        }
    }

    /// Run turns in `session` until every user message in it has a reply, one turn at a time.
    fn deliver(self: &Arc<Self>, session: SessionId) {
        if self.d.manager.is_none() {
            return;
        }
        if !self
            .delivering
            .lock()
            .expect("delivering")
            .insert(session.clone())
        {
            return;
        }
        let me = self.clone();
        (self.d.spawn)(Box::pin(async move {
            me.deliver_loop(&session).await;
            me.delivering.lock().expect("delivering").remove(&session);
            // A message stored after the loop's last check, or a park during its last turn.
            let pending = me
                .texts(&session)
                .map(|m| !pending_user_messages(&m).is_empty())
                .unwrap_or(false);
            match me.d.sessions.get(&session) {
                Ok(Some(s)) if s.state == SessionState::Active => {
                    if pending {
                        me.deliver(session);
                    }
                }
                _ => {
                    if let Some(m) = &me.d.manager {
                        m.detach(&session).await;
                    }
                }
            }
        }));
    }

    async fn deliver_loop(&self, id: &SessionId) {
        let Some(manager) = self.d.manager.clone() else {
            return;
        };
        // Messages that arrive during a turn have a seq above the last delivered one (ADR-0028).
        let mut delivered = 0u64;
        loop {
            let Ok(Some(session)) = self.d.sessions.get(id) else {
                return;
            };
            if session.state != SessionState::Active {
                return;
            }
            let Ok(messages) = self.texts(id) else { return };
            let pending: Vec<Message> = if delivered == 0 {
                pending_user_messages(&messages)
            } else {
                messages
                    .into_iter()
                    .filter(|m| m.role == MessageRole::User && m.seq.get() > delivered)
                    .collect()
            };
            let Some(last) = pending.iter().map(|m| m.seq.get()).max() else {
                return;
            };
            delivered = last;
            if session.kind == SessionKind::Conversation
                && let [source] = pending.as_slice()
                && self.offer_lesson(&manager, &session, source).await
            {
                continue;
            }
            self.d.turn_messages.begin(id, &pending);
            let outcome = manager
                .send(id, &conversation_prompt(&pending), TurnHandlers::default())
                .await;
            self.d.turn_messages.end(id);
            let now = self.d.clock.now();
            let reply = match outcome {
                Ok(turn) => {
                    let category = if session.kind == SessionKind::Learning {
                        UsageCategory::Learning
                    } else {
                        UsageCategory::Execution
                    };
                    for r in turn_usage_records(&turn, id, &session.chum_id, None, category, now) {
                        let _ = self.d.usage.insert(&r);
                    }
                    match turn.result.status {
                        TurnStatus::Completed if !turn.result.text.trim().is_empty() => {
                            (MessageRole::Chum, turn.result.text.trim().to_owned())
                        }
                        TurnStatus::Completed => (MessageRole::System, ANSWER_DELIVERED_NOTE.to_owned()),
                        TurnStatus::Interrupted => (
                            MessageRole::System,
                            "The reply was interrupted; send the message again to retry.".to_owned(),
                        ),
                        TurnStatus::Failed => (MessageRole::System, turn_failure_text(&turn.result)),
                    }
                }
                Err(e) => (
                    MessageRole::System,
                    format!("The model engine could not answer: {}", e.message()),
                ),
            };
            if self
                .append(&session.chum_id, id, reply.0, &reply.1, None)
                .is_err()
            {
                return;
            }
        }
    }

    /// Offer once for this message, only if it is still the latest message in the foreground.
    async fn offer_lesson(&self, manager: &SessionManager, session: &Session, source: &Message) -> bool {
        let text = message_text(source);
        if !lesson_candidate(&text) {
            return false;
        }
        let Ok(turn) = manager.classify_lesson(session, &text).await else {
            return false;
        };
        for r in turn_usage_records(
            &turn,
            &session.id,
            &session.chum_id,
            None,
            UsageCategory::Routing,
            self.d.clock.now(),
        ) {
            let _ = self.d.usage.insert(&r);
        }
        if turn.result.status != TurnStatus::Completed || turn.result.text.trim() != "OFFER" {
            return false;
        }
        let mut offered = false;
        let write = self.d.tx.transaction(&mut || {
            if self.foreground(&session.chum_id)?.as_ref().map(|s| &s.id) == Some(&session.id)
                && self.texts(&session.id)?.last().map(|m| &m.id) == Some(&source.id)
            {
                // System is reserved for runtime-generated messages, so model text cannot open an offer.
                self.append(
                    &session.chum_id,
                    &session.id,
                    MessageRole::System,
                    LESSON_OFFER,
                    None,
                )?;
                offered = true;
            }
            Ok(())
        });
        write.is_ok() && offered
    }
}

/// A failed turn in plain language (§15.1).
fn turn_failure_text(result: &TurnResult) -> String {
    match &result.failure {
        Some(InferenceFailureMessage::EngineError { message }) if !message.trim().is_empty() => {
            format!("The model engine failed: {message}")
        }
        Some(f) => match inference_failure(f) {
            Some(f) => block_for_inference_failure(&f).blocked.message.to_string(),
            None => "The model engine failed while answering.".into(),
        },
        None => "The model engine failed while answering.".into(),
    }
}

#[cfg(test)]
mod usage_tests {
    use super::*;

    fn report(input: Option<u64>, cached: Option<u64>) -> TurnUsage {
        let n = |v: Option<u64>| v.map(|v| NonNegInt::new(v).unwrap());
        TurnUsage {
            model: ModelSelection {
                family: ModelFamily::Luna,
                model_id: NonEmpty::new("gpt-6-luna").unwrap(),
                effort: Effort::new("medium").unwrap(),
            },
            usage: RawUsage {
                input_tokens: n(input),
                cached_input_tokens: n(cached),
                output_tokens: n(Some(1)),
                ..Default::default()
            },
            served_model: None,
            quota: None,
        }
    }

    #[test]
    fn e4_a_turns_requests_are_summed_and_a_counter_one_request_lacks_is_unavailable() {
        assert_eq!(merge_turn_usage(&[]), None);
        let merged = merge_turn_usage(&[report(Some(8), None), report(Some(10), Some(4))]).unwrap();
        assert_eq!(merged.usage.input_tokens.map(|n| n.get()), Some(18));
        assert_eq!(merged.usage.output_tokens.map(|n| n.get()), Some(2));
        assert_eq!(merged.usage.cached_input_tokens, None, "never a partial sum");
        assert_eq!(merged.usage.reasoning_tokens, None);
        let both = merge_turn_usage(&[report(Some(1), Some(0)), report(Some(1), Some(4))]).unwrap();
        assert_eq!(both.usage.cached_input_tokens.map(|n| n.get()), Some(4));
    }
}
