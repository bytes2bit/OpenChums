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
            "secrets",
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
        "family": "luna", "modelId": "gpt-6-luna", "effort": "medium",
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

/// An `ask` action as the gateway records it: the payload stored as an artifact whose hash binds approval.
fn ask_action(l: &Local, chum: &str, id: &str, task: &str, session: &str, dest: &str) -> Action {
    let d = &l.daemon;
    let content = ActionContent {
        tool: ToolName::new("files.create").unwrap(),
        account: None,
        destination: Some(dest.into()),
        payload: json!({"path": dest, "content": "q3"}),
    };
    let hash = payload_hash(&content);
    let chum_id = ChumId::new(chum).unwrap();
    let bytes = canonical_json(&serde_json::to_value(payload_document(&content)).unwrap());
    let meta: ArtifactMetadata = ArtifactMetadata {
        media_type: MediaType::new("application/json").unwrap(),
        provenance: serde_json::from_value(json!({"inputs": [], "taskId": task, "tainted": false})).unwrap(),
        created_at: l.clock.now(),
    };
    let stored = d.repos.artifacts.put(&chum_id, bytes.as_bytes(), &meta).unwrap();
    assert_eq!(stored.sha256, hash);
    let now = l.clock.now();
    let a: Action = serde_json::from_value(json!({"id": id, "chumId": chum, "taskId": task,
        "sessionId": session, "tool": "files.create", "effectClass": "external.reversible",
        "destination": dest, "payloadHash": hash, "idempotencyKey": format!("openchums-{id}"),
        "state": "awaiting_approval", "tainted": true, "createdAt": now, "updatedAt": now}))
    .unwrap();
    d.repos.actions.insert(&a).unwrap();
    let alert: Alert = serde_json::from_value(json!({"id": format!("alert_{}", &id[4..]), "chumId": chum,
        "kind": "approval_request", "actionId": id, "taskId": task, "state": "unread",
        "title": "Approve files.create", "body": "Create a file", "createdAt": now}))
    .unwrap();
    d.repos.alerts.insert(&alert).unwrap();
    a
}

