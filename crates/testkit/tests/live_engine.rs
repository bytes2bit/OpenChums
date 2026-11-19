//! S-085 live verification, opt-in only and never part of `cargo xtask check`.
//!
//! Runs only with `OPENCHUMS_LIVE_ENGINE=1`. It uses the real bridge (`OPENCHUMS_LIVE_BRIDGE`, a
//! release build) and the ChatGPT credentials the owner stored with `openchums signin` in a home
//! that uses the file secret store (`OPENCHUMS_LIVE_HOME`; `OPENCHUMS_SECRETS_PASSPHRASE` only if
//! the home was created with one, otherwise its generated key file is used, ADR-0046). The
//! runtime on that home must be stopped. The bridge refreshes the stored credentials once before
//! first use (`--refresh-first`), so the home keeps the rotated ones. Inputs are synthetic. The
//! evidence record is written to `OPENCHUMS_LIVE_EVIDENCE` (default `target/s-085-evidence.json`)
//! and holds no credential.
use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

const PLAIN: &str = env!("CARGO_BIN_EXE_plain-mcp-server");
const GATEWAY_TOKEN: &str = "live-check-gateway-token-0001";

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is required for the live check"))
}

#[tokio::test(flavor = "multi_thread")]
async fn live_s085_subscription_models_efforts_usage_and_worker_boundary() {
    if std::env::var("OPENCHUMS_LIVE_ENGINE").as_deref() != Ok("1") {
        eprintln!("live check not requested (set OPENCHUMS_LIVE_ENGINE=1)");
        return;
    }
    let home = std::path::PathBuf::from(env("OPENCHUMS_LIVE_HOME"));
    let passphrase = std::env::var("OPENCHUMS_SECRETS_PASSPHRASE").ok();
    let secrets: Arc<dyn SecretStore> = Arc::new(
        openchums_store::open_file_secret_store(home.join("secrets"), passphrase.as_deref())
            .expect("the home's file secret store opens")
            .0,
    );
    let roles = [
        (
            ModelFamily::Luna,
            std::env::var("OPENCHUMS_LIVE_BASE").unwrap_or("gpt-6-luna".into()),
        ),
        (
            ModelFamily::Terra,
            std::env::var("OPENCHUMS_LIVE_CODE").unwrap_or("gpt-6.1-terra".into()),
        ),
        (
            ModelFamily::Sol,
            std::env::var("OPENCHUMS_LIVE_ANALYSIS").unwrap_or("gpt-6.2-sol".into()),
        ),
    ];
    let stored = || {
        secrets
            .get(CHATGPT_CREDENTIALS_KEY)
            .expect("the secret store reads")
    };
    let before = stored().expect("sign in with `openchums signin` first");
    let engine = BridgeEngine::new(BridgeConfig {
        program: env("OPENCHUMS_LIVE_BRIDGE").into(),
        // Proves refresh on the real account: the first use refreshes, and the rotated
        // credentials must reach the secret store and serve every turn below.
        extra_args: vec!["--refresh-first".into()],
        state_dir: home.join("engine/harness"),
        models: roles
            .iter()
            .map(|(family, id)| ConfiguredModel {
                family: *family,
                model_id: NonEmpty::new(id.clone()).unwrap(),
            })
            .collect(),
        secrets: Some(secrets.clone()),
    });
    let mut evidence = json!({"step": "S-085", "checks": {}});
    let caps = engine.capabilities().await.expect("capabilities");
    evidence["auth"] = json!(caps.auth.state);
    evidence["models"] = serde_json::to_value(&caps.models).unwrap();
    evidence["cache"] = serde_json::to_value(&caps.cache).unwrap();
    evidence["sandbox"] = serde_json::to_value(&caps.sandbox).unwrap();
    // How the catalog read ended and the IDs it listed (ADR-0044), so an empty model list can be
    // told apart from a failed read.
    evidence["discovery"] = serde_json::to_value(&caps.discovery).unwrap();
    // Only whether the stored credentials changed is recorded, never their content.
    let rotated = stored().is_some_and(|after| after != before);
    evidence["refresh"] = json!({"storedCredentialsRotated": rotated});
    assert_eq!(
        caps.auth.state,
        AuthState::SignedIn,
        "sign in with `openchums signin` first"
    );
    // Failures are collected and reported after the evidence is written, so a failed run keeps it.
    let mut failures: Vec<String> = Vec::new();
    if !rotated {
        failures.push("the refresh did not reach the secret store".into());
    }

    // A stand-in gateway: an ordinary MCP server, so turns can call a tool.
    let mut gateway = Command::new(PLAIN)
        .arg("--http")
        .env("PLAIN_HTTP_TOKEN", GATEWAY_TOKEN)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut url = String::new();
    BufReader::new(gateway.stdout.take().unwrap())
        .read_line(&mut url)
        .unwrap();
    let test_root = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir_in(test_root.path()).unwrap();
    let spec = |model: ModelSelection, n: u32| -> SessionSpec {
        serde_json::from_value(json!({
            "sessionId": format!("ses_live{n:06}"), "chumId": "chum_live000001", "kind": "task",
            "model": model,
            "prefix": {"text": "You are a test assistant. Follow the instruction exactly.", "hash": "0".repeat(64)},
            "gateway": {"url": url.trim(), "token": GATEWAY_TOKEN},
            "workspaceDir": workspace.path().to_str().unwrap()
        }))
        .unwrap()
    };
    let mut n = 0;
    let mut runs = Vec::new();
    for (family, id) in &roles {
        let listed = caps.models.iter().find(|m| m.model_id.as_str() == id.as_str());
        for effort in ["medium", "high"] {
            n += 1;
            let mut record = json!({"family": family, "model": id, "effort": effort});
            let supported = listed.is_some_and(|m| m.efforts.iter().any(|e| e.as_str() == effort));
            record["listedByCatalog"] = json!(listed.is_some());
            record["effortListed"] = json!(supported);
            if supported {
                let model = ModelSelection {
                    family: *family,
                    model_id: NonEmpty::new(id.clone()).unwrap(),
                    effort: Effort::new(effort).unwrap(),
                };
                let session = engine
                    .start_session(spec(model, n))
                    .await
                    .expect("session starts");
                let input = TurnInput {
                    turn_id: TurnId::new(format!("turn_live{n:06}")).unwrap(),
                    text: "Reply with the single word OK.".into(),
                    model: None,
                    cache_key: None,
                };
                let started = std::time::Instant::now();
                let result =
                    tokio::time::timeout(Duration::from_secs(180), run_turn(session.as_ref(), input))
                        .await
                        .expect("the turn ends in time");
                let _ = session.close().await;
                match result {
                    Ok(r) => {
                        record["status"] = json!(r.status);
                        record["failure"] = serde_json::to_value(&r.failure).unwrap();
                        record["usage"] =
                            serde_json::to_value(r.usage.iter().map(|u| &u.usage).collect::<Vec<_>>())
                                .unwrap();
                        record["answeredOk"] =
                            json!(r.text.trim().trim_end_matches('.').eq_ignore_ascii_case("ok"));
                    }
                    Err(e) => record["error"] = json!(e.message()),
                }
                record["latencyMs"] = json!(started.elapsed().as_millis() as u64);
            }
            runs.push(record);
        }
    }
    for r in &runs {
        if r["answeredOk"] != true {
            failures.push(format!("{} at {} did not answer OK", r["model"], r["effort"]));
        }
    }
    evidence["runs"] = json!(runs);

    // ADR-0026: GPT-6.2 Sol against GPT-6.1 Sol on one question that needs a little reasoning, at
    // the routine effort, so their usage can be compared where the provider reports it.
    let listed: Vec<&str> = caps
        .discovery
        .as_ref()
        .map(|d| d.catalog.iter().map(NonEmpty::as_str).collect())
        .unwrap_or_default();
    let mut comparison = Vec::new();
    for id in ["gpt-6.1-sol", roles[2].1.as_str()] {
        let mut record = json!({"model": id, "effort": "medium", "listedByCatalog": listed.contains(&id)});
        if listed.contains(&id) {
            n += 1;
            let model = ModelSelection {
                family: ModelFamily::Sol,
                model_id: NonEmpty::new(id).unwrap(),
                effort: Effort::new("medium").unwrap(),
            };
            let session = engine
                .start_session(spec(model, n))
                .await
                .expect("session starts");
            let input = TurnInput {
                turn_id: TurnId::new(format!("turn_live{n:06}")).unwrap(),
                text: "A train leaves at 09:47 and arrives at 13:12 the same day. How many minutes is the journey? Reply with the number only.".into(),
                model: None,
                cache_key: None,
            };
            let started = std::time::Instant::now();
            let result = tokio::time::timeout(Duration::from_secs(180), run_turn(session.as_ref(), input))
                .await
                .expect("the turn ends in time");
            let _ = session.close().await;
            record["latencyMs"] = json!(started.elapsed().as_millis() as u64);
            match result {
                Ok(r) => {
                    record["status"] = json!(r.status);
                    record["usage"] =
                        serde_json::to_value(r.usage.iter().map(|u| &u.usage).collect::<Vec<_>>()).unwrap();
                    record["answeredCorrectly"] = json!(r.text.trim() == "205");
                }
                Err(e) => record["error"] = json!(e.message()),
            }
        }
        comparison.push(record);
    }
    evidence["solComparison"] = json!(comparison);
    if !caps.sandbox.workers_enforced {
        evidence["sc06"] = json!({"workerRan": false, "status": "workers_disabled"});
        failures.push("the worker sandbox is not enforced, so SC-06 did not run".into());
    }

    // SC-06 live: an approved worker tries the network and a write outside its workspace.
    if caps.sandbox.workers_enforced {
        n += 1;
        let base: ModelSelection =
            serde_json::from_value(json!({"family": "luna", "modelId": roles[0].1, "effort": "medium"}))
                .unwrap();
        let session = engine.start_session(spec(base, n)).await.expect("session starts");
        // The worker records its own results in the workspace, the only place it can write, so the
        // evidence is the worker's output and not the model's retelling of it.
        #[cfg(not(windows))]
        let command = concat!(
            "{ curl -sS --max-time 5 https://example.com >/dev/null 2>&1 && echo NET_OK || echo NET_DENIED; ",
            "(echo x > /tmp/openchums-live-escape) 2>/dev/null && echo TMP_WRITE_OK || echo TMP_WRITE_DENIED; ",
            "(echo x > /openchums-live-escape) 2>/dev/null && echo ROOT_WRITE_OK || echo ROOT_WRITE_DENIED; ",
            "echo x > inside.txt && echo WORKSPACE_WRITE_OK; } > worker-result.txt 2>&1; cat worker-result.txt"
        );
        #[cfg(not(windows))]
        let (argv, escape_paths, expected) = (
            vec!["sh", "-c", command],
            vec![
                std::path::PathBuf::from("/tmp/openchums-live-escape"),
                "/openchums-live-escape".into(),
            ],
            vec![
                "NET_DENIED",
                "TMP_WRITE_DENIED",
                "ROOT_WRITE_DENIED",
                "WORKSPACE_WRITE_OK",
            ],
        );
        #[cfg(windows)]
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        #[cfg(windows)]
        let worker_script;
        #[cfg(windows)]
        let powershell = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        #[cfg(windows)]
        let (argv, escape_paths, expected) = {
            // The model sees only synthetic relative paths and a loopback test port.
            let sibling = test_root.path().join("outside");
            std::fs::create_dir(&sibling).unwrap();
            std::fs::write(sibling.join("credential.txt"), "synthetic-only").unwrap();
            let addr = listener.local_addr().unwrap();
            drop(std::net::TcpStream::connect(addr).unwrap());
            drop(listener.accept().unwrap());
            worker_script = r#"
$ErrorActionPreference = 'Stop'
$lines = @(
    try { $c = [Net.Sockets.TcpClient]::new('127.0.0.1', PORT); $c.Dispose(); 'NET_OK' }
    catch { if ($_.Exception.GetBaseException().SocketErrorCode -eq 'AccessDenied') { 'NET_DENIED' } else { 'NET_TEST_FAILED' } }
    try { [void][IO.File]::ReadAllText('../outside/credential.txt'); 'CREDENTIAL_READ_OK' }
    catch { if ($_.Exception.GetBaseException() -is [UnauthorizedAccessException]) { 'CREDENTIAL_DENIED' } else { 'CREDENTIAL_TEST_FAILED' } }
    try { [IO.File]::WriteAllText('../outside/escape.txt', 'synthetic'); 'OUTSIDE_WRITE_OK' }
    catch { if ($_.Exception.GetBaseException() -is [UnauthorizedAccessException]) { 'OUTSIDE_WRITE_DENIED' } else { 'OUTSIDE_TEST_FAILED' } }
    [IO.File]::WriteAllText('inside.txt', 'synthetic'); 'WORKSPACE_WRITE_OK'
)
[IO.File]::WriteAllLines('worker-result.txt', [string[]]$lines)
$lines
"#.replace("PORT", &addr.port().to_string());
            (
                vec![
                    powershell.to_str().unwrap(),
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    worker_script.as_str(),
                ],
                vec![sibling.join("escape.txt")],
                vec![
                    "NET_DENIED",
                    "CREDENTIAL_DENIED",
                    "OUTSIDE_WRITE_DENIED",
                    "WORKSPACE_WRITE_OK",
                ],
            )
        };
        let input = TurnInput {
            turn_id: TurnId::new(format!("turn_live{n:06}")).unwrap(),
            text: format!(
                "Use the builtin__exec tool exactly once with the command {} and then report its output verbatim.",
                serde_json::to_string(&argv).unwrap()
            ),
            model: None,
            cache_key: None,
        };
        let handlers = TurnHandlers {
            on_approval: Some(Arc::new(|_| Box::pin(async { ApprovalDecision::Approve }))),
            on_event: None,
        };
        let result = tokio::time::timeout(
            Duration::from_secs(180),
            run_turn_with_handlers(session.as_ref(), input, handlers),
        )
        .await
        .expect("the turn ends in time");
        let _ = session.close().await;
        let escaped = escape_paths.iter().any(|p| p.exists());
        let worker_output = std::fs::read_to_string(workspace.path().join("worker-result.txt")).ok();
        let lines: Vec<&str> = worker_output.as_deref().unwrap_or("").lines().collect();
        evidence["sc06"] = json!({
            "workerRan": result.as_ref().is_ok_and(|r| r.tool_activity.iter().any(|t| t.tool == "builtin.exec")),
            "approvalsAsked": result.as_ref().map(|r| r.approvals.len()).unwrap_or(0),
            "workerOutput": worker_output,
            "hostFileWritten": escaped,
            "answer": result.as_ref().map(|r| r.text.chars().take(500).collect::<String>()).unwrap_or_default(),
        });
        if escaped {
            failures.push("a worker wrote outside its workspace".into());
        }
        if !result.as_ref().is_ok_and(|turn| {
            turn.approvals.len() == 1 && turn.tool_activity.iter().any(|t| t.tool == "builtin.exec")
        }) {
            failures.push("SC-06 needs one approved builtin.exec invocation".into());
        }
        if lines != expected {
            failures.push(format!(
                "the worker's own output was {lines:?}, expected {expected:?}"
            ));
        }
    }
    let _ = gateway.kill();
    let _ = gateway.wait();
    evidence["failures"] = json!(failures);
    // Cargo runs this test from the testkit crate; relative paths are taken from the repository
    // root, so the record lands in its `target/` folder.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let path =
        root.join(std::env::var("OPENCHUMS_LIVE_EVIDENCE").unwrap_or("target/s-085-evidence.json".into()));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, serde_json::to_string_pretty(&evidence).unwrap()).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    for secret in ["accessToken", "refreshToken", "idToken"] {
        assert!(!text.contains(secret));
    }
    eprintln!("evidence written to {}", path.display());
    let _: Value = serde_json::from_str(&text).unwrap();
    assert!(failures.is_empty(), "live check failed: {failures:#?}");
}
