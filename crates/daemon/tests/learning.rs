//! Learning through the Client API and the session's real MCP gateway (SPEC §9.4).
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
        c.call::<SkillConfirm>(revised).await.unwrap().status,
        SkillStatus::Verified
    );
    c.close().await;
    local.stop().await;
}
