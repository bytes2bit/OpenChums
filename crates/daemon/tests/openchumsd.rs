//! `openchumsd` as a process against a temporary home (SPEC §4.2, §15.3; PLAN S-060).
use serde_json::Value;
use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_openchumsd");
const PASSPHRASE: &str = "test-passphrase-not-real-0001";

fn repo_connectors() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../connectors")
}

fn home_with_config(config: &str) -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join("home")).unwrap();
    std::fs::write(temp.path().join("home/config.toml"), config).unwrap();
    temp
}

const FILE_SECRETS: &str = "[runtime]\nlisten = \"127.0.0.1:0\"\n\n[secrets]\nstore = \"file\"\n";

struct Running {
    child: Child,
    lines: mpsc::Receiver<String>,
    seen: Vec<String>,
}

fn spawn(home: &Path, passphrase: bool) -> Running {
    let mut cmd = Command::new(BIN);
    cmd.arg("--home")
        .arg(home)
        .arg("--builtin-connectors")
        .arg(repo_connectors())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
        cmd.env("SystemRoot", std::env::var_os("SystemRoot").unwrap());
    }
    if passphrase {
        cmd.env("OPENCHUMS_SECRETS_PASSPHRASE", PASSPHRASE);
    }
    let mut child = cmd.spawn().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    Running {
        child,
        lines: rx,
        seen: vec![],
    }
}

