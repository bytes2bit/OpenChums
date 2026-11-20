//! The coordinator over the real store, the session manager and the fake engine (SPEC §6, §15.2,
//! INV-09, ADR-0024).
use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_services::*;
use openchums_testkit::*;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Default)]
struct Host;
impl SessionHost for Host {
    fn open(&self, session: &Session) -> PortResult<SessionEnvironment> {
        Ok(SessionEnvironment {
            gateway: serde_json::from_value(json!({"url": format!("http://127.0.0.1:9/mcp/{}", session.id),
                "token": "test-token-not-real-0002"}))
            .unwrap(),
            workspace_dir: NonEmpty::new(format!("/tmp/ws/{}", session.id)).unwrap(),
            tools: vec![],
        })
    }
    fn close(&self, _: &SessionId) {}
}

/// Decides each turn's steps from the turn's session and the store.
type Behaviour = Arc<dyn Fn(&FakeTurnContext) -> Vec<FakeStep> + Send + Sync>;

struct Rig {
    sc: Scenario,
    chum: Chum,
    engine: FakeEngine,
    events: Arc<Mutex<Vec<CoordinatorEvent>>>,
    behaviour: Arc<Mutex<Behaviour>>,
    runtime_paused: Arc<std::sync::atomic::AtomicBool>,
}

