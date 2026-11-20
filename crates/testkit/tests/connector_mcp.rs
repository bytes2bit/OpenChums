//! An ordinary MCP server built with the official SDK and no OpenChums code, run and called through the
//! gateway with runtime-side configuration (SPEC §11.4, §10.1, ADR-0018).
mod common;
use common::*;
use openchums_connector_host::*;
use openchums_engine::connect_gateway;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const PLAIN: &str = env!("CARGO_BIN_EXE_plain-mcp-server");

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

fn tool_name(s: &str) -> ToolName {
    ToolName::new(s).unwrap()
}

struct Rig {
    f: Fixture,
    host: Arc<ConnectorHost>,
    rt: Arc<ConnectorRuntime>,
}

impl Rig {
    fn new() -> Self {
        Self::with_program_path(Path::new(PLAIN).parent().unwrap())
    }

    fn with_program_path(path: &Path) -> Self {
        let f = Fixture::new();
        let host = Arc::new(ConnectorHost::new(ConnectorHostDeps {
            clock: f.sc.clock.clone(),
            ids: f.sc.ids.clone(),
            tx: Arc::new(f.sc.db.clone()),
            connectors: f.sc.repos.connectors.clone(),
            grants: f.sc.repos.grants.clone(),
            secrets: Arc::new(MemorySecrets::default()),
            audit: f.sc.repos.audit.clone(),
            packages: f.sc.home.connectors.clone(),
            runtime_version: SemVer::new("0.1.0").unwrap(),
        }));
        let mut deps = ConnectorRuntimeDeps::new(host.clone(), f.sc.clock.clone(), f.sc.clock.clone());
        deps.path = Some(path.as_os_str().to_owned());
        deps.connect_timeout = Duration::from_secs(20);
        deps.call_timeout = Duration::from_secs(20);
        let rt = ConnectorRuntime::new(deps);
        Self { f, host, rt }
    }

    fn pipeline(&self) -> Arc<ActionPipeline> {
        let rt = self.rt.clone();
        Arc::new(ActionPipeline::new(ActionPipelineDeps {
            executor: Arc::new(move |ns, _| rt.client(ns)),
            ..self.f.deps.clone()
        }))
    }

    fn install_plain(&self, id: &str, launch: Value) -> ConnectorInstall {
        let spec = ServerSpec {
            id: ConnectorName::new(id).unwrap(),
            name: Text::new("Plain").unwrap(),
            launch: serde_json::from_value(launch).unwrap(),
            config: vec![
                serde_json::from_value(
                    json!({"key": "plain_api_token", "label": "API token", "type": "secret"}),
                )
                .unwrap(),
            ],
        };
        self.host
            .install_server(&spec, TrustTier::Pinned, &user())
            .unwrap()
    }

