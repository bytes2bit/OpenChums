//! Conversation routing over the real store, the session manager and the fake engine (SPEC §7.3,
//! ADR-0028, INV-07, INV-15).
use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_services::*;
use openchums_testkit::*;
use serde_json::json;
use std::{sync::Arc, time::Duration};

struct Host;
impl SessionHost for Host {
    fn open(&self, session: &Session) -> PortResult<SessionEnvironment> {
        Ok(SessionEnvironment {
            gateway: serde_json::from_value(json!({"url": format!("http://127.0.0.1:9/mcp/{}", session.id),
                "token": "test-token-not-real-0003"}))
            .unwrap(),
            workspace_dir: NonEmpty::new(format!("/tmp/ws/{}", session.id)).unwrap(),
            tools: vec![],
        })
    }
    fn close(&self, _: &SessionId) {}
}

struct Rig {
    sc: Scenario,
    chum: Chum,
    engine: FakeEngine,
    manager: Option<Arc<SessionManager>>,
    conv: Arc<Conversations>,
    client: ClientId,
}

impl Rig {
    fn new(with_engine: bool) -> Self {
        let sc = start_scenario(ScenarioOptions::default()).unwrap();
        let chum = sc.add_chum().unwrap();
        // Each reply quotes the last line of what the session was sent; "slowly" takes a while.
        let engine = FakeEngine::new(FakeEngineOptions {
            script: Arc::new(|input, _| {
                let last = input.text.lines().last().unwrap_or("");
                let mut steps = vec![];
                if last.contains("slowly") {
                    steps.push(FakeStep::Wait(150));
                }
                steps.push(FakeStep::Say(format!("Re: {last}")));
                steps
            }),
            ..Default::default()
        });
        let manager = with_engine.then(|| {
            SessionManager::new(SessionManagerDeps {
                tx: Arc::new(sc.db.clone()),
                sessions: sc.repos.sessions.clone(),
                tasks: sc.repos.tasks.clone(),
                chums: sc.repos.chums.clone(),
                responsibilities: sc.repos.responsibilities.clone(),
                messages: sc.repos.messages.clone(),
                skills: sc.repos.skills.clone(),
                memories: sc.repos.memories.clone(),
                engine: Arc::new(engine.clone()),
                host: Arc::new(Host),
                ids: sc.ids.clone(),
                clock: sc.clock.clone(),
                routing: RoutingConfig::default(),
                routes: sc.repos.routing.clone(),
                limits: DEFAULT_CONTINUATION_LIMITS,
                budgets: DEFAULT_CONTEXT_BUDGETS,
                installation_id: "inst-test".into(),
                workers: None,
            })
        });
        let conv = Conversations::new(ConversationDeps {
            tx: Arc::new(sc.db.clone()),
            chums: sc.repos.chums.clone(),
            briefing_chums: Default::default(),
            tasks: sc.repos.tasks.clone(),
            sessions: sc.repos.sessions.clone(),
            messages: sc.repos.messages.clone(),
            memories: sc.repos.memories.clone(),
            usage: sc.repos.usage.clone(),
            audit: sc.repos.audit.clone(),
            manager: manager.clone(),
            ids: sc.ids.clone(),
            clock: sc.clock.clone(),
            spawn: Arc::new(|f| {
                tokio::spawn(f);
            }),
            wake: Arc::new(|| {}),
            turn_messages: TurnMessages::new(),
        });
        let client = ClientId::new("client_000001").unwrap();
        Self {
            sc,
            chum,
            engine,
            manager,
            conv,
            client,
        }
    }

    async fn send(&self, text: &str) -> ConversationSent {
        let p: ConversationSendParams =
            serde_json::from_value(json!({"chumId": self.chum.id, "text": text})).unwrap();
        self.conv.send(&self.client, &p).await.unwrap()
    }

    fn session(&self, id: &SessionId) -> Session {
        self.sc.repos.sessions.get(id).unwrap().unwrap()
    }

    fn messages(&self, id: &SessionId) -> Vec<(MessageRole, String)> {
        self.sc
            .repos
            .messages
            .list_by_session(id)
            .unwrap()
            .iter()
            .map(|m| (m.role, message_text(m)))
            .collect()
    }

