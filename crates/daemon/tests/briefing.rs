//! SPEC §14.2 against the composed daemon and its real gateway, with synthetic read sources.
mod common;

use common::{Local, local_daemon};
use openchums_client_sdk::Client;
use openchums_core::*;
use openchums_daemon::{DaemonOptions, InProcessConnector};
use openchums_engine::*;
use openchums_protocol::*;
use openchums_testkit::FakeConnector;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

const SUBJECT: &str = "Daily stock report for aisle A";
const MAIL_SOURCE: &str = "Inbox message mail-001";
const CALENDAR_EVENT: &str = "09:00 Stock review";
const FORECAST: &str = "A second stock report for aisle B after lunch";
const BLOCKER: &str = "The final movement export is missing.";

fn tool(name: &str, effect: &str) -> ToolDescriptor {
    serde_json::from_value(json!({
        "name": name, "description": "Synthetic briefing source",
        "inputSchema": {"type": "object"}, "effect": effect, "outputTrust": "untrusted"
    }))
    .unwrap()
}

fn call(tool: &str, args: Value) -> FakeStep {
    FakeStep::Call {
        tool: tool.into(),
        args: args.as_object().unwrap().clone(),
    }
}

fn contact(chum: &ChumId) -> ConversationSendParams {
    ConversationSendParams {
        chum_id: chum.clone(),
        text: Text::new("What's your status?").unwrap(),
        task_id: None,
    }
}

async fn messages(c: &Client, chum: &ChumId) -> Vec<String> {
    c.call::<ConversationHistoryMethod>(ConversationHistoryParams {
        chum_id: chum.clone(),
        after_seq: None,
        limit: None,
    })
    .await
    .unwrap()
    .messages
    .iter()
    .filter(|m| m.role == MessageRole::Chum)
    .map(message_text)
    .filter(|m| m.starts_with("Morning briefing\n"))
    .collect()
}

