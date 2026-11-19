//! Standard MCP client connections (SPEC §11.4, ADR-0018). The official `rmcp` 3.5.1 SDK in `Auto`
//! lifecycle mode: `server/discover` with MCP 2026-07-28, falling back to the `initialize` handshake
//! with 2025-11-25 for older servers. No MCP message is changed.
use crate::errors::envelope;
use crate::launch::LaunchPlan;
use openchums_core::PortResult;
use openchums_protocol::{ErrorCode, ErrorEnvelope, JsonObject};
use rmcp::{
    RoleClient,
    model::{
        CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, Implementation, MetaObject,
        ProtocolVersion, RequestMetaObject, Tool,
    },
    service::{ClientLifecycleMode, ClientServiceExt, RunningService, ServiceError},
    transport::{StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig},
};
use std::{
    collections::VecDeque,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::oneshot,
};

/// The preferred revision, verified current on 2026-11-17 (ADR-0018).
pub const PREFERRED_REVISION: &str = "2026-07-28";
/// The revision offered to servers that only speak the `initialize` handshake.
pub const LEGACY_REVISION: &str = "2025-11-25";
const STDERR_TAIL_LINES: usize = 20;
const STOP_GRACE: Duration = Duration::from_secs(2);

fn lifecycle() -> ClientLifecycleMode {
    ClientLifecycleMode::Auto {
        preferred_versions: vec![ProtocolVersion::V_2026_07_28],
        legacy_version: Some(ProtocolVersion::V_2025_11_25),
    }
}

/// Why a call produced no tool result.
#[derive(Debug)]
pub enum CallFailure {
    /// The server answered with a JSON-RPC error; its message is connector content.
    Rejected(String),
    /// The connection failed or the call timed out; the outcome is unknown.
    Unavailable,
}

/// One live connection to a connector's MCP server.
pub struct Connection {
    service: RunningService<RoleClient, ClientConfig>,
    pub protocol_version: String,
    /// The server's tools, sorted by name.
    pub tools: Vec<Tool>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    exited: Mutex<Option<oneshot::Receiver<()>>>,
    stop: Mutex<Option<oneshot::Sender<()>>>,
    call_timeout: Duration,
}

fn unavailable(what: &str) -> ErrorEnvelope {
    envelope(ErrorCode::Unavailable, format!("The connector {what}."))
}

/// The child process side of a stdio connection: keeps the redacted standard error tail, reports an
/// exit, and on request waits briefly for the process to exit after its input closes, then kills it.
struct ChildWatch {
    stderr: Arc<Mutex<VecDeque<String>>>,
    exited: oneshot::Receiver<()>,
    stop: oneshot::Sender<()>,
}

#[cfg(unix)]
type ConnectorChild = tokio::process::Child;
#[cfg(windows)]
type ConnectorChild = Box<dyn process_wrap::tokio::ChildWrapper>;

#[cfg(unix)]
fn spawn_child(mut cmd: tokio::process::Command) -> std::io::Result<ConnectorChild> {
    cmd.process_group(0).kill_on_drop(true).spawn()
}

#[cfg(windows)]
fn spawn_child(cmd: tokio::process::Command) -> std::io::Result<ConnectorChild> {
    use process_wrap::tokio::{CommandWrap, JobObject, KillOnDrop};
    CommandWrap::from(cmd).wrap(KillOnDrop).wrap(JobObject).spawn()
}

#[cfg(unix)]
async fn wait_for_server(child: &mut ConnectorChild) -> std::io::Result<std::process::ExitStatus> {
    child.wait().await
}

#[cfg(windows)]
async fn wait_for_server(child: &mut ConnectorChild) -> std::io::Result<std::process::ExitStatus> {
    // Watch the server itself. Dropping its job then stops any surviving descendants.
    child.inner_mut().wait().await
}

fn watch_child(mut child: ConnectorChild, err: Option<tokio::process::ChildStderr>) -> ChildWatch {
    let stderr = Arc::new(Mutex::new(VecDeque::new()));
    if let Some(err) = err {
        let tail = stderr.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut t = tail.lock().unwrap_or_else(|p| p.into_inner());
                if t.len() == STDERR_TAIL_LINES {
                    t.pop_front();
                }
                t.push_back(openchums_util::redact(&line));
            }
        });
    }
    let (exit_tx, exited) = oneshot::channel();
    let (stop, stop_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        tokio::select! {
            _ = wait_for_server(&mut child) => {
                let _ = exit_tx.send(());
            }
            _ = stop_rx => {
                if tokio::time::timeout(STOP_GRACE, wait_for_server(&mut child)).await.is_err() {
                    let _ = child.start_kill();
                    let _ = wait_for_server(&mut child).await;
                }
            }
        }
    });
    ChildWatch { stderr, exited, stop }
}

