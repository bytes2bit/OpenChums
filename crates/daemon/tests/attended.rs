//! Attended skill tasks keep the user's own words (S-102b, §14.1, ADR-0055): the task a conversation
//! turn starts carries the exact messages that turn answered, whatever the Chum's summary left out, and
//! a message that arrives while the turn runs stays with the conversation.
mod common;
use common::*;
use openchums_core::*;
use openchums_daemon::InProcessConnector;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_testkit::{FakeConnector, load_skill_package, repository_skills_dir};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

const SKILL: &str = "example-quantity-report";
const ASKED: &str = "Let's do the daily quantity report for 2026-11-17. The movements CSV is at \
/srv/inbox/movements-2026-11-17.csv. Save the report to /srv/reports/quantity-2026-11-17.csv and \
email it to boss@example.test.";
const LATER: &str = "Also, the 2026-11-18 file is at /srv/inbox/movements-2026-11-18.csv.";

/// Every turn the engine saw: (kind, turn text).
type Seen = Arc<Mutex<Vec<(SessionKind, String)>>>;

fn call(tool: &str, args: serde_json::Value) -> FakeStep {
    FakeStep::Call {
        tool: tool.into(),
        args: args.as_object().unwrap().clone(),
    }
}

async fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    for _ in 0..2000 {
        if let Some(v) = f() {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread")]
async fn s_102b_a_task_carries_the_users_exact_words_and_not_a_message_sent_during_the_turn() {
    let seen: Seen = Arc::default();
    let s = seen.clone();
    let engine = FakeEngine::new(FakeEngineOptions {
        script: Arc::new(move |input: &TurnInput, ctx: &FakeTurnContext| {
            s.lock().unwrap().push((ctx.spec.kind, input.text.clone()));
            match ctx.spec.kind {
                // The first turn is slow, so the user's next message arrives while it runs. Its summary
                // leaves out the path, the day and the recipient.
                SessionKind::Conversation if input.text.contains(ASKED) => vec![
                    FakeStep::Wait(400),
                    call(
                        "chum.task.start",
                        json!({"skill": SKILL, "title": "Daily quantity report",
                            "request": "Prepare the daily quantity report and send it."}),
                    ),
                    FakeStep::Say("I've started the report as a task.".into()),
                ],
                SessionKind::Conversation => vec![FakeStep::Say("Noted.".into())],
                _ => vec![
                    call(
                        "chum.task.update",
                        json!({"status": "succeeded", "summary": "Read the brief."}),
                    ),
                    FakeStep::Say("Done.".into()),
                ],
            }
        }),
        invoke_tool: Some(mcp_tool_invoker()),
        ..Default::default()
    });
    let l = local_daemon(move |o| {
        o.engine = Some(Arc::new(engine));
        connectors(
            o,
            &Arc::new(FakeConnector::new()),
            &Arc::new(FakeConnector::new()),
        );
    })
    .await;
    let c = l.sdk().await;
    let chum = c
        .call::<ChumCreate>(ChumCreateParams {
            name: Text::new("Ledger").unwrap(),
            timezone: TimeZone::new("Europe/Paris").unwrap(),
            locale: Locale::new("en-GB").unwrap(),
            appearance: None,
        })
        .await
        .unwrap()
        .id;
    let (meta, files) = load_skill_package(&repository_skills_dir().join(SKILL));
    let skill: SkillVersion = serde_json::from_value(json!({"chumId": chum, "name": SKILL, "version": 1,
        "contentHash": openchums_store::skill_content_hash(&meta, &files).unwrap(), "status": "provisional",
        "meta": meta, "createdAt": l.clock.now()}))
    .unwrap();
    l.daemon.repos.skills.put(&skill, &files).unwrap();

    let send = |text: &'static str| {
        let c = &c;
        let chum = chum.clone();
        async move {
            c.call::<ConversationSend>(ConversationSendParams {
                chum_id: chum,
                text: Text::new(text).unwrap(),
                task_id: None,
            })
            .await
            .unwrap()
        }
    };
    send(ASKED).await;
    // The first turn has begun before the second message is stored.
    until("the first turn", || {
        seen.lock()
            .unwrap()
            .iter()
            .any(|(k, t)| *k == SessionKind::Conversation && t.contains(ASKED))
            .then_some(())
    })
    .await;
    send(LATER).await;

    let repos = l.daemon.repos.clone();
    let task = until("the task to finish", || {
        repos
            .tasks
            .list_by_state(&[TaskState::Succeeded], Some(&chum))
            .unwrap()
            .into_iter()
            .next()
    })
    .await;
    // The task carries the first message verbatim, attributed to it, and nothing from the later one.
    let messages = repos.messages.list_by_chum(&chum, None, None).unwrap();
    let asked = messages
        .iter()
        .find(|m| m.role == MessageRole::User && message_text(m) == ASKED)
        .unwrap();
    assert_eq!(
        task_user_words(&task),
        [TaskUserWords {
            message_id: asked.id.to_string(),
            text: ASKED.into()
        }]
    );
    assert_eq!(
        task_request(&task),
        Some("Prepare the daily quantity report and send it.")
    );
    // The task session's brief has the exact path, day and recipient, and not the later message.
    let brief = until("the task's first turn", || {
        seen.lock()
            .unwrap()
            .iter()
            .find(|(k, _)| *k == SessionKind::Task)
            .map(|(_, t)| t.clone())
    })
    .await;
    for exact in [
        "/srv/inbox/movements-2026-11-17.csv",
        "2026-11-17",
        "/srv/reports/quantity-2026-11-17.csv",
        "boss@example.test",
        asked.id.as_str(),
    ] {
        assert!(brief.contains(exact), "{exact} missing from:\n{brief}");
    }
    assert!(!brief.contains(LATER), "{brief}");
    // S-102f: the task follows its pinned skill, whose instructions and inputs it reads.
    for loaded in [
        "# Your task's skill: example-quantity-report@1",
        "- movements: ",
        "- period: ",
        "The runtime runs the checks and the script",
    ] {
        assert!(brief.contains(loaded), "{loaded} missing from:\n{brief}");
    }
    // The later message reached the conversation in a turn of its own.
    until("the later message's turn", || {
        seen.lock()
            .unwrap()
            .iter()
            .any(|(k, t)| *k == SessionKind::Conversation && t.contains(LATER) && !t.contains(ASKED))
            .then_some(())
    })
    .await;
    c.close().await;
    l.stop().await;
}

const BOSS: &str = "boss@example.test";
const REPORT: &str = "period,item,in,out,net\n2026-11-17,TOTAL,204,176,28\n";

fn tool(name: &str, effect: &str, dest: &str) -> ToolDescriptor {
    serde_json::from_value(
        json!({"name": name, "description": name, "inputSchema": {"type": "object"},
        "effect": effect, "destinationParams": [dest]}),
    )
    .unwrap()
}

/// The scripted model: the conversation starts the task; the task proposes the draft and the save;
/// once both are decided it sends the draft whose ID the draft's result gave it; then it reports.
fn report_engine(seen: Seen) -> Arc<FakeEngine> {
    Arc::new(FakeEngine::new(FakeEngineOptions {
        script: Arc::new(move |input: &TurnInput, ctx: &FakeTurnContext| {
            seen.lock().unwrap().push((ctx.spec.kind, input.text.clone()));
            if ctx.spec.kind == SessionKind::Conversation {
                return vec![
                    call(
                        "chum.task.start",
                        json!({"skill": SKILL, "title": "Daily quantity report", "request": "Send the report."}),
                    ),
                    FakeStep::Say("Started.".into()),
                ];
            }
            if input.text.contains("mail.send") {
                return vec![
                    call(
                        "chum.task.update",
                        json!({"status": "succeeded", "summary": "Sent."}),
                    ),
                    FakeStep::Say("Sent.".into()),
                ];
            }
            if input.text.contains("What became of your actions") {
                // Only the draft's result, read after the approval, names the draft.
                let Some(id) = input
                    .text
                    .split("The draft ID is ")
                    .nth(1)
                    .and_then(|rest| rest.split('.').next())
                else {
                    return vec![FakeStep::Say("I do not know the draft's ID.".into())];
                };
                return vec![
                    call("mail.send", json!({"to": BOSS, "draftId": id})),
                    FakeStep::Say("Sending waits for your approval.".into()),
                ];
            }
            vec![
                call(
                    "mail.draft.create",
                    json!({"to": BOSS, "subject": "Quantity report", "body": REPORT}),
                ),
                call(
                    "files.create",
                    json!({"path": "/srv/reports/quantity-2026-11-17.csv", "content": REPORT}),
                ),
                FakeStep::Say(format!(
                    "The report:\n{REPORT}Each action waits for your approval."
                )),
            ]
        }),
        invoke_tool: Some(mcp_tool_invoker()),
        ..Default::default()
    }))
}

fn connectors(
    o: &mut openchums_daemon::DaemonOptions,
    mail: &Arc<FakeConnector>,
    files: &Arc<FakeConnector>,
) {
    o.in_process_connectors = vec![
        InProcessConnector {
            namespace: "mail".into(),
            tools: vec![
                tool("mail.draft.create", "external.reversible", "to"),
                tool("mail.send", "external.irreversible", "to"),
            ],
            client: mail.clone(),
        },
        InProcessConnector {
            namespace: "files".into(),
            tools: vec![
                tool("files.stage", "read", "path"),
                tool("files.create", "external.reversible", "path"),
            ],
            client: files.clone(),
        },
    ];
}

/// Stores the example skill as version 1 of `chum`'s skill. Without `script`, its run spec is left out:
/// tests about approvals pin it so the task may propose actions without running it first, which only
/// skills that declare a script require (S-102i).
fn put_skill(l: &Local, chum: &ChumId, script: bool) {
    let (mut meta, pkg) = load_skill_package(&repository_skills_dir().join(SKILL));
    if !script {
        meta.run = None;
    }
    let skill: SkillVersion = serde_json::from_value(json!({"chumId": chum, "name": SKILL, "version": 1,
        "contentHash": openchums_store::skill_content_hash(&meta, &pkg).unwrap(), "status": "provisional",
        "meta": meta, "createdAt": l.clock.now()}))
    .unwrap();
    l.daemon.repos.skills.put(&skill, &pkg).unwrap();
}

#[tokio::test]
async fn s_102n_the_pinned_release_limits_mcp_discovery_and_direct_calls() {
    let mail = Arc::new(FakeConnector::new());
    let files = Arc::new(FakeConnector::new());
    let l = local_daemon(|o| {
        connectors(o, &mail, &files);
        o.in_process_connectors[1].tools[0].output_trust = Some(OutputTrust::Trusted);
        o.in_process_connectors[1]
            .tools
            .push(tool("files.peek", "read", "path"));
    })
    .await;
    let d = &l.daemon;
    let mut c = l.client().await;
    let chum: ChumId = serde_json::from_value(
        c.call(
            "chum.create",
            json!({"name":"Ledger", "timezone":"UTC", "locale":"en-GB"}),
        )
        .await["id"]
            .clone(),
    )
    .unwrap();
    put_skill(&l, &chum, true);
    let mut newer = d.repos.skills.get(&chum, SKILL, 1).unwrap().unwrap();
    let (_, pkg) = load_skill_package(&repository_skills_dir().join(SKILL));
    newer.version = PositiveInt::new(2).unwrap();
    newer.meta.needed_tools = vec![ToolName::new("files.peek").unwrap()];
    newer.content_hash = openchums_store::skill_content_hash(&newer.meta, &pkg).unwrap();
    d.repos.skills.put(&newer, &pkg).unwrap();
    let task: Task = serde_json::from_value(json!({"id":"task_000001", "chumId":chum,
        "idempotencyKey":"tool-surface", "title":"Report", "state":"queued", "leases":[],
        "budget":{}, "routePolicy":{}, "skillPin":{"name":SKILL,"version":1},
        "createdAt":l.clock.now(), "updatedAt":l.clock.now()}))
    .unwrap();
    d.repos.tasks.insert_if_new(&task).unwrap();
    let opened = d
        .gateway
        .open_session(openchums_gateway::GatewaySession {
            session_id: d.ids.next().unwrap(),
            chum_id: chum,
            kind: SessionKind::Task,
            task_id: Some(task.id),
        })
        .unwrap();
    let rpc = |method: &'static str, params: serde_json::Value| {
        let opened = &opened;
        async move {
            let value: serde_json::Value = reqwest::Client::new()
                .post(&opened.url)
                .bearer_auth(&opened.token)
                .header("Accept", "application/json, text/event-stream")
                .header("MCP-Protocol-Version", "2025-11-25")
                .json(&json!({"jsonrpc":"2.0", "id":1, "method":method, "params":params}))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            value["result"].clone()
        }
    };
    let listed = rpc("tools/list", json!({})).await;
    let names: Vec<_> = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"chum.skill.run"));
    assert!(names.contains(&"chum.task.update"));
    assert!(names.contains(&"chum.ask_user"));
    assert_eq!(
        names
            .iter()
            .copied()
            .filter(|name| !name.starts_with("chum."))
            .collect::<Vec<_>>(),
        ["files.create", "files.stage", "mail.draft.create", "mail.send"]
    );
    let refused = rpc(
        "tools/call",
        json!({"name":"files.peek", "arguments":{"path":"input.csv"}}),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(files.calls().is_empty());
    let allowed = rpc(
        "tools/call",
        json!({"name":"files.stage", "arguments":{"path":"input.csv"}}),
    )
    .await;
    assert_eq!(allowed["isError"], false, "{allowed}");
    assert_eq!(files.calls().len(), 1);
    l.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn s_102n_a_missing_required_tool_blocks_the_task_before_inference() {
    let seen: Seen = Arc::default();
    let l = local_daemon(|o| o.engine = Some(report_engine(seen.clone()))).await;
    let mut c = l.client().await;
    let chum: ChumId = serde_json::from_value(
        c.call(
            "chum.create",
            json!({"name":"Ledger", "timezone":"UTC", "locale":"en-GB"}),
        )
        .await["id"]
            .clone(),
    )
    .unwrap();
    put_skill(&l, &chum, true);
    c.call(
        "conversation.send",
        json!({"chumId":chum, "text":"Please send the report."}),
    )
    .await;
    let blocked = until("the task to be blocked", || {
        l.daemon
            .repos
            .tasks
            .list_by_state(&[TaskState::Blocked], Some(&chum))
            .unwrap()
            .into_iter()
            .next()
    })
    .await;
    let detail = c.call("task.get", json!({"taskId":blocked.id})).await;
    assert_eq!(
        detail["task"]["blocked"]["reason"], "connector_unavailable",
        "{detail}"
    );
    let message = detail["task"]["blocked"]["message"].as_str().unwrap();
    for named in ["files.stage", "files.create", "mail.draft.create", "mail.send"] {
        assert!(message.contains(named), "{message}");
    }
    assert!(
        l.daemon
            .repos
            .sessions
            .list_by_task(&blocked.id)
            .unwrap()
            .is_empty()
    );
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|(kind, _)| *kind != SessionKind::Task)
    );
    l.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn s_102c_the_resumed_task_sends_the_draft_the_connector_created_across_a_restart() {
    let seen: Seen = Arc::default();
    let engine = report_engine(seen.clone());
    let mail = Arc::new(FakeConnector::new());
    let files = Arc::new(FakeConnector::new());
    // An ID only the mail connector knows; the model learns it from the draft's result alone.
    let draft_id = format!(
        "d-{}",
        &sha256_hex(format!("{:?}", std::time::SystemTime::now())).as_str()[..16]
    );
    mail.set_reply(Some(format!(
        "Created the draft. The draft ID is {draft_id}. Token sk-live-0123456789abcdefghijklmnop."
    )));
    let (e, m, f) = (engine.clone(), mail.clone(), files.clone());
    let l = local_daemon(move |o| {
        o.engine = Some(e);
        connectors(o, &m, &f);
    })
    .await;
    let c = l.sdk().await;
    let chum = c
        .call::<ChumCreate>(ChumCreateParams {
            name: Text::new("Ledger").unwrap(),
            timezone: TimeZone::new("Europe/Paris").unwrap(),
            locale: Locale::new("en-GB").unwrap(),
            appearance: None,
        })
        .await
        .unwrap()
        .id;
    put_skill(&l, &chum, false);
    c.call::<ConversationSend>(ConversationSendParams {
        chum_id: chum.clone(),
        text: Text::new("Please do today's report and send it to boss@example.test.").unwrap(),
        task_id: None,
    })
    .await
    .unwrap();

    let repos = l.daemon.repos.clone();
    let waiting = |tool: &str| {
        repos
            .actions
            .list_by_state(&[ActionState::AwaitingApproval], Some(&chum))
            .unwrap()
            .into_iter()
            .find(|a| a.tool.as_str() == tool)
    };
    let draft = until("the draft to wait", || waiting("mail.draft.create")).await;
    let save = until("the save to wait", || waiting("files.create")).await;
    let approve = |a: Action| {
        let c = &c;
        async move {
            c.call::<ActionApprove>(ActionApproveParams {
                action_id: a.id.clone(),
                payload_hash: a.payload_hash.clone(),
            })
            .await
            .unwrap()
        }
    };
    // 1. The draft is approved and created once; the task still waits for the save.
    let created = approve(draft.clone()).await;
    assert_eq!(created.state, ActionState::Succeeded);
    assert_eq!(mail.effects().len(), 1);
    // Its result is kept with it: redacted, tainted (mail output is untrusted) and bound to its task.
    let kept = repos
        .artifacts
        .get(&chum, created.result_hash.as_ref().expect("the result is kept"))
        .unwrap()
        .unwrap();
    let text = String::from_utf8(kept.bytes.clone()).unwrap();
    assert!(text.contains(&draft_id), "{text}");
    assert!(!text.contains("sk-live-0123456789abcdefghijklmnop"), "{text}");
    assert!(kept.artifact.provenance.tainted);
    assert_eq!(kept.artifact.provenance.task_id.as_ref(), Some(&draft.task_id));
    assert_eq!(
        kept.artifact.provenance.inputs,
        std::slice::from_ref(&draft.payload_hash)
    );
    // No session has read it yet.
    assert!(!seen.lock().unwrap().iter().any(|(_, t)| t.contains(&draft_id)));

    // 2. A restart before the task resumes: the result survives in the store.
    c.close().await;
    let (e, m, f) = (engine.clone(), mail.clone(), files.clone());
    let l = l
        .restart(move |o| {
            o.engine = Some(e);
            connectors(o, &m, &f);
        })
        .await;
    let c = l.sdk().await;
    let repos = l.daemon.repos.clone();
    let waiting = |tool: &str| {
        repos
            .actions
            .list_by_state(&[ActionState::AwaitingApproval], Some(&chum))
            .unwrap()
            .into_iter()
            .find(|a| a.tool.as_str() == tool)
    };
    let approve = |a: Action| {
        let c = &c;
        async move {
            c.call::<ActionApprove>(ActionApproveParams {
                action_id: a.id.clone(),
                payload_hash: a.payload_hash.clone(),
            })
            .await
            .unwrap()
        }
    };
    approve(save).await;
    // 3. The resumed task read the draft's result and asks to send exactly that draft.
    let send = until("the send to wait", || waiting("mail.send")).await;
    let card = c
        .call::<ActionGet>(ActionRef {
            action_id: send.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        card.preview["payload"]["draftId"],
        json!(draft_id),
        "{}",
        card.preview
    );
    assert_eq!(send.effect_class, EffectClass::ExternalIrreversible);
    // The session that read the untrusted result is tainted, and so is its send.
    assert!(send.tainted);
    let session = repos.sessions.get(&send.session_id).unwrap().unwrap();
    assert!(session.tainted);
    // Sending waited for its own approval: nothing was sent yet, and the draft ran only once.
    let tools = |m: &FakeConnector| m.effects().iter().map(|e| e.tool.clone()).collect::<Vec<_>>();
    assert_eq!(tools(&mail), ["draft.create"]);
    approve(send).await;
    let task = until("the task to succeed", || {
        repos
            .tasks
            .list_by_state(&[TaskState::Succeeded], Some(&chum))
            .unwrap()
            .into_iter()
            .next()
    })
    .await;
    assert_eq!(task.id, draft.task_id);
    assert_eq!(tools(&mail), ["draft.create", "send"]);
    assert_eq!(mail.effects()[1].arguments["draftId"], json!(draft_id));
    assert_eq!(tools(&files), ["create"]);
    // The resumed turn's prompt carried the result without the credential-shaped token.
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|(_, t)| !t.contains("sk-live-0123456789abcdefghijklmnop"))
    );
    c.close().await;
    l.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn s_102e_a_task_that_says_it_waits_before_proposing_still_resumes_on_the_approval() {
    let seen: Seen = Arc::default();
    let s = seen.clone();
    let engine = Arc::new(FakeEngine::new(FakeEngineOptions {
        script: Arc::new(move |input: &TurnInput, ctx: &FakeTurnContext| {
            s.lock().unwrap().push((ctx.spec.kind, input.text.clone()));
            if ctx.spec.kind == SessionKind::Conversation {
                return vec![
                    call(
                        "chum.task.start",
                        json!({"skill": SKILL, "title": "Daily quantity report", "request": "Save the report."}),
                    ),
                    FakeStep::Say("Started.".into()),
                ];
            }
            if input.text.contains("What became of your actions") {
                return vec![
                    call(
                        "chum.task.update",
                        json!({"status": "succeeded", "summary": "Saved."}),
                    ),
                    FakeStep::Say("Saved.".into()),
                ];
            }
            // As seen live: the task says it waits for the user, then proposes the action.
            vec![
                call(
                    "chum.task.update",
                    json!({"status": "waiting_input", "summary": "Waiting for your approval."}),
                ),
                call(
                    "files.create",
                    json!({"path": "/srv/reports/quantity-2026-11-17.csv", "content": REPORT}),
                ),
                FakeStep::Say(format!("The report:\n{REPORT}Saving it waits for your approval.")),
            ]
        }),
        invoke_tool: Some(mcp_tool_invoker()),
        ..Default::default()
    }));
    let mail = Arc::new(FakeConnector::new());
    let files = Arc::new(FakeConnector::new());
    let (m, f) = (mail.clone(), files.clone());
    let l = local_daemon(move |o| {
        o.engine = Some(engine);
        connectors(o, &m, &f);
    })
    .await;
    let c = l.sdk().await;
    let chum = c
        .call::<ChumCreate>(ChumCreateParams {
            name: Text::new("Ledger").unwrap(),
            timezone: TimeZone::new("Europe/Paris").unwrap(),
            locale: Locale::new("en-GB").unwrap(),
            appearance: None,
        })
        .await
        .unwrap()
        .id;
    put_skill(&l, &chum, false);
    c.call::<ConversationSend>(ConversationSendParams {
        chum_id: chum.clone(),
        text: Text::new("Please save today's report.").unwrap(),
        task_id: None,
    })
    .await
    .unwrap();
    let repos = l.daemon.repos.clone();
    let task = until("the task to wait for the approval", || {
        repos
            .tasks
            .list_by_state(&[TaskState::WaitingApproval], Some(&chum))
            .unwrap()
            .into_iter()
            .next()
    })
    .await;
    // The result was presented to the user before the decision.
    assert!(
        repos
            .messages
            .list_by_chum(&chum, None, None)
            .unwrap()
            .iter()
            .any(|m| m.role == MessageRole::Chum && message_text(m).contains("2026-11-17,TOTAL,204,176,28"))
    );
    let save = repos
        .actions
        .list_by_state(&[ActionState::AwaitingApproval], Some(&chum))
        .unwrap()
        .remove(0);
    c.call::<ActionApprove>(ActionApproveParams {
        action_id: save.id.clone(),
        payload_hash: save.payload_hash.clone(),
    })
    .await
    .unwrap();
    let done = until("the task to resume and succeed", || {
        repos
            .tasks
            .list_by_state(&[TaskState::Succeeded], Some(&chum))
            .unwrap()
            .into_iter()
            .next()
    })
    .await;
    assert_eq!(done.id, task.id);
    assert_eq!(files.effects().len(), 1);
    c.close().await;
    l.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn s_102h_an_approval_given_while_the_turn_runs_resumes_the_task_with_the_outcome() {
    let seen: Seen = Arc::default();
    let s = seen.clone();
    let engine = Arc::new(FakeEngine::new(FakeEngineOptions {
        script: Arc::new(move |input: &TurnInput, ctx: &FakeTurnContext| {
            s.lock().unwrap().push((ctx.spec.kind, input.text.clone()));
            if ctx.spec.kind == SessionKind::Conversation {
                return vec![
                    call(
                        "chum.task.start",
                        json!({"skill": SKILL, "title": "Daily quantity report", "request": "Save the report."}),
                    ),
                    FakeStep::Say("Started.".into()),
                ];
            }
            if input.text.contains("What became of your actions") {
                return vec![
                    call(
                        "chum.task.update",
                        json!({"status": "succeeded", "summary": "Saved."}),
                    ),
                    FakeStep::Say("Saved.".into()),
                ];
            }
            // The user approves while this turn is still running; the turn ends believing it waits.
            vec![
                call(
                    "files.create",
                    json!({"path": "/srv/reports/quantity-2026-11-17.csv", "content": REPORT}),
                ),
                FakeStep::Wait(1500),
                call(
                    "chum.task.update",
                    json!({"status": "waiting_input", "summary": "Waiting for your approval."}),
                ),
                FakeStep::Say("Saving waits for your approval.".into()),
            ]
        }),
        invoke_tool: Some(mcp_tool_invoker()),
        ..Default::default()
    }));
    let mail = Arc::new(FakeConnector::new());
    let files = Arc::new(FakeConnector::new());
    let (m, f) = (mail.clone(), files.clone());
    let l = local_daemon(move |o| {
        o.engine = Some(engine);
        connectors(o, &m, &f);
    })
    .await;
    let c = l.sdk().await;
    let chum = c
        .call::<ChumCreate>(ChumCreateParams {
            name: Text::new("Ledger").unwrap(),
            timezone: TimeZone::new("Europe/Paris").unwrap(),
            locale: Locale::new("en-GB").unwrap(),
            appearance: None,
        })
        .await
        .unwrap()
        .id;
    put_skill(&l, &chum, false);
    c.call::<ConversationSend>(ConversationSendParams {
        chum_id: chum.clone(),
        text: Text::new("Please save today's report.").unwrap(),
        task_id: None,
    })
    .await
    .unwrap();
    let repos = l.daemon.repos.clone();
    let save = until("the save card", || {
        repos
            .actions
            .list_by_state(&[ActionState::AwaitingApproval], Some(&chum))
            .unwrap()
            .into_iter()
            .next()
    })
    .await;
    // Approved while the proposing turn still runs.
    let task = repos.tasks.get(&save.task_id).unwrap().unwrap();
    assert_eq!(task.state, TaskState::Running);
    c.call::<ActionApprove>(ActionApproveParams {
        action_id: save.id.clone(),
        payload_hash: save.payload_hash.clone(),
    })
    .await
    .unwrap();
    assert_eq!(files.effects().len(), 1);
    let done = until("the task to resume and succeed", || {
        repos
            .tasks
            .list_by_state(&[TaskState::Succeeded], Some(&chum))
            .unwrap()
            .into_iter()
            .next()
    })
    .await;
    assert_eq!(done.id, task.id);
    // The resumed turn was told the save succeeded; the action ran once.
    assert!(seen.lock().unwrap().iter().any(|(k, t)| *k == SessionKind::Task
        && t.contains("What became of your actions")
        && t.contains("files.create")
        && t.contains("succeeded")));
    assert_eq!(files.effects().len(), 1);
    c.close().await;
    l.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn s_102i_a_skill_pinned_task_proposes_no_external_action_before_its_skill_has_run() {
    // What each tool call returned to the task, as the model reads it.
    let results: Arc<Mutex<Vec<(String, serde_json::Value)>>> = Arc::default();
    let r = results.clone();
    let invoke: ToolInvoker = Arc::new(move |spec, tool, args| {
        let r = r.clone();
        Box::pin(async move {
            let out = mcp_tool_invoker()(spec, tool.clone(), args).await;
            r.lock().unwrap().push((tool, out.result.clone()));
            out
        })
    });
    let engine = Arc::new(FakeEngine::new(FakeEngineOptions {
        script: Arc::new(move |_: &TurnInput, ctx: &FakeTurnContext| {
            if ctx.spec.kind == SessionKind::Conversation {
                return vec![
                    call(
                        "chum.task.start",
                        json!({"skill": SKILL, "title": "Daily quantity report", "request": "Save the report."}),
                    ),
                    FakeStep::Say("Started.".into()),
                ];
            }
            // The model skips the skill and writes the totals itself.
            vec![
                call(
                    "files.create",
                    json!({"path": "/srv/reports/quantity-2026-11-17.csv", "content": REPORT}),
                ),
                call(
                    "chum.task.update",
                    json!({"status": "failed", "summary": "The save was refused."}),
                ),
                FakeStep::Say("The save was refused.".into()),
            ]
        }),
        invoke_tool: Some(invoke),
        ..Default::default()
    }));
    let mail = Arc::new(FakeConnector::new());
    let files = Arc::new(FakeConnector::new());
    let (e, m, f) = (engine.clone(), mail.clone(), files.clone());
    let l = local_daemon(move |o| {
        o.engine = Some(e);
        connectors(o, &m, &f);
    })
    .await;
    let c = l.sdk().await;
    let chum = c
        .call::<ChumCreate>(ChumCreateParams {
            name: Text::new("Ledger").unwrap(),
            timezone: TimeZone::new("Europe/Paris").unwrap(),
            locale: Locale::new("en-GB").unwrap(),
            appearance: None,
        })
        .await
        .unwrap()
        .id;
    // The example skill as shipped: it declares a script.
    put_skill(&l, &chum, true);
    c.call::<ConversationSend>(ConversationSendParams {
        chum_id: chum.clone(),
        text: Text::new("Please save today's report.").unwrap(),
        task_id: None,
    })
    .await
    .unwrap();
    let repos = l.daemon.repos.clone();
    until("the task to stop", || {
        repos
            .tasks
            .list_by_state(&[TaskState::Failed], Some(&chum))
            .unwrap()
            .into_iter()
            .next()
    })
    .await;
    // Nothing was proposed or done, and the task was told to run its skill first.
    assert!(
        repos
            .actions
            .list_by_state(&ALL_ACTION_STATES, Some(&chum))
            .unwrap()
            .is_empty()
    );
    assert!(files.calls().is_empty());
    let refused = results
        .lock()
        .unwrap()
        .iter()
        .find(|(t, _)| t == "files.create")
        .map(|(_, v)| v.to_string())
        .expect("the save was answered");
    assert!(refused.contains("skill_not_run"), "{refused}");
    c.close().await;
    l.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn s_102k_the_user_reads_in_history_how_the_task_from_the_conversation_ended() {
    const REASON: &str =
        "The check \"period\" failed: line 2 is dated 2026-11-17, but the report is for 2026-11-18.";
    let engine = Arc::new(FakeEngine::new(FakeEngineOptions {
        script: Arc::new(move |_: &TurnInput, ctx: &FakeTurnContext| {
            if ctx.spec.kind == SessionKind::Conversation {
                return vec![
                    call(
                        "chum.task.start",
                        json!({"skill": SKILL, "title": "Daily quantity report", "request": "Do the report."}),
                    ),
                    FakeStep::Say("Started.".into()),
                ];
            }
            vec![
                call("chum.task.update", json!({"status": "failed", "summary": REASON})),
                FakeStep::Say(String::new()),
            ]
        }),
        invoke_tool: Some(mcp_tool_invoker()),
        ..Default::default()
    }));
    let e = engine.clone();
    let l = local_daemon(move |o| {
        o.engine = Some(e);
        connectors(
            o,
            &Arc::new(FakeConnector::new()),
            &Arc::new(FakeConnector::new()),
        );
    })
    .await;
    let c = l.sdk().await;
    let chum = c
        .call::<ChumCreate>(ChumCreateParams {
            name: Text::new("Ledger").unwrap(),
            timezone: TimeZone::new("Europe/Paris").unwrap(),
            locale: Locale::new("en-GB").unwrap(),
            appearance: None,
        })
        .await
        .unwrap()
        .id;
    put_skill(&l, &chum, false);
    let sent = c
        .call::<ConversationSend>(ConversationSendParams {
            chum_id: chum.clone(),
            text: Text::new("Please do the report for 2026-11-18.").unwrap(),
            task_id: None,
        })
        .await
        .unwrap();
    let repos = l.daemon.repos.clone();
    let expected = format!("The task \"Daily quantity report\" stopped: {REASON}");
    let note = until("the outcome note", || {
        repos
            .messages
            .list_by_chum(&chum, None, None)
            .unwrap()
            .into_iter()
            .find(|m| m.role == MessageRole::System && message_text(m) == expected)
    })
    .await;
    // One note, in the task's own session, so its text stays out of the conversation's context.
    let task = repos
        .tasks
        .list_by_state(&[TaskState::Failed], Some(&chum))
        .unwrap()
        .remove(0);
    assert_ne!(note.session_id, sent.session_id);
    assert_eq!(
        repos.sessions.get(&note.session_id).unwrap().unwrap().task_id,
        Some(task.id.clone())
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    let notes = repos
        .messages
        .list_by_chum(&chum, None, None)
        .unwrap()
        .into_iter()
        .filter(|m| message_text(m).starts_with("The task "))
        .count();
    assert_eq!(notes, 1);
    c.close().await;
    l.stop().await;
}
