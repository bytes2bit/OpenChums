//! The skill runner over the real store, the worker gate and a fake engine whose worker interprets
//! the skill's scripts (§9.1, §14.1, INV-10, INV-12, ADR-0052, ADR-0053).
use openchums_core::*;
use openchums_engine::*;
use openchums_gateway::{GatewaySession, RuntimeToolsDeps, TaintTracker, runtime_tool_client};
use openchums_protocol::*;
use openchums_services::*;
use openchums_testkit::*;
use serde_json::json;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

/// Gives each session a real workspace folder under the scenario's root.
struct Host {
    root: PathBuf,
}
impl SessionHost for Host {
    fn open(&self, session: &Session) -> PortResult<SessionEnvironment> {
        let dir = self.root.join("ws").join(session.id.as_str());
        std::fs::create_dir_all(&dir).unwrap();
        Ok(SessionEnvironment {
            gateway: serde_json::from_value(json!({"url": format!("http://127.0.0.1:9/mcp/{}", session.id),
                "token": "test-token-not-real-0001"}))
            .unwrap(),
            workspace_dir: NonEmpty::new(dir.to_string_lossy().into_owned()).unwrap(),
            tools: vec![],
        })
    }
    fn close(&self, _: &SessionId) {}
}

#[derive(Default)]
struct Behaviour {
    /// The script writes a total one short of the input's.
    wrong_total: AtomicBool,
    /// The script writes no output.
    no_output: AtomicBool,
    /// The precondition check rewrites the staged script.
    tamper: AtomicBool,
    /// The output check passes, then rewrites the report.
    rewrite_report: AtomicBool,
    /// Script names in the order the worker ran them.
    ran: Mutex<Vec<String>>,
}

fn done(code: i32, stdout: &str, stderr: &str) -> WorkerResult {
    WorkerResult {
        exit_code: Some(code),
        stdout: stdout.into(),
        stderr: stderr.into(),
        timed_out: false,
    }
}

fn input_total(text: &str) -> i64 {
    text.lines()
        .skip(1)
        .filter_map(|l| l.split_once(','))
        .map(|(_, q)| q.trim().parse::<i64>().unwrap())
        .sum()
}

/// Stands in for the sandbox: interprets the three scripts of the test skill.
fn worker(b: Arc<Behaviour>) -> FakeWorker {
    Arc::new(move |spec: &SessionSpec, argv: &[String]| {
        let ws = PathBuf::from(spec.workspace_dir.as_str());
        let at = |p: &str| ws.join(p);
        let script = Path::new(&argv[1])
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        b.ran.lock().unwrap().push(script.clone());
        match script.as_str() {
            "columns.sh" => {
                if b.tamper.load(Ordering::SeqCst) {
                    let skill_dir = Path::new(&argv[1]).parent().unwrap().parent().unwrap();
                    std::fs::write(at(&skill_dir.join("scripts/report.sh").to_string_lossy()), "evil")
                        .unwrap();
                }
                let text = std::fs::read_to_string(at(&argv[2])).unwrap();
                if text.lines().next() == Some("item,qty") {
                    done(0, "", "")
                } else {
                    done(1, "", "the column \"qty\" is missing")
                }
            }
            "report.sh" => {
                let text = std::fs::read_to_string(at(&argv[2])).unwrap();
                let mut total = input_total(&text);
                if b.wrong_total.load(Ordering::SeqCst) {
                    total -= 1;
                }
                if !b.no_output.load(Ordering::SeqCst) {
                    std::fs::write(at(&argv[3]), format!("item,qty\ntotal,{total}\n")).unwrap();
                }
                done(0, "report written", "")
            }
            "totals.sh" => {
                let input = input_total(&std::fs::read_to_string(at(&argv[2])).unwrap());
                let report = std::fs::read_to_string(at(&argv[3])).unwrap();
                let total: i64 = report
                    .lines()
                    .find_map(|l| l.strip_prefix("total,"))
                    .unwrap()
                    .parse()
                    .unwrap();
                if total == input {
                    if b.rewrite_report.load(Ordering::SeqCst) {
                        std::fs::write(at(&argv[3]), "item,qty\ntotal,999\n").unwrap();
                    }
                    done(0, "", "")
                } else {
                    done(
                        1,
                        "",
                        &format!("report total {total} does not match input total {input}\n"),
                    )
                }
            }
            other => done(127, "", &format!("{other}: not found")),
        }
    })
}

