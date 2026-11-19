//! M6 learning and concurrent work through the Client API and the real MCP gateway (SPEC §9, §16).
mod common;

use common::*;
use openchums_client_sdk::Client;
use openchums_core::sha256_hex;
use openchums_engine::*;
use openchums_protocol::*;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

fn call(tool: &str, args: Value) -> FakeStep {
    FakeStep::Call {
        tool: tool.into(),
        args: args.as_object().unwrap().clone(),
    }
}

async fn create(c: &Client, name: &str) -> ChumId {
    c.call::<ChumCreate>(ChumCreateParams {
        name: Text::new(name).unwrap(),
        timezone: TimeZone::new("UTC").unwrap(),
        locale: Locale::new("en-US").unwrap(),
        appearance: None,
    })
    .await
    .unwrap()
    .id
}

async fn send(c: &Client, chum: &ChumId, text: &str) -> ConversationSent {
    c.call::<ConversationSend>(ConversationSendParams {
        chum_id: chum.clone(),
        text: Text::new(text).unwrap(),
        task_id: None,
    })
    .await
    .unwrap()
}

fn draft() -> Value {
    json!({
        "name": "quantity-report",
        "description": "Report the supplied quantity.",
        "instructions": "Use the quantity file as the report.",
        "inputs": [{"name":"quantity","description":"quantity in items"}],
        "outputs": [{"name":"report","description":"quantity report"}],
        "checks": [{"name":"nonempty","description":"report is present"}],
        "neededTools": [],
        "run": {
            "command": ["report-fixture", "{input:quantity}", "{output:report}"],
            "checks": {"nonempty":{"phase":"after","command":["check-fixture", "{output:report}"]}}
        },
        "files": {
            "scripts/report.txt":"Copy the input to the output.",
            "fixtures/first/fixture.json":"{\"source\":\"worked-example\"}",
            "fixtures/first/inputs/quantity":"12\n",
            "fixtures/first/expected/report":"12\n"
        }
    })
}

