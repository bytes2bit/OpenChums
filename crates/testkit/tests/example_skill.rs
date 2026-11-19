//! The example skill `skills/example-quantity-report` (PLAN S-101, SPEC §14.1): its package is complete,
//! and on Unix its real scripts pass every declared check on all three fixture cases, produce the
//! expected report as a task, and stop a task with a plain-language reason on bad input (INV-12,
//! ADR-0053, ADR-0054). The scripts are POSIX `sh` and `awk`, a stand-in for the owner's algorithm
//! (S-105).
use openchums_core::*;
use openchums_protocol::*;
use openchums_testkit::*;
use std::collections::{BTreeMap, BTreeSet};

const SKILL: &str = "example-quantity-report";

fn package() -> (SkillMeta, BTreeMap<String, Vec<u8>>) {
    load_skill_package(&repository_skills_dir().join(SKILL))
}

fn version(chum: &ChumId, status: &str) -> (SkillVersion, BTreeMap<String, Vec<u8>>) {
    let (meta, files) = package();
    let skill: SkillVersion = serde_json::from_value(serde_json::json!({"chumId": chum, "name": SKILL,
        "version": 1, "contentHash": skill_content_hash(&meta, &files).unwrap(), "status": status,
        "meta": meta, "createdAt": 1}))
    .unwrap();
    (skill, files)
}

#[test]
fn the_example_skill_package_is_complete_and_its_fixtures_name_distinct_sources() {
    let chum = ChumId::new("chum_000001").unwrap();
    let (skill, files) = version(&chum, "provisional");
    let hashed: Vec<(String, Sha256)> = files.iter().map(|(p, b)| (p.clone(), sha256_hex(b))).collect();
    let checks: Vec<_> = skill.meta.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(checks, ["columns", "values", "period", "totals"]);
    // Every declared check has a command, and a run plans the four checks around the script.
    let inputs = BTreeMap::from([
        ("movements".to_owned(), "in/movements.csv".to_owned()),
        ("period".to_owned(), "in/period".to_owned()),
    ]);
    let plan = plan_skill_run(&skill, &hashed, &inputs, "run_000001").unwrap();
    assert_eq!(plan.steps.len(), 5);
    assert_eq!(plan.steps[3].kind, SkillStepKind::Script);
    // Three cases, each from its own source, with every declared input and expected output.
    let cases = fixture_cases(&skill, &hashed).unwrap();
    let names: Vec<_> = cases.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["item-overdrawn", "no-movements", "ordinary-day"]);
    let sources: BTreeSet<String> = cases
        .iter()
        .map(|c| {
            let bytes = &files[&format!("fixtures/{}/fixture.json", c.name)];
            parse_fixture_case_info(&c.name, bytes)
                .unwrap()
                .source
                .to_string()
        })
        .collect();
    assert_eq!(sources.len(), MIN_VERIFIED_FIXTURES);
    // SKILL.md keeps the standard frontmatter (§9.1).
    let doc = String::from_utf8(files["SKILL.md"].clone()).unwrap();
    assert!(
        doc.starts_with(&format!("---\nname: {SKILL}\ndescription: ")),
        "{doc}"
    );
}

#[cfg(unix)]
mod on_this_host {
    use super::*;
    use openchums_engine::*;
    use openchums_services::*;
    use serde_json::json;
    use std::{path::PathBuf, sync::Arc};

    struct Host {
        root: PathBuf,
    }
    impl SessionHost for Host {
        fn open(&self, session: &Session) -> PortResult<SessionEnvironment> {
            let dir = self.root.join("ws").join(session.id.as_str());
            std::fs::create_dir_all(&dir).unwrap();
            Ok(SessionEnvironment {
                gateway: serde_json::from_value(
                    json!({"url": format!("http://127.0.0.1:9/mcp/{}", session.id),
                    "token": "test-token-not-real-0001"}),
                )
                .unwrap(),
                workspace_dir: NonEmpty::new(dir.to_string_lossy().into_owned()).unwrap(),
                tools: vec![],
            })
        }
        fn close(&self, _: &SessionId) {}
    }

    struct Rig {
        sc: Scenario,
        chum: Chum,
        manager: Arc<SessionManager>,
        runner: Arc<SkillRunner>,
    }

