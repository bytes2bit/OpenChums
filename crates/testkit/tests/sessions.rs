//! The session manager over the real store and the fake engine (SPEC §7, INV-07, INV-09, ADR-0023).
use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_services::*;
use openchums_testkit::*;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

const NOTE: &str = r#"{"goal":"Reconcile March","state":"3 of 5 statements matched","decisions":["Use the bank's CSV"],"openQuestions":["Is the 12 March fee expected?"]}"#;

/// Records gateway openings and closings instead of running a gateway.
#[derive(Default)]
struct Host {
    open: Mutex<Vec<SessionId>>,
    closed: Mutex<Vec<SessionId>>,
}
impl SessionHost for Host {
    fn open(&self, session: &Session) -> PortResult<SessionEnvironment> {
        self.open.lock().unwrap().push(session.id.clone());
        Ok(SessionEnvironment {
            gateway: serde_json::from_value(json!({"url": format!("http://127.0.0.1:9/mcp/{}", session.id),
                "token": "test-token-not-real-0001"}))
            .unwrap(),
            workspace_dir: NonEmpty::new(format!("/tmp/ws/{}", session.id)).unwrap(),
            tools: vec![],
        })
    }
    fn close(&self, id: &SessionId) {
        self.closed.lock().unwrap().push(id.clone());
    }
}

/// An engine that can refuse to start sessions.
struct Switchable {
    inner: FakeEngine,
    refuse: AtomicBool,
}
impl AgentEngine for Switchable {
    fn capabilities(&self) -> BoxFuture<'_, PortResult<EngineCapabilities>> {
        self.inner.capabilities()
    }
    fn start_session(&self, spec: SessionSpec) -> BoxFuture<'_, PortResult<Box<dyn EngineSession>>> {
        if self.refuse.load(Ordering::SeqCst) {
            return Box::pin(async {
                Err(ErrorEnvelope::new(ErrorCode::Unavailable, "The engine is unavailable.").unwrap())
            });
        }
        self.inner.start_session(spec)
    }
}

/// What the fake engine saw: (session, prefix, turn text).
type Seen = Arc<Mutex<Vec<(SessionId, String, String)>>>;

struct Rig {
    sc: Scenario,
    chum: Chum,
    engine: Arc<Switchable>,
    host: Arc<Host>,
    seen: Seen,
    /// What the fake session answers to a handoff request.
    handoff_reply: Arc<Mutex<String>>,
    /// Input tokens the fake engine reports per turn.
    tokens: Arc<Mutex<u64>>,
    /// When set, the gateway taints the session while it writes its handoff note.
    taint_during_handoff: Arc<AtomicBool>,
}