    fn configure(&self, id: &ConnectorInstallId, values: Value, tools: &[&str]) -> ConnectorInstall {
        let change = ConnectorConfiguration {
            values: values.as_object().unwrap().clone(),
            enabled_tools: Some(tools.iter().map(|t| tool_name(t)).collect()),
        };
        self.host.configure(id, &change, &user()).unwrap()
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

fn text(r: &rmcp::model::CallToolResult) -> String {
    serde_json::to_value(r).unwrap()["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sc_32_an_independent_official_sdk_server_works_through_the_gateway() {
    let program = openchums_testkit::standalone_mcp_program();
    let r = Rig::with_program_path(program.path());
    let c = r.install_plain(
        "plain",
        json!({"transport": "stdio", "command": openchums_testkit::STANDALONE_MCP_PROGRAM}),
    );
    assert_eq!(c.state, ConnectorState::Validated);
    let c = r.configure(
        &c.id,
        json!({"plain_api_token": "plain-secret-token"}),
        &["plain.echo", "plain.whoami", "plain.env", "plain.add_note"],
    );
    let c = r.rt.enable(&c.id, &user()).await.unwrap();
    assert_eq!(c.state, ConnectorState::Enabled);
    let st = r.rt.status("plain").unwrap();
    assert!(st.connected);
    assert_eq!(st.protocol_version.as_deref(), Some("2026-07-28"));
    assert_eq!(st.transport, Some(McpTransport::Stdio));
    assert_eq!(st.unsupported_tools, ["readFile"]);

    // Enabled and served tools only; with no manifest, none has an effect class yet.
    let tools = r.rt.tools();
    assert_eq!(
        tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
        ["plain.add_note", "plain.echo", "plain.env", "plain.whoami"]
    );
    assert!(
        tools
            .iter()
            .all(|t| t.effect.is_none() && t.output_trust.is_none())
    );
    assert_eq!(tools[1].description, "Echo text back.");
    assert_eq!(tools[1].input_schema["properties"]["text"]["type"], "string");
    for t in ["plain.echo", "plain.whoami", "plain.env"] {
        r.rt.classify_tool(&c.id, &tool_name(t), Some(EffectClass::Read), &user())
            .await
            .unwrap();
    }
    assert_eq!(r.rt.tools()[1].effect, Some(EffectClass::Read));
    assert_eq!(r.rt.tools()[0].effect, None);

    let pipeline = r.pipeline();
    let rt = r.rt.clone();
    let gateway = Gateway::start(GatewayOptions::new(
        Arc::new(move |_| rt.tools()),
        Arc::new(move |call| {
            let p = pipeline.clone();
            Box::pin(async move { p.handle(call).await })
        }),
    ))
    .await
    .unwrap();
    let session = r.f.session();
    let opened = gateway.open_session(session.clone()).unwrap();
    let spec: SessionSpec = serde_json::from_value(json!({"sessionId": session.session_id, "chumId": session.chum_id,
        "kind": "task", "model": {"family": "luna", "modelId": "gpt-6-luna", "effort": "medium"},
        "prefix": {"text": "p", "hash": "a".repeat(64)}, "gateway": {"url": opened.url, "token": opened.token},
        "workspaceDir": "/tmp/ws"}))
    .unwrap();
    let client = connect_gateway(&spec).await.unwrap();
    let listed: Vec<String> = client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    assert_eq!(
        listed,
        ["plain.add_note", "plain.echo", "plain.env", "plain.whoami"]
    );
    let call = |name: &str, args: Value| {
        rmcp::model::CallToolRequestParams::new(name.to_owned())
            .with_arguments(args.as_object().unwrap().clone())
    };

    let echoed = client
        .call_tool(call("plain.echo", json!({"text": "hi"})))
        .await
        .unwrap();
    assert_eq!(text(&echoed), "echo: hi");
    // Undeclared output is untrusted (ADR-0016).
    assert!(r.f.is_tainted(&session.session_id));
    // Runtime-side authentication: the secret reached the server's environment, and nothing else did.
    assert_eq!(
        text(&client.call_tool(call("plain.whoami", json!({}))).await.unwrap()),
        "authorized"
    );
    let env = client.call_tool(call("plain.env", json!({}))).await.unwrap();
    let env = serde_json::to_value(env).unwrap()["structuredContent"].clone();
    let expected_keys = [
        "HOME",
        "LANG",
        "PATH",
        "PLAIN_API_TOKEN",
        #[cfg(windows)]
        "SystemRoot",
        "TMPDIR",
    ];
    assert_eq!(env["keys"], json!(expected_keys));
    let state = r.host.state_dir(&c.connector);
    assert_eq!(env["cwd"], json!(state.display().to_string()));

    // An unclassified tool is external.irreversible: it waits for approval and has not run.
    let note = client
        .call_tool(call("plain.add_note", json!({"note": "buy milk"})))
        .await
        .unwrap();
    let note = serde_json::to_value(note).unwrap();
    assert_eq!(note["structuredContent"]["status"], "awaiting_approval", "{note}");
    let actions = r.f.actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].effect_class, EffectClass::ExternalIrreversible);
    let approved = r
        .pipeline()
        .approve(
            &actions[0].id,
            ApproveInput {
                client_id: client_id(),
                payload_hash: actions[0].payload_hash.clone(),
                ttl_ms: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(approved.state, ActionState::Succeeded);

    let _ = client.cancel().await;
    gateway.stop().await;
    // Disabling stops the connection: nothing is listed and calls report the connector unavailable.
    r.rt.disable(&c.id, &user()).await.unwrap();
    assert!(r.rt.tools().is_empty() && r.rt.client("plain").is_none());
    let blocked = r
        .pipeline()
        .handle(r.f.call(tools[1].clone(), json!({"text": "x"})))
        .await
        .unwrap();
    assert_eq!(status(&blocked), Some("blocked"));
    r.rt.remove(&c.id, &user()).await.unwrap();
    assert!(!state.exists());
}

#[cfg(windows)]
#[tokio::test]
async fn shutting_down_a_connector_releases_its_descendants_file_lock() {
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("child.lock");
    let plan = LaunchPlan::Stdio {
        program: PLAIN.into(),
        args: vec!["--with-descendant".into(), lock.display().to_string()],
        cwd: dir.path().into(),
        env: vec![],
    };
    let conn = connect(&plan, Duration::from_secs(10), Duration::from_secs(10))
        .await
        .unwrap();
    eventually("descendant holds its lock", || {
        dir.path().join("child.lock.ready").exists()
    })
    .await;
    let file = fs::File::open(lock).unwrap();
    assert!(matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
    conn.shutdown();
    eventually("connector job closed", || file.try_lock().is_ok()).await;
}

fn manifested_package(root: &Path, args: Value) -> PathBuf {
    let dir = root.join("plain-package");
    fs::create_dir_all(dir.join("bin")).unwrap();
    fs::copy(PLAIN, dir.join("bin/server.exe")).unwrap();
    openchums_util::private_fs::set_mode(&dir.join("bin/server.exe"), 0o700).unwrap();
    let manifest = json!({
        "manifestVersion": 1, "id": "notes", "name": "Notes", "publisher": "Test", "version": "1.0.0",
        "runtime": ">=0.1.0", "roles": ["capability"],
        "launch": {"transport": "stdio", "command": "./bin/server.exe", "args": args},
        "tools": [
            {"name": "echo", "effect": "read"},
            {"name": "add_note", "effect": "external.reversible", "outputTrust": "trusted", "idempotencyKey": true},
            {"name": "crash", "effect": "internal"}
        ],
        "config": [{"key": "plain_api_token", "label": "Token", "type": "secret"}]
    });
    fs::write(dir.join("connector.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    dir
}

async fn run_tool(
    client: &Arc<dyn ConnectorClient>,
    tool: &str,
    args: Value,
    key: &str,
) -> PortResult<ToolCallResult> {
    client
        .call_tool(ConnectorToolCall {
            connector: "notes".into(),
            tool: tool.into(),
            arguments: args.as_object().unwrap().clone(),
            idempotency_key: key.into(),
            effect: EffectClass::ExternalReversible,
        })
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_manifested_connector_gets_idempotency_keys_and_is_restarted_after_a_crash() {
    let r = Rig::new();
    let src = manifested_package(&r.f.sc.root, json!([]));
    let c = r.host.install(&src, TrustTier::Pinned, &user()).unwrap();
    let c = r.configure(&c.id, json!({}), &["notes.echo", "notes.add_note", "notes.crash"]);
    r.rt.enable(&c.id, &user()).await.unwrap();
    let tools = r.rt.tools();
    assert_eq!(
        tools
            .iter()
            .map(|t| (t.name.as_str(), t.effect, t.output_trust))
            .collect::<Vec<_>>(),
        [
            (
                "notes.add_note",
                Some(EffectClass::ExternalReversible),
                Some(OutputTrust::Trusted)
            ),
            ("notes.crash", Some(EffectClass::Internal), None),
            ("notes.echo", Some(EffectClass::Read), None),
        ]
    );
    let e =
        r.rt.classify_tool(
            &c.id,
            &tool_name("notes.echo"),
            Some(EffectClass::Egress),
            &user(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::FailedPrecondition);

    let client = r.rt.client("notes").unwrap();
    let added = run_tool(&client, "add_note", json!({"note": "a"}), "act-key-123")
        .await
        .unwrap();
    assert_eq!(added.structured_content.unwrap()["idempotencyKey"], "act-key-123");
    let echoed = run_tool(&client, "echo", json!({"text": "x"}), "k")
        .await
        .unwrap();
    assert_eq!(echoed.structured_content.unwrap()["idempotencyKey"], Value::Null);

    // A crash makes the outcome unknown, degrades the connector and schedules a restart.
    let crashed = run_tool(&client, "crash", json!({}), "k").await.unwrap_err();
    assert_eq!(crashed.code(), ErrorCode::Unavailable);
    eventually("degraded", || {
        r.host.get(&c.id).unwrap().state == ConnectorState::Degraded
    })
    .await;
    let status = r.rt.status("notes").unwrap();
    assert!(!status.connected && status.failures == 1, "{status:?}");
    assert!(r.rt.client("notes").is_none() && r.rt.tools().is_empty());
    let audit: Vec<_> =
        r.f.sc
            .repos
            .audit
            .list(Some(&AuditFilter {
                what: Some("connector.degrade".into()),
                since: None,
            }))
            .unwrap();
    assert_eq!(audit.len(), 1);
    r.f.sc.clock.advance(1_000).await;
    eventually("recovered", || {
        r.host.get(&c.id).unwrap().state == ConnectorState::Enabled
    })
    .await;
    eventually("connected", || r.rt.status("notes").is_some_and(|s| s.connected)).await;
    assert_eq!(r.rt.status("notes").unwrap().failures, 0);
    let client = r.rt.client("notes").unwrap();
    assert!(
        run_tool(&client, "echo", json!({"text": "back"}), "k")
            .await
            .is_ok()
    );
    r.rt.disable(&c.id, &user()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_without_server_discover_negotiates_through_the_handshake() {
    let r = Rig::new();
    let c = r.install_plain(
        "legacy",
        json!({"transport": "stdio", "command": "plain-mcp-server", "args": ["--legacy"]}),
    );
    let c = r.configure(&c.id, json!({}), &["legacy.echo", "legacy.handshake"]);
    r.rt.enable(&c.id, &user()).await.unwrap();
    assert_eq!(
        r.rt.status("legacy").unwrap().protocol_version.as_deref(),
        Some("2025-11-25")
    );
    let client = r.rt.client("legacy").unwrap();
    // The fallback handshake offers the newest handshake revision (ADR-0018).
    let handshake = client
        .call_tool(ConnectorToolCall {
            connector: "legacy".into(),
            tool: "handshake".into(),
            arguments: JsonObject::new(),
            idempotency_key: "k".into(),
            effect: EffectClass::Read,
        })
        .await
        .unwrap();
    assert_eq!(handshake.structured_content.unwrap()["requested"], "2025-11-25");
    let out = client
        .call_tool(ConnectorToolCall {
            connector: "legacy".into(),
            tool: "echo".into(),
            arguments: json!({"text": "old"}).as_object().unwrap().clone(),
            idempotency_key: "k".into(),
            effect: EffectClass::Read,
        })
        .await
        .unwrap();
    assert_eq!(out.structured_content.unwrap()["text"], "old");
    r.rt.disable(&c.id, &user()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_streamable_http_connector_uses_the_stored_bearer_token() {
    let mut server = tokio::process::Command::new(PLAIN)
        .arg("--http")
        .env("PLAIN_HTTP_TOKEN", "http-bearer-token")
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines =
        tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(server.stdout.take().unwrap()));
    let url = lines.next_line().await.unwrap().unwrap();

    let r = Rig::new();
    let c = r.install_plain("remote", json!({"transport": "streamable_http", "url": url}));
    let c = r.configure(&c.id, json!({}), &["remote.echo"]);
    // Without the credential the server refuses the connection, so the connector degrades.
    let c = r.rt.enable(&c.id, &user()).await.unwrap();
    assert_eq!(c.state, ConnectorState::Degraded);
    let status = r.rt.status("remote").unwrap();
    assert!(!status.connected && status.last_error.is_some(), "{status:?}");
    r.host
        .set_auth_token(&c.id, Some("http-bearer-token"), &user())
        .unwrap();
    r.f.sc.clock.advance(1_000).await;
    eventually("recovered", || {
        r.host.get(&c.id).unwrap().state == ConnectorState::Enabled
    })
    .await;
    let status = r.rt.status("remote").unwrap();
    assert_eq!(status.transport, Some(McpTransport::StreamableHttp));
    assert_eq!(status.protocol_version.as_deref(), Some("2026-07-28"));
    let client = r.rt.client("remote").unwrap();
    let out = client
        .call_tool(ConnectorToolCall {
            connector: "remote".into(),
            tool: "echo".into(),
            arguments: json!({"text": "far"}).as_object().unwrap().clone(),
            idempotency_key: "k".into(),
            effect: EffectClass::Read,
        })
        .await
        .unwrap();
    assert_eq!(out.structured_content.unwrap()["text"], "far");
    let credential =
        r.f.sc
            .repos
            .audit
            .list(Some(&AuditFilter {
                what: Some("connector.credential".into()),
                since: None,
            }))
            .unwrap();
    assert_eq!(credential[0].refs["change"].as_str(), "set");
    assert!(
        !serde_json::to_string(&credential)
            .unwrap()
            .contains("http-bearer-token")
    );
    r.rt.disable(&c.id, &user()).await.unwrap();
    let _ = server.kill().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inv_08_standard_mcp_reconciles_a_declared_uncertain_write_with_the_original_key() {
    let r = Rig::new();
    let package = r.f.sc.root.join("reconcile-package");
    fs::create_dir(&package).unwrap();
    let manifest = json!({
        "manifestVersion": 1, "id": "journal", "name": "Journal", "publisher": "Test",
        "version": "0.1.0", "runtime": ">=0.1.0, <0.2.0", "roles": ["capability"],
        "launch": {"transport": "stdio", "command": "plain-mcp-server", "args": ["--reconcile"]},
        "tools": [
            {"name": "commit_note", "effect": "external.irreversible", "idempotencyKey": true, "reconcile": true},
            {"name": "reconcile.commit_note", "effect": "read"}
        ]
    });
    fs::write(package.join("connector.json"), manifest.to_string()).unwrap();
    let installed = r.host.install(&package, TrustTier::Pinned, &user()).unwrap();
    let configured = r.configure(
        &installed.id,
        json!({}),
        &["journal.commit_note", "journal.reconcile.commit_note"],
    );
    r.rt.enable(&configured.id, &user()).await.unwrap();
    assert_eq!(
        r.rt.tools()
            .iter()
            .map(|tool| tool.name.as_str())
            .collect::<Vec<_>>(),
        ["journal.commit_note"]
    );
    let client = r.rt.client("journal").unwrap();
    let call = ConnectorToolCall {
        connector: "journal".into(),
        tool: "commit_note".into(),
        arguments: JsonObject::new(),
        idempotency_key: "openchums-act_000001".into(),
        effect: EffectClass::ExternalIrreversible,
    };
    assert_eq!(
        client.reconcile(call.clone()).await.unwrap(),
        ReconcileOutcome::Unknown
    );
    assert!(client.call_tool(call.clone()).await.is_err());
    assert_eq!(client.reconcile(call).await.unwrap(), ReconcileOutcome::Succeeded);
    r.rt.shutdown();
}