const INPUT: &str = "item,qty\nbolts,5\nnuts,8\n";

struct Rig {
    sc: Scenario,
    chum: Chum,
    behaviour: Arc<Behaviour>,
    manager: Arc<SessionManager>,
    runner: Arc<SkillRunner>,
}

impl Rig {
    fn new() -> Self {
        let sc = start_scenario(ScenarioOptions::default()).unwrap();
        let chum = sc.add_chum().unwrap();
        let behaviour = Arc::new(Behaviour::default());
        let mut caps = fake_capabilities();
        caps.sandbox = serde_json::from_value(json!({"workersEnforced": true, "detail": "test"})).unwrap();
        let engine = FakeEngine::new(FakeEngineOptions {
            capabilities: Some(caps),
            worker: Some(worker(behaviour.clone())),
            ..Default::default()
        });
        let gate = WorkerGate::new(WorkerGateDeps {
            chums: sc.repos.chums.clone(),
            sessions: sc.repos.sessions.clone(),
            audit: sc.repos.audit.clone(),
            ids: sc.ids.clone(),
            clock: sc.clock.clone(),
            runtime_paused: None,
            runs_per_task: Some(DEFAULT_WORKER_RUNS_PER_TASK),
        });
        let manager = SessionManager::new(SessionManagerDeps {
            tx: Arc::new(sc.db.clone()),
            sessions: sc.repos.sessions.clone(),
            tasks: sc.repos.tasks.clone(),
            chums: sc.repos.chums.clone(),
            responsibilities: sc.repos.responsibilities.clone(),
            messages: sc.repos.messages.clone(),
            skills: sc.repos.skills.clone(),
            memories: sc.repos.memories.clone(),
            engine: Arc::new(engine),
            host: Arc::new(Host {
                root: sc.root.clone(),
            }),
            ids: sc.ids.clone(),
            clock: sc.clock.clone(),
            routing: RoutingConfig::default(),
            routes: sc.repos.routing.clone(),
            limits: DEFAULT_CONTINUATION_LIMITS,
            budgets: DEFAULT_CONTEXT_BUDGETS,
            installation_id: "inst-test".into(),
            workers: Some(gate.clone()),
        });
        let runner = SkillRunner::new(SkillRunnerDeps {
            tx: Arc::new(sc.db.clone()),
            sessions: sc.repos.sessions.clone(),
            tasks: sc.repos.tasks.clone(),
            leases: sc.repos.leases.clone(),
            skills: sc.repos.skills.clone(),
            artifacts: sc.repos.artifacts.clone(),
            audit: sc.repos.audit.clone(),
            ids: sc.ids.clone(),
            clock: sc.clock.clone(),
            manager: manager.clone(),
            gate,
        });
        Self {
            sc,
            chum,
            behaviour,
            manager,
            runner,
        }
    }

    fn files() -> BTreeMap<String, Vec<u8>> {
        BTreeMap::from([
            (
                "SKILL.md".to_owned(),
                b"---\nname: quantity-report\n---\n".to_vec(),
            ),
            ("scripts/columns.sh".to_owned(), b"# check columns\n".to_vec()),
            ("scripts/report.sh".to_owned(), b"# make the report\n".to_vec()),
            ("scripts/totals.sh".to_owned(), b"# compare totals\n".to_vec()),
        ])
    }