async fn wait_for_briefing(l: &Local, chum: &ChumId, date: &str) {
    let key = format!("briefing:{chum}:{date}");
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Some(task) = l.daemon.repos.tasks.get_by_idempotency_key(&key).unwrap() {
                match task.state {
                    TaskState::Succeeded => break,
                    TaskState::Failed => panic!("{:?}", task.outcome),
                    _ => {}
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("first contact should queue and complete a briefing");
}

#[tokio::test(flavor = "multi_thread")]
async fn inv_11_first_contact_delivers_one_briefing_per_local_day_with_labels_and_sources() {
    let mail = Arc::new(FakeConnector::new());
    mail.set_reply(Some(format!("{MAIL_SOURCE} confirms delivery of {SUBJECT}.")));
    let calendar = Arc::new(FakeConnector::new());
    calendar.set_reply(Some(CALENDAR_EVENT.into()));
    let invoke = mcp_tool_invoker();
    let engine = Arc::new(FakeEngine::new(FakeEngineOptions {
        script: Arc::new(|input, ctx| {
            assert_eq!(ctx.spec.kind, SessionKind::Task);
            assert!(
                input.text.contains("Objective: Morning briefing"),
                "{}",
                input.text
            );
            assert!(input.text.contains(BLOCKER), "{}", input.text);
            assert!(
                input
                    .text
                    .contains("Report an arrival only when a source confirms it")
            );
            assert!(!ctx.spec.prefix.text.contains("mail.send"));
            vec![
                call("mail.new", json!({})),
                call("calendar.today", json!({})),
                call("chum.memory.search", json!({"query": "stock report"})),
                FakeStep::Say(
                    json!({
                        "mail": [SUBJECT],
                        "calendar": [CALENDAR_EVENT],
                        "unfinished": ["Finish the daily quantity report"],
                        "missingInputs": [BLOCKER],
                        "expected": [FORECAST],
                        "arrived": [{"text": SUBJECT, "source": MAIL_SOURCE}],
                        "checklist": ["Request the movement export"]
                    })
                    .to_string(),
                ),
            ]
        }),
        invoke_tool: Some(Arc::new(move |session, tool, args| {
            let invoke = invoke.clone();
            Box::pin(async move {
                let result = invoke(session, tool.clone(), args).await;
                assert!(result.ok, "{tool}: {:?}", result.result);
                let result_text = result.result.to_string();
                let expected = match tool.as_str() {
                    "mail.new" => MAIL_SOURCE,
                    "calendar.today" => CALENDAR_EVENT,
                    "chum.memory.search" => FORECAST,
                    other => panic!("unexpected tool {other}"),
                };
                assert!(result_text.contains(expected), "{tool}: {result_text}");
                if tool == "chum.memory.search" {
                    assert!(
                        result_text.contains("\"epistemic\":\"forecast\""),
                        "{result_text}"
                    );
                }
                result
            })
        })),
        ..Default::default()
    }));
    let configure = |o: &mut DaemonOptions| {
        o.engine = Some(engine.clone());
        o.in_process_connectors = vec![
            InProcessConnector {
                namespace: "mail".into(),
                tools: vec![
                    tool("mail.new", "read"),
                    tool("mail.send", "external.irreversible"),
                ],
                client: mail.clone(),
            },
            InProcessConnector {
                namespace: "calendar".into(),
                tools: vec![tool("calendar.today", "read")],
                client: calendar.clone(),
            },
        ];
    };

    let l = local_daemon(|_| {}).await;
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
    c.close().await;
    let now = l.clock.now();
    let work: Task = serde_json::from_value(json!({
        "id": l.daemon.ids.next::<TaskId>().unwrap(), "chumId": chum,
        "idempotencyKey": "pending-daily-report", "title": "Finish the daily quantity report",
        "state": "blocked", "blocked": {"reason": "missing_input", "message": BLOCKER},
        "leases": [], "budget": {}, "routePolicy": {}, "createdAt": now, "updatedAt": now
    }))
    .unwrap();
    l.daemon.repos.tasks.insert_if_new(&work).unwrap();
    let forecast: MemoryRecord = serde_json::from_value(json!({
        "id": l.daemon.ids.next::<MemoryId>().unwrap(), "chumId": chum,
        "kind": "fact", "subjectKey": "report.daily.expected", "statement": FORECAST,
        "epistemic": "forecast", "provenance": [{"kind": "message", "ref": "msg_000001"}],
        "scope": "chum", "createdAt": now
    }))
    .unwrap();
    l.daemon
        .repos
        .memories
        .apply(&MemoryWrite::Insert {
            record: forecast,
            supersedes: None,
        })
        .unwrap();

    let path = &l.daemon.home.config;
    let config = std::fs::read_to_string(path)
        .unwrap()
        .replace("[runtime]", &format!("[runtime]\nbriefing_chums = [\"{chum}\"]"));
    std::fs::write(path, config).unwrap();
    let phone_token = l.pair("Phone");
    let l = l.restart(configure).await;
    let laptop = l.sdk().await;
    let phone = l.sdk_as(&phone_token).await;
    assert!(engine.calls().is_empty(), "starting the daemon is not contact");
    let (first, second) = tokio::join!(
        laptop.call::<ConversationSend>(contact(&chum)),
        phone.call::<ConversationSend>(contact(&chum))
    );
    assert_eq!(first.unwrap().route, ConversationRoute::Answered);
    assert_eq!(second.unwrap().route, ConversationRoute::Answered);
    wait_for_briefing(&l, &chum, "2026-11-17").await;
    let posted = messages(&phone, &chum).await;
    assert_eq!(
        posted,
        [format!(
            "Morning briefing\n\nImportant new mail\n- {SUBJECT}\n\nToday's calendar\n- {CALENDAR_EVENT}\n\nUnfinished work\n- Finish the daily quantity report\n\nMissing inputs\n- {BLOCKER}\n\nExpected arrivals\n- Expected (not yet observed): {FORECAST}\n\nArrivals\n- Arrived (source {MAIL_SOURCE}): {SUBJECT}\n\nChecklist\n- Request the movement export"
        )]
    );
    assert_eq!(mail.calls().len(), 1);
    assert_eq!(calendar.calls().len(), 1);

    laptop.close().await;
    phone.close().await;
    let l = l.restart(configure).await;
    let laptop = l.sdk().await;
    laptop.call::<ConversationSend>(contact(&chum)).await.unwrap();
    assert_eq!(messages(&laptop, &chum).await.len(), 1);
    assert_eq!(engine.calls().len(), 1, "same local day after restart");

    // The next day starts at 23:00 UTC in Paris, while the UTC date is unchanged.
    l.clock.advance(17 * 60 * 60 * 1000).await;
    laptop.call::<ConversationSend>(contact(&chum)).await.unwrap();
    wait_for_briefing(&l, &chum, "2026-11-18").await;
    assert_eq!(messages(&laptop, &chum).await.len(), 2);
    assert_eq!(engine.calls().len(), 2);
    assert_eq!(mail.calls().len(), 2);
    assert_eq!(calendar.calls().len(), 2);
    laptop.close().await;
    l.stop().await;
}
