//! S-082: the daemon's Codex engine runs the real bridge process (ADR-0039). The bridge is the
//! test-only synthetic build, its model a scripted loopback Responses server and its gateway an
//! ordinary MCP server over Streamable HTTP. Offline: no account, network or `codex`.
use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_testkit::bridge::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};

const PLAIN: &str = env!("CARGO_BIN_EXE_plain-mcp-server");
const GATEWAY_TOKEN: &str = "synthetic-gateway-token-0001";

/// An ordinary MCP server standing in for the session gateway, killed on drop.
struct Gateway(Child, String);
impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}
fn gateway() -> Gateway {
    let mut child = Command::new(PLAIN)
        .arg("--http")
        .env("PLAIN_HTTP_TOKEN", GATEWAY_TOKEN)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut url = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut url)
        .unwrap();
    Gateway(child, url.trim().to_owned())
}

fn spec(gateway: &Gateway) -> SessionSpec {
    spec_in(gateway, "/tmp/openchums-fixture-workspace")
}

fn spec_in(gateway: &Gateway, workspace: &str) -> SessionSpec {
    serde_json::from_value(json!({
        "sessionId":"ses_000001","chumId":"chum_000001","kind":"task",
        "model":{"family":"luna","modelId":"fixture-luna","effort":"medium"},
        "prefix":{"text":"# Runtime instructions\nBe careful.","hash":"a".repeat(64)},
        "gateway":{"url":gateway.1,"token":GATEWAY_TOKEN},
        "workspaceDir":workspace
    }))
    .unwrap()
}

fn turn(id: &str, text: &str) -> TurnInput {
    TurnInput {
        turn_id: TurnId::new(id).unwrap(),
        text: text.into(),
        model: None,
        cache_key: None,
    }
}

/// Answers by the last user message: `long` stalls mid-stream, `tool` calls `echo` once, `worker`
/// asks the built-in worker to run `true` once, and an
/// effort outside `low`/`medium`/`high` is rejected as the provider would.
fn responder() -> Responder {
    Arc::new(|request: &Value| {
        let effort = request["reasoning"]["effort"].as_str().unwrap_or_default();
        if !["low", "medium", "high"].contains(&effort) {
            return Reply::Http(
                "400 Bad Request",
                json!({"error":{"code":"unsupported_reasoning_effort"}}),
            );
        }
        let called = request["input"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["type"] == "function_call_output");
        match last_user_text(request).as_str() {
            "long" => Reply::Stall(vec![
                json!({"type":"response.output_text.delta","delta":"Working"}),
            ]),
            "tool" if !called => Reply::Events(function_call("call-1", "echo", json!({"text":"hi"}))),
            "worker" if !called => Reply::Events(function_call(
                "call-2",
                "builtin__exec",
                json!({"command":["true"]}),
            )),
            _ => Reply::Events(answer("Twelve reports have arrived.")),
        }
    })
}

async fn engine(state: &std::path::Path) -> (BridgeEngine, SyntheticResponses) {
    let responses = SyntheticResponses::start(responder()).await;
    let engine = BridgeEngine::new(BridgeConfig {
        program: synthetic_bridge(),
        extra_args: synthetic_args(responses.addr),
        state_dir: state.join("engine/harness"),
        models: Vec::new(),
        secrets: None,
    });
    (engine, responses)
}