impl Rig {
    fn new() -> Self {
        let sc = start_scenario(ScenarioOptions::default()).unwrap();
        let chum = sc.add_chum().unwrap();
        let behaviour: Arc<Mutex<Behaviour>> = Arc::new(Mutex::new(Arc::new(|_| {
            vec![
                FakeStep::Wait(20),
                FakeStep::Say("Done: 5 of 5 statements matched.".into()),
            ]
        })));
        let b2 = behaviour.clone();
        let engine = FakeEngine::new(FakeEngineOptions {
            script: Arc::new(move |_, ctx| (b2.lock().unwrap().clone())(ctx)),
            ..Default::default()
        });
        Self {
            sc,
            chum,
            engine,
            events: Arc::default(),
            runtime_paused: Arc::default(),
            behaviour,
        }
    }
    fn behave(&self, f: impl Fn(&FakeTurnContext) -> Vec<FakeStep> + Send + Sync + 'static) {
        *self.behaviour.lock().unwrap() = Arc::new(f);
    }
    fn coordinator(&self, limits: CoordinatorLimits, with_engine: bool) -> Arc<Coordinator> {
        let manager = SessionManager::new(SessionManagerDeps {
            tx: Arc::new(self.sc.db.clone()),
            sessions: self.sc.repos.sessions.clone(),
            tasks: self.sc.repos.tasks.clone(),
            chums: self.sc.repos.chums.clone(),
            responsibilities: self.sc.repos.responsibilities.clone(),
            messages: self.sc.repos.messages.clone(),
            skills: self.sc.repos.skills.clone(),
            memories: self.sc.repos.memories.clone(),
            engine: Arc::new(self.engine.clone()),
            host: Arc::new(Host),
            ids: self.sc.ids.clone(),
            clock: self.sc.clock.clone(),
            routing: RoutingConfig::default(),
            routes: self.sc.repos.routing.clone(),
            limits: DEFAULT_CONTINUATION_LIMITS,
            budgets: DEFAULT_CONTEXT_BUDGETS,
            installation_id: "inst-test".into(),
            workers: None,
        });
        let events = self.events.clone();
        Coordinator::new(CoordinatorDeps {
            triggers: self.sc.repos.triggers.clone(),
            skills: self.sc.repos.skills.clone(),
            alerts: self.sc.repos.alerts.clone(),
            tx: Arc::new(self.sc.db.clone()),
            tasks: self.sc.repos.tasks.clone(),
            chums: self.sc.repos.chums.clone(),
            sessions: self.sc.repos.sessions.clone(),
            leases: self.sc.repos.leases.clone(),
            usage: self.sc.repos.usage.clone(),
            actions: self.sc.repos.actions.clone(),
            messages: self.sc.repos.messages.clone(),
            artifacts: self.sc.repos.artifacts.clone(),
            audit: self.sc.repos.audit.clone(),
            ids: self.sc.ids.clone(),
            manager: with_engine.then_some(manager),
            clock: self.sc.clock.clone(),
            timers: self.sc.clock.clone(),
            spawn: Arc::new(|f| {
                tokio::spawn(f);
            }),
            limits,
            observer: Some(Arc::new(move |e| events.lock().unwrap().push(e.clone()))),
            task_preflight: None,
            runtime_paused: Some({
                let p = self.runtime_paused.clone();
                Arc::new(move || p.load(std::sync::atomic::Ordering::SeqCst))
            }),
        })
    }
    fn task_for(&self, chum: &ChumId, title: &str, over: Value) -> Task {
        let id = self.sc.ids.next::<TaskId>().unwrap();
        let mut v = json!({"id": id, "chumId": chum, "idempotencyKey": format!("k-{id}"),
            "title": title, "state": "queued", "leases": [], "budget": {}, "routePolicy": {},
            "createdAt": self.sc.clock.now(), "updatedAt": self.sc.clock.now()});
        v.as_object_mut()
            .unwrap()
            .extend(over.as_object().unwrap().clone());
        let t: Task = serde_json::from_value(v).unwrap();
        self.sc.repos.tasks.insert_if_new(&t).unwrap();
        t
    }
    fn task(&self, title: &str, over: Value) -> Task {
        self.task_for(&self.chum.id.clone(), title, over)
    }
    fn get(&self, t: &Task) -> Task {
        self.sc.repos.tasks.get(&t.id).unwrap().unwrap()
    }
    async fn until(&self, what: &str, cond: impl Fn() -> bool) {
        for _ in 0..1000 {
            if cond() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!(
            "timed out waiting for {what}; events: {:#?}",
            self.events.lock().unwrap()
        );
    }
    fn events(&self) -> Vec<CoordinatorEvent> {
        self.events.lock().unwrap().clone()
    }
}

fn limits(max_running: usize, per_chum: usize) -> CoordinatorLimits {
    CoordinatorLimits {
        max_running,
        max_running_per_chum: per_chum,
        lease_ttl_ms: 30_000,
    }
}

#[tokio::test]
async fn inv_09_two_tasks_contending_for_a_lease_run_in_sequence() {
    let r = Rig::new();
    let report = json!({"input": {"leases": ["report:march"]}});
    let a = r.task("Monthly export", report.clone());
    let b = r.task("Reconcile March", report);
    let c = r.coordinator(limits(4, 4), true);
    assert_eq!(c.start().unwrap(), std::slice::from_ref(&a.id));

    // A holds the lease; B waits and says plainly why.
    let held = r.sc.repos.leases.list().unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].holder_task_id, a.id);
    assert_eq!(r.get(&a).leases, [LeaseName::new("report:march").unwrap()]);
    let waiting = r.get(&b);
    assert_eq!(waiting.state, TaskState::Blocked);
    let blocked = waiting.blocked.unwrap();
    assert_eq!(blocked.reason, BlockedReason::LeaseHeld);
    assert!(
        blocked.message.as_str().contains("Monthly export"),
        "{}",
        blocked.message
    );

    // When A finishes it releases the lease and B runs.
    r.until("both tasks to finish", || {
        r.get(&a).state == TaskState::Succeeded && r.get(&b).state == TaskState::Succeeded
    })
    .await;
    let order: Vec<String> = r
        .events()
        .iter()
        .map(|e| match e {
            CoordinatorEvent::Recovered { task } => format!("recover {task}"),
            CoordinatorEvent::Started { task, .. } => format!("start {task}"),
            CoordinatorEvent::Finished { task, .. } => format!("finish {task}"),
            CoordinatorEvent::Waiting { task, .. } => format!("wait {task}"),
            CoordinatorEvent::Error { task, error } => format!("error {task} {}", error.message()),
        })
        .collect();
    assert_eq!(
        order,
        [
            format!("wait {}", b.id),
            format!("start {}", a.id),
            format!("finish {}", a.id),
            format!("start {}", b.id),
            format!("finish {}", b.id),
        ]
    );
    assert!(r.sc.repos.leases.list().unwrap().is_empty());
    let done = r.get(&b);
    assert_eq!(done.outcome.unwrap().summary, "Done: 5 of 5 statements matched.");
    assert!(done.leases.is_empty() && done.owner_session_id.is_none());
    // Each task ran in its own session, closed when the task ended.
    for t in [&a, &b] {
        let sessions = r.sc.repos.sessions.list_by_task(&t.id).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].state, SessionState::Closed);
    }
    c.stop();
}

