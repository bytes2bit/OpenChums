//! Client API contract tests (SPEC §12.2, ADR-0027): each method runs against the composed daemon and every
//! request, result, error and event is checked against the published `docs/generated/client-api.schema.json`.
mod common;
use common::*;
use openchums_core::*;
use openchums_engine::*;
use openchums_gateway::PipelineControl;
use openchums_protocol::*;
use serde_json::{Value, json};
use std::sync::Arc;

fn engine() -> Arc<dyn AgentEngine> {
    Arc::new(FakeEngine::new(FakeEngineOptions::default()))
}

fn published_names() -> Vec<String> {
    let mut names: Vec<String> = rpc::published()["methods"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn every_published_method_is_served_and_every_served_method_is_published() {
    let l = local_daemon(|o| o.engine = Some(engine())).await;
    let served: Vec<String> = l
        .daemon
        .client_api
        .methods()
        .iter()
        .map(|m| m.to_string())
        .collect();
    assert_eq!(served, published_names());
    // The published document is generated from the same table the clients use.
    let table: Vec<&str> = client_methods().iter().map(|m| m.name).collect();
    assert_eq!(table, published_names());
    l.stop().await;
}

fn task(chum: &str, id: &str, state: &str, now: EpochMs) -> Task {
    serde_json::from_value(
        json!({"id": id, "chumId": chum, "idempotencyKey": format!("k-{id}"),
        "title": format!("Task {id}"), "state": state, "leases": [], "budget": {}, "routePolicy": {},
        "createdAt": now, "updatedAt": now}),
    )
    .unwrap()
}

#[tokio::test]
async fn runtime_chum_task_and_activity_methods_match_their_schemas() {
    let l = local_daemon(|o| o.engine = Some(engine())).await;
    let d = &l.daemon;
    let mut c = l.client().await;

    // runtime.*
    let info = c.call("runtime.info", json!({})).await;
    assert_eq!(info["paused"], false);
    assert_eq!(info["engine"], true);
    let me = info["clientId"].clone();
    let health = c.call("runtime.health", json!({})).await;
    let checks: Vec<(String, String)> = health["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["name"].as_str().unwrap().into(),
                c["status"].as_str().unwrap().into(),
            )
        })
        .collect();
    let names: Vec<&str> = checks.iter().map(|c| c.0.as_str()).collect();
    assert_eq!(
        names,
        [
            "engine",
            "auth",
            "models",
            "cache",
            "connectors",
            "store",
            "clock"
        ]
    );
    // The fake engine reports no cached-token counts: unsupported telemetry, not a measured miss (§15.3).
    assert!(checks.contains(&("cache".into(), "unsupported".into())));
    assert!(checks.contains(&("store".into(), "ok".into())));

    // chum.*
    let chum = c
        .call(
            "chum.create",
            json!({"name": "Ledger", "timezone": "Europe/Paris", "locale": "fr-FR"}),
        )
        .await;
    let chum_id = chum["id"].as_str().unwrap().to_owned();
    assert!(
        d.home
            .root
            .join("chums")
            .join(&chum_id)
            .join("workspace")
            .is_dir()
    );
    c.call("events.subscribe", json!({"chumId": chum_id, "afterSeq": 0}))
        .await;
    assert_eq!(c.event().await["kind"], "chum.created");
    let renamed = c
        .call(
            "chum.configure",
            json!({"chumId": chum_id, "name": "Ledger Two", "appearance": {"hue": 7}}),
        )
        .await;
    assert_eq!(renamed["name"], "Ledger Two");
    assert_eq!(
        c.event_of("chum.updated").await["data"]["chum"]["name"],
        "Ledger Two"
    );
    let paused = c
        .call("chum.pause", json!({"chumId": chum_id, "paused": true}))
        .await;
    assert_eq!(paused["paused"], true);
    let list = c.call("chum.list", json!({})).await;
    assert_eq!(list["chums"].as_array().unwrap().len(), 1);
    let bad = c
        .raw(
            "chum.create",
            json!({"name": "X", "timezone": "Nowhere/Land", "locale": "fr-FR"}),
        )
        .await;
    assert_eq!(bad["error"]["code"], -32602);

    // task.*: two tasks of the paused Chum, one waiting for an approval.
    let now = l.clock.now();
    let queued = task(&chum_id, "task_000001", "queued", now);
    let mut waiting = task(&chum_id, "task_000002", "running", now);
    d.repos.tasks.insert_if_new(&queued).unwrap();
    d.repos.tasks.insert_if_new(&waiting).unwrap();
    waiting.state = TaskState::WaitingApproval;
    d.repos.tasks.update(&waiting).unwrap();
    let action: Action = serde_json::from_value(json!({"id": "act_000001", "chumId": chum_id,
        "taskId": "task_000002", "sessionId": "ses_000001", "tool": "files.create",
        "effectClass": "external.reversible", "destination": "/home/u/q3.xlsx", "payloadHash": "a".repeat(64),
        "idempotencyKey": "openchums-act_000001", "state": "awaiting_approval", "tainted": false,
        "createdAt": now, "updatedAt": now}))
    .unwrap();
    d.repos.actions.insert(&action).unwrap();
    let alert: Alert = serde_json::from_value(json!({"id": "alert_000001", "chumId": chum_id,
        "kind": "approval_request", "actionId": "act_000001", "taskId": "task_000002", "state": "unread",
        "title": "Approve files.create", "body": "Create q3.xlsx", "createdAt": now}))
    .unwrap();
    d.repos.alerts.insert(&alert).unwrap();
    let lease = LeaseName::new("file:/home/u/q3.xlsx").unwrap();
    d.repos
        .leases
        .acquire(&[lease], &waiting.id, now, 60_000)
        .unwrap();
    assert_eq!(
        c.event_of("task.created").await["data"]["task"]["id"],
        "task_000001"
    );
    let all = c.call("task.list", json!({"chumId": chum_id})).await;
    assert_eq!(all["tasks"].as_array().unwrap().len(), 2);
    let only = c
        .call(
            "task.list",
            json!({"chumId": chum_id, "states": ["waiting_approval"]}),
        )
        .await;
    assert_eq!(only["tasks"][0]["id"], "task_000002");
    let detail = c.call("task.get", json!({"taskId": "task_000002"})).await;
    assert_eq!(detail["actions"][0]["id"], "act_000001");
    assert_eq!(detail["alerts"][0]["id"], "alert_000001");
    let kinds: Vec<&str> = detail["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"task.created") && kinds.contains(&"action") && kinds.contains(&"alert"));
    let activity = c.call("activity.list", json!({"chumId": chum_id})).await;
    assert_eq!(activity["headline"], "waiting_approval");
    assert_eq!(activity["paused"], true);

    // Cancelling releases the task and voids its pending approval (§6.1).
    let cancelled = c.call("task.cancel", json!({"taskId": "task_000002"})).await;
    assert_eq!(cancelled["state"], "cancelled");
    let voided = d
        .repos
        .actions
        .get(&ActionId::new("act_000001").unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(voided.state, ActionState::Denied);
    let alert = d
        .repos
        .alerts
        .get(&AlertId::new("alert_000001").unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(alert.state, AlertState::Resolved);
    // The stream carries every change in order, the cancellation last.
    loop {
        let e = c.event_of("task.updated").await;
        if e["data"]["task"]["id"] == "task_000002" && e["data"]["task"]["state"] == "cancelled" {
            break;
        }
    }
    assert!(
        d.repos.leases.list().unwrap().is_empty(),
        "its leases are released"
    );
    let again = c.fail("task.cancel", json!({"taskId": "task_000002"})).await;
    assert_eq!(again["data"]["code"], "failed_precondition");
    let missing = c.fail("task.get", json!({"taskId": "task_404404"})).await;
    assert_eq!(missing["data"]["code"], "not_found");
    let audit = d.repos.audit.list(None).unwrap();
    let cancel = audit.iter().find(|a| a.what.as_str() == "task.cancel").unwrap();
    assert_eq!(cancel.actor.kind, AuditActorKind::Client);
    assert_eq!(cancel.actor.id.as_ref().unwrap().as_str(), me.as_str().unwrap());
    let activity = c.call("activity.list", json!({"chumId": chum_id})).await;
    assert_eq!(activity["headline"], "available");
    assert_eq!(activity["recent"][0]["id"], "task_000002");

    // runtime.pause and runtime.usage
    let p = c.call("runtime.pause", json!({"paused": true})).await;
    assert_eq!(p["paused"], true);
    assert_eq!(c.event_of("runtime.updated").await["data"]["paused"], true);
    assert_eq!(c.call("runtime.info", json!({})).await["paused"], true);
    assert!(d.control.runtime_paused());
    c.call("runtime.pause", json!({"paused": false})).await;
    let usage: UsageRecord = serde_json::from_value(json!({"turnId": "turn_000001",
        "sessionId": "ses_000001", "chumId": chum_id, "taskId": "task_000001", "category": "execution",
        "family": "luna", "modelId": "gpt-luna-6", "effort": "medium",
        "inputTokens": {"availability": "provider", "value": 900},
        "outputTokens": {"availability": "provider", "value": 40},
        "cacheReadTokens": {"availability": "unavailable"},
        "cacheWriteTokens": {"availability": "unavailable"},
        "reasoningTokens": {"availability": "unavailable"}, "recordedAt": now}))
    .unwrap();
    d.repos.usage.insert(&usage).unwrap();
    let report = c.call("runtime.usage", json!({"chumId": chum_id})).await;
    assert_eq!(report["totals"]["tokens"], 940);
    assert_eq!(report["totals"]["turns"], 1);
    // Unreported counters are listed as unmeasured, never added as zero (§15.2).
    assert_eq!(
        report["totals"]["unmeasured"],
        json!(["cacheReadTokens", "cacheWriteTokens"])
    );
    let none = c.call("runtime.usage", json!({"taskId": "task_000002"})).await;
    assert_eq!(none["totals"]["turns"], 0);
    let _: Value = c
        .call("chum.pause", json!({"chumId": chum_id, "paused": false}))
        .await;
    l.stop().await;
}

#[tokio::test]
async fn a_change_that_rolls_back_takes_its_event_with_it() {
    let l = local_daemon(|_| {}).await;
    let d = &l.daemon;
    let mut c = l.client().await;
    let chum = c
        .call(
            "chum.create",
            json!({"name": "Ledger", "timezone": "Europe/Paris", "locale": "fr-FR"}),
        )
        .await;
    let id = ChumId::new(chum["id"].as_str().unwrap()).unwrap();
    let before = d.repos.stream.latest_seq(&id).unwrap();
    let mut renamed: Chum = serde_json::from_value(chum.clone()).unwrap();
    renamed.name = Text::new("Never").unwrap();
    let failed = d.db.transaction(|| {
        d.repos.chums.update(&renamed)?;
        Err::<(), _>(ErrorEnvelope::new(ErrorCode::Internal, "rolled back").unwrap())
    });
    assert!(failed.is_err());
    assert_eq!(
        d.repos.stream.latest_seq(&id).unwrap(),
        before,
        "no event for an undone change"
    );
    assert_eq!(d.repos.chums.get(&id).unwrap().unwrap().name.as_str(), "Ledger");
    // A committed change publishes exactly one event.
    d.repos.chums.update(&renamed).unwrap();
    assert_eq!(d.repos.stream.latest_seq(&id).unwrap(), before + 1);
    l.stop().await;
}

fn session(chum: &str, id: &str, kind: &str, state: &str, task: Option<&str>, now: EpochMs) -> Session {
    let mut v = json!({"id": id, "chumId": chum, "kind": kind, "state": state, "tainted": false,
        "continuations": [], "turns": 0, "createdAt": now});
    if let Some(t) = task {
        v["taskId"] = json!(t);
    }
    serde_json::from_value(v).unwrap()
}

#[tokio::test]
async fn conversation_methods_match_their_schemas_and_route_messages() {
    let l = local_daemon(|o| o.engine = Some(engine())).await;
    let d = &l.daemon;
    let mut c = l.client().await;
    let chum = c
        .call(
            "chum.create",
            json!({"name": "Ledger", "timezone": "Europe/Paris", "locale": "fr-FR"}),
        )
        .await;
    let chum_id = chum["id"].as_str().unwrap().to_owned();
    c.call("events.subscribe", json!({"chumId": chum_id, "afterSeq": 0}))
        .await;

    // An ordinary message goes to a new conversation session; the reply arrives on the stream.
    let sent = c
        .call(
            "conversation.send",
            json!({"chumId": chum_id, "text": "Hello there"}),
        )
        .await;
    assert_eq!(sent["route"], "session");
    assert_eq!(sent["message"]["role"], "user");
    assert_eq!(
        sent["message"]["clientId"],
        c.call("runtime.info", json!({})).await["clientId"]
    );
    assert!(sent.get("blocked").is_none());
    let conv = sent["sessionId"].clone();
    assert_eq!(
        c.event_of("conversation.foreground").await["data"]["sessionId"],
        conv
    );
    loop {
        let e = c.event_of("message.created").await;
        if e["data"]["message"]["role"] == "chum" {
            assert_eq!(e["data"]["message"]["sessionId"], conv);
            assert_eq!(e["data"]["message"]["content"]["text"], "ok");
            break;
        }
    }

    // A status question is answered from the store, in the result.
    let status = c
        .call(
            "conversation.send",
            json!({"chumId": chum_id, "text": "What are you working on?"}),
        )
        .await;
    assert_eq!(status["route"], "answered");
    assert_eq!(
        status["reply"]["content"]["text"],
        "I'm not working on anything right now."
    );
    let history = c.call("conversation.history", json!({"chumId": chum_id})).await;
    let texts: Vec<&str> = history["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["content"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        texts,
        [
            "Hello there",
            "ok",
            "What are you working on?",
            "I'm not working on anything right now."
        ]
    );
    assert_eq!(history["foregroundSessionId"], conv);
    let page = c
        .call(
            "conversation.history",
            json!({"chumId": chum_id, "afterSeq": 2, "limit": 1}),
        )
        .await;
    assert_eq!(page["messages"][0]["seq"], 3);
    assert_eq!(page["messages"].as_array().unwrap().len(), 1);

    // A task that asked a question resumes with the answer and finishes (§6.1).
    let now = l.clock.now();
    let mut asks = task(&chum_id, "task_000010", "running", now);
    d.repos.tasks.insert_if_new(&asks).unwrap();
    d.repos
        .sessions
        .insert(&session(
            &chum_id,
            "ses_000010",
            "task",
            "active",
            Some("task_000010"),
            now,
        ))
        .unwrap();
    asks.state = TaskState::WaitingInput;
    asks.owner_session_id = Some(SessionId::new("ses_000010").unwrap());
    d.repos.tasks.update(&asks).unwrap();
    // A task waiting for an approval cannot be "answered" past it (§10.4).
    let mut approval = task(&chum_id, "task_000011", "running", now);
    d.repos.tasks.insert_if_new(&approval).unwrap();
    d.repos
        .sessions
        .insert(&session(
            &chum_id,
            "ses_000011",
            "task",
            "active",
            Some("task_000011"),
            now,
        ))
        .unwrap();
    approval.state = TaskState::WaitingApproval;
    approval.owner_session_id = Some(SessionId::new("ses_000011").unwrap());
    d.repos.tasks.update(&approval).unwrap();
    let refused = c
        .fail(
            "conversation.send",
            json!({"chumId": chum_id, "text": "Sheet 2", "taskId": "task_000011"}),
        )
        .await;
    assert_eq!(refused["data"]["code"], "failed_precondition");
    assert_eq!(
        d.repos.tasks.get(&approval.id).unwrap().unwrap().state,
        TaskState::WaitingApproval
    );
    let answered = c
        .call(
            "conversation.send",
            json!({"chumId": chum_id, "text": "Sheet 2", "taskId": "task_000010"}),
        )
        .await;
    assert_eq!(answered["route"], "task");
    assert_eq!(answered["sessionId"], "ses_000010");
    loop {
        let e = c.event_of("task.updated").await;
        if e["data"]["task"]["id"] == "task_000010" && e["data"]["task"]["state"] == "succeeded" {
            break;
        }
    }
    let task_messages = d
        .repos
        .messages
        .list_by_session(&SessionId::new("ses_000010").unwrap())
        .unwrap();
    assert_eq!(task_messages.len(), 2, "the answer and the task's reply");
    assert_eq!(task_messages[1].role, MessageRole::Chum);

    // conversation.resume brings a parked lesson back into the foreground.
    d.repos
        .sessions
        .insert(&session(&chum_id, "ses_000020", "learning", "parked", None, now))
        .unwrap();
    let resumed = c
        .call(
            "conversation.resume",
            json!({"chumId": chum_id, "sessionId": "ses_000020"}),
        )
        .await;
    assert_eq!(resumed["session"]["state"], "active");
    assert!(resumed.get("parkedSessionId").is_none());
    let activity = c.call("activity.list", json!({"chumId": chum_id})).await;
    let lesson = activity["activities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["sessionId"] == "ses_000020")
        .unwrap();
    assert_eq!(lesson["kind"], "learning");
    assert_eq!(lesson["parked"], false);
    let audit = d.repos.audit.list(None).unwrap();
    assert!(audit.iter().any(|a| a.what.as_str() == "conversation.resume"));
    let missing = c
        .fail(
            "conversation.resume",
            json!({"chumId": chum_id, "sessionId": "ses_404404"}),
        )
        .await;
    assert_eq!(missing["data"]["code"], "not_found");
    l.stop().await;
}

#[tokio::test]
async fn without_an_engine_a_message_is_kept_and_reported_as_waiting() {
    let l = local_daemon(|_| {}).await;
    let mut c = l.client().await;
    let chum = c
        .call(
            "chum.create",
            json!({"name": "Ledger", "timezone": "Europe/Paris", "locale": "fr-FR"}),
        )
        .await;
    let sent = c
        .call(
            "conversation.send",
            json!({"chumId": chum["id"], "text": "Prepare the report"}),
        )
        .await;
    assert_eq!(sent["blocked"]["reason"], "model_unavailable");
    let history = c
        .call("conversation.history", json!({"chumId": chum["id"]}))
        .await;
    assert_eq!(history["messages"].as_array().unwrap().len(), 1);
    l.stop().await;
}
