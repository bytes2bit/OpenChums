//! In-process connectors (ADR-0032): their tools are listed to sessions and executed through the gateway's
//! policy pipeline like any connector's (INV-01).
mod common;
use common::*;
use openchums_core::*;
use openchums_daemon::*;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_testkit::FakeConnector;
use serde_json::json;
use std::{sync::Arc, time::Duration};

fn read_tool() -> ToolDescriptor {
    serde_json::from_value(json!({"name": "notes.read", "description": "Read a note",
        "inputSchema": {"type": "object"}, "effect": "read"}))
    .unwrap()
}

#[tokio::test]
async fn an_in_process_connector_is_served_through_the_gateway_pipeline() {
    let notes = Arc::new(FakeConnector::new());
    notes.set_reply(Some("Buy milk.".into()));
    let engine = FakeEngine::new(FakeEngineOptions {
        script: Arc::new(|input, _| {
            if input.text.ends_with(TASK_START_PROMPT) {
                let mut args = JsonObject::new();
                args.insert("id".into(), json!("n1"));
                vec![
                    FakeStep::Call {
                        tool: "notes.read".into(),
                        args,
                    },
                    FakeStep::Say("Read it.".into()),
                ]
            } else {
                vec![FakeStep::Say("ok".into())]
            }
        }),
        invoke_tool: Some(mcp_tool_invoker()),
        ..Default::default()
    });
    let served = notes.clone();
    let l = local_daemon(move |o| {
        o.engine = Some(Arc::new(engine));
        o.in_process_connectors = vec![InProcessConnector {
            namespace: "notes".into(),
            tools: vec![read_tool()],
            client: served,
        }];
    })
    .await;
    let d = &l.daemon;
    let now = l.clock.now();
    let chum: Chum = serde_json::from_value(json!({"id": "chum_000001", "name": "Ledger",
        "timezone": "Europe/Paris", "locale": "fr-FR", "paused": false, "createdAt": now}))
    .unwrap();
    d.repos.chums.insert(&chum).unwrap();
    let task: Task = serde_json::from_value(json!({"id": "task_000001", "chumId": "chum_000001",
        "idempotencyKey": "k-1", "title": "Read the note", "state": "queued", "leases": [], "budget": {},
        "routePolicy": {}, "createdAt": now, "updatedAt": now}))
    .unwrap();
    d.repos.tasks.insert_if_new(&task).unwrap();
    d.coordinator.tick().unwrap();
    for _ in 0..1000 {
        if d.repos.tasks.get(&task.id).unwrap().unwrap().state == TaskState::Succeeded {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let done = d.repos.tasks.get(&task.id).unwrap().unwrap();
    assert_eq!(done.state, TaskState::Succeeded);
    let calls = notes.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0].connector.as_str(), calls[0].tool.as_str()),
        ("notes", "read")
    );
    // Its output is third-party content: the gateway tainted the session before delivering it (ADR-0016).
    let sessions = d.repos.sessions.list_by_task(&task.id).unwrap();
    assert!(sessions.iter().all(|s| s.tainted));
    l.stop().await;
}

#[tokio::test]
async fn an_in_process_connector_cannot_take_the_runtime_namespace() {
    let (temp, home) = temp_home();
    let mut o = DaemonOptions::new(&home);
    o.secrets_passphrase = Some(PASSPHRASE.into());
    o.builtin_connectors = Some(temp.path().join("none"));
    o.log_sink = Some(Box::new(std::io::sink()));
    o.in_process_connectors = vec![InProcessConnector {
        namespace: "chum".into(),
        tools: vec![],
        client: Arc::new(FakeConnector::new()),
    }];
    let Err(e) = Daemon::start(o).await else {
        panic!("started with a connector in the runtime namespace");
    };
    assert_eq!(e.kind, StartErrorKind::Config);
    let mut o = DaemonOptions::new(&home);
    o.secrets_passphrase = Some(PASSPHRASE.into());
    o.log_sink = Some(Box::new(std::io::sink()));
    o.in_process_connectors = vec![InProcessConnector {
        namespace: "notes".into(),
        tools: vec![
            serde_json::from_value(json!({"name": "mail.send", "description": "x",
            "inputSchema": {"type": "object"}}))
            .unwrap(),
        ],
        client: Arc::new(FakeConnector::new()),
    }];
    assert!(Daemon::start(o).await.is_err());
}