#[tokio::test]
async fn the_concurrency_limits_hold() {
    let r = Rig::new();
    let other = r.sc.add_chum().unwrap();
    let mine: Vec<Task> = (0..3).map(|i| r.task(&format!("Mine {i}"), json!({}))).collect();
    let theirs = r.task_for(&other.id, "Theirs", json!({}));
    // One per Chum: the first pass starts one task of each Chum.
    let c = r.coordinator(limits(4, 1), true);
    let started = c.start().unwrap();
    assert_eq!(started, [mine[0].id.clone(), theirs.id.clone()]);
    r.until("all tasks to finish", || {
        mine.iter()
            .chain([&theirs])
            .all(|t| r.get(t).state == TaskState::Succeeded)
    })
    .await;
    // Never more than one of this Chum's tasks at once.
    let mut running = 0;
    for e in r.events() {
        match e {
            CoordinatorEvent::Started { task, .. } if task != theirs.id => {
                running += 1;
                assert!(running <= 1, "two tasks of one Chum ran at once");
            }
            CoordinatorEvent::Finished { task, .. } if task != theirs.id => running -= 1,
            _ => {}
        }
    }
    c.stop();

    // A global limit of one runs everything one at a time.
    let r = Rig::new();
    let tasks: Vec<Task> = (0..3).map(|i| r.task(&format!("Task {i}"), json!({}))).collect();
    let c = r.coordinator(limits(1, 4), true);
    assert_eq!(c.start().unwrap().len(), 1);
    r.until("all tasks to finish", || {
        tasks.iter().all(|t| r.get(t).state == TaskState::Succeeded)
    })
    .await;
    c.stop();
}

#[tokio::test]
async fn paused_chums_and_open_batch_windows_keep_tasks_queued() {
    let r = Rig::new();
    let paused =
        r.sc.add_chum_with(json!({"paused": true}).as_object().unwrap().clone())
            .unwrap();
    let held = r.task_for(&paused.id, "Paused work", json!({}));
    let later = r.sc.clock.now().get() + 60_000;
    let batched = r.task(
        "Inbox batch",
        json!({"input": {"triggerId": "trg_000001", "untrusted": true, "events": [], "notBefore": later}}),
    );
    let c = r.coordinator(limits(4, 4), true);
    assert!(c.start().unwrap().is_empty());
    assert_eq!(r.get(&held).state, TaskState::Queued);
    assert_eq!(r.get(&batched).state, TaskState::Queued);
    // The window closes; the next rescan starts the batch. The paused Chum's task still waits.
    r.sc.clock.advance(60_000).await;
    r.until("the batch to run", || {
        r.get(&batched).state == TaskState::Succeeded
    })
    .await;
    assert_eq!(r.get(&held).state, TaskState::Queued);
    // A task of untrusted input runs in a tainted session (ADR-0016).
    assert!(r.sc.repos.sessions.list_by_task(&batched.id).unwrap()[0].tainted);
    c.stop();
}

#[tokio::test]
async fn a_paused_runtime_starts_no_task_until_it_resumes() {
    let r = Rig::new();
    r.runtime_paused.store(true, std::sync::atomic::Ordering::SeqCst);
    let queued = r.task("Morning report", json!({}));
    let c = r.coordinator(limits(4, 4), true);
    assert!(c.start().unwrap().is_empty());
    r.sc.clock.advance(60_000).await;
    assert_eq!(r.get(&queued).state, TaskState::Queued);
    assert!(r.engine.calls().is_empty(), "no inference while paused");
    r.runtime_paused.store(false, std::sync::atomic::Ordering::SeqCst);
    c.tick().unwrap();
    r.until("the task to run", || r.get(&queued).state == TaskState::Succeeded)
        .await;
    c.stop();
}

#[tokio::test]
async fn without_an_engine_tasks_wait_with_a_plain_reason() {
    let r = Rig::new();
    let t = r.task("Monthly export", json!({}));
    // Left running by a process that had an engine.
    let orphan = r.task("Payroll export", json!({"state": "running"}));
    let c = r.coordinator(limits(4, 4), false);
    c.start().unwrap();
    let waiting = r.get(&t);
    assert_eq!(waiting.state, TaskState::Blocked);
    assert_eq!(waiting.blocked, Some(no_engine_block()));
    assert_eq!(r.get(&orphan).blocked, Some(no_engine_block()));
    // Later passes leave them as they are.
    r.sc.clock.advance(60_000).await;
    assert_eq!(r.get(&t).updated_at, waiting.updated_at);
    assert_eq!(r.events().len(), 2, "{:?}", r.events());
    c.stop();
}

#[tokio::test]
async fn a_spent_budget_or_bad_lease_list_blocks_before_any_session() {
    let r = Rig::new();
    let spent = r.task("Long job", json!({"budget": {"wallClockMs": 1000}}));
    let bad = r.task("Bad leases", json!({"input": {"leases": ["NOT A NAME!"]}}));
    r.sc.clock.advance(5_000).await;
    let c = r.coordinator(limits(4, 4), true);
    assert!(c.start().unwrap().is_empty());
    assert_eq!(
        r.get(&spent).blocked.unwrap().reason,
        BlockedReason::BudgetExhausted
    );
    assert_eq!(r.get(&bad).blocked.unwrap().reason, BlockedReason::MissingInput);
    assert!(r.engine.calls().is_empty());
    c.stop();
}