impl Rig {
    fn new() -> Self {
        let sc = start_scenario(ScenarioOptions::default()).unwrap();
        let chum = sc.add_chum().unwrap();
        let seen: Seen = Arc::default();
        let handoff_reply = Arc::new(Mutex::new(NOTE.to_owned()));
        let tokens = Arc::new(Mutex::new(100));
        let taint_during_handoff = Arc::new(AtomicBool::new(false));
        let (s2, h2, t2, d2) = (
            seen.clone(),
            handoff_reply.clone(),
            tokens.clone(),
            taint_during_handoff.clone(),
        );
        let repo = sc.repos.sessions.clone();
        let script: FakeScript = Arc::new(move |input: &TurnInput, ctx: &FakeTurnContext| {
            s2.lock().unwrap().push((
                ctx.spec.session_id.clone(),
                ctx.spec.prefix.text.clone(),
                input.text.clone(),
            ));
            let usage: RawUsage =
                serde_json::from_value(json!({"inputTokens": *t2.lock().unwrap(), "outputTokens": 10}))
                    .unwrap();
            if input.text == HANDOFF_REQUEST {
                if d2.load(Ordering::SeqCst) {
                    repo.mark_tainted(&ctx.spec.session_id).unwrap();
                }
                vec![FakeStep::Say(h2.lock().unwrap().clone()), FakeStep::Usage(usage)]
            } else {
                vec![FakeStep::Say("Working on it.".into()), FakeStep::Usage(usage)]
            }
        });
        let engine = Arc::new(Switchable {
            inner: FakeEngine::new(FakeEngineOptions {
                script,
                ..Default::default()
            }),
            refuse: AtomicBool::new(false),
        });
        Self {
            sc,
            chum,
            engine,
            host: Arc::default(),
            seen,
            handoff_reply,
            tokens,
            taint_during_handoff,
        }
    }
    fn manager(&self, max_turns: u64) -> Arc<SessionManager> {
        SessionManager::new(SessionManagerDeps {
            tx: Arc::new(self.sc.db.clone()),
            sessions: self.sc.repos.sessions.clone(),
            tasks: self.sc.repos.tasks.clone(),
            chums: self.sc.repos.chums.clone(),
            responsibilities: self.sc.repos.responsibilities.clone(),
            messages: self.sc.repos.messages.clone(),
            skills: self.sc.repos.skills.clone(),
            memories: self.sc.repos.memories.clone(),
            engine: self.engine.clone(),
            host: self.host.clone(),
            ids: self.sc.ids.clone(),
            clock: self.sc.clock.clone(),
            routing: RoutingConfig::default(),
            routes: self.sc.repos.routing.clone(),
            limits: ContinuationLimits {
                max_turns,
                max_tokens: 50_000,
            },
            budgets: DEFAULT_CONTEXT_BUDGETS,
            installation_id: "inst-test".into(),
            workers: None,
        })
    }
    fn task(&self, input: Value) -> Task {
        let t: Task = serde_json::from_value(json!({"id": self.sc.ids.next::<TaskId>().unwrap(),
            "chumId": self.chum.id, "idempotencyKey": format!("k-{}", self.sc.ids.next::<TaskId>().unwrap()),
            "title": "Reconcile March statements", "state": "running", "leases": [], "budget": {},
            "routePolicy": {}, "input": input, "createdAt": self.sc.clock.now(),
            "updatedAt": self.sc.clock.now()}))
        .unwrap();
        self.sc.repos.tasks.insert_if_new(&t).unwrap();
        t
    }
    fn session(&self, id: &SessionId) -> Session {
        self.sc.repos.sessions.get(id).unwrap().unwrap()
    }
    fn task_now(&self, id: &TaskId) -> Task {
        self.sc.repos.tasks.get(id).unwrap().unwrap()
    }
    fn turns_of(&self, id: &SessionId) -> Vec<(String, String)> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|(s, _, _)| s == id)
            .map(|(_, p, t)| (p.clone(), t.clone()))
            .collect()
    }
    fn new_task_session(&self, input: Value) -> NewSession {
        NewSession {
            chum_id: self.chum.id.clone(),
            kind: SessionKind::Task,
            task_id: Some(self.task(input).id),
        }
    }
}