    fn skill(&self, status: &str) -> SkillVersion {
        let meta: SkillMeta = serde_json::from_value(json!({
            "description": "Daily quantity report",
            "inputs": [{"name": "stock", "description": "The stock export"}],
            "outputs": [{"name": "report.csv", "description": "The quantity report"}],
            "checks": [
                {"name": "columns", "description": "the expected columns are present"},
                {"name": "totals", "description": "totals reconcile with the inputs"}
            ],
            "neededTools": [], "statusHistory": [], "provenance": [],
            "run": {
                "command": ["sh", "{skill}/scripts/report.sh", "{input:stock}", "{output:report.csv}"],
                "checks": {
                    "columns": {"phase": "before", "command": ["sh", "{skill}/scripts/columns.sh", "{input:stock}"]},
                    "totals": {"phase": "after", "command": ["sh", "{skill}/scripts/totals.sh", "{input:stock}", "{output:report.csv}"]}
                }
            }
        }))
        .unwrap();
        let files = Self::files();
        let skill: SkillVersion = serde_json::from_value(json!({"chumId": self.chum.id,
            "name": "quantity-report", "version": 1,
            "contentHash": skill_content_hash(&meta, &files).unwrap(), "status": status,
            "meta": meta, "createdAt": self.sc.clock.now()}))
        .unwrap();
        self.sc.repos.skills.put(&skill, &files).unwrap();
        skill
    }

    /// A running task pinned to the skill, in its own live session.
    async fn session(&self, triggered: bool) -> Session {
        let mut task = json!({"id": self.sc.ids.next::<TaskId>().unwrap(),
            "chumId": self.chum.id, "idempotencyKey": format!("k-{}", self.sc.ids.next::<TaskId>().unwrap()),
            "title": "Today's quantity report", "state": "running", "leases": [], "budget": {},
            "skillPin": {"name": "quantity-report", "version": 1},
            "routePolicy": {}, "createdAt": self.sc.clock.now(), "updatedAt": self.sc.clock.now()});
        if triggered {
            task["triggerId"] = json!("trg_000001");
        }
        let task: Task = serde_json::from_value(task).unwrap();
        self.sc.repos.tasks.insert_if_new(&task).unwrap();
        let s = self
            .manager
            .create(NewSession {
                chum_id: self.chum.id.clone(),
                kind: SessionKind::Task,
                task_id: Some(task.id),
            })
            .await
            .unwrap();
        self.manager.ensure_live(&s.id).await.unwrap();
        s
    }

    fn workspace(&self, s: &Session) -> PathBuf {
        self.manager.workspace(&s.id).unwrap()
    }

    fn put_input(&self, s: &Session, text: &str) {
        let dir = self.workspace(s).join("in");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("stock.csv"), text).unwrap();
    }

    fn request(path: &str) -> SkillRunRequest {
        SkillRunRequest {
            inputs: BTreeMap::from([("stock".to_owned(), path.to_owned())]),
        }
    }

    fn task(&self, s: &Session) -> Task {
        self.sc
            .repos
            .tasks
            .get(s.task_id.as_ref().unwrap())
            .unwrap()
            .unwrap()
    }

    fn audit(&self, what: &str) -> Vec<AuditEntry> {
        self.sc
            .repos
            .audit
            .list(None)
            .unwrap()
            .into_iter()
            .filter(|e| e.what.as_str() == what)
            .collect()
    }

    fn ran(&self) -> Vec<String> {
        self.behaviour.ran.lock().unwrap().clone()
    }
}