#[tokio::test]
async fn turn_outcomes_map_to_task_states_and_usage_is_recorded() {
    let r = Rig::new();
    let limited = r.task("Limited", json!({"input": {"leases": ["report:limited"]}}));
    let broken = r.task("Broken", json!({}));
    let asks = r.task("Asks", json!({"input": {"leases": ["file:/tmp/report.xlsx"]}}));
    let tasks = r.sc.repos.tasks.clone();
    let (l, b, a) = (limited.id.clone(), broken.id.clone(), asks.id.clone());
    r.behave(move |ctx| {
        let mine = tasks.list_by_state(&[TaskState::Running], None).unwrap();
        let task = mine
            .iter()
            .find(|t| t.owner_session_id.as_ref() == Some(&ctx.spec.session_id))
            .unwrap();
        let usage: RawUsage =
            serde_json::from_value(json!({"inputTokens": 1200, "outputTokens": 30})).unwrap();
        if task.id == l {
            vec![FakeStep::Fail(
                serde_json::from_value(json!({"kind": "usage_limit"})).unwrap(),
            )]
        } else if task.id == b {
            vec![FakeStep::Fail(
                serde_json::from_value(json!({"kind": "engine_error", "message": "stream reset"})).unwrap(),
            )]
        } else {
            assert_eq!(task.id, a);
            // The session asks the user a question through its runtime tool.
            let mut next = task.clone();
            next.state = TaskState::WaitingInput;
            tasks.update(&next).unwrap();
            vec![
                FakeStep::Usage(usage),
                FakeStep::Say("Which sheet should I use?".into()),
            ]
        }
    });
    let c = r.coordinator(limits(4, 4), true);
    c.start().unwrap();
    r.until("all turns to finish", || {
        r.events()
            .iter()
            .filter(|e| matches!(e, CoordinatorEvent::Finished { .. }))
            .count()
            == 3
    })
    .await;
    let limited = r.get(&limited);
    assert_eq!(
        limited.blocked.clone().unwrap().reason,
        BlockedReason::SubscriptionLimited
    );
    assert!(limited.leases.is_empty(), "a blocked task holds no leases");
    let broken = r.get(&broken);
    assert_eq!(broken.state, TaskState::Failed);
    assert!(broken.outcome.unwrap().summary.contains("stream reset"));
    // The session moved its task itself: the coordinator keeps that state and the session, and frees the
    // lease while the task waits.
    let asks = r.get(&asks);
    assert_eq!(asks.state, TaskState::WaitingInput);
    assert!(asks.owner_session_id.is_some());
    assert!(asks.leases.is_empty());
    assert!(r.sc.repos.leases.list().unwrap().is_empty());
    let usage =
        r.sc.repos
            .usage
            .list(&UsageRepositoryFilter {
                chum_id: None,
                task_id: Some(asks.id.clone()),
                since: None,
            })
            .unwrap();
    assert_eq!(usage.len(), 1);
    assert_eq!(usage[0].category, UsageCategory::Execution);
    assert_eq!(
        usage[0].output_tokens,
        Metric::Provider {
            value: NonNegInt::new(30).unwrap()
        }
    );
    c.stop();
}

#[tokio::test]
async fn a_running_task_keeps_its_leases_alive() {
    let r = Rig::new();
    r.behave(|_| vec![FakeStep::Wait(300), FakeStep::Say("Exported.".into())]);
    let t = r.task("Monthly export", json!({"input": {"leases": ["sap:main"]}}));
    let c = r.coordinator(limits(4, 4), true);
    c.start().unwrap();
    // Longer than the 30 s lease, in heartbeat-sized steps.
    for _ in 0..5 {
        r.sc.clock.advance(10_000).await;
        c.tick().unwrap();
    }
    let held = r.sc.repos.leases.list().unwrap();
    assert_eq!(held.len(), 1, "the lease expired while its task ran");
    assert!(held[0].expires_at > r.sc.clock.now());
    r.until("the export to finish", || r.get(&t).state == TaskState::Succeeded)
        .await;
    assert!(r.sc.repos.leases.list().unwrap().is_empty());
    c.stop();
}

