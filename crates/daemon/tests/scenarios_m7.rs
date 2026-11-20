//! SC-22 and SC-23 through the composed daemon, with a real stdio connector and synthetic tasks.
mod common;

use common::{Local, local_daemon};
use openchums_connector_host::{ConnectorConfiguration, ServerSpec};
use openchums_core::ConnectorToolCall;
use openchums_engine::{FakeEngine, FakeEngineOptions, FakeStep};
use openchums_protocol::*;
use openchums_testkit::{STANDALONE_MCP_PROGRAM, standalone_mcp_program};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

async fn add_chum(client: &mut common::rpc::Rpc) -> ChumId {
    serde_json::from_value(
        client
            .call(
                "chum.create",
                json!({"name": "Test Chum", "timezone": "UTC", "locale": "en-GB"}),
            )
            .await["id"]
            .clone(),
    )
    .unwrap()
}

fn queue(local: &Local, chum: &ChumId, title: &str, input: Value, pin: Option<&str>) -> TaskId {
    let id: TaskId = local.daemon.ids.next().unwrap();
    let now = local.clock.now();
    let mut data = json!({
        "id": id, "chumId": chum, "idempotencyKey": format!("test:{id}"), "title": title,
        "state": "queued", "leases": [], "budget": {}, "routePolicy": {},
        "input": input, "createdAt": now, "updatedAt": now
    });
    if let Some(name) = pin {
        data["skillPin"] = json!({"name": name, "version": 1});
    }
    let task: Task = serde_json::from_value(data).unwrap();
    assert!(local.daemon.repos.tasks.insert_if_new(&task).unwrap().created);
    local.daemon.coordinator.tick().unwrap();
    id
}

async fn wait_for<T>(label: &str, mut check: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(value) = check() {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("Timed out waiting for {label}"))
}

async fn task_state(local: &Local, id: &TaskId, state: TaskState) -> Task {
    wait_for(&format!("{id} to become {state:?}"), || {
        local
            .daemon
            .repos
            .tasks
            .get(id)
            .unwrap()
            .filter(|task| task.state == state)
    })
    .await
}

