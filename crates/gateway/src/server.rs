use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use openchums_core::*;
use openchums_protocol::*;
use rand::RngCore;
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, ListToolsResult, PaginatedRequestParams, ServerCapabilities,
        ServerConfig, Tool,
    },
    service::RequestContext,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use sha2::{Digest, Sha256 as Hash};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use subtle::ConstantTimeEq;
use tower::ServiceExt;

#[derive(Clone, Debug, PartialEq)]
pub struct GatewaySession {
    pub session_id: SessionId,
    pub chum_id: ChumId,
    pub kind: openchums_protocol::SessionKind,
    pub task_id: Option<TaskId>,
}
#[derive(Clone, Debug)]
pub struct GatewayCall {
    pub session: GatewaySession,
    pub tool: ToolDescriptor,
    pub arguments: serde_json::Value,
    pub capability_version: u64,
}
pub type Permitted = Arc<dyn Fn(&GatewaySession) -> Vec<ToolDescriptor> + Send + Sync>;
pub type Dispatcher =
    Arc<dyn Fn(GatewayCall) -> BoxFuture<'static, PortResult<ToolCallResult>> + Send + Sync>;
pub struct GatewayOptions {
    pub permitted: Permitted,
    pub dispatch: Dispatcher,
    pub host: String,
    pub port: u16,
}
impl GatewayOptions {
    pub fn new(permitted: Permitted, dispatch: Dispatcher) -> Self {
        Self {
            permitted,
            dispatch,
            host: "127.0.0.1".into(),
            port: 0,
        }
    }
}
#[derive(Clone)]
struct Entry {
    session: GatewaySession,
    digest: [u8; 32],
    surface: ToolSurface,
}
struct Shared {
    permitted: Permitted,
    dispatch: Dispatcher,
    sessions: Mutex<BTreeMap<SessionId, Arc<Mutex<Entry>>>>,
    dummy: [u8; 32],
    port: u16,
}
pub struct Gateway {
    state: Arc<Shared>,
    url: String,
    server: tokio::task::JoinHandle<()>,
}
#[derive(Clone, Debug)]
pub struct OpenedGatewaySession {
    pub url: String,
    pub token: String,
    pub surface: ToolSurface,
}
fn error(s: impl Into<String>) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::Internal, openchums_util::redact(&s.into())).unwrap()
}
fn digest(s: &str) -> [u8; 32] {
    Hash::digest(s.as_bytes()).into()
}
impl Gateway {
    pub async fn start(opts: GatewayOptions) -> PortResult<Self> {
        if !matches!(opts.host.as_str(), "127.0.0.1" | "::1" | "localhost") {
            return Err(error("the gateway binds loopback only"));
        }
        let listener = tokio::net::TcpListener::bind((opts.host.as_str(), opts.port))
            .await
            .map_err(|_| error("gateway listener failed"))?;
        let addr = listener
            .local_addr()
            .map_err(|_| error("gateway address unavailable"))?;
        let mut dummy = [0; 32];
        rand::rng().fill_bytes(&mut dummy);
        let state = Arc::new(Shared {
            permitted: opts.permitted,
            dispatch: opts.dispatch,
            sessions: Mutex::new(BTreeMap::new()),
            dummy,
            port: addr.port(),
        });
        let router = Router::new().fallback(handle).with_state(state.clone());
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self {
            state,
            url: format!("http://{addr}"),
            server,
        })
    }
    pub fn url(&self) -> &str {
        &self.url
    }
    pub fn open_session(&self, session: GatewaySession) -> PortResult<OpenedGatewaySession> {
        let mut sessions = self.state.sessions.lock().unwrap();
        if sessions.contains_key(&session.session_id) {
            return Err(error("gateway session already open"));
        }
        let mut bytes = [0; 32];
        rand::rng().fill_bytes(&mut bytes);
        let token = URL_SAFE_NO_PAD.encode(bytes);
        openchums_util::register_secret(&token);
        let surface = pin_surface(&(self.state.permitted)(&session), 1).map_err(error)?;
        let url = format!("{}/mcp/{}", self.url, session.session_id);
        sessions.insert(
            session.session_id.clone(),
            Arc::new(Mutex::new(Entry {
                session,
                digest: digest(&token),
                surface: surface.clone(),
            })),
        );
        Ok(OpenedGatewaySession { url, token, surface })
    }
    pub fn close_session(&self, id: &SessionId) {
        self.state.sessions.lock().unwrap().remove(id);
    }
    pub fn surface(&self, id: &SessionId) -> Option<ToolSurface> {
        self.state
            .sessions
            .lock()
            .unwrap()
            .get(id)
            .map(|x| x.lock().unwrap().surface.clone())
    }
    pub fn refresh_capabilities(&self, id: &SessionId) -> PortResult<ToolSurface> {
        let entry = self
            .state
            .sessions
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| error("gateway session not open"))?;
        let mut e = entry.lock().unwrap();
        e.surface = next_surface(&e.surface, &(self.state.permitted)(&e.session));
        Ok(e.surface.clone())
    }
    pub async fn stop(&self) {
        self.state.sessions.lock().unwrap().clear();
        self.server.abort();
    }
}
impl Drop for Gateway {
    fn drop(&mut self) {
        self.state.sessions.lock().unwrap().clear();
        self.server.abort();
    }
}
fn plain(status: StatusCode, text: &'static str) -> Response {
    (status, [("content-type", "text/plain; charset=utf-8")], text).into_response()
}
async fn handle(State(state): State<Arc<Shared>>, req: Request) -> Response {
    let path = req.uri().path();
    let id = path.strip_prefix("/mcp/").filter(|x| {
        !x.is_empty()
            && x.len() <= 128
            && x.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    });
    let Some(id) = id else {
        return plain(StatusCode::NOT_FOUND, "not found");
    };
    let entry = SessionId::new(id)
        .ok()
        .and_then(|id| state.sessions.lock().unwrap().get(&id).cloned());
    let auth = req
        .headers()
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| {
            let mut parts = h.split_whitespace();
            let a = parts.next()?;
            let b = parts.next()?;
            if a == "Bearer" && parts.next().is_none() {
                Some(b)
            } else {
                None
            }
        });
    let presented = digest(auth.unwrap_or(""));
    let expected = entry
        .as_ref()
        .map(|e| e.lock().unwrap().digest)
        .unwrap_or(state.dummy);
    if !bool::from(presented.ct_eq(&expected)) || entry.is_none() || auth.is_none() {
        let mut r = plain(StatusCode::UNAUTHORIZED, "unauthorized");
        r.headers_mut().insert(
            "www-authenticate",
            axum::http::HeaderValue::from_static("Bearer realm=\"openchums-gateway\""),
        );
        return r;
    }
    if req.method() != Method::POST {
        let mut r = plain(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
        r.headers_mut()
            .insert("allow", axum::http::HeaderValue::from_static("POST"));
        return r;
    }
    let hosts = [
        format!("127.0.0.1:{}", state.port),
        format!("localhost:{}", state.port),
        format!("[::1]:{}", state.port),
    ];
    if !req
        .headers()
        .get("host")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| hosts.iter().any(|h| h == s))
    {
        return plain(StatusCode::FORBIDDEN, "forbidden");
    }
    let handler = McpSession {
        state: state.clone(),
        entry: entry.unwrap(),
    };
    let service: StreamableHttpService<McpSession, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(handler.clone()),
        Default::default(),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .with_sse_keep_alive(None),
    );
    match service.oneshot(req).await {
        Ok(r) => r.map(Body::new),
        Err(_) => plain(StatusCode::INTERNAL_SERVER_ERROR, "gateway error"),
    }
}
#[derive(Clone)]
struct McpSession {
    state: Arc<Shared>,
    entry: Arc<Mutex<Entry>>,
}
impl McpSession {
    fn visible(&self) -> (GatewaySession, ToolSurface, Vec<ToolDescriptor>) {
        let e = self.entry.lock().unwrap().clone();
        let live = self
            .state
            .sessions
            .lock()
            .unwrap()
            .get(&e.session.session_id)
            .is_some_and(|v| Arc::ptr_eq(v, &self.entry));
        let tools = if live {
            visible_tools(&e.surface, &(self.state.permitted)(&e.session))
        } else {
            vec![]
        };
        (e.session, e.surface, tools)
    }
}
impl ServerHandler for McpSession {
    fn get_info(&self) -> ServerConfig {
        let mut c = ServerCapabilities::builder().enable_tools().build();
        if let Some(t) = c.tools.as_mut() {
            t.list_changed = Some(false);
        }
        ServerConfig::new(c)
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let (_, _, tools) = self.visible();
        let tools = tools
            .iter()
            .map(|t| {
                serde_json::from_value::<Tool>(listed_schema(t))
                    .map_err(|_| ErrorData::internal_error("invalid tool schema", None))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ListToolsResult {
            tools,
            ..Default::default()
        })
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let (session, surface, tools) = self.visible();
        let Some(tool) = tools.into_iter().find(|t| t.name.as_str() == request.name) else {
            return Ok(rmcp::model::CallToolResult::error(vec![rmcp::model::ContentBlock::text(format!("The tool {} is not available in this session. It may have been revoked; do not retry it.",request.name))]).into());
        };
        let result = (self.state.dispatch)(GatewayCall {
            session,
            tool,
            arguments: serde_json::Value::Object(request.arguments.unwrap_or_default()),
            capability_version: surface.version,
        })
        .await
        .map_err(|e| ErrorData::internal_error(openchums_util::redact(e.message()), None))?;
        let value = serde_json::to_value(result)
            .map_err(|_| ErrorData::internal_error("invalid tool result", None))?;
        let result: rmcp::model::CallToolResult = serde_json::from_value(value)
            .map_err(|_| ErrorData::internal_error("invalid tool result", None))?;
        Ok(result.into())
    }
}