#[tokio::test]
async fn a_task_left_running_by_a_lost_run_continues_in_its_own_session() {
    let r = Rig::new();
    // The first process's turn never ends.
    r.behave(|_| vec![FakeStep::Wait(60_000)]);
    let t = r.task("Monthly export", json!({"input": {"leases": ["sap:main"]}}));
    let first = r.coordinator(limits(4, 4), true);
    first.start().unwrap();
    r.until("the task to run in a session", || {
        r.get(&t).owner_session_id.is_some()
    })
    .await;
    let session = r.get(&t).owner_session_id.unwrap();
    first.stop();

    // A new process: a fresh coordinator and session manager over the same store.
    r.behave(|_| vec![FakeStep::Say("Exported after the restart.".into())]);
    // The dead run also held a lease the task no longer lists; recovery lets it go.
    let stale = LeaseName::new("report:old").unwrap();
    r.sc.repos
        .leases
        .acquire(std::slice::from_ref(&stale), &t.id, r.sc.clock.now(), 60_000)
        .unwrap();
    let second = r.coordinator(limits(4, 4), true);
    assert_eq!(second.start().unwrap(), std::slice::from_ref(&t.id));
    let held: Vec<String> =
        r.sc.repos
            .leases
            .list()
            .unwrap()
            .iter()
            .map(|l| l.name.to_string())
            .collect();
    assert_eq!(held, ["sap:main"]);
    r.until("the recovered task to finish", || {
        r.get(&t).state == TaskState::Succeeded
    })
    .await;
    let done = r.get(&t);
    assert_eq!(done.outcome.unwrap().summary, "Exported after the restart.");
    // Same task, same session, continued rather than started over.
    let sessions = r.sc.repos.sessions.list_by_task(&t.id).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, session);
    let calls = r.engine.calls();
    assert!(calls.last().unwrap().text.ends_with(TASK_CONTINUE_PROMPT));
    assert!(
        r.events()
            .contains(&CoordinatorEvent::Recovered { task: t.id.clone() })
    );
    assert!(r.sc.repos.leases.list().unwrap().is_empty());
    second.stop();
}

#[tokio::test]
async fn a_recovered_task_whose_lease_was_taken_waits_for_it() {
    let r = Rig::new();
    let holder = r.task("Payroll export", json!({"state": "waiting_input"}));
    let sap = LeaseName::new("sap:main").unwrap();
    r.sc.repos
        .leases
        .acquire(std::slice::from_ref(&sap), &holder.id, r.sc.clock.now(), 60_000)
        .unwrap();
    // Left running by a dead process, holding a lease that has since gone to another task.
    let orphan = r.task(
        "Monthly export",
        json!({"state": "running", "leases": ["sap:main"], "input": {"leases": ["sap:main"]}}),
    );
    let c = r.coordinator(limits(4, 4), true);
    assert!(c.start().unwrap().is_empty());
    let waiting = r.get(&orphan);
    assert_eq!(waiting.state, TaskState::Blocked);
    let blocked = waiting.blocked.unwrap();
    assert_eq!(blocked.reason, BlockedReason::LeaseHeld);
    assert!(blocked.message.as_str().contains("Payroll export"));
    assert!(waiting.leases.is_empty());
    assert!(r.engine.calls().is_empty());
    c.stop();
}