fn install_read_skill(local: &Local, chum: &ChumId) {
    let meta: SkillMeta = serde_json::from_value(json!({
        "description": "Read the synthetic connector.",
        "inputs": [], "outputs": [], "checks": [], "neededTools": ["plain.echo"],
        "statusHistory": [], "provenance": []
    }))
    .unwrap();
    let package = BTreeMap::from([(
        "SKILL.md".into(),
        b"# Read the fixture\nCall plain.echo.".to_vec(),
    )]);
    let version: SkillVersion = serde_json::from_value(json!({
        "chumId": chum, "name": "fixture-read", "version": 1,
        "status": "verified", "createdAt": local.clock.now(),
        "contentHash": openchums_store::skill_content_hash(&meta, &package).unwrap(),
        "meta": meta
    }))
    .unwrap();
    local.daemon.repos.skills.put(&version, &package).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sc_22_a_connector_exit_blocks_only_dependent_work_with_a_reason() {
    let program = standalone_mcp_program();
    let engine = Arc::new(FakeEngine::new(FakeEngineOptions::default()));
    let local = local_daemon(|opts| {
        opts.connector_path = Some(program.path().as_os_str().to_owned());
        opts.engine = Some(engine.clone());
    })
    .await;
    let mut client = local.client().await;
    let chum = add_chum(&mut client).await;
    let runtime = &local.daemon.connectors;
    let actor = AuditActor {
        kind: AuditActorKind::Client,
        id: Some(Text::new("client_000001").unwrap()),
    };
    let launch =
        serde_json::from_value(json!({"transport": "stdio", "command": STANDALONE_MCP_PROGRAM})).unwrap();
    let install = local
        .daemon
        .connector_host
        .install_server(
            &ServerSpec {
                id: ConnectorName::new("plain").unwrap(),
                name: Text::new("Plain").unwrap(),
                launch,
                config: Vec::new(),
            },
            TrustTier::Pinned,
            &actor,
        )
        .unwrap();
    let echo = ToolName::new("plain.echo").unwrap();
    local
        .daemon
        .connector_host
        .configure(
            &install.id,
            &ConnectorConfiguration {
                values: JsonObject::new(),
                enabled_tools: Some(vec![echo.clone()]),
            },
            &actor,
        )
        .unwrap();
    runtime.enable(&install.id, &actor).await.unwrap();
    runtime
        .classify_tool(&install.id, &echo, Some(EffectClass::Read), &actor)
        .await
        .unwrap();
    assert!(runtime.status("plain").unwrap().connected);
    assert!(runtime.tools().iter().any(|tool| tool.name == echo));
    install_read_skill(&local, &chum);

    // Terminate the real fixture process. Its fake backoff clock remains fixed.
    let offline = runtime
        .client("plain")
        .unwrap()
        .call_tool(ConnectorToolCall {
            connector: "plain".into(),
            tool: "crash".into(),
            arguments: JsonObject::new(),
            idempotency_key: "test-only".into(),
            effect: EffectClass::Read,
        })
        .await;
    assert!(offline.is_err());
    wait_for("the connector to degrade", || {
        (!runtime.status("plain").unwrap().connected).then_some(())
    })
    .await;

    let dependent = queue(
        &local,
        &chum,
        "Needs the connector",
        json!({}),
        Some("fixture-read"),
    );
    let independent = queue(&local, &chum, "Independent work", json!({}), None);
    task_state(&local, &dependent, TaskState::Blocked).await;
    task_state(&local, &independent, TaskState::Succeeded).await;
    let visible = client.call("task.get", json!({"taskId": dependent})).await;
    assert_eq!(visible["task"]["blocked"]["reason"], "connector_unavailable");
    assert!(
        visible["task"]["blocked"]["message"]
            .as_str()
            .unwrap()
            .contains("plain.echo")
    );
    assert!(
        local
            .daemon
            .repos
            .sessions
            .list_by_task(&dependent)
            .unwrap()
            .is_empty()
    );
    assert_eq!(engine.calls().len(), 1);
    local.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sc_23_inv_09_the_second_task_waits_for_the_same_desktop_window() {
    let turns = Arc::new(AtomicUsize::new(0));
    let script_turns = turns.clone();
    let engine = Arc::new(FakeEngine::new(FakeEngineOptions {
        script: Arc::new(move |_, _| {
            if script_turns.fetch_add(1, Ordering::SeqCst) == 0 {
                vec![FakeStep::Wait(600_000)]
            } else {
                vec![FakeStep::Say("The desktop work is done.".into())]
            }
        }),
        ..Default::default()
    }));
    let local = local_daemon(|opts| opts.engine = Some(engine)).await;
    let mut client = local.client().await;
    let chum = add_chum(&mut client).await;
    let needs_window = json!({"leases": ["device:warehouse/desktop"]});
    let first = queue(&local, &chum, "First desktop task", needs_window.clone(), None);
    task_state(&local, &first, TaskState::Running).await;
    wait_for("the first turn", || {
        (turns.load(Ordering::SeqCst) == 1).then_some(())
    })
    .await;
    let second = queue(&local, &chum, "Second desktop task", needs_window, None);
    task_state(&local, &second, TaskState::Blocked).await;
    let visible = client.call("task.get", json!({"taskId": second})).await;
    assert_eq!(visible["task"]["blocked"]["reason"], "lease_held");
    let message = visible["task"]["blocked"]["message"].as_str().unwrap();
    assert!(message.contains("the desktop on warehouse") && message.contains("First desktop task"));
    assert_eq!(turns.load(Ordering::SeqCst), 1);
    let held = local.daemon.repos.leases.list().unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].holder_task_id, first);

    client.call("task.cancel", json!({"taskId": first})).await;
    local.clock.advance(5_000).await;
    task_state(&local, &second, TaskState::Succeeded).await;
    assert_eq!(turns.load(Ordering::SeqCst), 2);
    wait_for("the lease to be released", || {
        local.daemon.repos.leases.list().unwrap().is_empty().then_some(())
    })
    .await;
    local.stop().await;
}