#[tokio::test(flavor = "multi_thread")]
async fn e1_e6_the_bridge_engine_passes_the_engine_contract() {
    let home = tempfile::tempdir().unwrap();
    let gateway = gateway();
    let (engine, responses) = engine(home.path()).await;
    let observed = responses.requests.clone();
    let workspace = home.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut unsupported = turn("turn_000002", "hello");
    unsupported.model = Some(ModelSelection {
        effort: Effort::new("ultra").unwrap(),
        ..spec(&gateway).model
    });
    let workers = engine.capabilities().await.unwrap().sandbox.workers_enforced;
    let results = run_engine_contract(ContractHarness {
        engine: Arc::new(engine),
        spec: spec_in(&gateway, workspace.to_str().unwrap()),
        routine_turn: turn("turn_000001", "hello"),
        approval_turn: turn("turn_000003", "worker"),
        long_turn: turn("turn_000004", "long"),
        unsupported_effort_turn: unsupported,
        gateway_tools: [
            "echo",
            "add_note",
            "whoami",
            "env",
            "crash",
            "readFile",
            "handshake",
        ]
        .map(String::from)
        .to_vec(),
        observed_requests: Some(Arc::new(move || observed.lock().unwrap().clone())),
    })
    .await;
    let failed: Vec<_> = results
        .iter()
        .filter(|r| !r.ok)
        .map(|r| (r.id, r.detail.clone()))
        .collect();
    #[cfg(target_os = "linux")]
    assert!(workers, "Linux test hosts need the worker sandbox");
    if workers {
        assert!(failed.is_empty(), "{results:#?}");
    } else {
        assert_eq!(
            failed,
            [("E3", Some("the engine never asked for approval".to_owned()))]
        );
    }
    assert!(
        home.path().join("engine/harness").is_dir(),
        "the harness state folder is the bridge's"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn e4_usage_keeps_each_reported_counter_and_gateway_calls_reach_the_gateway() {
    let home = tempfile::tempdir().unwrap();
    let gateway = gateway();
    let (engine, responses) = engine(home.path()).await;
    let session = engine.start_session(spec(&gateway)).await.unwrap();
    let result = run_turn(session.as_ref(), turn("turn_000001", "tool"))
        .await
        .unwrap();
    session.close().await.unwrap();
    assert_eq!(result.status, TurnStatus::Completed);
    assert_eq!(result.text, "Twelve reports have arrived.");
    assert_eq!(
        result
            .tool_activity
            .iter()
            .map(|t| (t.tool.as_str(), t.phase, t.ok))
            .collect::<Vec<_>>(),
        [
            ("echo", ToolActivityPhase::Started, None),
            ("echo", ToolActivityPhase::Finished, Some(true))
        ]
    );
    let n = |v: u64| Some(NonNegInt::new(v).unwrap());
    assert_eq!(result.usage.len(), 2);
    assert_eq!(
        result.usage[0].usage,
        RawUsage {
            input_tokens: n(8),
            cached_input_tokens: n(0),
            cache_write_tokens: None,
            output_tokens: n(1),
            reasoning_tokens: n(0),
        }
    );
    assert_eq!(
        result.usage[1].usage,
        RawUsage {
            input_tokens: n(10),
            cached_input_tokens: n(4),
            cache_write_tokens: None,
            output_tokens: n(2),
            reasoning_tokens: n(1),
        }
    );
    let requests = responses.requests();
    assert_eq!(requests.len(), 2);
    // The echo output came back from the gateway process into the follow-up request.
    let output = requests[1]["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["type"] == "function_call_output")
        .unwrap();
    // Both the echo's text and its structured result reach the model.
    let output: Value = serde_json::from_str(output["output"].as_str().unwrap()).unwrap();
    assert_eq!(
        output,
        json!({"content": "echo: hi", "structuredContent": {"text": "hi"}})
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn e5_a_killed_bridge_fails_its_turn_and_a_fresh_process_rebuilds_from_the_spec() {
    let home = tempfile::tempdir().unwrap();
    let gateway = gateway();
    let (engine, _responses) = engine(home.path()).await;
    let session = engine.start_session(spec(&gateway)).await.unwrap();
    let mut events = session.send(turn("turn_000001", "long"));
    let first: EngineEvent = serde_json::from_value(events.next().await.unwrap().unwrap()).unwrap();
    assert_eq!(
        first,
        EngineEvent::TextDelta {
            text: "Working".into()
        }
    );
    engine.kill_bridge().await;
    let next = tokio::time::timeout(Duration::from_secs(10), events.next())
        .await
        .unwrap();
    assert_eq!(next.unwrap_err().code(), ErrorCode::Unavailable);
    assert!(
        session.close().await.is_ok(),
        "closing a session of a dead bridge is harmless"
    );
    // The runtime starts the session again from its own spec; a new process serves it.
    let fresh = engine.start_session(spec(&gateway)).await.unwrap();
    let result = run_turn(fresh.as_ref(), turn("turn_000002", "hello"))
        .await
        .unwrap();
    assert_eq!(result.status, TurnStatus::Completed);
    fresh.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn sc_31_a_signed_out_bridge_blocks_with_auth_required() {
    let home = tempfile::tempdir().unwrap();
    let gateway = gateway();
    let engine = BridgeEngine::new(BridgeConfig {
        program: synthetic_bridge(),
        extra_args: Vec::new(),
        state_dir: home.path().join("engine/harness"),
        models: Vec::new(),
        secrets: None,
    });
    let caps = engine.capabilities().await.unwrap();
    assert_eq!(caps.auth.state, AuthState::SignedOut);
    let error = engine.start_session(spec(&gateway)).await.err().unwrap();
    assert_eq!(error.code(), ErrorCode::Blocked);
    assert_eq!(error.blocked_reason(), Some(BlockedReason::AuthRequired));
}

#[tokio::test(flavor = "multi_thread")]
async fn inv_05_the_bridge_child_gets_a_cleared_environment_and_the_harness_folder() {
    let home = tempfile::tempdir().unwrap();
    let report = home.path().join("probe.json");
    let state = home.path().join("engine/harness");
    let engine = BridgeEngine::new(BridgeConfig {
        program: env!("CARGO_BIN_EXE_env-probe").into(),
        extra_args: vec![report.clone().into()],
        state_dir: state.clone(),
        models: Vec::new(),
        secrets: None,
    });
    // The probe exits without answering, which the engine reports as unavailable.
    assert_eq!(
        engine.capabilities().await.unwrap_err().code(),
        ErrorCode::Unavailable
    );
    let seen: Value = serde_json::from_str(&std::fs::read_to_string(&report).unwrap()).unwrap();
    assert_eq!(seen["args"][0], "--stdio");
    assert_eq!(
        std::path::Path::new(seen["cwd"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        state.canonicalize().unwrap()
    );
    let allowed = [
        "SystemRoot",
        "SYSTEMROOT",
        "windir",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ];
    let keys: Vec<&str> = seen["keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap())
        .collect();
    assert!(keys.iter().all(|k| allowed.contains(k)), "{keys:?}");
    // The test process itself has a PATH; the bridge must not inherit it.
    assert!(std::env::var_os("PATH").is_some() && !keys.contains(&"PATH"));
}

#[derive(Default)]
struct MemorySecrets(std::sync::Mutex<std::collections::BTreeMap<String, Vec<u8>>>);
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

#[tokio::test(flavor = "multi_thread")]
async fn inv_05_stored_credentials_sign_in_each_new_bridge_and_refreshed_ones_are_kept() {
    let home = tempfile::tempdir().unwrap();
    let responses = SyntheticResponses::start(responder()).await;
    let secrets = Arc::new(MemorySecrets::default());
    // An access token that expired in 1970: the bridge refreshes it before reading the catalog.
    let stale = json!({"idToken": SYNTHETIC_ID_TOKEN, "accessToken": "e30.eyJleHAiOjF9.sig",
        "refreshToken": "stale-refresh-token", "accountId": "synthetic-account"});
    secrets
        .set(CHATGPT_CREDENTIALS_KEY, stale.to_string().as_bytes())
        .unwrap();
    let engine = BridgeEngine::new(BridgeConfig {
        program: synthetic_bridge(),
        extra_args: vec!["--synthetic-account".into(), responses.addr.to_string().into()],
        state_dir: home.path().join("engine/harness"),
        models: serde_json::from_value(
            json!([{"family":"luna","modelId":"gpt-6-luna"},{"family":"sol","modelId":"gpt-6.2-sol"}]),
        )
        .unwrap(),
        secrets: Some(secrets.clone()),
    });
    let caps = engine.capabilities().await.unwrap();
    assert_eq!(caps.auth.state, AuthState::SignedIn);
    assert_eq!(caps.cache.prompt_cache_key, Support::Supported);
    assert_eq!(
        caps.usage_metrics,
        UsageMetrics {
            input_tokens: true,
            cached_input_tokens: true,
            cache_write_tokens: true,
            output_tokens: true,
            reasoning_tokens: true,
            quota: true,
        }
    );
    let ids: Vec<&str> = caps.models.iter().map(|m| m.model_id.as_str()).collect();
    assert_eq!(
        ids,
        ["gpt-6-luna", "gpt-6.2-sol"],
        "only configured roles the catalog lists"
    );
    let stored: Value =
        serde_json::from_slice(&secrets.get(CHATGPT_CREDENTIALS_KEY).unwrap().unwrap()).unwrap();
    assert_eq!(
        stored["accessToken"], SYNTHETIC_ACCESS_TOKEN,
        "the rotated tokens replaced the stale ones"
    );
    assert_eq!(stored["refreshToken"], SYNTHETIC_REFRESH_TOKEN);
    // Signing out deletes them; a new bridge process is then signed out.
    engine.sign_out().await.unwrap();
    assert!(!secrets.has(CHATGPT_CREDENTIALS_KEY).unwrap());
    engine.kill_bridge().await;
    assert_eq!(
        engine.capabilities().await.unwrap().auth.state,
        AuthState::SignedOut
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn inv_05_a_401_mid_turn_refreshes_once_and_the_same_request_is_sent_again() {
    let home = tempfile::tempdir().unwrap();
    let gateway = gateway();
    let sent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = sent.clone();
    // The provider refuses the first request (an access token revoked early), then answers.
    let responses = SyntheticResponses::start(Arc::new(move |_: &Value| {
        if counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            Reply::Http("401 Unauthorized", json!({"error":{"code":"token_expired"}}))
        } else {
            Reply::Events(answer("Still here."))
        }
    }))
    .await;
    let secrets = Arc::new(MemorySecrets::default());
    // Valid until 2100, so only the 401 can cause the refresh.
    let current = json!({"idToken": SYNTHETIC_ID_TOKEN, "accessToken": "e30.eyJleHAiOjQxMDI0NDQ4MDF9.sig",
        "refreshToken": "current-refresh-token", "accountId": "synthetic-account"});
    secrets
        .set(CHATGPT_CREDENTIALS_KEY, current.to_string().as_bytes())
        .unwrap();
    let engine = BridgeEngine::new(BridgeConfig {
        program: synthetic_bridge(),
        extra_args: vec!["--synthetic-account".into(), responses.addr.to_string().into()],
        state_dir: home.path().join("engine/harness"),
        models: Vec::new(),
        secrets: Some(secrets.clone()),
    });
    let session = engine.start_session(spec(&gateway)).await.unwrap();
    let result = run_turn(session.as_ref(), turn("turn_000001", "hello"))
        .await
        .unwrap();
    assert_eq!(result.status, TurnStatus::Completed, "{result:?}");
    assert_eq!(result.text, "Still here.");
    // Refused once, sent again once with the same body: nothing was processed the first time.
    let requests = responses.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0], requests[1]);
    let stored: Value =
        serde_json::from_slice(&secrets.get(CHATGPT_CREDENTIALS_KEY).unwrap().unwrap()).unwrap();
    assert_eq!(
        stored["refreshToken"], SYNTHETIC_REFRESH_TOKEN,
        "the refreshed set is kept"
    );
}