/// Launch or reach the server, negotiate a revision and read its tools. On any failure the child
/// process, if one was started, is stopped.
pub async fn connect(
    plan: &LaunchPlan,
    connect_timeout: Duration,
    call_timeout: Duration,
) -> PortResult<Connection> {
    let config = ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new("openchums-connector-host", env!("CARGO_PKG_VERSION")),
    );
    let (started, watch) = match plan {
        LaunchPlan::Stdio {
            program,
            args,
            cwd,
            env,
        } => {
            let mut cmd = tokio::process::Command::new(program);
            cmd.args(args)
                .current_dir(cwd)
                .env_clear()
                .envs(env.iter().map(|(k, v)| (k, v)))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            #[cfg(windows)]
            if let Some(root) = std::env::var_os("SystemRoot") {
                // Winsock resolves its system providers relative to this directory.
                cmd.env("SystemRoot", root);
            }
            let mut child = spawn_child(cmd).map_err(|_| unavailable("process could not be started"))?;
            #[cfg(unix)]
            let pipes = (child.stdout.take(), child.stdin.take(), child.stderr.take());
            #[cfg(windows)]
            let pipes = (child.stdout().take(), child.stdin().take(), child.stderr().take());
            let (Some(stdout), Some(stdin), stderr) = pipes else {
                return Err(unavailable("process could not be started"));
            };
            let watch = watch_child(child, stderr);
            let started = tokio::time::timeout(
                connect_timeout,
                config.serve_with_lifecycle((stdout, stdin), lifecycle()),
            )
            .await;
            (started, Some(watch))
        }
        LaunchPlan::StreamableHttp { url, bearer } => {
            let mut transport_config = StreamableHttpClientTransportConfig::with_uri(url.as_str());
            if let Some(token) = bearer {
                transport_config = transport_config.auth_header(token.clone());
            }
            let transport =
                StreamableHttpClientTransport::with_client(reqwest::Client::new(), transport_config);
            let started = tokio::time::timeout(
                connect_timeout,
                config.serve_with_lifecycle(transport, lifecycle()),
            )
            .await;
            (started, None)
        }
    };
    let stop_child = |watch: Option<ChildWatch>| {
        if let Some(w) = watch {
            let _ = w.stop.send(());
        }
    };
    let service = match started {
        Ok(Ok(service)) => service,
        Ok(Err(_)) => {
            stop_child(watch);
            return Err(unavailable("did not complete the MCP handshake"));
        }
        Err(_) => {
            stop_child(watch);
            return Err(unavailable("did not answer the MCP handshake in time"));
        }
    };
    let protocol_version = service
        .peer_info()
        .map(|i| i.protocol_version.as_str().to_owned())
        .unwrap_or_default();
    if !ProtocolVersion::KNOWN_VERSIONS
        .iter()
        .any(|v| v.as_str() == protocol_version)
    {
        service.cancellation_token().cancel();
        stop_child(watch);
        return Err(unavailable("negotiated an unsupported MCP revision"));
    }
    let tools = match tokio::time::timeout(call_timeout, service.list_all_tools()).await {
        Ok(Ok(mut tools)) => {
            tools.sort_by(|a, b| a.name.cmp(&b.name));
            tools
        }
        _ => {
            service.cancellation_token().cancel();
            stop_child(watch);
            return Err(unavailable("did not list its tools"));
        }
    };
    let (stderr, exited, stop) = match watch {
        Some(w) => (w.stderr, Some(w.exited), Some(w.stop)),
        None => (Arc::default(), None, None),
    };
    Ok(Connection {
        service,
        protocol_version,
        tools,
        stderr,
        exited: Mutex::new(exited),
        stop: Mutex::new(stop),
        call_timeout,
    })
}

impl Connection {
    /// Send one standard `tools/call`, with optional request `_meta`.
    pub async fn call(
        &self,
        name: &str,
        arguments: JsonObject,
        meta: Option<JsonObject>,
    ) -> Result<CallToolResult, CallFailure> {
        let mut params = CallToolRequestParams::new(name.to_owned()).with_arguments(arguments);
        if let Some(meta) = meta {
            params.meta = Some(RequestMetaObject(MetaObject(meta)));
        }
        match tokio::time::timeout(self.call_timeout, self.service.call_tool(params)).await {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(ServiceError::McpError(e))) => Err(CallFailure::Rejected(e.message.into_owned())),
            _ => Err(CallFailure::Unavailable),
        }
    }

    pub fn is_closed(&self) -> bool {
        self.service.is_closed() || self.service.is_transport_closed()
    }

    /// Resolves when a stdio server's process exits on its own; never resolves for HTTP.
    pub fn exited(&self) -> Option<oneshot::Receiver<()>> {
        self.exited.lock().unwrap_or_else(|p| p.into_inner()).take()
    }

    /// The last lines the server wrote to standard error, redacted.
    pub fn stderr_tail(&self) -> Vec<String> {
        self.stderr
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Close the session (which closes a stdio server's input), then stop the process after a grace
    /// period.
    pub fn shutdown(&self) {
        self.service.cancellation_token().cancel();
        if let Some(stop) = self.stop.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let _ = stop.send(());
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.shutdown();
    }
}