    /// Wait until the session's last message is a reply.
    async fn replied(&self, id: &SessionId) -> String {
        for _ in 0..1000 {
            if let Some((role, text)) = self.messages(id).last()
                && *role != MessageRole::User
            {
                return text.clone();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no reply in {id}: {:#?}", self.messages(id));
    }

    fn foreground(&self) -> Option<SessionId> {
        self.sc.repos.sessions.get_foreground(&self.chum.id).unwrap()
    }

    /// A learning session in the foreground, as S-110's explicit entry will create it.
    async fn learning(&self) -> SessionId {
        let s = self
            .manager
            .as_ref()
            .unwrap()
            .create(NewSession {
                chum_id: self.chum.id.clone(),
                kind: SessionKind::Learning,
                task_id: None,
            })
            .await
            .unwrap();
        self.sc
            .repos
            .sessions
            .set_foreground(&self.chum.id, Some(&s.id))
            .unwrap();
        s.id
    }

    fn calls_in(&self, id: &SessionId) -> Vec<String> {
        self.engine
            .calls()
            .into_iter()
            .filter(|c| &c.session_id == id)
            .map(|c| c.text)
            .collect()
    }
}

/// PLAN S-072 "Done when": a topic change during learning parks the session; resuming restores it.
#[tokio::test]
async fn a_topic_change_during_learning_parks_the_session_and_resuming_restores_it() {
    let r = Rig::new(true);
    let lesson = r.learning().await;

    let taught = r
        .send("Let me teach you the quantity report: column C holds the quantities.")
        .await;
    assert_eq!(taught.route, ConversationRoute::Session);
    assert_eq!(taught.session_id, lesson);
    assert_eq!(
        r.replied(&lesson).await,
        "Re: Let me teach you the quantity report: column C holds the quantities."
    );

    // A change of subject parks the lesson and goes to a conversation session.
    let aside = r.send("By the way, will it rain on Saturday?").await;
    assert_eq!(aside.route, ConversationRoute::Parked);
    assert_eq!(aside.parked_session_id.as_ref(), Some(&lesson));
    let conv = aside.session_id.clone();
    assert_ne!(conv, lesson);
    assert_eq!(r.session(&conv).kind, SessionKind::Conversation);
    assert_eq!(r.session(&lesson).state, SessionState::Parked);
    assert_eq!(r.foreground(), Some(conv.clone()));
    assert_eq!(
        r.replied(&conv).await,
        "Re: By the way, will it rain on Saturday?"
    );
    assert!(
        r.engine.closed_sessions().contains(&lesson),
        "a parked session's engine session stops"
    );
    // It appears in activity, parked and titled by its first message, and is not the headline.
    let status = r.conv.status(&r.chum).unwrap();
    let parked: Vec<_> = status.activities.iter().filter(|a| a.parked).collect();
    assert_eq!(parked.len(), 1);
    assert_eq!(parked[0].session_id.as_ref(), Some(&lesson));
    assert!(
        parked[0]
            .title
            .starts_with("Let me teach you the quantity report")
    );
    assert_eq!(status.headline, ActivityKind::Available);
    // Further messages stay with the conversation.
    let more = r.send("And on Sunday?").await;
    assert_eq!(more.session_id, conv);
    r.replied(&conv).await;

    // Naming the lesson resumes the same session, with everything it had.
    let back = r.send("Let's continue the quantity report lesson").await;
    assert_eq!(back.route, ConversationRoute::Resumed);
    assert_eq!(back.session_id, lesson);
    assert_eq!(r.session(&lesson).state, SessionState::Active);
    assert_eq!(r.foreground(), Some(lesson.clone()));
    assert_eq!(
        r.replied(&lesson).await,
        "Re: Let's continue the quantity report lesson"
    );
    let texts: Vec<String> = r.messages(&lesson).into_iter().map(|m| m.1).collect();
    assert_eq!(
        texts,
        [
            "Let me teach you the quantity report: column C holds the quantities.",
            "Re: Let me teach you the quantity report: column C holds the quantities.",
            "Let's continue the quantity report lesson",
            "Re: Let's continue the quantity report lesson",
        ]
    );
    // The lesson's engine session was rebuilt from the store: its first turn after resuming starts from
    // the start-up context again.
    let calls = r.calls_in(&lesson);
    assert_eq!(calls.len(), 2);
    assert!(
        calls[1].ends_with("\n\nLet's continue the quantity report lesson"),
        "{}",
        calls[1]
    );
    assert_eq!(r.session(&conv).state, SessionState::Active);
}

#[tokio::test]
async fn inv_15_status_questions_are_answered_from_the_store_without_a_model_call() {
    let r = Rig::new(true);
    let t: Task = serde_json::from_value(json!({"id": "task_000777", "chumId": r.chum.id,
        "idempotencyKey": "k-777", "title": "Morning briefing", "state": "running", "leases": [],
        "budget": {}, "routePolicy": {}, "createdAt": 1, "updatedAt": 1}))
    .unwrap();
    r.sc.repos.tasks.insert_if_new(&t).unwrap();
    let sent = r.send("Hey, what are you working on right now?").await;
    assert_eq!(sent.route, ConversationRoute::Answered);
    let reply = sent.reply.unwrap();
    assert_eq!(reply.role, MessageRole::Chum);
    assert!(
        message_text(&reply).contains("Working on: \u{201c}Morning briefing\u{201d}"),
        "{reply:?}"
    );
    assert_eq!(r.foreground(), Some(sent.session_id.clone()));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(r.engine.calls().is_empty(), "no inference for a status question");
    // Both are part of the conversation history.
    let h = r
        .conv
        .history(&serde_json::from_value(json!({"chumId": r.chum.id})).unwrap())
        .unwrap();
    assert_eq!(h.messages.len(), 2);
    assert_eq!(h.foreground_session_id, Some(sent.session_id));
}

#[tokio::test]
async fn lesson_requests_park_or_ask_which_lesson_without_guessing() {
    let r = Rig::new(true);
    let first = r.learning().await;
    r.send("Learn the quantity report").await;
    r.replied(&first).await;
    let stop = r.send("Let's stop the lesson for now").await;
    assert_eq!(stop.route, ConversationRoute::Answered);
    assert_eq!(stop.parked_session_id.as_ref(), Some(&first));
    assert!(message_text(&stop.reply.unwrap()).contains("Learn the quantity report"));
    let second = r.learning().await;
    r.send("Learn the SAP invoice export").await;
    r.replied(&second).await;
    // Resuming the first while the second is in the foreground parks the second.
    let back = r.send("back to the quantity lesson").await;
    assert_eq!(back.route, ConversationRoute::Resumed);
    assert_eq!(back.session_id, first);
    assert_eq!(back.parked_session_id.as_ref(), Some(&second));
    r.replied(&first).await;
    let calls_before = r.engine.calls().len();
    // A topic that names no parked lesson is answered with the choices, from the store.
    let unknown = r.send("Let's continue the cooking lesson").await;
    assert_eq!(unknown.route, ConversationRoute::Answered);
    assert!(message_text(&unknown.reply.unwrap()).contains("Learn the SAP invoice export"));
    assert_eq!(r.session(&first).state, SessionState::Active);
    assert_eq!(r.engine.calls().len(), calls_before);
    // conversation.resume names the session directly.
    let resumed = r
        .conv
        .resume(
            &r.client,
            &serde_json::from_value(json!({"chumId": r.chum.id, "sessionId": second})).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resumed.session.id, second);
    assert_eq!(resumed.parked_session_id, Some(first.clone()));
    assert_eq!(r.foreground(), Some(second));
    let err = r
        .conv
        .resume(
            &r.client,
            &serde_json::from_value(json!({"chumId": r.chum.id, "sessionId": resumed.session.id})).unwrap(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::FailedPrecondition);
}

#[tokio::test]
async fn without_an_engine_messages_are_kept_and_wait_with_a_plain_reason() {
    let r = Rig::new(false);
    let sent = r.send("Please prepare the report.").await;
    assert_eq!(sent.route, ConversationRoute::Session);
    assert_eq!(sent.blocked.unwrap().reason, BlockedReason::ModelUnavailable);
    assert_eq!(sent.message.client_id.as_ref(), Some(&r.client));
    assert_eq!(
        r.messages(&sent.session_id),
        [(MessageRole::User, "Please prepare the report.".to_owned())]
    );
    // A status question still gets its answer.
    let status = r.send("status?").await;
    assert_eq!(status.route, ConversationRoute::Answered);
    assert!(status.blocked.is_none());
}

#[tokio::test]
async fn a_message_sent_during_a_turn_is_answered_by_the_next_turn() {
    let r = Rig::new(true);
    let first = r.send("Think about it slowly").await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    let second = r.send("Also check March").await;
    assert_eq!(first.session_id, second.session_id);
    let s = first.session_id;
    for _ in 0..1000 {
        if r.messages(&s).len() == 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let texts: Vec<String> = r.messages(&s).into_iter().map(|m| m.1).collect();
    assert_eq!(
        texts,
        [
            "Think about it slowly",
            "Also check March",
            "Re: Think about it slowly",
            "Re: Also check March",
        ]
    );
    // One turn at a time, each with only what it had not seen.
    let calls = r.calls_in(&s);
    assert_eq!(calls.len(), 2);
    assert!(calls[0].ends_with("Think about it slowly"));
    assert_eq!(calls[1], "Also check March");
}
