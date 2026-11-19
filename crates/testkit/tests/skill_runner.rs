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
        self.skill_with(status, Self::files())
    }

    /// The skill with fixture cases: each `(case, source, stock, expected report)`.
    fn skill_with_fixtures(&self, status: &str, cases: &[(&str, &str, &str, &str)]) -> SkillVersion {
        let mut files = Self::files();
        for (case, source, stock, report) in cases {
            files.insert(
                format!("fixtures/{case}/fixture.json"),
                json!({"source": source}).to_string().into_bytes(),
            );
            files.insert(format!("fixtures/{case}/inputs/stock"), stock.as_bytes().to_vec());
            files.insert(
                format!("fixtures/{case}/expected/report.csv"),
                report.as_bytes().to_vec(),
            );
        }
        self.skill_with(status, files)
    }

    fn skill_with(&self, status: &str, files: BTreeMap<String, Vec<u8>>) -> SkillVersion {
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
            ..Default::default()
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
        skill_drafts: None,
        skill_runs: Some(r.runner.clone()),
        task_starts: None,
    };
    let client = runtime_tool_client(
        deps,
        GatewaySession {
            session_id: s.id.clone(),
            chum_id: r.chum.id.clone(),
            kind: openchums_protocol::SessionKind::Task,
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

/// Three cases from distinct runs whose reports the script reproduces.
const CASES: [(&str, &str, &str, &str); 3] = [
    (
        "monday",
        "run of 2026-11-16",
        "item,qty\nbolts,5\nnuts,8\n",
        "item,qty\ntotal,13\n",
    ),
    (
        "tuesday",
        "run of 2026-11-17",
        "item,qty\nbolts,1\n",
        "item,qty\ntotal,1\n",
    ),
    ("empty", "run of 2026-11-18", "item,qty\n", "item,qty\ntotal,0\n"),
];

#[tokio::test]
async fn s_101a_each_fixture_case_runs_in_its_own_folder_and_is_recorded_as_readiness_evidence() {
    let r = Rig::new();
    // This case exercises the disposable maintenance session for a published version.
    let skill = r.skill_with_fixtures("provisional", &CASES);
    let report = r
        .runner
        .check_fixtures(&r.chum.id, "quantity-report", 1)
        .await
        .unwrap()
        .unwrap();
    assert!(report.passed(), "{report:?}");
    let names: Vec<_> = report.cases.iter().map(|c| c.case.as_str()).collect();
    assert_eq!(names, ["empty", "monday", "tuesday"]);
    for c in &report.cases {
        assert_eq!(
            c.checks,
            [
                ("columns".to_owned(), "pass".to_owned()),
                ("totals".to_owned(), "pass".to_owned())
            ]
        );
        assert_eq!(c.expected_matched, Some(true));
    }
    // Each step was allowed by the table's fixture row, three steps per case.
    let allowed = r.audit("worker.allowed");
    assert_eq!(allowed.len(), 9);
    assert!(allowed.iter().all(|e| e.refs["rule"].as_str() == "fixture-step"
        && e.refs["origin"].as_str() == "fixture_step"));
    // Nothing a fixture run writes becomes an artifact.
    assert!(
        r.sc.repos
            .artifacts
            .get(&r.chum.id, &sha256_hex("item,qty\ntotal,13\n"))
            .unwrap()
            .is_none()
    );
    // The fixture session is closed again.
    let sessions = r.sc.repos.sessions.list_by_chum(&r.chum.id).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].kind, SessionKind::Maintenance);
    assert_eq!(sessions[0].state, SessionState::Closed);
    // The recorded results are what the readiness gate reads: only the user's word is missing.
    let results = r.runner.fixture_results(&skill).unwrap();
    assert_eq!(results.len(), 3);
    let evidence = ReadinessEvidence {
        fixture_results: results,
        run_outcomes: vec![],
        user_confirmed: false,
    };
    assert_eq!(
        readiness(&skill, &evidence).missing,
        ["the user has not confirmed"]
    );
    let checked = r.audit(FIXTURE_AUDIT_VERB);
    assert_eq!(checked.len(), 3);
    assert!(
        checked
            .iter()
            .all(|e| e.refs["contentHash"].as_str() == skill.content_hash.as_str())
    );
    assert!(checked[0].hashes.contains(&sha256_hex(CASES[2].2)));
}

#[tokio::test]
async fn a_case_whose_output_differs_from_its_expected_file_is_recorded_and_does_not_count() {
    let r = Rig::new();
    let mut cases = CASES;
    cases[0].3 = "item,qty\ntotal,14\n";
    let skill = r.skill_with_fixtures("provisional", &cases);
    let report = r
        .runner
        .check_fixtures(&r.chum.id, "quantity-report", 1)
        .await
        .unwrap()
        .unwrap();
    assert!(!report.passed());
    let monday = report.cases.iter().find(|c| c.case == "monday").unwrap();
    assert_eq!(monday.expected_matched, Some(false));
    assert_eq!(
        monday.reason.as_deref(),
        Some("The output \"report.csv\" differs from the expected file.")
    );
    let evidence = ReadinessEvidence {
        fixture_results: r.runner.fixture_results(&skill).unwrap(),
        run_outcomes: vec![],
        user_confirmed: true,
    };
    let missing = readiness(&skill, &evidence).missing;
    assert!(missing[0].contains("(have 2)"), "{missing:?}");
}

