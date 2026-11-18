//! A daemon run as a separate process that the test can kill (SPEC §15.1). The production binary has no
//! engine until M3, so the child is the calling test binary itself, re-run on one named test function that
//! starts a `Daemon` with the fake engine when the parent sets its environment.
#![allow(dead_code)]
pub mod rpc;
use serde_json::Value;
use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

pub const CHILD_HOME: &str = "OPENCHUMS_TEST_CHILD_HOME";
pub const CHILD_PHASE: &str = "OPENCHUMS_TEST_CHILD_PHASE";
pub const PASSPHRASE: &str = "process-test-passphrase-not-real";

/// A temporary home whose secrets live in the encrypted file.
pub fn temp_home() -> (tempfile::TempDir, std::path::PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join("config.toml"),
        "[runtime]\nlisten = \"127.0.0.1:0\"\n\n[secrets]\nstore = \"file\"\n",
    )
    .unwrap();
    (temp, home)
}

pub struct Proc {
    child: Child,
    lines: mpsc::Receiver<String>,
    pub seen: Vec<Value>,
}

impl Proc {
    /// Run `entry` (a test function of the calling binary) as a daemon process on `home`.
    pub fn spawn(entry: &str, home: &Path, phase: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([entry, "--exact", "--nocapture", "--test-threads=1"])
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

    /// Wait for a log line with this event whose fields include those of `with`.
    pub fn wait_for(&mut self, event: &str, with: Value) -> Value {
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

    /// SIGKILL: no shutdown, no flushing, nothing the process could clean up.
    pub fn kill(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

/// A daemon in this test process on a fake clock, with a paired client token.
pub struct Local {
    pub temp: tempfile::TempDir,
    pub clock: std::sync::Arc<openchums_testkit::FakeClock>,
    pub daemon: openchums_daemon::Daemon,
    pub token: String,
}

impl Local {
    pub fn url(&self) -> String {
        self.daemon.client_api.url().to_owned()
    }
    pub async fn client(&self) -> rpc::Rpc {
        rpc::Rpc::connect(&self.url(), &self.token).await
    }
    /// The typed SDK client the scenarios use (S-075).
    pub async fn sdk(&self) -> openchums_client_sdk::Client {
        self.sdk_as(&self.token).await
    }
    pub async fn sdk_as(&self, token: &str) -> openchums_client_sdk::Client {
        openchums_client_sdk::Client::connect(&self.url(), token)
            .await
            .unwrap()
            .with_timeout(std::time::Duration::from_secs(20))
    }
    /// Pair another client, as `client.pair` or `openchums init` would, and return its token.
    pub fn pair(&self, name: &str) -> String {
        let actor = openchums_protocol::AuditActor {
            kind: openchums_protocol::AuditActorKind::Runtime,
            id: None,
        };
        self.daemon.clients.pair(name, &actor).unwrap().1
    }
    pub async fn stop(self) {
        self.daemon.shutdown().await;
    }
    /// Stop this daemon and start a new one on the same home and clock (a restart); `configure` adjusts
    /// the new one's options. Work left in flight by the old process is only what the store says.
    pub async fn restart(self, configure: impl FnOnce(&mut openchums_daemon::DaemonOptions)) -> Local {
        let home = self.daemon.home.root.clone();
        self.daemon.shutdown().await;
        let mut o = options(self.temp.path(), &home, &self.clock);
        configure(&mut o);
        let daemon = openchums_daemon::Daemon::start(o)
            .await
            .unwrap_or_else(|e| panic!("{}", e.message));
        Local {
            temp: self.temp,
            clock: self.clock,
            daemon,
            token: self.token,
        }
    }
}

fn options(
    temp: &Path,
    home: &Path,
    clock: &std::sync::Arc<openchums_testkit::FakeClock>,
) -> openchums_daemon::DaemonOptions {
    let mut o = openchums_daemon::DaemonOptions::new(home);
    o.secrets_passphrase = Some(PASSPHRASE.into());
    o.builtin_connectors = Some(temp.join("no-builtins"));
    o.clock = Some(clock.clone());
    o.timers = Some(clock.clone());
    o.log_sink = Some(Box::new(std::io::sink()));
    o
}

/// Start a daemon in this process; `configure` adjusts the options (engine, connectors) before start.
pub async fn local_daemon(configure: impl FnOnce(&mut openchums_daemon::DaemonOptions)) -> Local {
    let (temp, home) = temp_home();
    let clock = std::sync::Arc::new(openchums_testkit::FakeClock::default());
    let mut o = options(temp.path(), &home, &clock);
    configure(&mut o);
    let daemon = openchums_daemon::Daemon::start(o)
        .await
        .unwrap_or_else(|e| panic!("{}", e.message));
    let actor = openchums_protocol::AuditActor {
        kind: openchums_protocol::AuditActorKind::Runtime,
        id: None,
    };
    let token = daemon.clients.pair("Laptop", &actor).unwrap().1;
    Local {
        temp,
        clock,
        daemon,
        token,
    }
}
