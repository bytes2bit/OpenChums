//! `Daemon` in process with a fake clock (SPEC §4.2, §6.2, INV-05; PLAN S-060, S-061).
use openchums_daemon::*;
use openchums_protocol::*;
use openchums_testkit::FakeClock;
use std::{
    io::Write,
    sync::{Arc, Mutex},
};

const MINUTE: i64 = 60_000;
const ALL_STATES: [TaskState; 9] = [
    TaskState::Queued,
    TaskState::Ready,
    TaskState::Running,
    TaskState::WaitingInput,
    TaskState::WaitingApproval,
    TaskState::Blocked,
    TaskState::Succeeded,
    TaskState::Failed,
    TaskState::Cancelled,
];

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);
impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Captured {
    fn events(&self) -> Vec<serde_json::Value> {
        String::from_utf8(self.0.lock().unwrap().clone())
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

struct Rig {
    _temp: tempfile::TempDir,
    clock: Arc<FakeClock>,
    log: Captured,
    daemon: Daemon,
}

async fn start(passphrase: &str) -> Rig {
    start_with(passphrase, None).await
}

async fn start_with(passphrase: &str, engine: Option<Arc<dyn openchums_core::AgentEngine>>) -> Rig {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join("config.toml"),
        "[runtime]\nlisten = \"127.0.0.1:0\"\n\n[secrets]\nstore = \"file\"\n",
    )
    .unwrap();
    let clock = Arc::new(FakeClock::default());
    let log = Captured::default();
    let mut o = DaemonOptions::new(&home);
    o.secrets_passphrase = Some(passphrase.into());
    o.builtin_connectors = Some(temp.path().join("no-builtins"));
    o.clock = Some(clock.clone());
    o.timers = Some(clock.clone());
    o.log_sink = Some(Box::new(log.clone()));
    o.engine = engine;
    let daemon = Daemon::start(o).await.unwrap_or_else(|e| panic!("{}", e.message));
    Rig {
        _temp: temp,
        clock,
        log,
        daemon,
    }
}

#[tokio::test]
async fn inv_05_the_secret_store_passphrase_is_registered_for_redaction() {
    let pass = "daemon-test-passphrase-not-real-7c1e";
    let rig = start(pass).await;
    assert!(!openchums_util::redact(&format!("x {pass} y")).contains(pass));
    rig.daemon.shutdown().await;
}

#[tokio::test]
async fn the_daemon_scheduler_turns_a_due_schedule_into_one_task() {
    let rig = start("daemon-test-passphrase-not-real-0002").await;
    let d = &rig.daemon;
    let now = rig.clock.now();
    let chum: Chum = serde_json::from_value(serde_json::json!({"id": "chum_000001", "name": "Ledger",
        "timezone": "Europe/Paris", "locale": "fr-FR", "paused": false, "createdAt": now}))
    .unwrap();
    d.repos.chums.insert(&chum).unwrap();
    // 06:00Z is 07:00 in Paris; the trigger fires at 07:30.
    let trigger: Trigger = serde_json::from_value(serde_json::json!({"id": "trg_000001",
        "chumId": "chum_000001", "title": "Morning report",
        "spec": {"kind": "schedule", "cron": "30 7 * * *"}}))
    .unwrap();
    d.repos.triggers.insert(&trigger).unwrap();
    rig.clock.advance(2 * MINUTE).await; // a rescan sees the trigger
    rig.clock.advance(40 * MINUTE).await;
    let tasks = d.repos.tasks.list_by_state(&ALL_STATES, None).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].trigger_id.as_ref(), Some(&trigger.id));
    // Without an engine the coordinator holds it with a plain reason.
    assert_eq!(tasks[0].blocked, Some(openchums_core::no_engine_block()));
    let created: Vec<_> = rig
        .log
        .events()
        .into_iter()
        .filter(|e| e["event"] == "scheduler.tasks_created")
        .collect();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0]["tasks"][0], tasks[0].id.as_str());

    // After shutdown the scheduler is stopped: the next day's occurrence creates nothing.
    let Rig { clock, daemon, .. } = rig;
    let tasks = daemon.repos.tasks.clone();
    let _still_referenced = daemon.scheduler.clone();
    daemon.shutdown().await;
    clock.advance(24 * 60 * MINUTE).await;
    assert_eq!(tasks.list_by_state(&ALL_STATES, None).unwrap().len(), 1);
}

#[tokio::test]
async fn with_an_engine_the_daemon_runs_sessions_in_their_own_workspace_and_gateway_endpoint() {
    use openchums_engine::*;
    let specs: Arc<Mutex<Vec<SessionSpec>>> = Arc::default();
    let seen = specs.clone();
    let engine = FakeEngine::new(FakeEngineOptions {
        script: Arc::new(move |_, ctx| {
            seen.lock().unwrap().push(ctx.spec.clone());
            vec![FakeStep::Say("Done.".into())]
        }),
        ..Default::default()
    });
    let rig = start_with(
        "daemon-test-passphrase-not-real-0003",
        Some(Arc::new(engine.clone())),
    )
    .await;
    let d = &rig.daemon;
    assert!(
        start("daemon-test-passphrase-not-real-0004")
            .await
            .daemon
            .sessions
            .is_none()
    );
    let chum: Chum = serde_json::from_value(serde_json::json!({"id": "chum_000001", "name": "Ledger",
        "timezone": "Europe/Paris", "locale": "fr-FR", "paused": false, "createdAt": rig.clock.now()}))
    .unwrap();
    d.repos.chums.insert(&chum).unwrap();
    let sessions = d.sessions.clone().unwrap();
    let s = sessions
        .create(openchums_services::NewSession {
            chum_id: chum.id.clone(),
            kind: SessionKind::Conversation,
            task_id: None,
        })
        .await
        .unwrap();
    sessions
        .send(&s.id, "Hello", TurnHandlers::default())
        .await
        .unwrap();
    let spec = specs.lock().unwrap()[0].clone();
    let gateway = spec.gateway.as_ref().expect("a conversation has a gateway");
    assert!(gateway.url.starts_with(d.gateway.url()), "{}", gateway.url);
    assert!(gateway.url.ends_with(s.id.as_str()));
    let workspace = std::path::PathBuf::from(spec.workspace_dir.as_str());
    assert!(workspace.is_dir());
    assert!(workspace.starts_with(d.home.chums.join("chum_000001")));
    assert_eq!(spec.model.model_id.as_str(), "gpt-6-luna");
    assert!(
        d.gateway.surface(&s.id).is_some(),
        "the session's gateway endpoint is open"
    );

    let Rig { daemon, .. } = rig;
    let repo = daemon.repos.sessions.clone();
    daemon.shutdown().await;
    assert!(engine.closed_sessions().contains(&s.id));
    assert_eq!(
        repo.get(&s.id).unwrap().unwrap().state,
        SessionState::Active,
        "records outlive the process"
    );
}