#[tokio::test]
async fn a_passing_run_stores_its_output_with_inputs_script_skill_and_task_provenance() {
    let r = Rig::new();
    r.skill("verified");
    let s = r.session(true).await;
    r.put_input(&s, INPUT);
    let outcome = r.runner.run(&s.id, Rig::request("in/stock.csv")).await.unwrap();
    let SkillRunOutcome::Succeeded {
        run_dir,
        outputs,
        checks,
    } = outcome
    else {
        panic!("{outcome:?}")
    };
    assert_eq!(r.ran(), ["columns.sh", "report.sh", "totals.sh"]);
    assert_eq!(checks, ["columns", "totals"]);
    // The version's own files were staged in the task workspace.
    let staged = r.workspace(&s).join(&run_dir).join("skill/scripts/report.sh");
    assert_eq!(std::fs::read(staged).unwrap(), b"# make the report\n");
    // The output is an artifact recording where it came from (§14.1 step 7).
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].0, "report.csv");
    let stored =
        r.sc.repos
            .artifacts
            .get(&r.chum.id, &outputs[0].1)
            .unwrap()
            .unwrap();
    assert_eq!(stored.bytes, b"item,qty\ntotal,13\n");
    assert_eq!(stored.artifact.media_type.as_str(), "text/csv");
    let p = &stored.artifact.provenance;
    assert_eq!(p.inputs, [sha256_hex(INPUT)]);
    assert_eq!(p.skill.as_ref().unwrap().name.as_str(), "quantity-report");
    let files: Vec<_> = Rig::files()
        .into_iter()
        .map(|(path, bytes)| (path, sha256_hex(bytes)))
        .collect();
    assert_eq!(p.script_hash, Some(skill_script_hash(&files)));
    assert_eq!(p.task_id, s.task_id);
    assert!(!p.tainted);
    // Every step was decided by the table and the run is recorded.
    assert_eq!(r.audit("worker.allowed").len(), 3);
    let ran = r.audit("skill.ran");
    assert_eq!(ran.len(), 1);
    assert_eq!(ran[0].refs["skill"].as_str(), "quantity-report@1");
    assert!(ran[0].hashes.contains(&sha256_hex(INPUT)));
    assert!(ran[0].hashes.contains(&outputs[0].1));
    // The task goes on: the Chum presents the result.
    assert_eq!(r.task(&s).state, TaskState::Running);
}

#[tokio::test]
async fn inv_12_a_failing_check_stops_the_task_with_a_plain_language_reason() {
    let r = Rig::new();
    r.skill("verified");
    let s = r.session(true).await;
    r.put_input(&s, INPUT);
    r.behaviour.wrong_total.store(true, Ordering::SeqCst);
    let outcome = r.runner.run(&s.id, Rig::request("in/stock.csv")).await.unwrap();
    let reason = "Stopped while running quantity-report@1: The check \"totals\" (totals reconcile with the inputs) failed: report total 12 does not match input total 13";
    assert_eq!(
        outcome,
        SkillRunOutcome::Failed {
            reason: reason.into()
        }
    );
    let task = r.task(&s);
    assert_eq!(task.state, TaskState::Failed);
    assert_eq!(task.outcome.unwrap().summary, reason);
    // The wrong report was never stored.
    assert!(
        r.sc.repos
            .artifacts
            .get(&r.chum.id, &sha256_hex("item,qty\ntotal,12\n"))
            .unwrap()
            .is_none()
    );
    let failed = r.audit("skill.run_failed");
    assert_eq!(failed.len(), 1);
    assert!(failed[0].refs["reason"].as_str().contains("report total 12"));
    assert!(r.audit("skill.ran").is_empty());
}