    fn rig() -> Rig {
        let sc = start_scenario(ScenarioOptions::default()).unwrap();
        let chum = sc.add_chum().unwrap();
        let mut caps = fake_capabilities();
        caps.sandbox = serde_json::from_value(json!({"workersEnforced": true, "detail": "test"})).unwrap();
        let engine = FakeEngine::new(FakeEngineOptions {
            capabilities: Some(caps),
            worker: Some(host_worker()),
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
        Rig {
            sc,
            chum,
            manager,
            runner,
        }
    }

    impl Rig {
        fn store(&self, status: &str) -> (SkillVersion, BTreeMap<String, Vec<u8>>) {
            let (skill, files) = version(&self.chum.id, status);
            self.sc.repos.skills.put(&skill, &files).unwrap();
            (skill, files)
        }

        /// A running task pinned to the skill, attended (no trigger), in its own live session, with the
        /// two inputs written to its workspace.
        async fn task_with(&self, movements: &[u8], period: &[u8]) -> (Session, PathBuf) {
            let now = self.sc.clock.now();
            let id = self.sc.ids.next::<TaskId>().unwrap();
            let task: Task = serde_json::from_value(json!({"id": id, "chumId": self.chum.id,
                "idempotencyKey": format!("k-{id}"), "title": "Today's quantity report", "state": "running",
                "leases": [], "budget": {}, "skillPin": {"name": SKILL, "version": 1},
                "routePolicy": {}, "createdAt": now, "updatedAt": now}))
            .unwrap();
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
            let ws = self.manager.workspace(&s.id).unwrap();
            std::fs::create_dir_all(ws.join("in")).unwrap();
            std::fs::write(ws.join("in/movements.csv"), movements).unwrap();
            std::fs::write(ws.join("in/period"), period).unwrap();
            (s, ws)
        }

        async fn run(&self, s: &Session) -> SkillRunOutcome {
            let request = SkillRunRequest {
                inputs: BTreeMap::from([
                    ("movements".to_owned(), "in/movements.csv".to_owned()),
                    ("period".to_owned(), "in/period".to_owned()),
                ]),
                ..Default::default()
            };
            self.runner.run(&s.id, request).await.unwrap()
        }
    }

    #[tokio::test]
    async fn s_101_the_example_skill_passes_its_checks_on_all_three_fixtures() {
        let r = rig();
        let (skill, _) = r.store("provisional");
        let report = r
            .runner
            .check_fixtures(&r.chum.id, SKILL, 1)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(report.cases.len(), 3);
        for case in &report.cases {
            assert!(case.passed(), "{case:?}");
            assert!(case.checks.iter().all(|(_, s)| s == "pass"), "{case:?}");
        }
        assert!(report.passed());
        // The recorded results pass the readiness gate once the user confirms (D-14).
        let evidence = ReadinessEvidence {
            fixture_results: r.runner.fixture_results(&skill).unwrap(),
            run_outcomes: vec![],
            user_confirmed: true,
        };
        assert_eq!(
            readiness(&skill, &evidence),
            Readiness {
                ready: true,
                missing: vec![]
            }
        );
    }

    #[tokio::test]
    async fn s_101_a_task_run_stores_the_report_the_fixture_expects() {
        let r = rig();
        let (_, files) = r.store("provisional");
        let case = |f: &str| files[&format!("fixtures/item-overdrawn/{f}")].clone();
        let (s, _) = r
            .task_with(&case("inputs/movements"), &case("inputs/period"))
            .await;
        let SkillRunOutcome::Succeeded { outputs, checks, .. } = r.run(&s).await else {
            panic!("the run did not succeed")
        };
        assert_eq!(checks, ["columns", "values", "period", "totals"]);
        for (name, hash) in &outputs {
            let stored = r.sc.repos.artifacts.get(&r.chum.id, hash).unwrap().unwrap();
            assert_eq!(stored.bytes, case(&format!("expected/{name}")), "{name}");
            assert_eq!(
                stored.artifact.provenance.skill.as_ref().unwrap().name.as_str(),
                SKILL
            );
        }
        let names: Vec<_> = outputs.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["report.csv", "anomalies.txt"]);
    }

    #[tokio::test]
    async fn s_101_bad_inputs_stop_the_task_with_the_failing_checks_reason() {
        let r = rig();
        r.store("provisional");
        let ok = "date,item,in,out\n2026-11-17,bolts,4,1\n";
        let cases = [
            (
                "date;item;in;out\n",
                "2026-11-17\n",
                "The check \"columns\" (the movements file has the columns date,item,in,out) failed: the movements file must start with the columns date,item,in,out, not \"date;item;in;out\"",
            ),
            (
                "date,item,in,out\n2026-11-17,bolts,four,1\n",
                "2026-11-17\n",
                "The check \"values\" (every movement names an item and whole quantities of zero or more) failed: line 2: \"four\" is not a whole quantity in",
            ),
            (
                ok,
                "2026-11-18\n",
                "The check \"period\" (every movement is dated the report's day) failed: line 2 is dated 2026-11-17, but the report is for 2026-11-18",
            ),
            (
                ok,
                "yesterday\n",
                "The check \"period\" (every movement is dated the report's day) failed: the period must be one day as YYYY-MM-DD, not \"yesterday\"",
            ),
        ];
        for (movements, period, reason) in cases {
            let (s, _) = r.task_with(movements.as_bytes(), period.as_bytes()).await;
            assert_eq!(
                r.run(&s).await,
                SkillRunOutcome::Failed {
                    reason: format!("Stopped while running {SKILL}@1: {reason}")
                }
            );
            let task =
                r.sc.repos
                    .tasks
                    .get(s.task_id.as_ref().unwrap())
                    .unwrap()
                    .unwrap();
            assert_eq!(task.state, TaskState::Failed);
        }
        // Nothing those runs produced was stored.
        assert!(
            r.sc.repos
                .audit
                .list(None)
                .unwrap()
                .iter()
                .all(|e| e.what.as_str() != "skill.ran")
        );
    }
}
