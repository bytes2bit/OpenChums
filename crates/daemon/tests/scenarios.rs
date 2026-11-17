//! M1 acceptance scenarios SC-01 to SC-03 (SPEC §16) against the composed daemon: real store, scheduler,
//! event endpoint, coordinator, session manager and gateway, with the fake engine standing in for the model.
mod common;
use common::*;
use openchums_core::*;
use openchums_daemon::*;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_testkit::FakeClock;
use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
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

fn chum(now: EpochMs) -> Chum {
    serde_json::from_value(
        json!({"id": "chum_000001", "name": "Ledger", "timezone": "Europe/Paris",
        "locale": "fr-FR", "paused": false, "createdAt": now}),
    )
    .unwrap()
}
fn trigger(v: Value) -> Trigger {
    serde_json::from_value(v).unwrap()
}
fn mail_manifest() -> ConnectorManifest {
    serde_json::from_value(
        json!({"manifestVersion": 1, "id": "mail", "name": "Mail", "publisher": "Test",
        "version": "1.0.0", "runtime": ">=0.1.0", "roles": ["event-source"],
        "launch": {"transport": "stdio", "command": "mail-server"},
        "events": [{"type": "message.received"}]}),
    )
    .unwrap()
}
fn mail_event(id: &str) -> Value {
    json!({"type": "message.received", "externalId": id, "payload": {"from": "bank@example.test",
        "subject": "March statement"}})
}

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

struct InProcess {
    _temp: tempfile::TempDir,
    clock: Arc<FakeClock>,
    engine: FakeEngine,
    daemon: Daemon,
}

/// A daemon in this process on a fake clock, with a fake engine that finishes every turn.
async fn in_process() -> InProcess {
    let (temp, home) = temp_home();
    let clock = Arc::new(FakeClock::default());
    let engine = FakeEngine::new(FakeEngineOptions {
        script: Arc::new(|_, _| {
            let usage: RawUsage =
                serde_json::from_value(json!({"inputTokens": 900, "outputTokens": 40})).unwrap();
            vec![
                FakeStep::Usage(usage),
                FakeStep::Say("Report filed: 5 of 5 statements matched.".into()),
            ]
        }),
        ..Default::default()
    });
    let mut o = DaemonOptions::new(&home);
    o.secrets_passphrase = Some(PASSPHRASE.into());
    o.builtin_connectors = Some(temp.path().join("no-builtins"));
    o.clock = Some(clock.clone());
    o.timers = Some(clock.clone());
    o.log_sink = Some(Box::new(Captured::default()));
    o.engine = Some(Arc::new(engine.clone()));
    let daemon = Daemon::start(o).await.unwrap_or_else(|e| panic!("{}", e.message));
    InProcess {
        _temp: temp,
        clock,
        engine,
        daemon,
    }
}

async fn eventually(what: &str, cond: impl Fn() -> bool) {
    for _ in 0..2000 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test]
async fn sc_01_scheduled_work_runs_and_its_outcome_is_recorded_with_no_client_connected() {
    let p = in_process().await;
    let d = &p.daemon;
    d.repos.chums.insert(&chum(p.clock.now())).unwrap();
    // 06:00Z is 07:00 in Paris; the report is due at 07:30.
    let t = trigger(
        json!({"id": "trg_000001", "chumId": "chum_000001", "title": "Morning report",
        "spec": {"kind": "schedule", "cron": "30 7 * * *"}}),
    );
    d.repos.triggers.insert(&t).unwrap();

    // Idle until it is due: rescans, but no task and no inference (INV-15).
    p.clock.advance(29 * MINUTE).await;
    assert!(d.repos.tasks.list_by_state(&ALL_STATES, None).unwrap().is_empty());
    assert!(p.engine.calls().is_empty());

    // Due: the scheduler creates the task and the coordinator runs it, with no client connected.
    p.clock.advance(MINUTE).await;
    eventually("the report to finish", || {
        d.repos
            .tasks
            .list_by_state(&[TaskState::Succeeded], None)
            .unwrap()
            .len()
            == 1
    })
    .await;
    let tasks = d.repos.tasks.list_by_state(&ALL_STATES, None).unwrap();
    assert_eq!(tasks.len(), 1);
    let task = &tasks[0];
    assert_eq!(task.trigger_id.as_ref(), Some(&t.id));
    assert_eq!(
        task.outcome.as_ref().unwrap().summary,
        "Report filed: 5 of 5 statements matched."
    );
    // The outcome is recorded with its session and usage.
    let sessions = d.repos.sessions.list_by_task(&task.id).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].state, SessionState::Closed);
    let usage = d
        .repos
        .usage
        .list(&UsageRepositoryFilter {
            chum_id: None,
            task_id: Some(task.id.clone()),
            since: None,
        })
        .unwrap();
    assert_eq!(usage.len(), 1);
    assert_eq!(usage[0].routine_id.as_ref(), Some(&t.id));

    // Idle again until the next occurrence: one model call in all.
    p.clock.advance(6 * 60 * MINUTE).await;
    assert_eq!(p.engine.calls().len(), 1);
    let InProcess { daemon, .. } = p;
    daemon.shutdown().await;
}