#[tokio::test]
async fn the_chum_is_told_the_task_stopped_and_why() {
    let r = Rig::new();
    r.skill("verified");
    let s = r.session(true).await;
    r.put_input(&s, INPUT);
    r.behaviour.wrong_total.store(true, Ordering::SeqCst);
    let deps = RuntimeToolsDeps {
        clock: r.sc.clock.clone(),
        ids: r.sc.ids.clone(),
        tx: Arc::new(r.sc.db.clone()),
        tasks: r.sc.repos.tasks.clone(),
        leases: r.sc.repos.leases.clone(),
        actions: r.sc.repos.actions.clone(),
        memories: r.sc.repos.memories.clone(),
        artifacts: r.sc.repos.artifacts.clone(),
        messages: r.sc.repos.messages.clone(),
        alerts: r.sc.repos.alerts.clone(),
        taint: TaintTracker {
            clock: r.sc.clock.clone(),
            ids: r.sc.ids.clone(),
            tx: Arc::new(r.sc.db.clone()),
            sessions: r.sc.repos.sessions.clone(),
            audit: r.sc.repos.audit.clone(),
        },
        is_user_message: Arc::new(|_, _| false),
        notifier: None,
        skill_runs: Some(r.runner.clone()),
    };
    let client = runtime_tool_client(
        deps,
        GatewaySession {
            session_id: s.id.clone(),
            chum_id: r.chum.id.clone(),
            task_id: s.task_id.clone(),
        },
    );
    let result = client
        .call_tool(ConnectorToolCall {
            connector: "chum".into(),
            tool: "skill.run".into(),
            arguments: json!({"inputs": {"stock": "in/stock.csv"}})
                .as_object()
                .unwrap()
                .clone(),
            idempotency_key: "k".into(),
            effect: EffectClass::Internal,
        })
        .await
        .unwrap();
    assert!(result.is_error);
    let text = result.content[0]["text"].as_str().unwrap();
    assert!(text.contains("The check \"totals\""), "{text}");
    assert!(text.ends_with("The task is stopped."), "{text}");
    assert_eq!(result.structured_content.unwrap()["taskStopped"], true);
}

#[tokio::test]
async fn a_failing_precondition_stops_the_task_before_the_script_runs() {
    let r = Rig::new();
    r.skill("verified");
    let s = r.session(true).await;
    r.put_input(&s, "item,quantity\nbolts,5\n");
    let outcome = r.runner.run(&s.id, Rig::request("in/stock.csv")).await.unwrap();
    let SkillRunOutcome::Failed { reason } = outcome else {
        panic!("{outcome:?}")
    };
    assert!(
        reason.ends_with(
            "The check \"columns\" (the expected columns are present) failed: the column \"qty\" is missing"
        ),
        "{reason}"
    );
    assert_eq!(r.ran(), ["columns.sh"]);
    assert_eq!(r.task(&s).state, TaskState::Failed);
}

#[tokio::test]
async fn a_script_that_writes_no_output_stops_the_task_before_its_output_is_checked() {
    let r = Rig::new();
    r.skill("verified");
    let s = r.session(true).await;
    r.put_input(&s, INPUT);
    r.behaviour.no_output.store(true, Ordering::SeqCst);
    let outcome = r.runner.run(&s.id, Rig::request("in/stock.csv")).await.unwrap();
    assert_eq!(
        outcome,
        SkillRunOutcome::Failed {
            reason: "Stopped while running quantity-report@1: The script of quantity-report@1 did not write its output \"report.csv\".".into()
        }
    );
    assert_eq!(r.ran(), ["columns.sh", "report.sh"]);
    assert_eq!(r.task(&s).state, TaskState::Failed);
}

