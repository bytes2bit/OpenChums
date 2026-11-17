//! Event ingestion from a real connector process: the loopback emit endpoint and scheduled polling feed
//! the event router (SPEC §11.2, §6.2, ADR-0019).
use openchums_connector_host::*;
use openchums_core::*;
use openchums_protocol::*;
use openchums_services::*;
use openchums_testkit::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

const EVENTS: &str = env!("CARGO_BIN_EXE_event-mcp-server");

#[derive(Default)]
struct MemorySecrets(Mutex<BTreeMap<String, Vec<u8>>>);
impl SecretStore for MemorySecrets {
    fn set(&self, key: &str, value: &[u8]) -> PortResult<()> {
        self.0.lock().unwrap().insert(key.into(), value.into());
        Ok(())
    }
    fn get(&self, key: &str) -> PortResult<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn delete(&self, key: &str) -> PortResult<()> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
    fn has(&self, key: &str) -> PortResult<bool> {
        Ok(self.0.lock().unwrap().contains_key(key))
    }
}

fn user() -> AuditActor {
    AuditActor {
        kind: AuditActorKind::Client,
        id: Some(Text::new("client_000001").unwrap()),
    }
}

fn manifest(polled: bool) -> Value {
    let mut m = json!({
        "manifestVersion": 1, "id": "inbox", "name": "Inbox", "publisher": "Test", "version": "1.0.0",
        "runtime": ">=0.1.0", "roles": ["event-source"],
        "launch": {"transport": "stdio", "command": "event-mcp-server"},
        "tools": [{"name": "poll", "effect": "read"}],
        "events": [{"type": "message.received"}],
        "config": [
            {"key": "emit_body", "label": "Emit", "type": "string"},
            {"key": "emit_times", "label": "Times", "type": "integer"},
            {"key": "emit_token_file", "label": "Token file", "type": "string"},
            {"key": "poll_events", "label": "Poll", "type": "string"}
        ]
    });
    if polled {
        m["pollTool"] = json!("poll");
    }
    m
}

struct Rig {
    sc: Scenario,
    trigger: Trigger,
    host: Arc<ConnectorHost>,
    rt: Arc<ConnectorRuntime>,
    intake: Arc<EventIntake>,
}

impl Rig {
    async fn new(poll_interval_ms: i64) -> Self {
        let sc = start_scenario(ScenarioOptions::default()).unwrap();
        let chum = sc.add_chum().unwrap();
        let trigger: Trigger = serde_json::from_value(json!({"id": "trg_000001", "chumId": chum.id,
            "title": "New mail", "spec": {"kind": "event", "source": "inbox", "eventType": "message.received"}}))
        .unwrap();
        sc.repos.triggers.insert(&trigger).unwrap();
        let router = Arc::new(EventRouter::new(EventRouterDeps {
            tx: Arc::new(sc.db.clone()),
            triggers: sc.repos.triggers.clone(),
            events: sc.repos.events.clone(),
            tasks: sc.repos.tasks.clone(),
            artifacts: sc.repos.artifacts.clone(),
            ids: sc.ids.clone(),
            clock: sc.clock.clone(),
        }));
        let intake = EventIntake::start(EventIntakeDeps {
            sink: router,
            ids: sc.ids.clone(),
            clock: sc.clock.clone(),
        })
        .await
        .unwrap();
        let host = Arc::new(ConnectorHost::new(ConnectorHostDeps {
            clock: sc.clock.clone(),
            ids: sc.ids.clone(),
            tx: Arc::new(sc.db.clone()),
            connectors: sc.repos.connectors.clone(),
            grants: sc.repos.grants.clone(),
            secrets: Arc::new(MemorySecrets::default()),
            audit: sc.repos.audit.clone(),
            packages: sc.home.connectors.clone(),
            runtime_version: SemVer::new("0.1.0").unwrap(),
        }));
        let mut deps = ConnectorRuntimeDeps::new(host.clone(), sc.clock.clone(), sc.clock.clone());
        let bin = Path::new(EVENTS).parent().unwrap().display().to_string();
        deps.path = Some(OsString::from(format!("{bin}:/usr/bin:/bin")));
        deps.connect_timeout = Duration::from_secs(20);
        deps.call_timeout = Duration::from_secs(20);
        deps.events = Some(intake.clone());
        deps.poll_interval_ms = poll_interval_ms;
        let rt = ConnectorRuntime::new(deps);
        Self {
            sc,
            trigger,
            host,
            rt,
            intake,
        }
    }

