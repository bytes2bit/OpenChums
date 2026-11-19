//! S-102: the attended daily quantity report of SPEC §14.1, end to end. The user asks in `openchums chat`;
//! the Chum starts a task on the example skill; the task session stages the movements file from the
//! user's folder, runs the skill (its real scripts, on this host), reads the report and the anomalies,
//! presents them and proposes saving and drafting, then sending, each a separate action through the real
//! gateway and §10 policy that the user approves with `openchums approve`. Fake engine (scripted turns),
//! in-process files and mail connectors (ADR-0032). Unix only: the stand-in scripts are POSIX `sh`/`awk`.
#![cfg(unix)]
use base64::{Engine, engine::general_purpose::STANDARD};
use openchums_cli::*;
use openchums_core::*;
use openchums_daemon::*;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_testkit::{FakeConnector, host_worker, load_skill_package, repository_skills_dir};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

const SKILL: &str = "example-quantity-report";
const CASE: &str = "item-overdrawn";
const BOSS: &str = "boss@example.test";

fn env() -> Env {
    Env {
        openchums_home: None,
        user_home: None,
        configure: None,
        stop: None,
        input: Box::new(std::io::Cursor::new(Vec::new())),
        reply_wait: Duration::from_secs(10),
    }
}

async fn ok(home: &Path, args: &[&str]) -> String {
    let mut all = vec!["--home".to_owned(), home.display().to_string()];
    all.extend(args.iter().map(|s| s.to_string()));
    let mut out = Vec::new();
    let r = run(&all, env(), &mut out).await;
    let out = String::from_utf8(out).unwrap();
    if let Err(e) = r {
        panic!("{args:?} failed: {}\n{out}", e.message);
    }
    out
}

fn fixture(file: &str) -> Vec<u8> {
    std::fs::read(
        repository_skills_dir()
            .join(SKILL)
            .join("fixtures")
            .join(CASE)
            .join(file),
    )
    .unwrap()
}

fn text(file: &str) -> String {
    String::from_utf8(fixture(file)).unwrap()
}

/// The user's folders, served as the `files` connector: `stage` returns a file from the input folder as
/// an embedded resource, `create` writes a new file and never overwrites.
struct Folders {
    calls: Mutex<Vec<ConnectorToolCall>>,
}

impl ConnectorClient for Folders {
    fn call_tool(&self, call: ConnectorToolCall) -> BoxFuture<'_, PortResult<ToolCallResult>> {
        self.calls.lock().unwrap().push(call.clone());
        let path = PathBuf::from(call.arguments["path"].as_str().unwrap_or_default());
        let result = match call.tool.as_str() {
            "stage" => {
                let bytes = std::fs::read(&path).unwrap();
                ToolCallResult {
                    content: vec![
                        json!({"type": "text", "text": format!("Staged {}.", path.display())}),
                        json!({"type": "resource", "resource": {"uri": format!("file://{}", path.display()),
                            "mimeType": "text/csv", "blob": STANDARD.encode(bytes)}}),
                    ],
                    is_error: false,
                    structured_content: None,
                }
            }
            "create" => {
                assert!(!path.exists(), "create never overwrites");
                std::fs::write(&path, call.arguments["content"].as_str().unwrap()).unwrap();
                ToolCallResult {
                    content: vec![json!({"type": "text", "text": format!("Created {}.", path.display())})],
                    is_error: false,
                    structured_content: None,
                }
            }
            other => panic!("unexpected files.{other}"),
        };
        Box::pin(async move { Ok(result) })
    }
    fn reconcile(&self, _: ConnectorToolCall) -> BoxFuture<'_, PortResult<ReconcileOutcome>> {
        Box::pin(async { Ok(ReconcileOutcome::Unknown) })
    }
}

fn tool(name: &str, effect: &str, dest: Option<&str>) -> ToolDescriptor {
    let mut v =
        json!({"name": name, "description": name, "inputSchema": {"type": "object"}, "effect": effect});
    if let Some(d) = dest {
        v["destinationParams"] = json!([d]);
    }
    serde_json::from_value(v).unwrap()
}

fn call(tool: &str, args: Value) -> FakeStep {
    FakeStep::Call {
        tool: tool.into(),
        args: args.as_object().unwrap().clone(),
    }
}