#[tokio::test]
async fn with_an_engine_the_daemon_runs_a_queued_task_to_its_outcome() {
    use openchums_engine::*;
    let engine = FakeEngine::new(FakeEngineOptions {
        script: Arc::new(|_, _| vec![FakeStep::Say("The export is done.".into())]),
        ..Default::default()
    });
    let rig = start_with("daemon-test-passphrase-not-real-0005", Some(Arc::new(engine))).await;
    let d = &rig.daemon;
    let now = rig.clock.now();
    let chum: Chum = serde_json::from_value(serde_json::json!({"id": "chum_000001", "name": "Ledger",
        "timezone": "Europe/Paris", "locale": "fr-FR", "paused": false, "createdAt": now}))
    .unwrap();
    d.repos.chums.insert(&chum).unwrap();
    let task: Task = serde_json::from_value(serde_json::json!({"id": "task_000001", "chumId": "chum_000001",
        "idempotencyKey": "manual:test:1", "title": "Monthly export", "state": "queued", "leases": [],
        "budget": {}, "routePolicy": {}, "createdAt": now, "updatedAt": now}))
    .unwrap();
    d.repos.tasks.insert_if_new(&task).unwrap();
    // The coordinator's next rescan picks it up.
    rig.clock.advance(5_000).await;
    for _ in 0..400 {
        if d.repos.tasks.get(&task.id).unwrap().unwrap().state == TaskState::Succeeded {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let done = d.repos.tasks.get(&task.id).unwrap().unwrap();
    assert_eq!(done.state, TaskState::Succeeded);
    assert_eq!(done.outcome.unwrap().summary, "The export is done.");
    let events: Vec<String> = rig
        .log
        .events()
        .iter()
        .map(|e| e["event"].as_str().unwrap().to_owned())
        .collect();
    assert!(events.contains(&"task.started".to_owned()), "{events:?}");
    rig.daemon.shutdown().await;
}

#[tokio::test]
async fn the_daemon_serves_the_client_api_to_paired_clients_and_streams_chum_events() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest, http::HeaderValue};
    let rig = start("daemon-test-passphrase-not-real-0003").await;
    let d = &rig.daemon;
    let home = d.home.root.clone();
    // Local clients find the endpoint in the home while the daemon runs.
    let url = std::fs::read_to_string(home.join(CLIENT_API_URL_FILE)).unwrap();
    assert_eq!(url, d.client_api.url());
    let ready: Vec<_> = rig
        .log
        .events()
        .into_iter()
        .filter(|e| e["event"] == "daemon.ready")
        .collect();
    assert_eq!(ready[0]["clientApi"], url.as_str());
    let now = rig.clock.now();
    let chum: Chum = serde_json::from_value(serde_json::json!({"id": "chum_000001", "name": "Ledger",
        "timezone": "Europe/Paris", "locale": "fr-FR", "paused": false, "createdAt": now}))
    .unwrap();
    // Inserting the Chum publishes it on its stream (§12.2).
    d.repos.chums.insert(&chum).unwrap();
    let actor = AuditActor {
        kind: AuditActorKind::Runtime,
        id: None,
    };
    let (_, token) = d.clients.pair("Laptop", &actor).unwrap();
    // The token never reaches a log line.
    assert!(!openchums_util::redact(&token).contains(&token));
    let mut request = url.as_str().into_client_request().unwrap();
    request.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    let subscribe = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "events.subscribe",
        "params": {"chumId": "chum_000001", "afterSeq": 0}});
    ws.send(Message::Text(subscribe.to_string().into()))
        .await
        .unwrap();
    let mut got = vec![];
    while got.len() < 2 {
        if let Some(Ok(Message::Text(t))) = ws.next().await {
            got.push(serde_json::from_str::<serde_json::Value>(t.as_str()).unwrap());
        }
    }
    assert_eq!(got[0]["result"]["latestSeq"], 1);
    assert_eq!(got[1]["params"]["kind"], "chum.created");
    let Rig { daemon, .. } = rig;
    daemon.shutdown().await;
    // Stopping closes the connection and removes the endpoint file.
    let closed = loop {
        match ws.next().await {
            Some(Ok(Message::Close(f))) => break f.map(|f| u16::from(f.code)),
            Some(Ok(_)) => continue,
            _ => break None,
        }
    };
    assert_eq!(closed, Some(1001));
    assert!(!home.join(CLIENT_API_URL_FILE).exists());
}