#[tokio::test]
async fn a_failing_check_on_a_case_is_recorded_with_the_later_checks_not_run() {
    let r = Rig::new();
    let mut cases = CASES;
    cases[2].2 = "item,quantity\n";
    let skill = r.skill_with_fixtures("verified", &cases);
    let report = r
        .runner
        .check_fixtures(&r.chum.id, "quantity-report", 1)
        .await
        .unwrap()
        .unwrap();
    let empty = &report.cases[0];
    assert_eq!(empty.case, "empty");
    assert_eq!(
        empty.checks,
        [
            ("columns".to_owned(), "fail".to_owned()),
            ("totals".to_owned(), "not_run".to_owned())
        ]
    );
    assert_eq!(empty.expected_matched, None);
    assert!(
        empty
            .reason
            .as_deref()
            .unwrap()
            .ends_with("failed: the column \"qty\" is missing"),
        "{empty:?}"
    );
    // The other cases still ran and passed; the failed one does not count.
    assert!(report.cases[1].passed() && report.cases[2].passed());
    let results = r.runner.fixture_results(&skill).unwrap();
    let failed = results.iter().find(|f| f.case_id == "empty").unwrap();
    assert_eq!(failed.checks["columns"], "fail");
    assert!(!failed.expected_matched);
}

#[tokio::test]
async fn a_fixture_step_whose_staged_files_changed_is_declined_by_the_table() {
    let r = Rig::new();
    r.skill_with_fixtures("verified", &CASES);
    r.behaviour.tamper.store(true, Ordering::SeqCst);
    let refused = r
        .runner
        .check_fixtures(&r.chum.id, "quantity-report", 1)
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(
        refused,
        "The staged skill files differ from the version under test."
    );
    let denied = r.audit("worker.denied");
    assert_eq!(denied.len(), 1);
    assert_eq!(denied[0].refs["rule"].as_str(), "fixture-changed");
    // Nothing is recorded for the case the check stopped in.
    assert!(r.audit(FIXTURE_AUDIT_VERB).is_empty());
}

#[tokio::test]
async fn a_version_without_complete_fixtures_is_not_checked() {
    let r = Rig::new();
    r.skill("verified");
    assert_eq!(
        r.runner
            .check_fixtures(&r.chum.id, "quantity-report", 1)
            .await
            .unwrap()
            .unwrap_err(),
        "quantity-report@1 has no fixture cases."
    );
    assert_eq!(
        r.runner
            .check_fixtures(&r.chum.id, "quantity-report", 2)
            .await
            .unwrap()
            .unwrap_err(),
        "The skill quantity-report@2 was not found."
    );
    assert!(r.ran().is_empty());
}

#[tokio::test]
async fn s_102_an_artifact_input_is_written_into_the_run_and_its_taint_reaches_the_outputs() {
    let r = Rig::new();
    r.skill("provisional");
    let s = r.session(false).await;
    // A file staged from the user's folder is a tainted artifact, not a workspace file (ADR-0021).
    let staged =
        r.sc.repos
            .artifacts
            .put(
                &r.chum.id,
                INPUT.as_bytes(),
                &ArtifactMetadata {
                    media_type: MediaType::new("text/csv").unwrap(),
                    provenance: serde_json::from_value(json!({"inputs": [], "tainted": true})).unwrap(),
                    created_at: r.sc.clock.now(),
                },
            )
            .unwrap();
    let request = SkillRunRequest {
        artifacts: BTreeMap::from([("stock".to_owned(), staged.sha256.clone())]),
        ..Default::default()
    };
    let SkillRunOutcome::Succeeded { run_dir, outputs, .. } = r.runner.run(&s.id, request).await.unwrap()
    else {
        panic!("the run did not succeed")
    };
    let placed = r.workspace(&s).join(&run_dir).join("in/stock");
    assert_eq!(std::fs::read_to_string(placed).unwrap(), INPUT);
    let stored =
        r.sc.repos
            .artifacts
            .get(&r.chum.id, &outputs[0].1)
            .unwrap()
            .unwrap();
    assert_eq!(
        stored.artifact.provenance.inputs,
        std::slice::from_ref(&staged.sha256)
    );
    assert!(stored.artifact.provenance.tainted);
    // An unknown artifact, or one input bound twice, runs nothing.
    let missing = SkillRunRequest {
        artifacts: BTreeMap::from([("stock".to_owned(), sha256_hex("nothing"))]),
        ..Default::default()
    };
    let SkillRunOutcome::Refused { reason } = r.runner.run(&s.id, missing).await.unwrap() else {
        panic!("not refused")
    };
    assert!(reason.starts_with("No artifact"), "{reason}");
    let twice = SkillRunRequest {
        inputs: BTreeMap::from([("stock".to_owned(), "in/stock.csv".to_owned())]),
        artifacts: BTreeMap::from([("stock".to_owned(), staged.sha256)]),
    };
    assert_eq!(
        r.runner.run(&s.id, twice).await.unwrap(),
        SkillRunOutcome::Refused {
            reason: "The input \"stock\" is bound to both a file and an artifact.".into()
        }
    );
}
