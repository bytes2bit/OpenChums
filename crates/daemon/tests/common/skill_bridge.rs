//! Bridge setup and task launch shared by the native skill tests.
use openchums_engine::{BridgeConfig, BridgeEngine};
use openchums_testkit::bridge::*;
use serde_json::json;
use std::{path::Path, sync::Arc};
#[cfg(any(target_os = "linux", windows))]
use {crate::common::Local, openchums_protocol::*, std::time::Duration};

pub fn bridge_engine(home: &Path, responses: &SyntheticResponses) -> Arc<BridgeEngine> {
    Arc::new(BridgeEngine::new(BridgeConfig {
        program: synthetic_bridge(),
        extra_args: synthetic_args(responses.addr),
        state_dir: home.join("engine/harness"),
        // The default roles, which the synthetic catalog lists.
        models: serde_json::from_value(json!([
            {"family":"luna","modelId":"gpt-6-luna"},
            {"family":"terra","modelId":"gpt-6.1-terra"},
            {"family":"sol","modelId":"gpt-6.2-sol"}
        ]))
        .unwrap(),
        secrets: None,
    }))
}

/// Starts a task pinned to `skill` and waits until it stops running.
#[cfg(any(target_os = "linux", windows))]
pub async fn run_skill_task(l: &Local, chum: &ChumId, skill: &str) -> Task {
    let d = &l.daemon;
    let now = l.clock.now();
    let id = d.ids.next::<TaskId>().unwrap();
    let t: Task = serde_json::from_value(json!({"id": id, "chumId": chum,
        "idempotencyKey": format!("k-{id}"), "title": format!("Run {skill}"), "state": "queued",
        "leases": [], "budget": {}, "routePolicy": {}, "skillPin": {"name": skill, "version": 1},
        "createdAt": now, "updatedAt": now}))
    .unwrap();
    d.repos.tasks.insert_if_new(&t).unwrap();
    for _ in 0..6000 {
        let _ = d.coordinator.tick();
        let t = d.repos.tasks.get(&id).unwrap().unwrap();
        if !matches!(t.state, TaskState::Queued | TaskState::Ready | TaskState::Running)
            && !d.coordinator.is_running(&id)
        {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("task {id} never stopped running");
}

#[cfg(windows)]
pub const WINDOWS_WORKER_PATH: &str = "scripts/report_worker.exe";

#[cfg(windows)]
pub fn windows_worker() -> Vec<u8> {
    use std::sync::OnceLock;

    static BINARY: OnceLock<Vec<u8>> = OnceLock::new();
    BINARY
        .get_or_init(|| {
            let temp = tempfile::tempdir().unwrap();
            let exe = temp.path().join("report_worker.exe");
            let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/report_worker.rs");
            let output = std::process::Command::new("rustc")
                .args(["--edition", "2024", "-O", "-C", "target-feature=+crt-static"])
                .arg(source)
                .arg("-o")
                .arg(&exe)
                .output()
                .expect("rustc is installed");
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            std::fs::read(exe).unwrap()
        })
        .clone()
}

/// Launch the staged executable from the child's workspace using a system interpreter. The Windows
/// process launcher resolves a relative executable in the bridge's directory before setting the worker cwd.
#[cfg(windows)]
pub fn windows_worker_command(args: &[&str]) -> Vec<Text<1, 1024>> {
    let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot is set"));
    let powershell = system.join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let args = args
        .iter()
        .map(|arg| format!("'{arg}'"))
        .collect::<Vec<_>>()
        .join(" ");
    let code =
        format!("& (Join-Path (Get-Location) '{{skill}}/{WINDOWS_WORKER_PATH}') {args}; exit $LASTEXITCODE");
    [
        powershell.display().to_string(),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-Command".into(),
        code,
    ]
    .map(|arg| Text::new(arg).unwrap())
    .into()
}
