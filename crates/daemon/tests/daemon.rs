//! `Daemon` in process with a fake clock (SPEC §4.2, §6.2, INV-05; PLAN S-060, S-061).
use openchums_daemon::*;
use openchums_protocol::*;
use openchums_testkit::FakeClock;
use std::{
    io::Write,
    sync::{Arc, Mutex},
};

const MINUTE: i64 = 60_000;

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
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "[secrets]\nstore = \"file\"\n").unwrap();
    let clock = Arc::new(FakeClock::default());
    let log = Captured::default();
    let mut o = DaemonOptions::new(&home);
    o.secrets_passphrase = Some(passphrase.into());
    o.builtin_connectors = Some(temp.path().join("no-builtins"));
    o.clock = Some(clock.clone());
    o.timers = Some(clock.clone());
    o.log_sink = Some(Box::new(log.clone()));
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
    let tasks = d.repos.tasks.list_by_state(&[TaskState::Queued], None).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].trigger_id.as_ref(), Some(&trigger.id));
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
    assert_eq!(tasks.list_by_state(&[TaskState::Queued], None).unwrap().len(), 1);
}