#[tokio::test]
async fn inv_07_rotation_preserves_task_progress_across_engine_sessions() {
    let r = Rig::new();
    let m = r.manager(2);
    let first = m
        .create(r.new_task_session(json!({"triggerId": "trg_000001", "fireAt": 1})))
        .await
        .unwrap();
    let task_id = first.task_id.clone().unwrap();
    assert_eq!(r.task_now(&task_id).owner_session_id, Some(first.id.clone()));

    // Turn 1 carries the start-up context; turn 2 reaches the limit and rotates.
    let t1 = m
        .send(&first.id, "Match the statements.", TurnHandlers::default())
        .await
        .unwrap();
    assert_eq!(t1.rotated_to, None);
    assert!(r.turns_of(&first.id)[0].1.contains("Reconcile March statements"));
    let t2 = m
        .send(&first.id, "Continue.", TurnHandlers::default())
        .await
        .unwrap();
    let second = t2.rotated_to.expect("rotated at the turn limit");

    // The old session is closed with its note, its engine session and gateway token are gone.
    let old = r.session(&first.id);
    assert_eq!(old.state, SessionState::Closed);
    assert_eq!(old.turns.get(), 2);
    let note = old.handoff.clone().unwrap();
    assert_eq!(note.state, "3 of 5 statements matched");
    assert_eq!(note.open_questions, ["Is the 12 March fee expected?"]);
    assert!(r.engine.inner.closed_sessions().contains(&first.id));
    assert!(r.host.closed.lock().unwrap().contains(&first.id));
    assert!(!m.is_live(&first.id));

    // The successor owns the task, which is otherwise unchanged, and continues from the note.
    let new = r.session(&second);
    assert_eq!(new.state, SessionState::Active);
    assert_eq!(new.previous_session_id, Some(first.id.clone()));
    assert_eq!(new.task_id, Some(task_id.clone()));
    let task = r.task_now(&task_id);
    assert_eq!(task.owner_session_id, Some(second.clone()));
    assert_eq!(task.state, TaskState::Running);
    assert_eq!(task.input, r.task_now(&task_id).input);
    m.send(&second, "Continue.", TurnHandlers::default())
        .await
        .unwrap();
    let first_turn = &r.turns_of(&second)[0].1;
    assert!(first_turn.contains("3 of 5 statements matched"), "{first_turn}");
    assert!(first_turn.contains("Use the bank's CSV"));
    assert!(first_turn.contains("Reconcile March statements"));
    assert!(first_turn.ends_with("Continue."));
    assert_eq!(r.session(&second).turns.get(), 1);

    // A restarted runtime rebuilds the engine session from the store and the note again (INV-07).
    let restarted = r.manager(10);
    assert!(!restarted.is_live(&second));
    restarted
        .send(&second, "Status?", TurnHandlers::default())
        .await
        .unwrap();
    let rebuilt = r.turns_of(&second).last().unwrap().1.clone();
    assert!(rebuilt.contains("3 of 5 statements matched"), "{rebuilt}");
}

#[tokio::test]
async fn sessions_for_untrusted_tasks_start_tainted_and_rotation_keeps_taint() {
    let r = Rig::new();
    let m = r.manager(10);
    let untrusted = m
        .create(r.new_task_session(json!({"triggerId": "trg_000001", "untrusted": true, "events": []})))
        .await
        .unwrap();
    assert!(r.session(&untrusted.id).tainted);

    let clean = m.create(r.new_task_session(json!({}))).await.unwrap();
    assert!(!r.session(&clean.id).tainted);
    // The gateway taints the session while it runs; its successor stays tainted.
    r.sc.repos.sessions.mark_tainted(&clean.id).unwrap();
    let next = m.rotate(&clean.id).await.unwrap();
    assert!(r.session(&next).tainted);
    // Taint that arrives while the session writes its handoff note is inherited too.
    let late = m.create(r.new_task_session(json!({}))).await.unwrap();
    r.taint_during_handoff.store(true, Ordering::SeqCst);
    let after = m.rotate(&late.id).await.unwrap();
    assert!(r.session(&late.id).tainted);
    assert!(r.session(&after).tainted);
}

#[tokio::test]
async fn without_a_usable_note_the_runtime_writes_one_from_the_task() {
    let r = Rig::new();
    *r.handoff_reply.lock().unwrap() = "Sure, all good!".into();
    let m = r.manager(10);
    let s = m.create(r.new_task_session(json!({}))).await.unwrap();
    let next = m.rotate(&s.id).await.unwrap();
    let note = r.session(&s.id).handoff.unwrap();
    assert_eq!(note.goal, "Reconcile March statements");
    assert!(note.state.contains("running"));
    m.send(&next, "Go on.", TurnHandlers::default()).await.unwrap();
    assert!(r.turns_of(&next)[0].1.contains("without a handoff note"));
}