/// The user's answer reaches a task that asked a question (§6.1 `waiting_input`), once.
#[tokio::test]
async fn a_task_waiting_for_input_continues_with_the_users_answer() {
    let r = Rig::new();
    let t = r.task("Reconcile statements", json!({}));
    let tasks = r.sc.repos.tasks.clone();
    let turns = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n = turns.clone();
    let id = t.id.clone();
    r.behave(move |_| {
        let turn = n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let ask = |say: &str| {
            let mut next = tasks.get(&id).unwrap().unwrap();
            next.state = TaskState::WaitingInput;
            tasks.update(&next).unwrap();
            if say.is_empty() {
                vec![]
            } else {
                vec![FakeStep::Say(say.into())]
            }
        };
        match turn {
            0 => ask("Which sheet should I use?"),
            // Asks again without saying anything.
            1 => ask(""),
            _ => vec![FakeStep::Say("Matched with the second sheet.".into())],
        }
    });
    let c = r.coordinator(limits(4, 4), true);
    c.start().unwrap();
    let finished = |n: usize| {
        r.events()
            .iter()
            .filter(|e| matches!(e, CoordinatorEvent::Finished { .. }))
            .count()
            == n
    };
    r.until("the question", || finished(1)).await;
    let session = r.get(&t).owner_session_id.unwrap();
    let texts = |role: MessageRole| -> Vec<String> {
        r.sc.repos
            .messages
            .list_by_session(&session)
            .unwrap()
            .iter()
            .filter(|m| m.role == role)
            .map(message_text)
            .collect()
    };
    assert_eq!(texts(MessageRole::Chum), ["Which sheet should I use?"]);

    // The user answers, as conversation.send does: a message in the task's session, and the task runs.
    let answer = |text: &str| {
        let m: Message = serde_json::from_value(json!({"id": r.sc.ids.next::<MessageId>().unwrap(),
            "chumId": r.chum.id, "seq": 1, "sessionId": session, "role": "user",
            "content": {"text": text}, "createdAt": r.sc.clock.now()}))
        .unwrap();
        r.sc.repos.messages.append(&m).unwrap();
        let task = r.get(&t);
        let next = transition_task(
            &task,
            TaskState::Running,
            TransitionOptions {
                at: r.sc.clock.now(),
                blocked: None,
            },
        )
        .unwrap()
        .task;
        r.sc.repos.tasks.update(&next).unwrap();
        c.tick().unwrap();
    };
    answer("The second sheet.");
    r.until("the second question", || finished(2)).await;
    assert_eq!(r.get(&t).state, TaskState::WaitingInput);
    let second = r.engine.calls().last().unwrap().text.clone();
    assert!(second.starts_with(TASK_CONTINUE_PROMPT), "{second}");
    assert!(second.ends_with("The second sheet."), "{second}");
    // A silent turn still marks the answer as delivered.
    assert_eq!(texts(MessageRole::System), [ANSWER_DELIVERED_NOTE]);

    answer("Use the totals row.");
    r.until("the task to finish", || r.get(&t).state == TaskState::Succeeded)
        .await;
    let third = r.engine.calls().last().unwrap().text.clone();
    assert!(third.ends_with("Use the totals row."), "{third}");
    assert!(
        !third.contains("The second sheet."),
        "an answer is delivered once: {third}"
    );
    assert_eq!(
        texts(MessageRole::Chum),
        ["Which sheet should I use?", "Matched with the second sheet."]
    );
    assert_eq!(r.sc.repos.sessions.list_by_task(&t.id).unwrap().len(), 1);
    c.stop();
}

/// A turn that leaves an action waiting for approval leaves its task waiting for it (§6.1, §10.4); the
/// resumed turn is told what became of the action.
#[tokio::test]
async fn a_task_with_an_action_awaiting_approval_waits_and_resumes_with_the_decision() {
    let r = Rig::new();
    let t = r.task("Send the report", json!({}));
    let actions = r.sc.repos.actions.clone();
    let clock = r.sc.clock.clone();
    let turns = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n = turns.clone();
    let id = t.id.clone();
    r.behave(move |ctx| {
        if n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            // What the gateway records for an `ask` action.
            let a: Action = serde_json::from_value(json!({"id": "act_000100", "chumId": "chum_000001",
                "taskId": id, "sessionId": ctx.spec.session_id, "tool": "files.create",
                "effectClass": "external.reversible", "destination": "/home/u/report.xlsx",
                "payloadHash": "b".repeat(64), "idempotencyKey": "openchums-act_000100",
                "state": "awaiting_approval", "tainted": false, "createdAt": clock.now(),
                "updatedAt": clock.now()}))
            .unwrap();
            actions.insert(&a).unwrap();
            vec![FakeStep::Say("I asked to save the report.".into())]
        } else {
            vec![FakeStep::Say("Saved.".into())]
        }
    });
    assert_eq!(r.chum.id.as_str(), "chum_000001");
    let c = r.coordinator(limits(4, 4), true);
    c.start().unwrap();
    r.until("the task to wait for approval", || {
        r.get(&t).state == TaskState::WaitingApproval
    })
    .await;
    assert!(r.get(&t).outcome.is_none(), "it did not succeed");
    assert!(r.get(&t).owner_session_id.is_some());

    // The user approves and the action runs (as the Client API does through the pipeline).
    let a =
        r.sc.repos
            .actions
            .get(&ActionId::new("act_000100").unwrap())
            .unwrap()
            .unwrap();
    let mut done = a.clone();
    done.state = ActionState::Succeeded;
    done.outcome = Some(Text::new("created report.xlsx").unwrap());
    r.sc.repos.actions.update(&done, a.state).unwrap();
    let next = transition_task(
        &r.get(&t),
        TaskState::Running,
        TransitionOptions {
            at: r.sc.clock.now(),
            blocked: None,
        },
    )
    .unwrap()
    .task;
    r.sc.repos.tasks.update(&next).unwrap();
    c.tick().unwrap();
    r.until("the task to finish", || r.get(&t).state == TaskState::Succeeded)
        .await;
    let resumed = r.engine.calls().last().unwrap().text.clone();
    assert!(resumed.starts_with(TASK_CONTINUE_PROMPT), "{resumed}");
    assert!(
        resumed.contains(
            "act_000100 files.create \u{2192} /home/u/report.xlsx: succeeded (created report.xlsx)"
        ),
        "{resumed}"
    );
    c.stop();
}

