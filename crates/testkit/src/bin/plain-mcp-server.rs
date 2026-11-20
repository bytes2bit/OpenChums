#![forbid(unsafe_code)]

//! An ordinary MCP server built only with the official Rust SDK (`rmcp`), with no OpenChums code, for
//! compatibility tests (SPEC §11.4, ADR-0018).
//!
//! `plain-mcp-server` serves stdio. `--http` serves Streamable HTTP on a loopback port, prints its URL
//! on the first line of standard output and, when `PLAIN_HTTP_TOKEN` is set, requires it as a bearer
//! token. `--legacy` behaves like a server from before MCP 2026-07-28: it does not know
//! `server/discover`, answering it as an unknown method, so clients fall back to `initialize`.
//! With `PLAIN_EXTRA_TOOL=1` it lists one more tool (`lookup`), a changed tool surface for the cache replay.
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, DiscoverResult, ErrorCode,
        InitializeRequestParams, InitializeResult, ListToolsResult, MetaObject, PaginatedRequestParams,
        ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
struct Plain {
    legacy: bool,
    reconcile: bool,
    notes: Arc<Mutex<Vec<String>>>,
    /// The protocol version a client asked for in `initialize`, if it used the handshake.
    requested: Arc<Mutex<Option<String>>>,
}

fn tool(name: &str, description: &str, properties: Value) -> Tool {
    serde_json::from_value(json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": properties}
    }))
    .expect("tool")
}

fn result(text: String, is_error: bool, structured: Option<Value>) -> CallToolResponse {
    let mut v = json!({"content": [{"type": "text", "text": text}], "isError": is_error});
    if let Some(s) = structured {
        v["structuredContent"] = s;
    }
    serde_json::from_value::<CallToolResult>(v)
        .expect("result")
        .into()
}

impl ServerHandler for Plain {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }
    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<InitializeResult, ErrorData> {
        *self.requested.lock().unwrap() = Some(request.protocol_version.to_string());
        context.peer.set_peer_info(request.clone());
        self.negotiate_initialize(&request)
    }
    async fn discover(&self, _: RequestContext<RoleServer>) -> Result<DiscoverResult, ErrorData> {
        // A server from before 2026-07-28 does not know `server/discover`.
        if self.legacy {
            return Err(ErrorData::new(
                ErrorCode::METHOD_NOT_FOUND,
                "Method not found",
                None,
            ));
        }
        Ok(DiscoverResult::from_server_info(
            self.supported_protocol_versions().into_owned(),
            self.get_info(),
        ))
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let mut tools = vec![
            tool("echo", "Echo text back.", json!({"text": {"type": "string"}})),
            tool(
                "add_note",
                "Remember a note.",
                json!({"note": {"type": "string"}}),
            ),
            tool("whoami", "Check the configured API token.", json!({})),
            tool("env", "List environment variable names.", json!({})),
            tool("crash", "Exit immediately.", json!({})),
            tool(
                "readFile",
                "A tool whose name is not a lowercase identifier.",
                json!({}),
            ),
            tool(
                "handshake",
                "The protocol version requested in initialize.",
                json!({}),
            ),
        ];
        if self.reconcile {
            tools.push(tool("commit_note", "Commit a note.", json!({})));
            tools.push(tool(
                "reconcile.commit_note",
                "Check an earlier commit.",
                json!({"idempotencyKey": {"type": "string"}}),
            ));
        }
        if std::env::var("PLAIN_EXTRA_TOOL").as_deref() == Ok("1") {
            tools.push(tool(
                "lookup",
                "Look a word up.",
                json!({"word": {"type": "string"}}),
            ));
        }
        Ok(ListToolsResult {
            tools,
            ..Default::default()
        })
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.unwrap_or_default();
        let text = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        Ok(match request.name.as_ref() {
            "echo" => result(
                format!("echo: {}", text("text")),
                false,
                Some(json!({"text": text("text")})),
            ),
            "add_note" => {
                let mut notes = self.notes.lock().unwrap();
                notes.push(text("note"));
                let key = context
                    .meta
                    .get("openchums/idempotencyKey")
                    .cloned()
                    .unwrap_or(Value::Null);
                result(
                    "noted".into(),
                    false,
                    Some(json!({"count": notes.len(), "idempotencyKey": key})),
                )
            }
            "whoami" => match std::env::var("PLAIN_API_TOKEN") {
                Ok(t) if t == "plain-secret-token" => result("authorized".into(), false, None),
                _ => result("missing or wrong PLAIN_API_TOKEN".into(), true, None),
            },
            "env" => {
                let mut keys: Vec<String> = std::env::vars_os()
                    .filter_map(|(k, _)| k.into_string().ok())
                    .collect();
                keys.sort();
                let cwd = std::env::current_dir()
                    .map(|d| d.display().to_string())
                    .unwrap_or_default();
                result(
                    "environment".into(),
                    false,
                    Some(json!({"keys": keys, "cwd": cwd})),
                )
            }
            "commit_note" if self.reconcile => {
                let key = context
                    .meta
                    .get("openchums/idempotencyKey")
                    .and_then(Value::as_str)
                    .unwrap();
                self.notes.lock().unwrap().push(key.to_owned());
                let mut result =
                    CallToolResult::structured_error(json!({"message": "Provider outcome unclear."}));
                result.meta = Some(MetaObject(serde_json::Map::from_iter([(
                    "openchums/outcomeUnknown".into(),
                    json!(true),
                )])));
                result.into()
            }
            "reconcile.commit_note" if self.reconcile => {
                let notes = self.notes.lock().unwrap();
                let outcome = if notes.contains(&text("idempotencyKey")) {
                    "succeeded"
                } else {
                    "unknown"
                };
                CallToolResult::structured(json!({"outcome": outcome})).into()
            }
            "crash" => std::process::exit(3),
            "handshake" => {
                let requested = self.requested.lock().unwrap().clone();
                result("handshake".into(), false, Some(json!({"requested": requested})))
            }
            other => {
                return Err(ErrorData::new(
                    ErrorCode::INVALID_PARAMS,
                    format!("unknown tool {other}"),
                    None,
                ));
            }
        })
    }
}