fn worker(spec: &SessionSpec, command: &[String]) -> WorkerResult {
    let workspace = std::path::Path::new(spec.workspace_dir.as_str());
    match command {
        [name, input, output] if name == "report-fixture" => {
            std::fs::copy(workspace.join(input), workspace.join(output)).unwrap();
        }
        [name, output] if name == "check-fixture" => {
            assert!(!std::fs::read(workspace.join(output)).unwrap().is_empty());
        }
        other => panic!("unexpected worker command {other:?}"),
    }
    WorkerResult {
        exit_code: Some(0),
        stdout: String::new(),
        stderr: String::new(),
        timed_out: false,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn s_111_only_the_owning_learning_session_can_run_its_visible_draft() {
    let (send_result, mut results) = tokio::sync::mpsc::unbounded_channel();
    let invoke = mcp_tool_invoker();
    let mut capabilities = fake_capabilities();
    capabilities.sandbox.workers_enforced = true;
    let engine = FakeEngine::new(FakeEngineOptions {
        capabilities: Some(capabilities),
        script: Arc::new(|input, _| {
            let pin = json!({"name":"quantity-report","version":1});
            let mut steps = vec![];
            if input.text.contains("quantity report") {
                let mut unsafe_draft = draft();
                unsafe_draft["files"]["scripts/../escape"] = json!("escape");
                steps.push(call("chum.skill.draft", unsafe_draft));
                steps.push(call("chum.skill.draft", draft()));
            }
            steps.push(call("chum.skill.preview", pin));
            steps.push(FakeStep::Say("I checked the example.".into()));
            steps
        }),
        invoke_tool: Some(Arc::new(move |spec, name, args| {
            let invoke = invoke.clone();
            let result = send_result.clone();
            Box::pin(async move {
                let r = invoke(spec.clone(), name, args).await;
                result.send((spec, r.clone())).unwrap();
                r
            })
        })),
        worker: Some(Arc::new(worker)),
        ..Default::default()
    });
    let local = local_daemon(|o| o.engine = Some(Arc::new(engine))).await;
    let c = local.sdk().await;
    let chum = create(&c, "Ledger").await;
    let lesson = send(&c, &chum, "Let me teach you the quantity report.").await;
    let (_, invalid) = tokio::time::timeout(Duration::from_secs(10), results.recv())
        .await
        .unwrap()
        .unwrap();
    let (_, saved) = tokio::time::timeout(Duration::from_secs(10), results.recv())
        .await
        .unwrap()
        .unwrap();
    let (owner, tried) = tokio::time::timeout(Duration::from_secs(10), results.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(!invalid.ok, "{invalid:?}");
    assert!(saved.ok, "{saved:?}");
    assert!(tried.ok, "{tried:?}");
    assert_eq!(owner.session_id, lesson.session_id);

    let pin = SkillRef {
        chum_id: chum.clone(),
        name: SkillName::new("quantity-report").unwrap(),
        version: PositiveInt::new(1).unwrap(),
    };
    let detail = c.call::<SkillInspect>(pin.clone()).await.unwrap();
    assert_eq!(detail.skill.status, SkillStatus::Draft);
    assert!(detail.instructions.as_str().contains("Use the quantity file"));
    let list = c
        .call::<SkillListMethod>(SkillListParams {
            chum_id: chum.clone(),
            name: None,
        })
        .await
        .unwrap();
    assert_eq!(list.skills, vec![detail.skill]);
    assert!(
        local
            .daemon
            .repos
            .artifacts
            .get(&chum, &sha256_hex(b"12\n"))
            .unwrap()
            .is_none()
    );

    let other = send(&c, &chum, "Let me teach you something else.").await;
    assert_eq!(other.parked_session_id, Some(lesson.session_id));
    let (spec, rejected) = tokio::time::timeout(Duration::from_secs(10), results.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(spec.session_id, other.session_id);
    assert!(!rejected.ok, "{rejected:?}");
    assert!(
        local
            .daemon
            .skill_runner
            .as_ref()
            .unwrap()
            .check_fixtures(&chum, pin.name.as_str(), pin.version.get())
            .await
            .unwrap()
            .is_err()
    );
    c.close().await;
    local.stop().await;
}

fn install_report(local: &Local, chum: &ChumId, status: SkillStatus) -> SkillVersion {
    let package = draft();
    let meta: SkillMeta = serde_json::from_value(json!({
        "description": package["description"], "inputs": package["inputs"], "outputs": package["outputs"],
        "checks": package["checks"], "neededTools": package["neededTools"], "run": package["run"],
        "statusHistory": [], "provenance": []
    }))
    .unwrap();
    let mut files: std::collections::BTreeMap<_, _> = package["files"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(path, value)| (path.clone(), value.as_str().unwrap().as_bytes().to_vec()))
        .collect();
    files.insert("SKILL.md".into(), b"---\nname: quantity-report\ndescription: Report the supplied quantity.\n---\n\nUse the quantity file.\n".to_vec());
    let skill = SkillVersion {
        chum_id: chum.clone(),
        name: SkillName::new("quantity-report").unwrap(),
        version: PositiveInt::new(1).unwrap(),
        content_hash: openchums_store::skill_content_hash(&meta, &files).unwrap(),
        status,
        meta,
        created_at: local.clock.now(),
    };
    local.daemon.repos.skills.put(&skill, &files).unwrap();
    skill
}

async fn correct(
    c: &Client,
    chum: &ChumId,
    target: CorrectionTarget,
    text: &str,
    scope: Option<CorrectionScope>,
) -> ConversationSent {
    c.call::<ConversationCorrect>(ConversationCorrectParams {
        chum_id: chum.clone(),
        target,
        text: Text::new(text).unwrap(),
        scope,
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn s_112_corrections_are_scoped_by_runtime_and_keep_existing_pins() {
    use openchums_core::{message_text, plan_session, task_corrections};
    let local = local_daemon(|_| {}).await;
    let c = local.sdk().await;
    let chum = create(&c, "Ledger").await;
    let skill = install_report(&local, &chum, SkillStatus::Verified);
    let pin = SkillPin {
        name: skill.name.clone(),
        version: skill.version,
    };
    let now = local.clock.now();
    let id = TaskId::new("task_corret").unwrap();
    let session_id = SessionId::new("ses_corret").unwrap();
    let task: Task = serde_json::from_value(json!({
        "id":id, "chumId":chum, "title":"Daily report", "idempotencyKey":"correction-test", "state":"waiting_input",
        "skillPin":pin, "ownerSessionId":session_id, "leases":[], "budget":{}, "routePolicy":{},
        "createdAt":now, "updatedAt":now,
    })).unwrap();
    let session = plan_session(session_id, &chum, SessionKind::Task, Some(&task), None, now);
    local.daemon.repos.tasks.insert_if_new(&task).unwrap();
    local.daemon.repos.sessions.insert(&session).unwrap();
    let target = CorrectionTarget::Task { task_id: id.clone() };
    let unclear = correct(&c, &chum, target.clone(), "Use cases instead of items.", None).await;
    assert_eq!(
        message_text(&unclear.reply.unwrap()),
        "Should that apply this time only, or every time?"
    );
    assert_eq!(local.daemon.repos.tasks.get(&id).unwrap().unwrap(), task);
    assert_eq!(
        local.daemon.repos.skills.list(&chum, None).unwrap(),
        vec![skill.clone()]
    );

    let one_off = c
        .call::<ConversationSend>(ConversationSendParams {
            chum_id: chum.clone(),
            task_id: Some(id.clone()),
            text: Text::new("Only for today, show cases.").unwrap(),
        })
        .await
        .unwrap();
    assert_eq!(one_off.route, ConversationRoute::Task);
    assert_eq!(one_off.session_id, session.id);
    let current = local.daemon.repos.tasks.get(&id).unwrap().unwrap();
    assert_eq!(current.skill_pin.as_ref(), Some(&pin));
    assert_eq!(task_corrections(&current)[0].text, "Only for today, show cases.");
    assert_eq!(
        task_corrections(&current)[0].message_id,
        one_off.message.id.to_string()
    );

    let revised = correct(
        &c,
        &chum,
        target,
        "Use cases instead of items.",
        Some(CorrectionScope::Standing),
    )
    .await;
    let versions = c
        .call::<SkillListMethod>(SkillListParams {
            chum_id: chum.clone(),
            name: None,
        })
        .await
        .unwrap()
        .skills;
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0], skill);
    assert_eq!(versions[1].status, SkillStatus::Draft);
    assert_ne!(versions[1].content_hash, versions[0].content_hash);
    assert_eq!(
        versions[1].meta.provenance[0].r#ref.as_str(),
        revised.session_id.as_str()
    );
    let detail = c
        .call::<SkillInspect>(SkillRef {
            chum_id: chum.clone(),
            name: skill.name,
            version: versions[1].version,
        })
        .await
        .unwrap();
    assert!(
        detail
            .instructions
            .as_str()
            .contains("Use cases instead of items.")
    );
    assert!(!detail.instructions.as_str().contains("Only for today"));
    assert_eq!(
        local.daemon.repos.tasks.get(&id).unwrap().unwrap().skill_pin,
        Some(pin)
    );

    let subject_key = SubjectKey::new("report.display").unwrap();
    let preference = CorrectionTarget::Preference {
        subject_key: subject_key.clone(),
    };
    let first = correct(&c, &chum, preference.clone(), "I like tables.", None).await;
    assert_eq!(
        message_text(&first.reply.unwrap()),
        "I'll remember that preference."
    );
    let memory = local
        .daemon
        .repos
        .memories
        .active_for(&chum, subject_key.as_str())
        .unwrap()
        .unwrap();
    assert_eq!(memory.kind, MemoryKind::Preference);
    assert_eq!(memory.epistemic, EpistemicLabel::UserStated);
    assert_eq!(memory.provenance[0].r#ref.as_str(), first.message.id.as_str());
    correct(&c, &chum, preference, "I prefer plain text.", None).await;
    assert!(
        local
            .daemon
            .repos
            .memories
            .get(&memory.id)
            .unwrap()
            .unwrap()
            .superseded_by
            .is_some()
    );
    c.close().await;
    local.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn d_14_publication_and_verification_check_exact_fixtures_and_retain_failures() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let fail = Arc::new(AtomicBool::new(true));
    let failing_worker = fail.clone();
    let mut capabilities = fake_capabilities();
    capabilities.sandbox.workers_enforced = true;
    let engine = FakeEngine::new(FakeEngineOptions {
        capabilities: Some(capabilities),
        script: Arc::new(|input, _| {
            let mut steps = vec![];
            if input.text.contains("teach you") {
                let mut draft = draft();
                for (case, source) in [
                    ("second", "worked-example"),
                    ("third", "next-run"),
                    ("fourth", "later-run"),
                ] {
                    let files = draft["files"].as_object_mut().unwrap();
                    files.insert(
                        format!("fixtures/{case}/fixture.json"),
                        json!(json!({"source":source}).to_string()),
                    );
                    files.insert(format!("fixtures/{case}/inputs/quantity"), json!("12\n"));
                    files.insert(format!("fixtures/{case}/expected/report"), json!("12\n"));
                }
                steps.push(call("chum.skill.draft", draft));
            }
            steps.push(FakeStep::Say("The report draft is ready for your review.".into()));
            steps
        }),
        invoke_tool: Some(mcp_tool_invoker()),
        worker: Some(Arc::new(move |spec, command| {
            let result = worker(spec, command);
            if let [name, _, output] = command
                && name == "report-fixture"
                && failing_worker.load(Ordering::SeqCst)
            {
                std::fs::write(
                    std::path::Path::new(spec.workspace_dir.as_str()).join(output),
                    "wrong\n",
                )
                .unwrap();
            }
            result
        })),
        ..Default::default()
    });
    let local = local_daemon(|o| o.engine = Some(Arc::new(engine))).await;
    let c = local.sdk().await;
    let chum = create(&c, "Ledger").await;
    let sent = send(&c, &chum, "Let me teach you the quantity report.").await;
    let r = SkillRef {
        chum_id: chum.clone(),
        name: SkillName::new("quantity-report").unwrap(),
        version: PositiveInt::new(1).unwrap(),
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        while c.call::<SkillInspect>(r.clone()).await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let failed_publish = c.call::<SkillPublish>(r.clone()).await.unwrap_err();
    assert!(
        failed_publish.to_string().contains("fixtures must pass"),
        "{failed_publish}"
    );
    let detail = c.call::<SkillInspect>(r.clone()).await.unwrap();
    assert_eq!(detail.skill.status, SkillStatus::Draft);
    assert_eq!(
        local.daemon.repos.sessions.get_foreground(&chum).unwrap(),
        Some(sent.session_id.clone())
    );
    fail.store(false, Ordering::SeqCst);
    assert_eq!(
        c.call::<SkillPublish>(r.clone()).await.unwrap().status,
        SkillStatus::Provisional
    );
    assert_eq!(
        local
            .daemon
            .repos
            .sessions
            .get(&sent.session_id)
            .unwrap()
            .unwrap()
            .state,
        SessionState::Closed
    );

    let mismatched = c
        .call::<SkillFixtureAttest>(SkillFixtureAttestParams {
            skill: r.clone(),
            case: Text::new("first").unwrap(),
            source: Text::new("invented-source").unwrap(),
        })
        .await;
    assert!(mismatched.is_err());
    for (case, source) in [
        ("first", "worked-example"),
        ("second", "worked-example"),
        ("third", "next-run"),
    ] {
        c.call::<SkillFixtureAttest>(SkillFixtureAttestParams {
            skill: r.clone(),
            case: Text::new(case).unwrap(),
            source: Text::new(source).unwrap(),
        })
        .await
        .unwrap();
    }
    let duplicate = c.call::<SkillConfirm>(r.clone()).await.unwrap_err();
    assert!(duplicate.to_string().contains("(have 2)"), "{duplicate}");
    c.call::<SkillFixtureAttest>(SkillFixtureAttestParams {
        skill: r.clone(),
        case: Text::new("fourth").unwrap(),
        source: Text::new("later-run").unwrap(),
    })
    .await
    .unwrap();
    let still_failed = c.call::<SkillConfirm>(r.clone()).await.unwrap_err();
    assert!(
        still_failed
            .to_string()
            .contains("a run of this version has failed"),
        "{still_failed}"
    );
    assert!(!still_failed.to_string().contains("(have "), "{still_failed}");

    let pin = SkillPin {
        name: r.name.clone(),
        version: r.version,
    };
    correct(
        &c,
        &chum,
        CorrectionTarget::Skill { skill: pin },
        "From now on, describe quantities as items.",
        None,
    )
    .await;
    let revised = SkillRef {
        version: PositiveInt::new(2).unwrap(),
        ..r
    };
    let published = c.call::<SkillPublish>(revised.clone()).await.unwrap();
    assert_eq!(published.status, SkillStatus::Provisional);
    let detail = c.call::<SkillInspect>(revised.clone()).await.unwrap();
    assert!(detail.readiness.ready, "{detail:?}");
    assert_eq!(detail.readiness.missing, ["the user has not confirmed"]);
    assert_eq!(
        c.call::<SkillConfirm>(revised.clone()).await.unwrap().status,
        SkillStatus::Verified
    );
    let verified = c.call::<SkillInspect>(revised).await.unwrap();
    assert!(verified.readiness.ready && verified.readiness.missing.is_empty());
    c.close().await;
    local.stop().await;
}

fn report_engine(script: FakeScript) -> FakeEngineOptions {
    let mut capabilities = fake_capabilities();
    capabilities.sandbox.workers_enforced = true;
    FakeEngineOptions {
        script,
        capabilities: Some(capabilities),
        worker: Some(Arc::new(worker)),
        invoke_tool: Some(mcp_tool_invoker()),
        ..Default::default()
    }
}

async fn report_version(c: &Client, chum: &ChumId, version: u64) -> SkillRef {
    let r = SkillRef {
        chum_id: chum.clone(),
        name: SkillName::new("quantity-report").unwrap(),
        version: PositiveInt::new(version).unwrap(),
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        while c.call::<SkillInspect>(r.clone()).await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("report draft was not saved");
    r
}

fn run_report() -> FakeStep {
    call(
        "chum.skill.run",
        json!({"inputs":{"quantity":{"artifact":sha256_hex(b"36\n")}}}),
    )
}

fn store_work_input(local: &Local, chum: &ChumId) {
    local
        .daemon
        .repos
        .artifacts
        .put(
            chum,
            b"36\n",
            &openchums_core::ArtifactMetadata {
                media_type: MediaType::new("text/plain").unwrap(),
                provenance: ArtifactProvenance {
                    inputs: vec![],
                    skill: None,
                    script_hash: None,
                    task_id: None,
                    tainted: false,
                },
                created_at: local.clock.now(),
            },
        )
        .unwrap();
}

fn start_report() -> FakeStep {
    call(
        "chum.task.start",
        json!({"skill":"quantity-report","title":"Daily quantity report","request":"Run the daily quantity report."}),
    )
}

fn wait_on_report_input() -> FakeStep {
    call(
        "chum.task.update",
        json!({"status":"waiting_input","summary":"Which unit should the report display?"}),
    )
}

async fn task_in(c: &Client, chum: &ChumId, state: TaskState) -> Task {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let tasks = c
                .call::<TaskListMethod>(TaskListParams {
                    chum_id: Some(chum.clone()),
                    states: Some(vec![state]),
                })
                .await
                .unwrap();
            if let Some(task) = tasks.tasks.into_iter().next() {
                return task;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no report task reached {state:?}"))
}

async fn answer_report(c: &Client, task: &Task, text: &str) -> ConversationSent {
    c.call::<ConversationSend>(ConversationSendParams {
        chum_id: task.chum_id.clone(),
        text: Text::new(text).unwrap(),
        task_id: Some(task.id.clone()),
    })
    .await
    .unwrap()
}

async fn teach_report(c: &Client, chum: &ChumId) -> (ConversationSent, SkillVersion) {
    let lesson = send(
        c,
        chum,
        "Let me teach you the quantity report. Copy the item count and check that the report is present.",
    )
    .await;
    let r = report_version(c, chum, 1).await;
    let published = c.call::<SkillPublish>(r).await.unwrap();
    (lesson, published)
}

async fn fire_report_deadline(local: &Local, chum: &ChumId) -> TriggerId {
    let id = local.daemon.ids.next::<TriggerId>().unwrap();
    let trigger: Trigger = serde_json::from_value(json!({
        "id": id, "chumId": chum, "title": "Daily quantity report", "skill": "quantity-report",
        "spec": {"kind":"deadline","at":local.clock.now().get()+1000,"leadMs":0},
    }))
    .unwrap();
    local.daemon.repos.triggers.insert(&trigger).unwrap();
    local.daemon.scheduler.start().unwrap();
    local.clock.advance(1000).await;
    id
}

fn lesson_writes_report() -> FakeScript {
    Arc::new(|_, ctx| {
        assert_eq!(ctx.spec.kind, SessionKind::Learning);
        vec![
            call("chum.skill.draft", draft()),
            FakeStep::Say("The quantity report draft is ready.".into()),
        ]
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn sc_16_teaching_a_report_produces_a_provisional_skill_with_passing_fixtures() {
    let local =
        local_daemon(|o| o.engine = Some(Arc::new(FakeEngine::new(report_engine(lesson_writes_report())))))
            .await;
    let c = local.sdk().await;
    let chum = create(&c, "Ledger").await;
    let (lesson, published) = teach_report(&c, &chum).await;
    assert_eq!(published.status, SkillStatus::Provisional);
    let detail = c
        .call::<SkillInspect>(SkillRef {
            chum_id: chum.clone(),
            name: published.name,
            version: published.version,
        })
        .await
        .unwrap();
    assert!(!detail.readiness.ready);
    let history = c
        .call::<ConversationHistoryMethod>(ConversationHistoryParams {
            chum_id: chum.clone(),
            after_seq: None,
            limit: None,
        })
        .await
        .unwrap();
    assert!(history.foreground_session_id.is_none());
    assert!(
        history.messages.iter().any(|m| m.session_id == lesson.session_id
            && openchums_core::message_text(m).contains("as provisional"))
    );
    let evidence = local
        .daemon
        .repos
        .audit
        .list(Some(&openchums_core::AuditFilter {
            what: Some(openchums_core::FIXTURE_AUDIT_VERB.into()),
            since: None,
        }))
        .unwrap();
    assert_eq!(evidence.len(), 1);
    assert_eq!(evidence[0].refs["check:nonempty"].as_str(), "pass");
    assert_eq!(evidence[0].refs["expected"].as_str(), "match");
    c.close().await;
    local.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sc_17_a_one_time_correction_changes_only_the_current_task() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let mut options = report_engine(Arc::new(|input, ctx| match ctx.spec.kind {
        SessionKind::Conversation => vec![start_report(), FakeStep::Say("I'll run it.".into())],
        SessionKind::Task if ctx.turn_index == 0 => vec![
            wait_on_report_input(),
            call("chum.memory.search", json!({"query":"previous preferences"})),
        ],
        SessionKind::Task => {
            assert!(input.text.contains("User corrections for this task only:"));
            assert!(
                input
                    .text
                    .contains("Only for today, display the quantity in cases.")
            );
            vec![
                run_report(),
                FakeStep::Say("The report is ready in cases for today's task.".into()),
            ]
        }
        other => panic!("unexpected {other:?} turn"),
    }));
    let (started, proceed, invoke) = (entered.clone(), release.clone(), mcp_tool_invoker());
    options.invoke_tool = Some(Arc::new(move |spec, name, args| {
        let (started, proceed, invoke) = (started.clone(), proceed.clone(), invoke.clone());
        Box::pin(async move {
            if name == "chum.memory.search" {
                started.notify_one();
                proceed.notified().await;
            }
            invoke(spec, name, args).await
        })
    }));
    let local = local_daemon(|o| o.engine = Some(Arc::new(FakeEngine::new(options)))).await;
    let c = local.sdk().await;
    let chum = create(&c, "Ledger").await;
    let skill = install_report(&local, &chum, SkillStatus::Verified);
    store_work_input(&local, &chum);
    send(&c, &chum, "Run the quantity report.").await;
    tokio::time::timeout(Duration::from_secs(10), entered.notified())
        .await
        .unwrap();
    let waiting = task_in(&c, &chum, TaskState::WaitingInput).await;
    let sent = answer_report(&c, &waiting, "Only for today, display the quantity in cases.").await;
    assert_eq!(task_in(&c, &chum, TaskState::WaitingInput).await.id, waiting.id);
    release.notify_one();
    let done = task_in(&c, &chum, TaskState::Succeeded).await;
    assert_eq!(done.id, waiting.id);
    assert_eq!(
        openchums_core::task_corrections(&done)[0].message_id,
        sent.message.id.to_string()
    );
    assert!(done.outcome.unwrap().summary.contains("in cases"));
    assert_eq!(local.daemon.repos.skills.list(&chum, None).unwrap(), vec![skill]);
    c.close().await;
    local.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sc_18_due_work_runs_in_a_separate_session_while_the_lesson_is_busy() {
    use std::sync::Mutex;
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let specs: Arc<Mutex<Vec<SessionSpec>>> = Arc::default();
    let seen = specs.clone();
    let mut options = report_engine(Arc::new(move |_, ctx| {
        seen.lock().unwrap().push(ctx.spec.clone());
        match ctx.spec.kind {
            SessionKind::Learning => vec![
                call("chum.memory.search", json!({"query":"examples"})),
                FakeStep::Say("Let's work through an example.".into()),
            ],
            SessionKind::Task => vec![
                run_report(),
                FakeStep::Say("The scheduled report is done.".into()),
            ],
            other => panic!("unexpected {other:?} turn"),
        }
    }));
    let (started, proceed, invoke) = (entered.clone(), release.clone(), mcp_tool_invoker());
    options.invoke_tool = Some(Arc::new(move |spec, name, args| {
        let (started, proceed, invoke) = (started.clone(), proceed.clone(), invoke.clone());
        Box::pin(async move {
            if spec.kind == SessionKind::Learning {
                started.notify_one();
                proceed.notified().await;
            }
            invoke(spec, name, args).await
        })
    }));
    let local = local_daemon(|o| o.engine = Some(Arc::new(FakeEngine::new(options)))).await;
    let c = local.sdk().await;
    let chum = create(&c, "Ledger").await;
    let skill = install_report(&local, &chum, SkillStatus::Verified);
    store_work_input(&local, &chum);
    let lesson = send(&c, &chum, "Let me teach you a stock check.").await;
    tokio::time::timeout(Duration::from_secs(10), entered.notified())
        .await
        .unwrap();
    let trigger = fire_report_deadline(&local, &chum).await;
    let done = task_in(&c, &chum, TaskState::Succeeded).await;
    assert_eq!(done.trigger_id, Some(trigger));
    assert_eq!(
        done.skill_pin,
        Some(SkillPin {
            name: skill.name,
            version: skill.version
        })
    );
    assert_eq!(
        local.daemon.repos.sessions.get_foreground(&chum).unwrap(),
        Some(lesson.session_id.clone())
    );
    {
        let specs = specs.lock().unwrap();
        let [learning, job] = specs.as_slice() else {
            panic!("wrong number of sessions")
        };
        assert_eq!(learning.session_id, lesson.session_id);
        assert_eq!(job.kind, SessionKind::Task);
        assert_ne!(job.workspace_dir, learning.workspace_dir);
        assert_ne!(
            job.gateway.as_ref().unwrap().token,
            learning.gateway.as_ref().unwrap().token
        );
    }
    release.notify_one();
    c.close().await;
    local.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sc_19_in_flight_work_executes_the_original_pin_after_a_revision_is_published() {
    use std::sync::Mutex;
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let calls: Arc<Mutex<Vec<(SessionKind, String)>>> = Arc::default();
    let seen = calls.clone();
    let mut options = report_engine(Arc::new(|_, ctx| match ctx.spec.kind {
        SessionKind::Conversation => vec![start_report(), FakeStep::Say("I'll run it.".into())],
        SessionKind::Task => vec![
            call("chum.memory.search", json!({"query":"report notes"})),
            run_report(),
            FakeStep::Say("This report is ready.".into()),
        ],
        SessionKind::Learning => {
            let mut revision = draft();
            revision["instructions"] = json!("Use the revised routine for future work.");
            revision["run"]["command"][0] = json!("report-v2");
            revision["files"]["scripts/report.txt"] = json!("A different script revision.");
            vec![
                call("chum.skill.draft", revision),
                FakeStep::Say("I drafted the revision.".into()),
            ]
        }
        other => panic!("unexpected {other:?} turn"),
    }));
    options.worker = Some(Arc::new(move |spec, command| {
        seen.lock().unwrap().push((spec.kind, command[0].clone()));
        let mut command = command.to_vec();
        if command[0] == "report-v2" {
            command[0] = "report-fixture".into();
        }
        worker(spec, &command)
    }));
    let (started, proceed, invoke) = (entered.clone(), release.clone(), mcp_tool_invoker());
    options.invoke_tool = Some(Arc::new(move |spec, name, args| {
        let (started, proceed, invoke) = (started.clone(), proceed.clone(), invoke.clone());
        Box::pin(async move {
            if spec.kind == SessionKind::Task && name == "chum.memory.search" {
                started.notify_one();
                proceed.notified().await;
            }
            invoke(spec, name, args).await
        })
    }));
    let local = local_daemon(|o| o.engine = Some(Arc::new(FakeEngine::new(options)))).await;
    let c = local.sdk().await;
    let chum = create(&c, "Ledger").await;
    let skill = install_report(&local, &chum, SkillStatus::Verified);
    store_work_input(&local, &chum);
    send(&c, &chum, "Run the quantity report.").await;
    tokio::time::timeout(Duration::from_secs(10), entered.notified())
        .await
        .unwrap();
    let running = task_in(&c, &chum, TaskState::Running).await;
    correct(
        &c,
        &chum,
        CorrectionTarget::Task {
            task_id: running.id.clone(),
        },
        "From now on, revise how the routine handles units.",
        None,
    )
    .await;
    let revision = c
        .call::<SkillPublish>(report_version(&c, &chum, 3).await)
        .await
        .unwrap();
    assert_ne!(revision.content_hash, skill.content_hash);
    assert_eq!(task_in(&c, &chum, TaskState::Running).await.id, running.id);
    release.notify_one();
    let done = task_in(&c, &chum, TaskState::Succeeded).await;
    assert_eq!(done.id, running.id);
    assert_eq!(done.skill_pin, running.skill_pin);
    assert_eq!(done.skill_pin.unwrap().version, skill.version);
    let recorded = calls.lock().unwrap().clone();
    assert!(recorded.contains(&(SessionKind::Learning, "report-v2".into())));
    assert!(recorded.contains(&(SessionKind::Task, "report-fixture".into())));
    assert!(!recorded.contains(&(SessionKind::Task, "report-v2".into())));
    c.close().await;
    local.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sc_20_an_unattended_provisional_trigger_is_refused_and_requests_verification() {
    let engine = FakeEngine::new(report_engine(lesson_writes_report()));
    let model = engine.clone();
    let local = local_daemon(|o| o.engine = Some(Arc::new(engine))).await;
    let c = local.sdk().await;
    let chum = create(&c, "Ledger").await;
    let (lesson, published) = teach_report(&c, &chum).await;
    let trigger = fire_report_deadline(&local, &chum).await;
    let blocked = task_in(&c, &chum, TaskState::Blocked).await;
    assert_eq!(blocked.trigger_id, Some(trigger));
    assert_eq!(
        blocked.skill_pin,
        Some(SkillPin {
            name: published.name,
            version: published.version
        })
    );
    assert_eq!(
        blocked.blocked.unwrap().reason,
        BlockedReason::SkillVerificationRequired
    );
    let alerts = c
        .call::<AlertListMethod>(AlertListParams {
            chum_id: chum.clone(),
            states: None,
        })
        .await
        .unwrap();
    assert_eq!(alerts.alerts.len(), 1);
    assert_eq!(alerts.alerts[0].task_id.as_ref(), Some(&blocked.id));
    assert!(alerts.alerts[0].body.as_str().contains("Verify it"));
    assert!(
        model
            .calls()
            .iter()
            .all(|call| call.session_id == lesson.session_id)
    );
    assert!(
        local
            .daemon
            .repos
            .sessions
            .list_by_task(&blocked.id)
            .unwrap()
            .is_empty()
    );
    let actions = c
        .call::<ActionListMethod>(ActionListParams {
            chum_id: Some(chum),
            states: Some(openchums_core::ALL_ACTION_STATES.to_vec()),
        })
        .await
        .unwrap();
    assert!(actions.actions.is_empty());
    c.close().await;
    local.stop().await;
}
