//! The worker gate over the real store and the fake engine (ADR-0052, ADR-0040, INV-02, INV-03).
use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_services::*;
use openchums_testkit::*;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

struct Host;
impl SessionHost for Host {
    fn open(&self, session: &Session) -> PortResult<SessionEnvironment> {
        Ok(SessionEnvironment {
            gateway: serde_json::from_value(json!({"url": format!("http://127.0.0.1:9/mcp/{}", session.id),
                "token": "test-token-not-real-0001"}))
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
    gate: Arc<WorkerGate>,
    paused: Arc<AtomicBool>,
}

fn confined_capabilities() -> EngineCapabilities {
    let mut caps = fake_capabilities();
    caps.sandbox = serde_json::from_value(json!({"workersEnforced": true, "detail": "test"})).unwrap();
    caps
}

impl Rig {
    fn new(runs_per_task: Option<u64>) -> Self {
        let sc = start_scenario(ScenarioOptions::default()).unwrap();
        let chum = sc.add_chum().unwrap();
        let paused = Arc::new(AtomicBool::new(false));
        let p = paused.clone();
        let gate = WorkerGate::new(WorkerGateDeps {
            chums: sc.repos.chums.clone(),
            sessions: sc.repos.sessions.clone(),
            audit: sc.repos.audit.clone(),
            ids: sc.ids.clone(),
            clock: sc.clock.clone(),
            runtime_paused: Some(Arc::new(move || p.load(Ordering::SeqCst))),
            runs_per_task,
        });
        Self {
            sc,
            chum,
            gate,
            paused,
        }
    }

    fn manager(&self) -> Arc<SessionManager> {
        let engine = FakeEngine::new(FakeEngineOptions {
            script: constant_script(vec![
                FakeStep::Approve {
                    kind: EngineApprovalKind::Exec,
                    summary: r#"Run ["sh", "-c", "echo hi > out.txt"] in the task workspace."#.into(),
                    on_approve: vec![FakeStep::Say("RAN".into())],
                },
                FakeStep::Say("done".into()),
            ]),
            capabilities: Some(confined_capabilities()),
            ..Default::default()
        });
        SessionManager::new(SessionManagerDeps {
            tx: Arc::new(self.sc.db.clone()),
            sessions: self.sc.repos.sessions.clone(),
            tasks: self.sc.repos.tasks.clone(),
            chums: self.sc.repos.chums.clone(),
            responsibilities: self.sc.repos.responsibilities.clone(),
            messages: self.sc.repos.messages.clone(),
            skills: self.sc.repos.skills.clone(),
            memories: self.sc.repos.memories.clone(),
            engine: Arc::new(engine),
            host: Arc::new(Host),
            ids: self.sc.ids.clone(),
            clock: self.sc.clock.clone(),
            routing: RoutingConfig::default(),
            routes: self.sc.repos.routing.clone(),
            limits: DEFAULT_CONTINUATION_LIMITS,
            budgets: DEFAULT_CONTEXT_BUDGETS,
            installation_id: "inst-test".into(),
            workers: Some(self.gate.clone()),
        })
    }

    fn task(&self) -> Task {
        let t: Task = serde_json::from_value(json!({"id": self.sc.ids.next::<TaskId>().unwrap(),
            "chumId": self.chum.id, "idempotencyKey": format!("k-{}", self.sc.ids.next::<TaskId>().unwrap()),
            "title": "Quantity report", "state": "running", "leases": [], "budget": {},
            "routePolicy": {}, "createdAt": self.sc.clock.now(), "updatedAt": self.sc.clock.now()}))
        .unwrap();
        self.sc.repos.tasks.insert_if_new(&t).unwrap();
        t
    }

    async fn task_session(&self, m: &SessionManager) -> Session {
        let task = self.task();
        m.create(NewSession {
            chum_id: self.chum.id.clone(),
            kind: SessionKind::Task,
            task_id: Some(task.id),
        })
        .await
        .unwrap()
    }

    fn decisions(&self) -> Vec<AuditEntry> {
        self.sc
            .repos
            .audit
            .list(None)
            .unwrap()
            .into_iter()
            .filter(|e| e.what.as_str().starts_with("worker."))
            .collect()
    }

    fn step(&self, session: &Session, file: &str) -> WorkerRequest {
        WorkerRequest {
            session_id: session.id.clone(),
            origin: WorkerOrigin::SkillStep,
            confined: true,
            command: vec!["python3".into(), "scripts/run.py".into()],
            skill: Some((
                SkillPin {
                    name: SkillName::new("quantity-report").unwrap(),
                    version: SkillVersionNumber::new(1).unwrap(),
                },
                WorkerSkillFacts {
                    status: SkillStatus::Verified,
                    refused: None,
                    intact: true,
                },
            )),
            files: vec![("scripts/run.py".into(), sha256_hex(file))],
        }
    }
}

#[tokio::test]
async fn a_command_the_model_composes_is_declined_and_the_decision_names_its_row() {
    let r = Rig::new(Some(DEFAULT_WORKER_RUNS_PER_TASK));
    let m = r.manager();
    let s = r.task_session(&m).await;
    let turn = m
        .send(&s.id, "Make the report.", TurnHandlers::default())
        .await
        .unwrap();
    assert_eq!(turn.result.approvals.len(), 1);
    assert_eq!(turn.result.approvals[0].decision, ApprovalDecision::Deny);
    assert!(!turn.result.text.contains("RAN"));
    let audit = r.decisions();
    assert_eq!(audit.len(), 1);
    let e = &audit[0];
    assert_eq!(e.what.as_str(), "worker.denied");
    assert_eq!(e.refs["rule"].as_str(), "model-command");
    assert_eq!(e.refs["origin"].as_str(), "command");
    assert_eq!(e.refs["session"].as_str(), s.id.as_str());
    assert_eq!(e.refs["task"].as_str(), s.task_id.as_ref().unwrap().as_str());
    assert!(!e.refs["reason"].as_str().is_empty());
    assert_eq!(e.hashes.len(), 1);
}

#[tokio::test]
async fn a_pause_is_the_first_row_to_decide() {
    let r = Rig::new(None);
    let m = r.manager();
    let s = r.task_session(&m).await;
    r.paused.store(true, Ordering::SeqCst);
    let d = r.gate.decide(&r.step(&s, "a")).unwrap();
    assert_eq!((d.verdict, d.rule), (WorkerVerdict::Deny, "paused"));
    r.paused.store(false, Ordering::SeqCst);
    let mut chum = r.chum.clone();
    chum.paused = true;
    r.sc.repos.chums.update(&chum).unwrap();
    let d = r.gate.decide(&r.step(&s, "a")).unwrap();
    assert_eq!(d.rule, "paused");
}

#[tokio::test]
async fn skill_steps_are_allowed_until_the_task_has_used_its_worker_runs() {
    let r = Rig::new(Some(2));
    let m = r.manager();
    let s = r.task_session(&m).await;
    for _ in 0..2 {
        let d = r.gate.decide(&r.step(&s, "a")).unwrap();
        assert_eq!((d.verdict, d.rule), (WorkerVerdict::Allow, "skill-step"));
    }
    let d = r.gate.decide(&r.step(&s, "a")).unwrap();
    assert_eq!((d.verdict, d.rule), (WorkerVerdict::Deny, "budget"));
    // Another task has its own runs.
    let other = r.task_session(&m).await;
    assert_eq!(
        r.gate.decide(&r.step(&other, "a")).unwrap().verdict,
        WorkerVerdict::Allow
    );
    let verbs: Vec<_> = r.decisions().iter().map(|e| e.what.to_string()).collect();
    assert_eq!(
        verbs,
        [
            "worker.allowed",
            "worker.allowed",
            "worker.denied",
            "worker.allowed"
        ]
    );
}

#[tokio::test]
async fn inv_03_each_decision_records_the_hash_of_exactly_what_would_run() {
    let r = Rig::new(None);
    let m = r.manager();
    let s = r.task_session(&m).await;
    let a = r.gate.decide(&r.step(&s, "a")).unwrap();
    let b = r.gate.decide(&r.step(&s, "b")).unwrap();
    assert_ne!(a.run_hash, b.run_hash);
    let hashes: Vec<_> = r.decisions().iter().map(|e| e.hashes[0].clone()).collect();
    assert_eq!(hashes, [a.run_hash, b.run_hash]);
}

#[tokio::test]
async fn inv_02_an_unconfined_worker_is_never_allowed() {
    let r = Rig::new(None);
    let m = r.manager();
    let s = r.task_session(&m).await;
    let mut step = r.step(&s, "a");
    step.confined = false;
    let d = r.gate.decide(&step).unwrap();
    assert_eq!((d.verdict, d.rule), (WorkerVerdict::Deny, "outside-workspace"));
}