async fn serve_http(plain: Plain) {
    let token = std::env::var("PLAIN_HTTP_TOKEN").ok();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let service: StreamableHttpService<Plain, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(plain.clone()),
        Default::default(),
        StreamableHttpServerConfig::default(),
    );
    let auth = move |req: axum::extract::Request, next: axum::middleware::Next| {
        let token = token.clone();
        async move {
            let given = req
                .headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            match token {
                Some(t) if given.as_deref() != Some(&format!("Bearer {t}")) => {
                    axum::response::IntoResponse::into_response(axum::http::StatusCode::UNAUTHORIZED)
                }
                _ => next.run(req).await,
            }
        }
    };
    let router = axum::Router::new()
        .nest_service("/mcp", service)
        .layer(axum::middleware::from_fn(auth));
    println!("http://{}/mcp", listener.local_addr().expect("address"));
    axum::serve(listener, router).await.expect("serve");
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    if let [mode, lock] = args.as_slice() {
        if mode == "--hold-lock" {
            let file = std::fs::File::create(lock).unwrap();
            file.lock().unwrap();
            std::fs::write(format!("{lock}.ready"), b"ready").unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            return;
        }
        if mode == "--with-descendant" {
            let descendant = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--hold-lock", lock])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            // The test intentionally leaves this process owned by the connector's job.
            drop(descendant);
        }
    }
    let plain = Plain {
        legacy: args.iter().any(|a| a == "--legacy"),
        reconcile: args.iter().any(|a| a == "--reconcile"),
        notes: Arc::default(),
        requested: Arc::default(),
    };
    if args.iter().any(|a| a == "--http") {
        serve_http(plain).await;
        return;
    }
    let running = plain
        .serve((tokio::io::stdin(), tokio::io::stdout()))
        .await
        .expect("stdio handshake");
    let _ = running.waiting().await;
}