impl Running {
    /// Wait for a log line with this event and return it.
    fn wait_for(&mut self, event: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if let Ok(line) = self.lines.recv_timeout(Duration::from_millis(100)) {
                self.seen.push(line.clone());
                let v: Value = serde_json::from_str(&line).unwrap_or_else(|_| panic!("not JSON: {line}"));
                if v["event"] == event {
                    return v;
                }
            }
        }
        panic!("no {event} line; saw {:#?}", self.seen);
    }

    #[cfg(windows)]
    fn signal(&self, _: &str) {
        // CTRL_BREAK can target exactly this child's console process group.
        winconsole::console::generate_ctrl_event(true, self.child.id()).unwrap();
    }

    #[cfg(unix)]
    fn signal(&self, name: &str) {
        let ok = Command::new("kill")
            .args([format!("-{name}"), self.child.id().to_string()])
            .status()
            .unwrap()
            .success();
        assert!(ok);
    }

    fn exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                while let Ok(line) = self.lines.recv_timeout(Duration::from_millis(200)) {
                    self.seen.push(line);
                }
                return status;
            }
            assert!(Instant::now() < deadline, "the daemon did not exit");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn events(&self) -> Vec<String> {
        self.seen
            .iter()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .map(|v| v["event"].as_str().unwrap_or_default().to_owned())
            .collect()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

#[test]
fn openchumsd_starts_and_stops_cleanly_against_a_temp_home() {
    let temp = home_with_config(FILE_SECRETS);
    let home = temp.path().join("home");
    let mut d = spawn(&home, true);
    let ready = d.wait_for("daemon.ready");
    assert!(home.join("openchums.db").is_file());
    assert!(home.join("chums").is_dir() && home.join("connectors").is_dir());
    let files = ready["connectors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "files")
        .expect("the shipped files connector is installed");
    assert_eq!(files["trust"], "builtin");
    assert_eq!(files["state"], "validated");
    assert!(
        ready["gateway"]
            .as_str()
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    d.signal("TERM");
    let status = d.exit();
    assert_eq!(status.code(), Some(0), "{:#?}", d.seen);
    let events = d.events();
    let tail: Vec<&str> = events.iter().rev().take(3).rev().map(String::as_str).collect();
    assert_eq!(tail, ["daemon.signal", "daemon.stopping", "daemon.stopped"]);
    assert!(d.seen.iter().all(|l| !l.contains(PASSPHRASE)), "INV-05");

    // The home is released: a second start finds everything in place and stops on SIGINT.
    let mut again = spawn(&home, true);
    let recovered = again.wait_for("store.recovered");
    assert_eq!(recovered["migrationsApplied"], 0);
    again.wait_for("daemon.ready");
    assert!(!again.events().contains(&"connector.installed".to_owned()));
    again.signal("INT");
    assert_eq!(again.exit().code(), Some(0));
    assert!(
        again
            .events()
            .ends_with(&["daemon.stopping".into(), "daemon.stopped".into()])
    );
}

#[test]
fn a_second_daemon_for_the_same_home_is_refused() {
    let temp = home_with_config(FILE_SECRETS);
    let home = temp.path().join("home");
    let mut first = spawn(&home, true);
    first.wait_for("daemon.ready");
    let mut second = spawn(&home, true);
    let failed = second.wait_for("daemon.failed");
    assert_eq!(second.exit().code(), Some(3));
    assert_eq!(failed["reason"], "locked");
    assert!(failed["message"].as_str().unwrap().contains("already running"));
    first.signal("TERM");
    assert_eq!(first.exit().code(), Some(0));
}

#[test]
fn an_invalid_configuration_stops_the_start_before_the_store_is_touched() {
    let temp = home_with_config("[runtime]\nlog_levle = \"info\"\n");
    let home = temp.path().join("home");
    let mut d = spawn(&home, true);
    let failed = d.wait_for("daemon.failed");
    assert_eq!(d.exit().code(), Some(2));
    assert_eq!(failed["reason"], "config");
    assert!(
        failed["message"].as_str().unwrap().contains("log_levle"),
        "{failed}"
    );
    assert!(!home.join("openchums.db").exists());
}

#[test]
fn a_new_encrypted_store_generates_its_key_and_starts_again_without_input() {
    let temp = home_with_config(FILE_SECRETS);
    let home = temp.path().join("home");
    // No passphrase: the store makes its own key, readable only by the owner (ADR-0046).
    for _ in 0..2 {
        let mut d = spawn(&home, false);
        assert_eq!(d.wait_for("secrets.opened")["key"], "key_file");
        d.wait_for("daemon.ready");
        d.signal("TERM");
        assert_eq!(d.exit().code(), Some(0), "{:#?}", d.seen);
    }
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    let key = home.join("secrets").join("key");
    #[cfg(windows)]
    assert!(openchums_util::private_fs::read_private_string(&key).is_ok());
    #[cfg(unix)]
    assert_eq!(
        std::fs::metadata(&key).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let text = std::fs::read_to_string(&key).unwrap();
    assert!(text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()));
}

#[test]
fn a_store_created_with_a_passphrase_still_needs_it() {
    let temp = home_with_config(FILE_SECRETS);
    let home = temp.path().join("home");
    let mut d = spawn(&home, true);
    assert_eq!(d.wait_for("secrets.opened")["key"], "passphrase");
    d.wait_for("daemon.ready");
    d.signal("TERM");
    assert_eq!(d.exit().code(), Some(0));
    // The vault exists once a secret is kept; the passphrase made its key.
    openchums_core::SecretStore::set(
        &openchums_store::EncryptedFileSecretStore::open(home.join("secrets"), PASSPHRASE).unwrap(),
        "acct:test:one",
        b"synthetic",
    )
    .unwrap();
    let mut d = spawn(&home, false);
    let failed = d.wait_for("daemon.failed");
    assert_eq!(d.exit().code(), Some(2));
    assert_eq!(failed["reason"], "secrets");
    assert!(
        failed["message"]
            .as_str()
            .unwrap()
            .contains("OPENCHUMS_SECRETS_PASSPHRASE")
    );
}

#[test]
fn an_unknown_argument_is_a_usage_error() {
    let out = Command::new(BIN)
        .arg("--frobnicate")
        .env_clear()
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let line: Value = serde_json::from_slice(out.stderr.split(|b| *b == b'\n').next().unwrap()).unwrap();
    assert_eq!(line["reason"], "usage");
}