/// A task recovered after a restart continues in its session, told that an action's outcome is unknown
/// (ADR-0025, ADR-0033; the gateway refuses to repeat that action until it is settled). A task waiting for
/// the user continues on the next pass once nothing is left to decide.
#[tokio::test]
async fn a_recovered_task_is_told_of_its_in_doubt_action_and_a_decided_wait_resumes() {
    let r = Rig::new();
    r.behave(|_| vec![FakeStep::Say("Checked; nothing to redo.".into())]);
    let action = |id: &str, task: &TaskId, state: &str| -> Action {
        serde_json::from_value(json!({"id": id, "chumId": "chum_000001", "taskId": task,
            "sessionId": "ses_000200", "tool": "mail.send", "effectClass": "external.irreversible",
            "destination": "boss@example.test", "payloadHash": "c".repeat(64),
            "idempotencyKey": format!("openchums-{id}"), "state": state, "tainted": false,
            "createdAt": r.sc.clock.now(), "updatedAt": r.sc.clock.now()}))
        .unwrap()
    };
    let to = |t: &Task, s: TaskState| {
        transition_task(
            t,
            s,
            TransitionOptions {
                at: r.sc.clock.now(),
                blocked: None,
            },
        )
        .unwrap()
        .task
    };
    // A task left running by a dead process, its send in doubt.
    let sent = r.task("Send the report", json!({}));
    let running = to(&to(&r.get(&sent), TaskState::Ready), TaskState::Running);
    r.sc.repos.tasks.update(&running).unwrap();
    let mut doubt = action("act_000200", &sent.id, "in_doubt");
    doubt.outcome = Some(Text::new("outcome unknown: the call did not complete").unwrap());
    r.sc.repos.actions.insert(&doubt).unwrap();
    // A task waiting for the user's decision on another send.
    let asks = r.task("Send the summary", json!({}));
    let waiting = to(
        &to(&to(&r.get(&asks), TaskState::Ready), TaskState::Running),
        TaskState::WaitingApproval,
    );
    r.sc.repos.tasks.update(&waiting).unwrap();
    let pending = action("act_000201", &asks.id, "awaiting_approval");
    r.sc.repos.actions.insert(&pending).unwrap();

    let c = r.coordinator(limits(4, 4), true);
    c.start().unwrap();
    r.until("the recovered task to finish", || {
        r.get(&sent).state == TaskState::Succeeded
    })
    .await;
    let prompt = r.engine.calls()[0].text.clone();
    assert!(
        prompt.contains("act_000200 mail.send \u{2192} boss@example.test: in_doubt (outcome unknown"),
        "{prompt}"
    );
    assert!(prompt.ends_with("did not complete)"), "{prompt}");
    assert_eq!(r.get(&asks).state, TaskState::WaitingApproval);
    assert_eq!(r.engine.calls().len(), 1);

    // The user decides; the next pass continues the waiting task.
    let mut denied = pending.clone();
    denied.state = ActionState::Denied;
    r.sc.repos.actions.update(&denied, pending.state).unwrap();
    c.tick().unwrap();
    r.until("the decided task to finish", || {
        r.get(&asks).state == TaskState::Succeeded
    })
    .await;
    assert!(r.engine.calls()[1].text.contains("act_000201 mail.send"));
    c.stop();
}

#[tokio::test]
async fn sc_31_subscription_limited_work_resumes_at_the_providers_reset_time_and_not_before() {
    let r = Rig::new();
    let reset = r.sc.clock.now().get() + 3_600_000;
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = calls.clone();
    r.behave(move |_| {
        if seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            vec![FakeStep::Fail(
                serde_json::from_value(json!({"kind": "usage_limit", "resetsAt": reset})).unwrap(),
            )]
        } else {
            vec![FakeStep::Say("Done after the reset.".into())]
        }
    });
    let t = r.task("Limited", json!({}));
    let c = r.coordinator(limits(4, 4), true);
    c.start().unwrap();
    r.until("the limit to block the task", || {
        r.get(&t).state == TaskState::Blocked
    })
    .await;
    let blocked = r.get(&t).blocked.unwrap();
    assert_eq!(blocked.reason, BlockedReason::SubscriptionLimited);
    assert_eq!(blocked.retry_at.map(|at| at.get()), Some(reset));
    // Passes before the reset change nothing and call no model (INV-15).
    r.sc.clock.advance(3_000_000).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(r.get(&t).state, TaskState::Blocked);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    // After the reset the coordinator starts it again.
    r.sc.clock.advance(700_000).await;
    r.until("the task to finish after the reset", || {
        r.get(&t).state == TaskState::Succeeded
    })
    .await;
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    c.stop();
}