#[tokio::test]
async fn a_session_rotates_when_its_context_reaches_the_token_limit() {
    let r = Rig::new();
    let m = r.manager(100);
    let s = m
        .create(NewSession {
            chum_id: r.chum.id.clone(),
            kind: SessionKind::Conversation,
            task_id: None,
        })
        .await
        .unwrap();
    r.sc.repos
        .sessions
        .set_foreground(&r.chum.id, Some(&s.id))
        .unwrap();
    assert_eq!(
        m.send(&s.id, "Hello", TurnHandlers::default())
            .await
            .unwrap()
            .rotated_to,
        None
    );
    *r.tokens.lock().unwrap() = 50_000;
    let next = m
        .send(&s.id, "Tell me more", TurnHandlers::default())
        .await
        .unwrap()
        .rotated_to
        .expect("rotated at the token limit");
    // The user's foreground pointer follows the conversation (§7.3).
    assert_eq!(
        r.sc.repos.sessions.get_foreground(&r.chum.id).unwrap(),
        Some(next)
    );
}

#[tokio::test]
async fn a_failed_start_stores_nothing_and_a_failed_rotation_keeps_the_old_session() {
    let r = Rig::new();
    let m = r.manager(10);
    r.engine.refuse.store(true, Ordering::SeqCst);
    let req = r.new_task_session(json!({}));
    let task_id = req.task_id.clone().unwrap();
    assert!(m.create(req).await.is_err());
    assert!(r.sc.repos.sessions.list_by_chum(&r.chum.id).unwrap().is_empty());
    assert_eq!(r.task_now(&task_id).owner_session_id, None);
    assert_eq!(
        r.host.open.lock().unwrap().len(),
        r.host.closed.lock().unwrap().len()
    );

    r.engine.refuse.store(false, Ordering::SeqCst);
    let s = m.create(r.new_task_session(json!({}))).await.unwrap();
    r.engine.refuse.store(true, Ordering::SeqCst);
    assert!(m.rotate(&s.id).await.is_err());
    let old = r.session(&s.id);
    assert_eq!(old.state, SessionState::Active);
    assert_eq!(old.handoff, None);
    assert_eq!(r.sc.repos.sessions.list_by_chum(&r.chum.id).unwrap().len(), 1);
    assert_eq!(
        r.task_now(s.task_id.as_ref().unwrap()).owner_session_id,
        Some(s.id.clone())
    );
    assert!(m.is_live(&s.id));
}

#[tokio::test]
async fn park_resume_close_and_archive_follow_the_lifecycle() {
    let r = Rig::new();
    let m = r.manager(10);
    let s = m.create(r.new_task_session(json!({}))).await.unwrap();
    let task_id = s.task_id.clone().unwrap();
    r.sc.repos
        .sessions
        .set_foreground(&r.chum.id, Some(&s.id))
        .unwrap();

    // Parking keeps the record and stops the engine session.
    assert_eq!(m.park(&s.id).await.unwrap().state, SessionState::Parked);
    assert!(!m.is_live(&s.id));
    assert!(r.engine.inner.closed_sessions().contains(&s.id));
    assert!(m.send(&s.id, "Hello?", TurnHandlers::default()).await.is_err());
    assert!(m.archive(&s.id).is_err(), "only a closed session is archived");

    // Resuming starts a fresh engine session from the store.
    assert_eq!(m.resume(&s.id).await.unwrap().state, SessionState::Active);
    assert!(m.is_live(&s.id));
    m.send(&s.id, "Where were we?", TurnHandlers::default())
        .await
        .unwrap();
    assert!(
        r.turns_of(&s.id)
            .last()
            .unwrap()
            .1
            .contains("Reconcile March statements")
    );

    // Closing releases the task and the foreground pointer.
    let closed = m.close(&s.id).await.unwrap();
    assert_eq!(closed.state, SessionState::Closed);
    assert_eq!(closed.closed_at, Some(r.sc.clock.now()));
    assert_eq!(r.task_now(&task_id).owner_session_id, None);
    assert_eq!(r.sc.repos.sessions.get_foreground(&r.chum.id).unwrap(), None);
    assert!(m.resume(&s.id).await.is_err());
    assert!(m.rotate(&s.id).await.is_err());

    assert_eq!(m.archive(&s.id).unwrap().state, SessionState::Archived);
    assert!(m.close(&s.id).await.is_err());
    assert_eq!(
        r.host.open.lock().unwrap().len(),
        r.host.closed.lock().unwrap().len()
    );
}