/// What the model does in each session, scripted. The hashes it names are those of the bytes it was
/// shown: the staged movements, the period it stored, and the outputs the skill reported.
fn script(inbox: PathBuf, reports: PathBuf) -> FakeScript {
    Arc::new(move |input: &TurnInput, ctx: &FakeTurnContext| {
        let movements = fixture("inputs/movements");
        let period = text("inputs/period");
        let report = text("expected/report.csv");
        let anomalies = text("expected/anomalies.txt");
        let saved = reports.join("quantity-2026-11-17.csv");
        if ctx.spec.kind == SessionKind::Conversation {
            return vec![
                call(
                    "chum.task.start",
                    json!({"skill": SKILL, "title": "Today's quantity report",
                        "request": "Let's do today's quantity report."}),
                ),
                FakeStep::Say(
                    "I've started today's quantity report as a task. I'll check the movements file, run the \
                     report and show you the result before anything is saved or sent."
                        .into(),
                ),
            ];
        }
        if input.text.contains("mail.send") {
            return vec![
                call(
                    "chum.task.update",
                    json!({"status": "succeeded",
                        "summary": format!("Saved the report to {}, drafted it and sent it to {BOSS}.", saved.display())}),
                ),
                FakeStep::Say("Done: saved, drafted and sent.".into()),
            ];
        }
        if input.text.contains("What became of your actions") {
            // The draft's ID is the connector's own; the model learns it only from the draft's result,
            // which reaches the task when it resumes after the approval (S-102c).
            let draft_id = input
                .text
                .split("The draft ID is ")
                .nth(1)
                .and_then(|rest| rest.split('.').next())
                .expect("the draft's result reached the resumed task")
                .to_owned();
            return vec![
                call("mail.send", json!({"to": BOSS, "draftId": draft_id})),
                FakeStep::Say(format!(
                    "The report is saved and the draft is ready. Sending it to {BOSS} waits for your approval."
                )),
            ];
        }
        vec![
            call(
                "files.stage",
                json!({"path": inbox.join("movements-2026-11-17.csv").display().to_string()}),
            ),
            call(
                "chum.artifact.put",
                json!({"mediaType": "text/plain", "text": period}),
            ),
            call(
                "chum.skill.run",
                json!({"inputs": {
                    "movements": {"artifact": sha256_hex(&movements)},
                    "period": {"artifact": sha256_hex(&period)}
                }}),
            ),
            call("chum.artifact.get", json!({"sha256": sha256_hex(&report)})),
            call("chum.artifact.get", json!({"sha256": sha256_hex(&anomalies)})),
            // The report goes into both actions by reference, never retyped (S-102j, ADR-0060).
            call(
                "files.create",
                json!({"path": saved.display().to_string(),
                    "content": format!("{{{{artifact:{}}}}}", sha256_hex(&report))}),
            ),
            call(
                "mail.draft.create",
                json!({"to": BOSS, "subject": "Quantity report 2026-11-17",
                    "body": format!("Today's report:\n\n{{{{artifact:{}}}}}", sha256_hex(&report))}),
            ),
            FakeStep::Say(format!(
                "Today's quantity report for {} is ready; all four checks passed.\n\n{report}\nAnomalies:\n{anomalies}\n\
                 I'd like to save it to {} and create an email draft to {BOSS}. Each waits for your approval.",
                period.trim(),
                saved.display()
            )),
        ]
    })
}

async fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    for _ in 0..1000 {
        if let Some(v) = f() {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread")]
async fn s_102_the_user_asks_for_the_report_in_chat_and_approves_each_action_separately() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let inbox = temp.path().join("inbox");
    let reports = temp.path().join("reports");
    for d in [&home, &inbox, &reports] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(
        home.join("config.toml"),
        "[runtime]\nlisten = \"127.0.0.1:0\"\n\n[secrets]\nstore = \"file\"\n",
    )
    .unwrap();
    std::fs::write(
        inbox.join("movements-2026-11-17.csv"),
        fixture("inputs/movements"),
    )
    .unwrap();
    ok(&home, &["init"]).await;

    let mut caps = fake_capabilities();
    caps.sandbox = serde_json::from_value(json!({"workersEnforced": true, "detail": "test"})).unwrap();
    let engine = FakeEngine::new(FakeEngineOptions {
        script: script(inbox.clone(), reports.clone()),
        invoke_tool: Some(mcp_tool_invoker()),
        capabilities: Some(caps),
        worker: Some(host_worker()),
        ..Default::default()
    });
    let folders = Arc::new(Folders {
        calls: Mutex::default(),
    });
    let mail = Arc::new(FakeConnector::new());
    // An opaque ID that only the mail connector issues, unknown to the scripted model until the draft
    // exists.
    let draft_id = format!(
        "d-{}",
        &sha256_hex(format!("{:?}", std::time::SystemTime::now())).as_str()[..16]
    );
    mail.set_reply(Some(format!("Created the draft. The draft ID is {draft_id}.")));
    let mut o = DaemonOptions::new(&home);
    o.secrets_passphrase = Some("attended-test-passphrase-not-real".into());
    o.builtin_connectors = Some(temp.path().join("no-builtins"));
    o.log_sink = Some(Box::new(std::io::sink()));
    o.engine = Some(Arc::new(engine));
    o.in_process_connectors = vec![
        InProcessConnector {
            namespace: "files".into(),
            tools: vec![
                tool("files.stage", "read", None),
                tool("files.create", "external.reversible", Some("path")),
            ],
            client: folders.clone(),
        },
        InProcessConnector {
            namespace: "mail".into(),
            tools: vec![
                tool("mail.draft.create", "external.reversible", Some("to")),
                tool("mail.send", "external.irreversible", Some("to")),
            ],
            client: mail.clone(),
        },
    ];
    let daemon = Daemon::start(o).await.unwrap_or_else(|e| panic!("{}", e.message));
    let created = ok(
        &home,
        &[
            "chums",
            "create",
            "Ledger",
            "--timezone",
            "Europe/Paris",
            "--locale",
            "en-GB",
        ],
    )
    .await;
    let chum = ChumId::new(created.split('(').nth(1).unwrap().trim_end_matches(").\n")).unwrap();
    // The example skill, provisional: it runs only while the user attends (§9.2).
    let (meta, files) = load_skill_package(&repository_skills_dir().join(SKILL));
    let skill: SkillVersion = serde_json::from_value(json!({"chumId": chum, "name": SKILL, "version": 1,
        "contentHash": openchums_store::skill_content_hash(&meta, &files).unwrap(), "status": "provisional",
        "meta": meta, "createdAt": daemon.clock.now()}))
    .unwrap();
    daemon.repos.skills.put(&skill, &files).unwrap();

    // 1. The user asks in `openchums chat`; the conversation starts the task and says so.
    let said = ok(
        &home,
        &[
            "chat",
            "--chum",
            chum.as_str(),
            "let's do today's quantity report",
        ],
    )
    .await;
    assert!(
        said.contains("started today's quantity report as a task"),
        "{said}"
    );
    let repos = daemon.repos.clone();
    let tasks = |state: TaskState| repos.tasks.list_by_state(&[state], Some(&chum)).unwrap();
    let task = until("the task to wait for approval", || {
        tasks(TaskState::WaitingApproval).into_iter().next()
    })
    .await;
    assert_eq!(task.skill_pin.as_ref().unwrap().name.as_str(), SKILL);
    assert!(task.trigger_id.is_none());

    // 2-4. Inputs checked and the skill run by script; the outputs are stored with their provenance.
    let report = fixture("expected/report.csv");
    let stored = daemon
        .repos
        .artifacts
        .get(&chum, &sha256_hex(&report))
        .unwrap()
        .unwrap();
    let p = &stored.artifact.provenance;
    assert_eq!(p.task_id.as_ref(), Some(&task.id));
    assert_eq!(p.skill.as_ref().unwrap().name.as_str(), SKILL);
    assert_eq!(
        p.inputs,
        [
            sha256_hex(fixture("inputs/movements")),
            sha256_hex(fixture("inputs/period"))
        ]
    );
    let ran: Vec<_> = daemon
        .repos
        .audit
        .list(None)
        .unwrap()
        .into_iter()
        .filter(|e| e.what.as_str() == "skill.ran")
        .collect();
    assert_eq!(ran.len(), 1);

    // 5. The result and its anomalies are presented to the user before anything leaves the workspace.
    let history = daemon.repos.messages.list_by_chum(&chum, None, None).unwrap();
    let presented = history
        .iter()
        .filter(|m| m.role == MessageRole::Chum)
        .find_map(|m| match &m.content {
            MessageContent::Text { text } if text.as_str().contains("Anomalies:") => Some(text.to_string()),
            _ => None,
        })
        .expect("the task presented its result");
    assert!(
        presented.contains("pallets: 2 more out than in (in 4, out 6)"),
        "{presented}"
    );
    assert!(presented.contains("2026-11-17,TOTAL,204,176,28"), "{presented}");
    assert!(std::fs::read_dir(&reports).unwrap().next().is_none());
    assert!(mail.effects().is_empty());

    // 6. Each external action is its own approval: save and draft now, send after the draft exists.
    let listed = ok(&home, &["approve"]).await;
    let pending = |tool: &str| {
        daemon
            .repos
            .actions
            .list_by_state(&[ActionState::AwaitingApproval], Some(&chum))
            .unwrap()
            .into_iter()
            .find(|a| a.tool.as_str() == tool)
            .unwrap_or_else(|| panic!("{tool} is not waiting"))
    };
    let save = pending("files.create");
    let draft = pending("mail.draft.create");
    assert!(
        listed.contains(save.id.as_str()) && listed.contains(draft.id.as_str()),
        "{listed}"
    );
    assert_eq!(save.effect_class, EffectClass::ExternalReversible);
    // The staged file came from the user's folder: untrusted content, so the actions say so (§10.5).
    assert!(save.tainted && draft.tainted);
    let card = ok(&home, &["approve", save.id.as_str(), "--yes"]).await;
    assert!(card.contains("2026-11-17,pallets,4,6,-2"), "{card}");
    assert!(card.contains("succeeded"), "{card}");
    ok(&home, &["approve", draft.id.as_str(), "--yes"]).await;
    let saved = reports.join("quantity-2026-11-17.csv");
    assert_eq!(std::fs::read(&saved).unwrap(), report);

    let send = until("the send to wait", || {
        daemon
            .repos
            .actions
            .list_by_state(&[ActionState::AwaitingApproval], Some(&chum))
            .unwrap()
            .into_iter()
            .find(|a| a.tool.as_str() == "mail.send")
    })
    .await;
    assert_eq!(send.effect_class, EffectClass::ExternalIrreversible);
    assert_eq!(send.destination.as_ref().map(|d| d.as_str()), Some(BOSS));
    // The send names the draft the connector created, and needs its own approval bound to that payload.
    let card = ok(&home, &["approve", send.id.as_str()]).await;
    assert!(card.contains(&draft_id), "{card}");
    let sent: Vec<String> = mail.effects().iter().map(|c| c.tool.clone()).collect();
    assert_eq!(sent, ["draft.create"]);
    ok(&home, &["approve", send.id.as_str(), "--yes"]).await;

    let done = until("the task to finish", || {
        tasks(TaskState::Succeeded).into_iter().next()
    })
    .await;
    assert_eq!(done.id, task.id);
    let sent: Vec<String> = mail.effects().iter().map(|c| c.tool.clone()).collect();
    assert_eq!(sent, ["draft.create", "send"]);
    assert_eq!(
        mail.effects()[0].arguments["body"],
        json!(format!("Today's report:\n\n{}", text("expected/report.csv")))
    );
    // Both took the report by reference: the audit lists it after each payload's hash (ADR-0060).
    let report_hash = sha256_hex(&report);
    let took_report = daemon
        .repos
        .audit
        .list(None)
        .unwrap()
        .into_iter()
        .filter(|e| e.what.as_str() == "action.propose" && e.hashes.get(1) == Some(&report_hash))
        .count();
    assert_eq!(took_report, 2);
    assert_eq!(mail.effects()[1].arguments["draftId"], json!(draft_id));
    // Three distinct actions, each approved by the user and executed once.
    let all = daemon
        .repos
        .actions
        .list_by_state(&ALL_ACTION_STATES, Some(&chum))
        .unwrap();
    assert_eq!(all.len(), 3);
    assert!(all.iter().all(|a| a.state == ActionState::Succeeded));
    let shown = ok(&home, &["tasks", "show", task.id.as_str()]).await;
    assert!(shown.contains("succeeded"), "{shown}");
    let staged: Vec<String> = folders
        .calls
        .lock()
        .unwrap()
        .iter()
        .map(|c| c.tool.clone())
        .collect();
    assert_eq!(staged, ["stage", "create"]);
    daemon.shutdown().await;
}
