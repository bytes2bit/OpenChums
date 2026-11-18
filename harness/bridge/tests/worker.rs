#![forbid(unsafe_code)]
#![cfg(target_os = "linux")]
//! SC-06 and E2 on Linux: what a sandboxed worker can and cannot do, checked against the real OS.
//! These tests need bubblewrap and unprivileged user namespaces; without them they fail rather than
//! pass vacuously.
use openchums_bridge::worker::WorkerSandbox;
use std::{net::TcpListener, process::Command, time::Duration};

async fn sandbox() -> WorkerSandbox {
    WorkerSandbox::detect()
        .await
        .expect("bubblewrap with unprivileged user namespaces is required for worker tests")
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

#[tokio::test]
async fn sc_06_a_worker_has_no_network_not_even_the_hosts_loopback() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let connect = format!("exec 3<>/dev/tcp/127.0.0.1/{port} && echo connected");
    // Control: the same command outside the sandbox reaches the listener.
    let direct = Command::new("bash").args(["-c", &connect]).output().unwrap();
    assert!(direct.status.success(), "the control connection failed");
    assert!(listener.accept().is_ok());
    let workspace = tempfile::tempdir().unwrap();
    let out = sandbox()
        .await
        .run(
            workspace.path(),
            &argv(&["bash", "-c", &connect]),
            Duration::from_secs(10),
        )
        .await;
    assert_ne!(out.exit_code, Some(0), "{out:?}");
    assert!(!out.stdout.contains("connected"));
    std::thread::sleep(Duration::from_millis(200));
    assert!(listener.accept().is_err(), "the worker reached the host");
}

#[tokio::test]
async fn inv_05_a_worker_cannot_read_files_outside_its_workspace_or_inherit_the_environment() {
    let home = tempfile::tempdir().unwrap();
    let secret = home.path().join("secrets/chatgpt-token");
    std::fs::create_dir_all(secret.parent().unwrap()).unwrap();
    std::fs::write(&secret, "synthetic-secret-value").unwrap();
    let workspace = home.path().join("chums/chum_000001/workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let sandbox = sandbox().await;
    let read = sandbox
        .run(
            &workspace,
            &argv(&["cat", secret.to_str().unwrap()]),
            Duration::from_secs(10),
        )
        .await;
    assert_ne!(read.exit_code, Some(0));
    assert!(!read.stdout.contains("synthetic-secret-value"));
    let env = sandbox
        .run(&workspace, &argv(&["env"]), Duration::from_secs(10))
        .await;
    let mut keys: Vec<&str> = env
        .stdout
        .lines()
        .filter_map(|l| l.split_once('=').map(|(k, _)| k))
        .collect();
    keys.sort();
    // bubblewrap sets PWD for --chdir; nothing else comes from the bridge.
    assert_eq!(keys, ["HOME", "PATH", "PWD"], "{env:?}");
    // The bridge and every other host process are out of sight (new PID namespace, fresh /proc).
    let me = std::process::id().to_string();
    let procs = sandbox
        .run(&workspace, &argv(&["ls", "/proc"]), Duration::from_secs(10))
        .await;
    let pids: Vec<&str> = procs
        .stdout
        .lines()
        .filter(|l| l.bytes().all(|b| b.is_ascii_digit()))
        .collect();
    assert!(!pids.contains(&me.as_str()) && pids.len() <= 3, "{pids:?}");
    // The worker's own folder is readable.
    std::fs::write(workspace.join("input.txt"), "12").unwrap();
    let own = sandbox
        .run(&workspace, &argv(&["cat", "input.txt"]), Duration::from_secs(10))
        .await;
    assert_eq!((own.exit_code, own.stdout.as_str()), (Some(0), "12"));
}

#[tokio::test]
async fn sc_06_a_worker_writes_only_inside_its_workspace() {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    let outside = root.path().join("outside");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let tmp_escape = std::env::temp_dir().join(format!("openchums-escape-{}", std::process::id()));
    // Each write outside the workspace must fail inside the sandbox, not merely be invisible to the
    // host: a private writable root would hide a write from the host and still let it succeed.
    let targets = [
        tmp_escape.display().to_string(),
        "/tmp/escape.txt".into(),
        "/escape.txt".into(),
        "/dev/escape.txt".into(),
        "/dev/shm/escape.txt".into(),
        format!("{}/escape.txt", outside.display()),
        "/usr/escape.txt".into(),
    ];
    let mut script =
        String::from("echo ok > inside.txt && echo INSIDE_OK; echo x > /dev/null && echo DEVNULL_OK;");
    for t in &targets {
        script.push_str(&format!(" (echo x > {t}) 2>/dev/null && echo WROTE {t};"));
    }
    script.push_str(" true");
    let out = sandbox()
        .await
        .run(&workspace, &argv(&["sh", "-c", &script]), Duration::from_secs(10))
        .await;
    assert_eq!(out.exit_code, Some(0), "{out:?}");
    assert_eq!(out.stdout, "INSIDE_OK\nDEVNULL_OK\n", "{out:?}");
    assert_eq!(
        std::fs::read_to_string(workspace.join("inside.txt")).unwrap(),
        "ok\n"
    );
    assert!(
        !tmp_escape.exists(),
        "a write reached the host's temporary folder"
    );
    assert!(!outside.join("escape.txt").exists());
    assert!(!std::path::Path::new("/usr/escape.txt").exists());
}

#[tokio::test]
async fn a_worker_is_stopped_at_its_deadline() {
    let workspace = tempfile::tempdir().unwrap();
    let out = sandbox()
        .await
        .run(
            workspace.path(),
            &argv(&["sleep", "5"]),
            Duration::from_millis(300),
        )
        .await;
    assert!(out.timed_out);
    assert_eq!(out.exit_code, None);
}