#[tokio::test]
async fn inv_09_a_task_session_needs_its_own_unowned_task() {
    let r = Rig::new();
    let m = r.manager(10);
    let no_task = NewSession {
        chum_id: r.chum.id.clone(),
        kind: SessionKind::Task,
        task_id: None,
    };
    assert_eq!(
        m.create(no_task).await.unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
    let req = r.new_task_session(json!({}));
    let first = m.create(req.clone()).await.unwrap();
    // A second session cannot take a task another session owns.
    assert_eq!(m.create(req).await.unwrap_err().code(), ErrorCode::Conflict);
    assert_eq!(
        r.task_now(first.task_id.as_ref().unwrap()).owner_session_id,
        Some(first.id)
    );
    let other = r.sc.add_chum().unwrap();
    let foreign = NewSession {
        chum_id: other.id,
        ..r.new_task_session(json!({}))
    };
    assert!(m.create(foreign).await.is_err());
}

#[tokio::test]
async fn shutdown_stops_engine_sessions_and_keeps_records() {
    let r = Rig::new();
    let m = r.manager(10);
    let s = m.create(r.new_task_session(json!({}))).await.unwrap();
    m.shutdown().await;
    assert!(!m.is_live(&s.id));
    assert!(r.engine.inner.closed_sessions().contains(&s.id));
    assert_eq!(r.session(&s.id).state, SessionState::Active);
}

impl Rig {
    fn conversation(&self) -> NewSession {
        NewSession {
            chum_id: self.chum.id.clone(),
            kind: SessionKind::Conversation,
            task_id: None,
        }
    }
    /// Store a message as the Conversations service does.
    fn say(&self, session: &SessionId, role: MessageRole, text: &str) {
        let m: Message = serde_json::from_value(json!({"id": self.sc.ids.next::<MessageId>().unwrap(),
            "chumId": self.chum.id, "seq": 1, "sessionId": session, "role": role,
            "content": {"text": text}, "createdAt": self.sc.clock.now()}))
        .unwrap();
        self.sc.repos.messages.append(&m).unwrap();
    }
    fn verified_skill(&self, name: &str) {
        let files = std::collections::BTreeMap::from([("SKILL.md".to_owned(), b"# Reconcile\n".to_vec())]);
        let meta: SkillMeta = serde_json::from_value(json!({"description": "Reconcile bank statements",
            "inputs": [], "outputs": [], "checks": [], "neededTools": [], "statusHistory": [],
            "provenance": []}))
        .unwrap();
        let skill: SkillVersion = serde_json::from_value(json!({"chumId": self.chum.id, "name": name,
            "version": 1, "contentHash": skill_content_hash(&meta, &files).unwrap(),
            "status": "verified", "meta": meta, "createdAt": self.sc.clock.now()}))
        .unwrap();
        self.sc.repos.skills.put(&skill, &files).unwrap();
    }
}

#[tokio::test]
async fn inv_07_a_session_rebuilt_after_a_restart_starts_from_its_dialogue_so_far() {
    let r = Rig::new();
    let m = r.manager(10);
    let s = m.create(r.conversation()).await.unwrap();
    r.say(&s.id, MessageRole::User, "Which bank holds the March statements?");
    m.send(
        &s.id,
        "Which bank holds the March statements?",
        TurnHandlers::default(),
    )
    .await
    .unwrap();
    r.say(
        &s.id,
        MessageRole::Chum,
        "The cooperative bank, account ending 042.",
    );

    // The process dies: the engine thread and its history are gone; the store keeps the dialogue.
    let restarted = r.manager(10);
    r.say(&s.id, MessageRole::User, "And the fee on 12 March?");
    restarted
        .send(&s.id, "And the fee on 12 March?", TurnHandlers::default())
        .await
        .unwrap();
    let (prefix, turn) = r.turns_of(&s.id).last().unwrap().clone();
    let asked = turn
        .find("User: Which bank holds the March statements?")
        .expect(&turn);
    let answered = turn
        .find("You: The cooperative bank, account ending 042.")
        .expect(&turn);
    assert!(asked < answered);
    // The new message is delivered once, after the context, never inside the dialogue.
    assert_eq!(turn.matches("And the fee on 12 March?").count(), 1, "{turn}");
    assert!(turn.ends_with("And the fee on 12 March?"));
    assert!(!prefix.contains("cooperative bank"));
    // The rebuilt session keeps its prefix version: nothing in the prefix changed.
    assert_eq!(prefix, r.turns_of(&s.id)[0].0);
    assert_eq!(r.session(&s.id).prefix_version_id, s.prefix_version_id);
    assert!(s.prefix_version_id.is_some());
}

#[tokio::test]
async fn inv_17_rotation_keeps_the_prefix_version_and_carries_the_lineage_dialogue() {
    let r = Rig::new();
    let m = r.manager(1);
    let first = m.create(r.conversation()).await.unwrap();
    r.say(&first.id, MessageRole::User, "Remind me which bank it was.");
    let turn = m
        .send(&first.id, "Remind me which bank it was.", TurnHandlers::default())
        .await
        .unwrap();
    r.say(&first.id, MessageRole::Chum, "Working on it.");
    let second = turn.rotated_to.expect("rotated at the turn limit");
    r.say(&second, MessageRole::User, "Thanks, continue.");
    m.send(&second, "Thanks, continue.", TurnHandlers::default())
        .await
        .unwrap();
    let (prefix, turn) = r.turns_of(&second)[0].clone();
    // Same stable prefix and version: rotation is a continuation boundary, not a prefix change (§7.2).
    assert_eq!(prefix, r.turns_of(&first.id)[0].0);
    assert_eq!(r.session(&second).prefix_version_id, first.prefix_version_id);
    // The successor starts from the handoff note and the predecessor's dialogue, not from nothing.
    assert!(turn.contains("3 of 5 statements matched"), "{turn}");
    assert!(turn.contains("User: Remind me which bank it was."), "{turn}");
    assert!(turn.contains("You: Working on it."), "{turn}");
    assert_eq!(turn.matches("Thanks, continue.").count(), 1);
}

#[tokio::test]
async fn inv_17_a_new_skill_gives_a_rebuilt_session_a_recorded_prefix_version() {
    let r = Rig::new();
    let m = r.manager(10);
    let s = m.create(r.conversation()).await.unwrap();
    m.send(&s.id, "Hello.", TurnHandlers::default()).await.unwrap();
    let before = s.prefix_version_id.clone().unwrap();
    r.verified_skill("bank-reconcile");
    // A live session keeps its pinned prefix; the skill reaches it only when it is rebuilt (§7.6).
    m.send(&s.id, "Again.", TurnHandlers::default()).await.unwrap();
    assert_eq!(r.turns_of(&s.id).len(), 2);
    assert!(!r.turns_of(&s.id)[1].0.contains("bank-reconcile"));
    m.detach(&s.id).await;
    m.send(&s.id, "Once more.", TurnHandlers::default())
        .await
        .unwrap();
    let (prefix, _) = r.turns_of(&s.id).last().unwrap().clone();
    assert!(
        prefix.contains("bank-reconcile@1 [verified]: Reconcile bank statements"),
        "{prefix}"
    );
    let after = r.session(&s.id).prefix_version_id.unwrap();
    assert_ne!(after, before);
    let version = r.sc.repos.routing.get_prefix_version(&after).unwrap().unwrap();
    let old = r.sc.repos.routing.get_prefix_version(&before).unwrap().unwrap();
    assert_ne!(version.profile_hash, old.profile_hash);
    assert_eq!(version.instructions_hash, old.instructions_hash);
}