#[tokio::test]
async fn sc_03_a_connector_emitting_the_same_event_twice_creates_one_task() {
    let p = in_process().await;
    let d = &p.daemon;
    d.repos.chums.insert(&chum(p.clock.now())).unwrap();
    let t = trigger(
        json!({"id": "trg_000001", "chumId": "chum_000001", "title": "Inbox",
        "spec": {"kind": "event", "source": "mail", "eventType": "message.received"}}),
    );
    d.repos.triggers.insert(&t).unwrap();

    // The connector's per-connection emit credential, as its launch would receive it (ADR-0019).
    let credential = d.events.register(Arc::new(mail_manifest()));
    let http = reqwest::Client::new();
    let mut answers = vec![];
    for _ in 0..2 {
        let response = http
            .post(&credential.url)
            .bearer_auth(&credential.token)
            .json(&json!({"events": [mail_event("<m-1@bank.test>")]}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        answers.push(response.json::<Value>().await.unwrap());
    }
    assert_eq!(answers[0], json!({"accepted": 1, "duplicates": 0}));
    assert_eq!(answers[1], json!({"accepted": 0, "duplicates": 1}));

    // One event, one task, run once.
    p.clock.advance(5_000).await;
    eventually("the task to finish", || {
        d.repos
            .tasks
            .list_by_state(&[TaskState::Succeeded], None)
            .unwrap()
            .len()
            == 1
    })
    .await;
    assert_eq!(d.repos.tasks.list_by_state(&ALL_STATES, None).unwrap().len(), 1);
    assert_eq!(p.engine.calls().len(), 1);
    let event = d
        .repos
        .events
        .get_by_source_external_id("mail", "<m-1@bank.test>")
        .unwrap();
    assert!(event.is_some());
    let InProcess { daemon, .. } = p;
    daemon.shutdown().await;
}

/// The SC-02 daemon process. Does nothing unless the parent test set its environment.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sc_02_child_process() {
    let Ok(home) = std::env::var(CHILD_HOME) else {
        return;
    };
    let phase = std::env::var(CHILD_PHASE).unwrap();
    // First turns never end, so the process dies mid-task; continued tasks finish.
    let engine = FakeEngine::new(FakeEngineOptions {
        script: Arc::new(|input, _| {
            if input.text.ends_with(TASK_START_PROMPT) {
                vec![FakeStep::Wait(600_000)]
            } else {
                vec![FakeStep::Say("Finished after the restart.".into())]
            }
        }),
        ..Default::default()
    });
    let mut o = DaemonOptions::new(&home);
    o.secrets_passphrase = Some(PASSPHRASE.into());
    o.builtin_connectors = Some(Path::new(&home).join("no-builtins"));
    o.engine = Some(Arc::new(engine));
    let d = Daemon::start(o).await.unwrap_or_else(|e| panic!("{}", e.message));
    let manifest = mail_manifest();
    let event: ConnectorEvent = serde_json::from_value(mail_event("<m-1@bank.test>")).unwrap();
    if phase == "1" {
        let now = d.clock.now();
        d.repos.chums.insert(&chum(now)).unwrap();
        // A deadline due in a moment, and an inbox trigger.
        d.repos
            .triggers
            .insert(&trigger(json!({"id": "trg_000001", "chumId": "chum_000001",
                "title": "Quarter close", "spec": {"kind": "deadline", "at": now.get() + 1500, "leadMs": 0}})))
            .unwrap();
        d.repos
            .triggers
            .insert(&trigger(
                json!({"id": "trg_000002", "chumId": "chum_000001", "title": "Inbox",
                "spec": {"kind": "event", "source": "mail", "eventType": "message.received"}}),
            ))
            .unwrap();
        d.scheduler.start().unwrap();
        d.events
            .ingest(&manifest, std::slice::from_ref(&event))
            .await
            .unwrap();
        d.coordinator.tick().unwrap();
        // Wait until both tasks are mid-turn, then record an action whose call is in flight.
        let running = loop {
            let running = d.repos.tasks.list_by_state(&[TaskState::Running], None).unwrap();
            if running.len() == 2 && running.iter().all(|t| t.owner_session_id.is_some()) {
                break running;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let deadline_task = running
            .iter()
            .find(|t| t.title.as_str() == "Quarter close")
            .unwrap();
        let action: Action = serde_json::from_value(json!({"id": "act_000001", "chumId": "chum_000001",
            "taskId": deadline_task.id, "sessionId": deadline_task.owner_session_id,
            "tool": "files.create", "effectClass": "external.reversible", "destination": "/tmp/q3.xlsx",
            "payloadHash": "a".repeat(64), "idempotencyKey": "openchums-act_000001", "state": "executing",
            "tainted": false, "createdAt": now, "updatedAt": now}))
        .unwrap();
        d.repos.actions.insert(&action).unwrap();
        d.log.info("test.ready", json!({}));
    } else {
        // The connector redelivers the same event after the restart.
        let again = d
            .events
            .ingest(&manifest, std::slice::from_ref(&event))
            .await
            .unwrap();
        d.log
            .info("test.redelivered", json!({"duplicates": again.duplicates}));
    }
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[test]
fn sc_02_the_runtime_killed_mid_task_and_restarted_loses_no_state() {
    let (_temp, home) = temp_home();
    let mut first = Proc::spawn("sc_02_child_process", &home, "1");
    first.wait_for("test.ready", json!({}));
    first.kill();

    let mut second = Proc::spawn("sc_02_child_process", &home, "2");
    // The interrupted call is reported in doubt, never assumed failed or re-run (§15.1, INV-08).
    let recovered = second.wait_for("store.recovered", json!({}));
    assert_eq!(recovered["actionsInDoubt"], json!(["act_000001"]));
    // Both tasks resume and finish; the redelivered event is a duplicate.
    let redelivered = second.wait_for("test.redelivered", json!({}));
    assert_eq!(redelivered["duplicates"], 1);
    for _ in 0..2 {
        second.wait_for("task.turn_finished", json!({"state": "succeeded"}));
    }
    second.kill();

    let db = openchums_store::Database::open(home.join("openchums.db")).unwrap();
    let repos = openchums_store::repositories(
        &db,
        &openchums_store::home_layout(&home),
        Arc::new(openchums_testkit::SequentialIds::default()),
    );
    let tasks = repos.tasks.list_by_state(&ALL_STATES, None).unwrap();
    assert_eq!(tasks.len(), 2, "no task was lost or created twice");
    for t in &tasks {
        assert_eq!(t.state, TaskState::Succeeded, "{}", t.title);
        assert_eq!(t.outcome.as_ref().unwrap().summary, "Finished after the restart.");
        let sessions = repos.sessions.list_by_task(&t.id).unwrap();
        assert_eq!(sessions.len(), 1, "{} continued in its own session", t.title);
    }
    // The event task's session still carries the taint of its third-party input.
    let inbox = tasks.iter().find(|t| t.title.as_str() == "Inbox").unwrap();
    assert!(repos.sessions.list_by_task(&inbox.id).unwrap()[0].tainted);
    let action = repos
        .actions
        .get(&ActionId::new("act_000001").unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(action.state, ActionState::InDoubt);
    assert!(action.outcome.unwrap().as_str().contains("outcome is unknown"));
    assert!(
        repos
            .triggers
            .get_evaluated_until(&TriggerId::new("trg_000001").unwrap())
            .unwrap()
            .is_some()
    );
    assert!(repos.leases.list().unwrap().is_empty());
}