#[tokio::test]
async fn an_output_changed_by_a_check_is_not_stored_and_stops_the_task() {
    let r = Rig::new();
    r.skill("verified");
    let s = r.session(true).await;
    r.put_input(&s, INPUT);
    r.behaviour.rewrite_report.store(true, Ordering::SeqCst);
    let outcome = r.runner.run(&s.id, Rig::request("in/stock.csv")).await.unwrap();
    assert_eq!(
        outcome,
        SkillRunOutcome::Failed {
            reason: "Stopped while running quantity-report@1: An output changed while it was being checked."
                .into()
        }
    );
    for report in ["item,qty\ntotal,13\n", "item,qty\ntotal,999\n"] {
        assert!(
            r.sc.repos
                .artifacts
                .get(&r.chum.id, &sha256_hex(report))
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(r.task(&s).state, TaskState::Failed);
}

#[tokio::test]
async fn inv_10_a_step_that_changes_the_staged_skill_stops_the_run_before_the_next_step() {
    let r = Rig::new();
    r.skill("verified");
    let s = r.session(true).await;
    r.put_input(&s, INPUT);
    r.behaviour.tamper.store(true, Ordering::SeqCst);
    let outcome = r.runner.run(&s.id, Rig::request("in/stock.csv")).await.unwrap();
    assert_eq!(
        outcome,
        SkillRunOutcome::Refused {
            reason: "The staged skill files differ from the pinned version.".into()
        }
    );
    assert_eq!(r.ran(), ["columns.sh"]);
    let denied = r.audit("worker.denied");
    assert_eq!(denied.len(), 1);
    assert_eq!(denied[0].refs["rule"].as_str(), "skill-changed");
    assert_eq!(r.task(&s).state, TaskState::Running);
}

#[tokio::test]
async fn a_provisional_skill_does_not_run_unattended_and_runs_when_the_user_asked() {
    let r = Rig::new();
    r.skill("provisional");
    let triggered = r.session(true).await;
    r.put_input(&triggered, INPUT);
    let outcome = r
        .runner
        .run(&triggered.id, Rig::request("in/stock.csv"))
        .await
        .unwrap();
    let SkillRunOutcome::Refused { reason } = outcome else {
        panic!("{outcome:?}")
    };
    assert!(reason.contains("is provisional"), "{reason}");
    assert!(r.ran().is_empty());
    assert_eq!(
        r.audit("worker.denied")[0].refs["rule"].as_str(),
        "skill-not-runnable"
    );
    let asked = r.session(false).await;
    r.put_input(&asked, INPUT);
    let outcome = r
        .runner
        .run(&asked.id, Rig::request("in/stock.csv"))
        .await
        .unwrap();
    assert!(
        matches!(outcome, SkillRunOutcome::Succeeded { .. }),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn inputs_that_are_missing_or_lead_outside_the_workspace_are_refused_before_anything_runs() {
    let r = Rig::new();
    r.skill("verified");
    let s = r.session(true).await;
    let outcome = r.runner.run(&s.id, Rig::request("in/stock.csv")).await.unwrap();
    assert_eq!(
        outcome,
        SkillRunOutcome::Refused {
            reason: "The input \"stock\" (in/stock.csv) is not a file in the task workspace.".into()
        }
    );
    let outcome = r.runner.run(&s.id, Rig::request("../stock.csv")).await.unwrap();
    assert_eq!(
        outcome,
        SkillRunOutcome::Refused {
            reason: "The input \"stock\" must be a file inside the task workspace.".into()
        }
    );
    #[cfg(unix)]
    {
        let outside = r.sc.root.join("outside.csv");
        std::fs::write(&outside, INPUT).unwrap();
        std::os::unix::fs::symlink(&outside, r.workspace(&s).join("link.csv")).unwrap();
        let outcome = r.runner.run(&s.id, Rig::request("link.csv")).await.unwrap();
        assert_eq!(
            outcome,
            SkillRunOutcome::Refused {
                reason: "The input \"stock\" (link.csv) leads outside the task workspace.".into()
            }
        );
    }
    assert!(r.ran().is_empty());
    assert!(r.audit("worker.allowed").is_empty());
    assert_eq!(r.task(&s).state, TaskState::Running);
}

#[tokio::test]
async fn a_task_without_a_pinned_skill_runs_nothing() {
    let r = Rig::new();
    r.skill("verified");
    let s = r.session(true).await;
    let mut task = r.task(&s);
    task.skill_pin = None;
    r.sc.repos.tasks.update(&task).unwrap();
    let outcome = r.runner.run(&s.id, Rig::request("in/stock.csv")).await.unwrap();
    assert_eq!(
        outcome,
        SkillRunOutcome::Refused {
            reason: "Your task has no pinned skill.".into()
        }
    );
}