    fn install(&self, polled: bool, config: Value) -> ConnectorInstall {
        let src = self.sc.root.join("sources").join("inbox");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("connector.json"),
            serde_json::to_vec(&manifest(polled)).unwrap(),
        )
        .unwrap();
        let c = self.host.install(&src, TrustTier::Pinned, &user()).unwrap();
        let change = ConnectorConfiguration {
            values: config.as_object().unwrap().clone(),
            enabled_tools: None,
        };
        self.host.configure(&c.id, &change, &user()).unwrap()
    }

    fn state_file(&self, name: &str) -> PathBuf {
        self.host
            .state_dir(&ConnectorName::new("inbox").unwrap())
            .join(name)
    }

    fn lines(&self, name: &str) -> Vec<String> {
        std::fs::read_to_string(self.state_file(name))
            .map(|s| s.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    fn tasks(&self) -> Vec<Task> {
        self.sc
            .repos
            .tasks
            .list_by_state(&[TaskState::Queued], None)
            .unwrap()
            .into_iter()
            .filter(|t| t.trigger_id.as_ref() == Some(&self.trigger.id))
            .collect()
    }

    fn polls(&self) -> u64 {
        self.rt.status("inbox").map_or(0, |s| s.polls)
    }

    fn intake_manifest(&self) -> Arc<ConnectorManifest> {
        Arc::new(serde_json::from_value(manifest(false)).unwrap())
    }
}

async fn eventually(what: &str, check: impl Fn() -> bool) {
    for _ in 0..500 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

fn mail(id: &str) -> Value {
    json!({"type": "message.received", "externalId": id, "payload": {"subject": "Q4 figures"}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inv_08_an_emitted_event_delivered_twice_yields_one_task() {
    let r = Rig::new(DEFAULT_POLL_INTERVAL_MS).await;
    let c = r.install(
        false,
        json!({"emit_body": json!({"events": [mail("m-1")]}).to_string(), "emit_times": 2}),
    );
    let c = r.rt.enable(&c.id, &user()).await.unwrap();
    assert_eq!(c.state, ConnectorState::Enabled);
    eventually("two emit responses", || r.lines("emit.log").len() == 2).await;
    assert_eq!(
        r.lines("emit.log"),
        [
            r#"200 {"accepted":1,"duplicates":0}"#,
            r#"200 {"accepted":0,"duplicates":1}"#
        ]
    );
    let tasks = r.tasks();
    assert_eq!(tasks.len(), 1);
    let input = EventTaskInput::from_task(&tasks[0]).unwrap();
    assert!(input.untrusted && input.events.len() == 1);
    assert_eq!(input.events[0].source, "inbox");
    assert_eq!(input.events[0].external_id, "m-1");
    let stored =
        r.sc.repos
            .artifacts
            .get(&tasks[0].chum_id, input.events[0].payload.as_ref().unwrap())
            .unwrap()
            .unwrap();
    assert!(stored.artifact.provenance.tainted);
    r.rt.disable(&c.id, &user()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inv_08_a_polled_event_seen_twice_yields_one_task_and_the_cursor_returns() {
    let r = Rig::new(DEFAULT_POLL_INTERVAL_MS).await;
    let c = r.install(true, json!({"poll_events": json!([mail("m-7")]).to_string()}));
    r.rt.enable(&c.id, &user()).await.unwrap();
    eventually("the first poll", || r.polls() == 1).await;
    assert_eq!(r.tasks().len(), 1);
    // Nothing more until the interval passes on the injected clock.
    r.sc.clock.advance(DEFAULT_POLL_INTERVAL_MS - 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(r.polls(), 1);
    r.sc.clock.advance(1).await;
    eventually("the second poll", || r.polls() == 2).await;
    assert_eq!(r.lines("polls.log"), ["-", "c1"]);
    assert_eq!(r.tasks().len(), 1);
    assert_eq!(r.rt.status("inbox").unwrap().last_poll_error, None);
    // Disabling stops polling.
    r.rt.disable(&c.id, &user()).await.unwrap();
    r.sc.clock.advance(DEFAULT_POLL_INTERVAL_MS * 2).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(r.lines("polls.log").len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn polling_never_runs_more_often_than_once_a_minute() {
    let r = Rig::new(1_000).await;
    let c = r.install(true, json!({"poll_events": "[]"}));
    r.rt.enable(&c.id, &user()).await.unwrap();
    eventually("the first poll", || r.polls() == 1).await;
    r.sc.clock.advance(MIN_POLL_INTERVAL_MS - 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(r.polls(), 1);
    r.sc.clock.advance(1).await;
    eventually("the second poll", || r.polls() == 2).await;
    r.rt.disable(&c.id, &user()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_invalid_poll_result_is_reported_and_records_nothing() {
    let r = Rig::new(DEFAULT_POLL_INTERVAL_MS).await;
    let bad = json!([mail("m-1"), {"type": "message.deleted", "externalId": "m-2"}]);
    let c = r.install(true, json!({"poll_events": bad.to_string()}));
    r.rt.enable(&c.id, &user()).await.unwrap();
    eventually("a poll error", || {
        r.rt.status("inbox").and_then(|s| s.last_poll_error).is_some()
    })
    .await;
    let status = r.rt.status("inbox").unwrap();
    assert!(
        status
            .last_poll_error
            .unwrap()
            .contains("does not declare the event type message.deleted")
    );
    assert_eq!(status.polls, 0);
    assert!(
        r.sc.repos
            .events
            .get_by_source_external_id("inbox", "m-1")
            .unwrap()
            .is_none()
    );
    assert!(r.tasks().is_empty());
    r.rt.disable(&c.id, &user()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_emit_token_dies_with_its_connection() {
    let r = Rig::new(DEFAULT_POLL_INTERVAL_MS).await;
    let c = r.install(false, json!({"emit_token_file": "token"}));
    r.rt.enable(&c.id, &user()).await.unwrap();
    eventually("the token file", || r.state_file("token").exists()).await;
    let old = std::fs::read_to_string(r.state_file("token")).unwrap();
    let post = |token: String| {
        let url = r.intake.url().to_owned();
        async move {
            reqwest::Client::new()
                .post(url)
                .bearer_auth(token)
                .json(&json!({"events": [mail("m-9")]}))
                .send()
                .await
                .unwrap()
                .status()
        }
    };
    assert_eq!(post(old.clone()).await, 200);
    r.rt.disable(&c.id, &user()).await.unwrap();
    assert_eq!(post(old.clone()).await, 401);
    std::fs::remove_file(r.state_file("token")).unwrap();
    r.rt.enable(&c.id, &user()).await.unwrap();
    eventually("a new token file", || r.state_file("token").exists()).await;
    let new = std::fs::read_to_string(r.state_file("token")).unwrap();
    assert_ne!(new, old);
    assert_eq!(post(old).await, 401);
    r.rt.disable(&c.id, &user()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_emit_endpoint_authenticates_and_validates_requests() {
    let r = Rig::new(DEFAULT_POLL_INTERVAL_MS).await;
    let cred = r.intake.register(r.intake_manifest());
    assert_eq!(cred.url, r.intake.url());
    let http = reqwest::Client::new();
    let send = |req: reqwest::RequestBuilder| async move {
        let res = req.send().await.unwrap();
        (res.status().as_u16(), res.text().await.unwrap())
    };
    let url = r.intake.url();
    let body = json!({"events": [mail("m-1")]});
    assert_eq!(send(http.post(url).json(&body)).await.0, 401);
    assert_eq!(send(http.post(url).bearer_auth("wrong").json(&body)).await.0, 401);
    assert_eq!(send(http.get(url).bearer_auth(&cred.token)).await.0, 405);
    assert_eq!(
        send(
            http.post(url)
                .bearer_auth(&cred.token)
                .header("Host", "evil.example")
                .json(&body)
        )
        .await
        .0,
        403
    );
    let other = url.replace("/events", "/other");
    assert_eq!(
        send(http.post(other).bearer_auth(&cred.token).json(&body))
            .await
            .0,
        404
    );
    assert_eq!(
        send(http.post(url).bearer_auth(&cred.token).body("{not json"))
            .await
            .0,
        400
    );
    assert_eq!(
        send(
            http.post(url)
                .bearer_auth(&cred.token)
                .json(&json!({"events": []}))
        )
        .await
        .0,
        400
    );
    // One invalid event rejects the request before anything is recorded.
    let mixed = json!({"events": [mail("m-1"), {"type": "message.deleted", "externalId": "m-2"}]});
    let (status, text) = send(http.post(url).bearer_auth(&cred.token).json(&mixed)).await;
    assert_eq!(status, 400);
    assert!(
        text.contains("does not declare the event type message.deleted"),
        "{text}"
    );
    assert!(
        r.sc.repos
            .events
            .get_by_source_external_id("inbox", "m-1")
            .unwrap()
            .is_none()
    );
    let huge = json!({"events": [{"type": "message.received", "externalId": "m-3",
        "payload": {"body": "x".repeat(MAX_EMIT_BODY_BYTES)}}]});
    assert_eq!(
        send(http.post(url).bearer_auth(&cred.token).json(&huge)).await.0,
        413
    );
    let ok = send(http.post(url).bearer_auth(&cred.token).json(&body)).await;
    assert_eq!(ok, (200, r#"{"accepted":1,"duplicates":0}"#.to_owned()));
    assert_eq!(r.tasks().len(), 1);
    r.intake.revoke(&cred);
    assert_eq!(
        send(http.post(url).bearer_auth(&cred.token).json(&body)).await.0,
        401
    );
}

#[test]
fn emit_tokens_are_redacted() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let r = Rig::new(DEFAULT_POLL_INTERVAL_MS).await;
        let cred = r.intake.register(r.intake_manifest());
        let line = format!("posting with {}", cred.token);
        assert!(!openchums_util::redact(&line).contains(&cred.token));
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_stops_connections_and_polls_but_keeps_records_for_the_next_boot() {
    let r = Rig::new(DEFAULT_POLL_INTERVAL_MS).await;
    let c = r.install(true, json!({"poll_events": "[]", "emit_token_file": "token"}));
    r.rt.enable(&c.id, &user()).await.unwrap();
    eventually("the first poll", || r.polls() == 1).await;
    eventually("the token file", || r.state_file("token").exists()).await;
    let token = std::fs::read_to_string(r.state_file("token")).unwrap();
    r.rt.shutdown();
    let status = r.rt.status("inbox").unwrap();
    assert!(!status.connected);
    assert!(r.rt.client("inbox").is_none());
    assert_eq!(
        r.sc.clock.pending_timers(),
        0,
        "no poll or retry is left scheduled"
    );
    assert_eq!(r.host.get(&c.id).unwrap().state, ConnectorState::Enabled);
    let refused = reqwest::Client::new()
        .post(r.intake.url())
        .bearer_auth(&token)
        .json(&json!({"events": [mail("m-1")]}))
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(refused, 401);
    std::fs::remove_file(r.state_file("token")).unwrap();
    r.rt.boot().await.unwrap();
    assert!(r.rt.status("inbox").unwrap().connected);
    eventually("a new token file", || r.state_file("token").exists()).await;
    r.rt.disable(&c.id, &user()).await.unwrap();
}