#[test]
fn sc_31_a_rate_limit_delay_counts_from_the_end_of_the_turn() {
    let result = TurnResult {
        text: String::new(),
        tool_activity: vec![],
        usage: vec![],
        approvals: vec![],
        status: TurnStatus::Failed,
        failure: Some(
            serde_json::from_value(json!({"kind": "rate_limited", "retryAfterMs": 30000})).unwrap(),
        ),
        continuation_ref: None,
    };
    let block = |retry_at: Option<i64>| {
        TurnVerdict::Block(BlockedInfo {
            reason: BlockedReason::SubscriptionLimited,
            message: NonEmpty::new("limited").unwrap(),
            retry_at: retry_at.map(|ms| EpochMs::new(ms).unwrap()),
        })
    };
    let now = EpochMs::new(1_000).unwrap();
    assert_eq!(with_retry_delay(block(None), &result, now), block(Some(31_000)));
    assert_eq!(
        with_retry_delay(block(Some(5)), &result, now),
        block(Some(5)),
        "a reset time wins"
    );
}

#[tokio::test]
async fn sc_28_routine_then_a_specialist_task_then_routine_routes_base_terra_base() {
    let r = Rig::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    r.behave(move |ctx| {
        log.lock().unwrap().push(ctx.spec.model.clone());
        vec![FakeStep::Say("Done.".into())]
    });
    let mut tasks: Vec<Task> = Vec::new();
    for (i, over) in [
        json!({}),
        json!({"input": {"need": "hard_code"}, "budget": {"tokens": 50000, "specialistCalls": 2}}),
        json!({}),
    ]
    .into_iter()
    .enumerate()
    {
        tasks.push(r.task(&format!("Step {i}"), over));
        r.sc.clock.advance(1).await;
    }
    let c = r.coordinator(limits(1, 1), true);
    c.start().unwrap();
    r.until("all three tasks to finish", || {
        tasks.iter().all(|t| r.get(t).state == TaskState::Succeeded)
    })
    .await;
    let models: Vec<(String, String)> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|m| (m.model_id.to_string(), m.effort.to_string()))
        .collect();
    assert_eq!(
        models,
        [
            ("gpt-6-luna", "medium"),
            ("gpt-6.1-terra", "medium"),
            ("gpt-6-luna", "medium")
        ]
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
    );
    for (t, (reason, family)) in tasks.iter().zip([
        (RouteReason::Routine, ModelFamily::Luna),
        (RouteReason::TaskRequirement, ModelFamily::Terra),
        (RouteReason::Routine, ModelFamily::Luna),
    ]) {
        let routes = r.sc.repos.routing.routes_by_task(&t.id).unwrap();
        assert_eq!(routes.len(), 1, "one route, one owning session (INV-09)");
        assert_eq!((routes[0].reason, routes[0].family), (reason, family));
        assert_eq!(
            routes[0].budget,
            r.get(t).budget,
            "the task's budget is recorded with the route"
        );
        assert!(!routes[0].resolved_model_id.as_str().contains("astra"));
        assert_eq!(r.sc.repos.sessions.list_by_task(&t.id).unwrap().len(), 1);
    }
    c.stop();
}

#[tokio::test]
async fn sc_31_a_route_the_account_cannot_serve_blocks_before_any_inference() {
    let r = Rig::new();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = calls.clone();
    r.behave(move |_| {
        seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        vec![FakeStep::Say("Done.".into())]
    });
    // The fake account lists gpt-6.1-sol; the analysis role is configured as gpt-6.2-sol.
    let t = r.task("Deep analysis", json!({"input": {"need": "hard_analysis"}}));
    let c = r.coordinator(limits(4, 4), true);
    c.start().unwrap();
    r.until("the route to block the task", || {
        r.get(&t).state == TaskState::Blocked
    })
    .await;
    let blocked = r.get(&t).blocked.unwrap();
    assert_eq!(blocked.reason, BlockedReason::ModelUnavailable);
    assert!(
        blocked.message.as_str().contains("gpt-6.2-sol"),
        "{}",
        blocked.message
    );
    // Passes leave it blocked; no model was called and nothing substituted another model.
    r.sc.clock.advance(120_000).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(r.get(&t).state, TaskState::Blocked);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(r.sc.repos.routing.routes_by_task(&t.id).unwrap().is_empty());
    c.stop();
}
