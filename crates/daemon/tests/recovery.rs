//! Restart recovery end to end (SPEC §15.1, INV-07; PLAN S-064): a daemon process is killed with SIGKILL in
//! the middle of a task's turn, a new process starts on the same home, and the task finishes in the same
//! session with nothing lost.
//!
//! The production binary has no engine until M3, so the child process is this test binary itself, running
//! `child_daemon_process` with the fake engine; the parent kills it like any other process.
use openchums_core::*;
use openchums_daemon::*;
use openchums_engine::*;
use openchums_protocol::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

const CHILD_HOME: &str = "OPENCHUMS_TEST_CHILD_HOME";
const CHILD_PHASE: &str = "OPENCHUMS_TEST_CHILD_PHASE";
const PASSPHRASE: &str = "recovery-test-passphrase-not-real";

/// The child daemon. Does nothing unless the parent test set its environment.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn child_daemon_process() {
    let Ok(home) = std::env::var(CHILD_HOME) else {
        return;
    };
    let phase = std::env::var(CHILD_PHASE).unwrap();
    // The first turn never ends, so the process is killed mid-turn; a continued task finishes.
    let engine = FakeEngine::new(FakeEngineOptions {
        script: Arc::new(|input, _| {
            if input.text.ends_with(TASK_START_PROMPT) {
                vec![FakeStep::Wait(600_000)]
            } else {
                vec![FakeStep::Say("Exported after the restart.".into())]
            }
        }),
        ..Default::default()
    });
    let mut o = DaemonOptions::new(&home);
    o.secrets_passphrase = Some(PASSPHRASE.into());
    o.builtin_connectors = Some(Path::new(&home).join("no-builtins"));
    o.engine = Some(Arc::new(engine));
    let daemon = Daemon::start(o).await.unwrap_or_else(|e| panic!("{}", e.message));
    if phase == "1" {
        let now = daemon.clock.now();
        let chum: Chum = serde_json::from_value(json!({"id": "chum_000001", "name": "Ledger",
            "timezone": "Europe/Paris", "locale": "fr-FR", "paused": false, "createdAt": now}))
        .unwrap();
        daemon.repos.chums.insert(&chum).unwrap();
        let task: Task = serde_json::from_value(json!({"id": "task_000001", "chumId": "chum_000001",
            "idempotencyKey": "manual:test:1", "title": "Monthly export", "state": "queued", "leases": [],
            "budget": {}, "routePolicy": {}, "input": {"leases": ["sap:main"]},
            "createdAt": now, "updatedAt": now}))
        .unwrap();
        daemon.repos.tasks.insert_if_new(&task).unwrap();
        daemon.coordinator.tick().unwrap();
    }
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

struct Proc {
    child: Child,
    lines: mpsc::Receiver<String>,
    seen: Vec<Value>,
}

impl Proc {
    fn spawn(home: &Path, phase: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "child_daemon_process",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_HOME, home)
            .env(CHILD_PHASE, phase)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = child.stderr.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    return;
                }
            }
        });
        Self {
            child,
            lines: rx,
            seen: vec![],
        }
    }

    /// Wait for a log line with this event whose fields include `with`.
    fn wait_for(&mut self, event: &str, with: Value) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if let Ok(line) = self.lines.recv_timeout(Duration::from_millis(100))
                && let Ok(v) = serde_json::from_str::<Value>(&line)
            {
                self.seen.push(v.clone());
                let matches = with.as_object().unwrap().iter().all(|(k, want)| &v[k] == want);
                if v["event"] == event && matches {
                    return v;
                }
            }
        }
        panic!("no {event} line; saw {:#?}", self.seen);
    }

    fn kill(mut self) {
        // SIGKILL: no shutdown, no flushing, nothing the process could clean up.
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

#[test]
fn inv_07_killing_the_process_mid_task_and_restarting_loses_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "[secrets]\nstore = \"file\"\n").unwrap();

    // The first process starts the task and is killed while its turn is still running.
    let mut first = Proc::spawn(&home, "1");
    let started = first.wait_for("task.started", json!({"task": "task_000001"}));
    let session = started["session"].clone();
    std::thread::sleep(Duration::from_millis(300));
    first.kill();

    // The second process continues it in the same session and finishes it.
    let mut second = Proc::spawn(&home, "2");
    second.wait_for("store.recovered", json!({}));
    second.wait_for("task.recovered", json!({"task": "task_000001"}));
    let resumed = second.wait_for("task.started", json!({"task": "task_000001"}));
    assert_eq!(
        resumed["session"], session,
        "the task continued in its own session"
    );
    second.wait_for(
        "task.turn_finished",
        json!({"task": "task_000001", "state": "succeeded"}),
    );
    second.kill();

    // Nothing was lost: one task, finished, one session, no lease left behind.
    let db = openchums_store::Database::open(home.join("openchums.db")).unwrap();
    let repos = openchums_store::repositories(
        &db,
        &openchums_store::home_layout(&home),
        Arc::new(openchums_testkit::SequentialIds::default()),
    );
    let task = repos
        .tasks
        .get(&TaskId::new("task_000001").unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(task.state, TaskState::Succeeded);
    assert_eq!(task.outcome.unwrap().summary, "Exported after the restart.");
    assert_eq!(task.input.unwrap()["leases"], json!(["sap:main"]));
    let sessions = repos.sessions.list_by_task(&task.id).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(json!(sessions[0].id), session);
    assert_eq!(sessions[0].state, SessionState::Closed);
    assert_eq!(
        sessions[0].turns.get(),
        1,
        "the interrupted turn never completed; the continued one did"
    );
    assert!(repos.leases.list().unwrap().is_empty());
    assert_eq!(
        repos
            .tasks
            .list_by_state(&[TaskState::Queued, TaskState::Ready, TaskState::Running], None)
            .unwrap()
            .len(),
        0
    );
}