#[tokio::test]
async fn action_grant_and_alert_methods_match_their_schemas() {
    let fake = FakeEngine::new(FakeEngineOptions::default());
    let engine: Arc<dyn AgentEngine> = Arc::new(fake.clone());
    let l = local_daemon(|o| o.engine = Some(engine)).await;
    let d = &l.daemon;
    let mut c = l.client().await;
    let me = c.call("runtime.info", json!({})).await["clientId"].clone();
    let chum = c
        .call(
            "chum.create",
            json!({"name": "Ledger", "timezone": "Europe/Paris", "locale": "fr-FR"}),
        )
        .await;
    let chum_id = chum["id"].as_str().unwrap().to_owned();
    c.call("events.subscribe", json!({"chumId": chum_id, "afterSeq": 0}))
        .await;

    // A task waiting on two approvals.
    let now = l.clock.now();
    let mut t = task(&chum_id, "task_000030", "running", now);
    d.repos.tasks.insert_if_new(&t).unwrap();
    d.repos
        .sessions
        .insert(&session(
            &chum_id,
            "ses_000030",
            "task",
            "active",
            Some("task_000030"),
            now,
        ))
        .unwrap();
    t.state = TaskState::WaitingApproval;
    t.owner_session_id = Some(SessionId::new("ses_000030").unwrap());
    d.repos.tasks.update(&t).unwrap();
    let first = ask_action(
        &l,
        &chum_id,
        "act_000031",
        "task_000030",
        "ses_000030",
        "/home/u/a.xlsx",
    );
    ask_action(
        &l,
        &chum_id,
        "act_000032",
        "task_000030",
        "ses_000030",
        "/home/u/b.xlsx",
    );

    let pending = c.call("action.list", json!({"chumId": chum_id})).await;
    let ids: Vec<&str> = pending["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["act_000031", "act_000032"]);
    // The approval card: tool, destination, payload preview and hash, task, taint flag (§10.4).
    let card = c.call("action.get", json!({"actionId": "act_000031"})).await;
    assert_eq!(card["taskTitle"], "Task task_000030");
    assert_eq!(card["preview"]["payload"]["path"], "/home/u/a.xlsx");
    assert_eq!(card["action"]["tainted"], true);
    assert_eq!(
        hash_canonical(&card["preview"]).as_str(),
        first.payload_hash.as_str()
    );

    // An approval for other content is refused and changes nothing (INV-03).
    let wrong = c
        .fail(
            "action.approve",
            json!({"actionId": "act_000031", "payloadHash": "f".repeat(64)}),
        )
        .await;
    assert_eq!(wrong["data"]["code"], "conflict");
    // Approving the exact content runs it; no connector serves `files` here, so it stays approved.
    let approved = c
        .call(
            "action.approve",
            json!({"actionId": "act_000031", "payloadHash": first.payload_hash}),
        )
        .await;
    assert_eq!(approved["state"], "approved");
    assert_eq!(approved["approval"]["clientId"], me);
    // One approval is still pending, so the task keeps waiting: no turn runs.
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert!(fake.calls().is_empty(), "{:?}", fake.calls());
    assert_eq!(
        d.repos.tasks.get(&t.id).unwrap().unwrap().state,
        TaskState::WaitingApproval
    );
    let denied = c.call("action.deny", json!({"actionId": "act_000032"})).await;
    assert_eq!(denied["state"], "denied");
    let again = c.fail("action.deny", json!({"actionId": "act_000032"})).await;
    assert_eq!(again["data"]["code"], "failed_precondition");
    // Nothing is left to decide: the task continues, told what became of its actions.
    loop {
        let e = c.event_of("task.updated").await;
        if e["data"]["task"]["id"] == "task_000030" && e["data"]["task"]["state"] == "succeeded" {
            break;
        }
    }
    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert!(
        calls[0].text.contains("act_000032 files.create"),
        "{}",
        calls[0].text
    );
    assert!(calls[0].text.contains(": denied"), "{}", calls[0].text);

    // Alerts: approval requests resolve with their decision; others are acknowledged and dismissed.
    let alerts = c.call("alert.list", json!({"chumId": chum_id})).await;
    assert!(alerts["alerts"].as_array().unwrap().is_empty(), "{alerts}");
    let resolved = c
        .call("alert.list", json!({"chumId": chum_id, "states": ["resolved"]}))
        .await;
    assert_eq!(resolved["alerts"].as_array().unwrap().len(), 2);
    ask_action(
        &l,
        &chum_id,
        "act_000033",
        "task_000030",
        "ses_000030",
        "/home/u/c.xlsx",
    );
    let seen = c.call("alert.ack", json!({"alertId": "alert_000033"})).await;
    assert_eq!(seen["state"], "seen");
    let refused = c.fail("alert.dismiss", json!({"alertId": "alert_000033"})).await;
    assert_eq!(refused["data"]["code"], "failed_precondition");
    let finding: Alert = serde_json::from_value(json!({"id": "alert_000040", "chumId": chum_id,
        "kind": "finding", "state": "unread", "title": "Totals differ", "body": "Row 7",
        "createdAt": now}))
    .unwrap();
    d.repos.alerts.insert(&finding).unwrap();
    let dismissed = c.call("alert.dismiss", json!({"alertId": "alert_000040"})).await;
    assert_eq!(dismissed["state"], "resolved");

    // Grants: created, listed and revoked by the user only (INV-04).
    let grant = c
        .call(
            "grant.create",
            json!({"chumId": chum_id, "tool": "files.create",
                "constraints": {"destinations": ["/home/u/reports"]}, "effectCeiling": "external.reversible"}),
        )
        .await;
    assert_eq!(grant["createdByClientId"], me);
    assert_eq!(grant["dailyLimit"], 10);
    assert_eq!(grant["allowTainted"], false);
    assert_eq!(
        grant["expiresAt"].as_i64().unwrap(),
        l.clock.now().get() + 90 * 86_400_000
    );
    assert_eq!(
        c.event_of("grant.updated").await["data"]["grant"]["id"],
        grant["id"]
    );
    for bad in [
        json!({"chumId": chum_id, "tool": "mail.send", "constraints": {}, "effectCeiling": "external.irreversible"}),
        json!({"chumId": chum_id, "tool": "files.read", "constraints": {}, "effectCeiling": "read"}),
        json!({"chumId": chum_id, "tool": "chum.memory.write", "constraints": {}, "effectCeiling": "egress"}),
        json!({"chumId": chum_id, "tool": "files.create", "constraints": {}, "effectCeiling": "egress",
            "expiresAt": 1}),
    ] {
        let e = c.fail("grant.create", bad.clone()).await;
        assert_eq!(e["data"]["code"], "invalid_argument", "{bad}");
    }
    let list = c.call("grant.list", json!({"chumId": chum_id})).await;
    assert_eq!(list["grants"].as_array().unwrap().len(), 1);
    let revoked = c.call("grant.revoke", json!({"grantId": grant["id"]})).await;
    assert!(revoked["revokedAt"].is_i64());
    assert_eq!(revoked["tool"], grant["tool"]);
    let list = c.call("grant.list", json!({"chumId": chum_id})).await;
    assert!(list["grants"].as_array().unwrap().is_empty());
    let twice = c.fail("grant.revoke", json!({"grantId": grant["id"]})).await;
    assert_eq!(twice["data"]["code"], "failed_precondition");
    let audit = d.repos.audit.list(None).unwrap();
    for verb in ["grant.create", "grant.revoke", "action.approve", "action.deny"] {
        let e = audit.iter().find(|a| a.what.as_str() == verb).unwrap();
        assert_eq!(e.actor.kind, AuditActorKind::Client, "{verb}");
    }
    l.stop().await;
}

#[test]
fn inv_04_no_runtime_tool_touches_grants_or_policy() {
    for t in openchums_gateway::runtime_tools() {
        let name = t.name.as_str();
        assert!(
            !name.contains("grant") && !name.contains("policy") && !name.contains("permission"),
            "{name}"
        );
    }
}

fn put_skill(l: &Local, chum: &str, name: &str, version: u64) -> SkillVersion {
    let files = std::collections::BTreeMap::from([(
        "SKILL.md".to_owned(),
        b"---\nname: totals\ndescription: Add up the totals\n---\nAdd column C.\n".to_vec(),
    )]);
    let meta: SkillMeta = serde_json::from_value(json!({"description": "Add up the totals", "inputs": [],
        "outputs": [], "checks": [{"name": "sum", "description": "The sum matches"}], "neededTools": [],
        "statusHistory": [], "provenance": []}))
    .unwrap();
    let hash = openchums_store::skill_content_hash(&meta, &files).unwrap();
    let skill: SkillVersion =
        serde_json::from_value(json!({"chumId": chum, "name": name, "version": version,
        "contentHash": hash, "status": "provisional", "meta": meta, "createdAt": l.clock.now()}))
        .unwrap();
    l.daemon.repos.skills.put(&skill, &files).unwrap();
    skill
}

#[tokio::test]
async fn skill_and_memory_methods_match_their_schemas() {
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

    // skill.*
    put_skill(&l, &chum_id, "totals", 1);
    let list = c.call("skill.list", json!({"chumId": chum_id})).await;
    assert_eq!(list["skills"][0]["status"], "provisional");
    let r = json!({"chumId": chum_id, "name": "totals", "version": 1});
    let detail = c.call("skill.inspect", r.clone()).await;
    assert!(detail["instructions"].as_str().unwrap().contains("Add column C."));
    assert_eq!(detail["readiness"]["ready"], false);
    let missing = detail["readiness"]["missing"].to_string();
    assert!(missing.contains("3 fixture cases"), "{missing}");
    // The user's confirmation alone does not verify it: the readiness gate still holds (D-14).
    let refused = c.fail("skill.confirm", r.clone()).await;
    assert_eq!(refused["data"]["code"], "failed_precondition");
    assert!(refused["data"]["message"].as_str().unwrap().contains("not ready"));
    let retired = c.call("skill.retire", r.clone()).await;
    assert_eq!(retired["status"], "retired");
    assert_eq!(
        c.call("skill.list", json!({"chumId": chum_id, "name": "totals"}))
            .await["skills"][0]["status"],
        "retired"
    );
    let gone = c
        .fail(
            "skill.inspect",
            json!({"chumId": chum_id, "name": "totals", "version": 9}),
        )
        .await;
    assert_eq!(gone["data"]["code"], "not_found");

    // memory.*
    let id = ChumId::new(&chum_id).unwrap();
    let record: MemoryRecord = serde_json::from_value(json!({"id": "mem_000001", "chumId": chum_id,
        "kind": "preference", "subjectKey": "report.format", "statement": "The report is a PDF",
        "epistemic": "inferred", "provenance": [{"kind": "session", "ref": "ses_000001"}],
        "scope": "chum", "createdAt": l.clock.now()}))
    .unwrap();
    d.repos
        .memories
        .apply(&MemoryWrite::Insert {
            record,
            supersedes: None,
        })
        .unwrap();
    let found = c
        .call("memory.search", json!({"chumId": chum_id, "query": "report"}))
        .await;
    assert_eq!(found["memories"][0]["id"], "mem_000001");
    let corrected = c
        .call(
            "memory.correct",
            json!({"memoryId": "mem_000001", "statement": "The report is an Excel workbook"}),
        )
        .await;
    // The correction is the user's statement, with their message as provenance (INV-11).
    assert_eq!(corrected["epistemic"], "user_stated");
    assert_eq!(corrected["subjectKey"], "report.format");
    assert_eq!(corrected["provenance"][0]["kind"], "message");
    let note = d
        .repos
        .messages
        .list_by_chum(&id, None, None)
        .unwrap()
        .into_iter()
        .find(|m| m.id.as_str() == corrected["provenance"][0]["ref"].as_str().unwrap())
        .unwrap();
    assert_eq!(note.role, MessageRole::User);
    assert!(message_text(&note).contains("The report is an Excel workbook"));
    let old = d
        .repos
        .memories
        .get(&MemoryId::new("mem_000001").unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(old.superseded_by.as_ref().unwrap().as_str(), corrected["id"]);
    let found = c
        .call(
            "memory.search",
            json!({"chumId": chum_id, "query": "report", "limit": 5}),
        )
        .await;
    assert_eq!(found["memories"].as_array().unwrap().len(), 1);
    assert_eq!(found["memories"][0]["id"], corrected["id"]);
    let stale = c
        .fail(
            "memory.correct",
            json!({"memoryId": "mem_000001", "statement": "Again"}),
        )
        .await;
    assert_eq!(stale["data"]["code"], "failed_precondition");
    let deleted = c
        .call("memory.delete", json!({"memoryId": corrected["id"]}))
        .await;
    assert_eq!(deleted["ok"], true);
    let found = c
        .call("memory.search", json!({"chumId": chum_id, "query": "report"}))
        .await;
    assert!(found["memories"].as_array().unwrap().is_empty());
    let audit = d.repos.audit.list(None).unwrap();
    for verb in ["skill.retire", "memory.correct", "memory.delete"] {
        let e = audit.iter().find(|a| a.what.as_str() == verb).unwrap();
        assert_eq!(e.actor.kind, AuditActorKind::Client, "{verb}");
    }
    l.stop().await;
}

/// A connector package whose server exits at once, so starting it fails and leaves it `degraded`.
fn package(root: &std::path::Path, id: &str, version: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let dir = root.join(format!("{id}-{version}"));
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let manifest = json!({"manifestVersion": 1, "id": id, "name": "Notes", "publisher": "Tests",
        "version": version, "runtime": ">=0.1.0, <0.2.0", "roles": ["capability"],
        "launch": {"transport": "stdio", "command": "./bin/server"},
        "tools": [{"name": "write", "effect": "external.reversible", "destinationParams": ["path"]}],
        "config": [{"key": "token", "label": "Token", "type": "secret", "required": true}]});
    std::fs::write(dir.join("connector.json"), manifest.to_string()).unwrap();
    std::fs::write(dir.join("bin/server"), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(dir.join("bin/server"), std::fs::Permissions::from_mode(0o755)).unwrap();
    dir.display().to_string()
}

#[tokio::test]
async fn connector_methods_match_their_schemas_and_keep_the_users_decisions() {
    let l = local_daemon(|_| {}).await;
    let d = &l.daemon;
    let mut c = l.client().await;
    let src = l.temp.path().join("packages");
    // A client cannot claim builtin trust: the schema has no such value.
    let builtin = c
        .raw(
            "connector.install",
            json!({"source": package(&src, "notes", "0.1.0"), "trust": "builtin"}),
        )
        .await;
    assert_eq!(builtin["error"]["code"], -32602);

    let installed = c
        .call(
            "connector.install",
            json!({"source": package(&src, "notes", "0.1.0"), "trust": "pinned"}),
        )
        .await;
    assert_eq!(installed["state"], "validated");
    assert_eq!(installed["trustTier"], "pinned");
    let id = installed["id"].clone();
    let configured = c
        .call(
            "connector.configure",
            json!({"connectorId": id, "values": {"token": "notes-secret-value-91"}}),
        )
        .await;
    assert_eq!(configured["state"], "configured");
    assert!(!configured.to_string().contains("notes-secret-value-91"));
    // Enabling starts the connection; this server exits, so the connector is degraded and retrying.
    let enabled = c.call("connector.enable", json!({"connectorId": id})).await;
    assert_eq!(enabled["state"], "degraded");
    let list = c.call("connector.list", json!({})).await;
    let view = &list["connectors"][0];
    assert_eq!(view["connected"], false);
    assert!(view["lastError"].is_string());
    assert!(!list.to_string().contains("notes-secret-value-91"));
    let classified = c
        .call(
            "connector.classify",
            json!({"connectorId": id, "tool": "notes.archive", "effect": "read"}),
        )
        .await;
    assert_eq!(classified["toolEffects"]["notes.archive"], "read");

    // Updating a running connector needs the user's decision for exactly the new package.
    let next = package(&src, "notes", "0.1.1");
    let undecided = c
        .fail("connector.update", json!({"connectorId": id, "source": next}))
        .await;
    assert_eq!(undecided["data"]["code"], "failed_precondition");
    let hash = undecided["data"]["details"]["packageHash"].clone();
    assert!(hash.is_string());
    let wrong = c
        .fail(
            "connector.update",
            json!({"connectorId": id, "source": next, "packageHash": "e".repeat(64)}),
        )
        .await;
    assert_eq!(wrong["data"]["code"], "failed_precondition");
    let updated = c
        .call(
            "connector.update",
            json!({"connectorId": id, "source": next, "packageHash": hash}),
        )
        .await;
    assert_eq!(updated["version"], "0.1.1");

    // An untrusted connector runs only with the user's explicit allowance.
    let other = c
        .call(
            "connector.install",
            json!({"source": package(&src, "jots", "0.1.0"), "trust": "untrusted"}),
        )
        .await;
    let oid = other["id"].clone();
    c.call(
        "connector.configure",
        json!({"connectorId": oid, "values": {"token": "jots-secret-value-77"}}),
    )
    .await;
    let refused = c.fail("connector.enable", json!({"connectorId": oid})).await;
    assert_eq!(refused["data"]["code"], "failed_precondition");
    let allowed = c
        .call(
            "connector.enable",
            json!({"connectorId": oid, "allowUntrusted": true}),
        )
        .await;
    assert_ne!(allowed["state"], "configured");

    let disabled = c.call("connector.disable", json!({"connectorId": id})).await;
    assert_eq!(disabled["state"], "disabled");
    let removed = c.call("connector.remove", json!({"connectorId": id})).await;
    assert_eq!(removed["state"], "removed");
    let audit = d.repos.audit.list(None).unwrap();
    let enable = audit
        .iter()
        .find(|a| {
            a.what.as_str() == "connector.enable"
                && a.refs.get("allowUntrusted").map(|v| v.as_str()) == Some("true")
        })
        .unwrap();
    assert_eq!(enable.actor.kind, AuditActorKind::Client);
    for verb in [
        "connector.install",
        "connector.configure",
        "connector.update",
        "connector.remove",
    ] {
        let e = audit.iter().find(|a| a.what.as_str() == verb).unwrap();
        assert_eq!(e.actor.kind, AuditActorKind::Client, "{verb}");
    }
    l.stop().await;
}

#[tokio::test]
async fn action_resolve_reconciles_again_or_takes_the_users_word() {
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
    let now = l.clock.now();
    let t = task(&chum_id, "task_000050", "running", now);
    d.repos.tasks.insert_if_new(&t).unwrap();
    let a = ask_action(
        &l,
        &chum_id,
        "act_000051",
        "task_000050",
        "ses_000050",
        "/home/u/r.xlsx",
    );
    let mut doubt = a.clone();
    doubt.state = ActionState::InDoubt;
    d.repos.actions.update(&doubt, a.state).unwrap();

    // Without an answer the runtime asks the connector again; none serves `files` here, so the user is asked.
    let again = c.call("action.resolve", json!({"actionId": "act_000051"})).await;
    assert_eq!(again["state"], "in_doubt");
    let alerts = c.call("alert.list", json!({"chumId": chum_id})).await;
    let question = alerts["alerts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["kind"] == "action_in_doubt")
        .unwrap()
        .clone();
    assert_eq!(question["actionId"], "act_000051");
    // The user's word settles it and resolves the question.
    let settled = c
        .call(
            "action.resolve",
            json!({"actionId": "act_000051", "outcome": "failed"}),
        )
        .await;
    assert_eq!(settled["state"], "failed");
    assert!(settled["outcome"].as_str().unwrap().contains("did not happen"));
    let open = c.call("alert.list", json!({"chumId": chum_id})).await;
    assert!(
        !open["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["kind"] == "action_in_doubt")
    );
    let twice = c
        .fail(
            "action.resolve",
            json!({"actionId": "act_000051", "outcome": "succeeded"}),
        )
        .await;
    assert_eq!(twice["data"]["code"], "failed_precondition");
    // An action waiting for approval is decided by approve or deny, not resolved.
    ask_action(
        &l,
        &chum_id,
        "act_000052",
        "task_000050",
        "ses_000050",
        "/home/u/s.xlsx",
    );
    let pending = c.fail("action.resolve", json!({"actionId": "act_000052"})).await;
    assert_eq!(pending["data"]["code"], "failed_precondition");
    let audit = d.repos.audit.list(None).unwrap();
    let e = audit
        .iter()
        .find(|e| e.what.as_str() == "action.resolve")
        .unwrap();
    assert_eq!(e.actor.kind, AuditActorKind::Client);
    l.stop().await;
}
