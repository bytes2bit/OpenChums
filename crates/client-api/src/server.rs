//! The Client API endpoint (§12.1, ADR-0027): JSON-RPC 2.0 over one WebSocket at `/rpc`, authenticated with a
//! paired client's bearer token on the upgrade request, with per-Chum event subscriptions.
use crate::{Caller, ChangeFeed, ClientRegistry, MethodError, MethodTable, decode_params};
use axum::{
    Router,
    extract::{
        State,
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::{SinkExt, StreamExt};
use openchums_core::*;
use openchums_protocol::*;
use serde_json::Value;
use std::{collections::HashMap, net::SocketAddr, sync::Arc};
use tokio::sync::{broadcast, mpsc, watch};

/// Events sent per store read while catching a subscription up.
const CATCH_UP_BATCH: usize = 500;

#[derive(Clone)]
pub struct ClientApiDeps {
    pub registry: Arc<ClientRegistry>,
    pub feed: Arc<ChangeFeed>,
    pub chums: Arc<dyn ChumRepository>,
}

pub struct ClientApiOptions {
    /// Loopback by default; a private-network address only when the user configures one (§12.1).
    pub listen: SocketAddr,
    /// Extra `Host` names accepted, for the user's own TLS proxy or private network name.
    pub allowed_hosts: Vec<String>,
    pub deps: ClientApiDeps,
    /// Methods beyond the built-in `client.*` and `events.*`.
    pub methods: MethodTable,
}

struct Shared {
    deps: ClientApiDeps,
    methods: MethodTable,
    hosts: Vec<String>,
    shutdown: watch::Receiver<bool>,
}

pub struct ClientApi {
    url: String,
    methods: Vec<&'static str>,
    addr: SocketAddr,
    stop: watch::Sender<bool>,
    server: tokio::task::JoinHandle<()>,
}

fn unavailable(message: &str) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::Unavailable, message).expect("non-empty message")
}

/// The built-in methods: pairing and revoking clients.
fn builtin(registry: Arc<ClientRegistry>) -> MethodTable {
    let mut t = MethodTable::new();
    let r = registry.clone();
    t.add::<ClientPair, _, _>(move |caller, p| {
        let r = r.clone();
        async move {
            let (record, token) = r.pair(p.name.as_str(), &caller.actor())?;
            Ok(Paired {
                client: ClientInfo::from(&record),
                token: Text::new(token).expect("tokens fit"),
            })
        }
    });
    let r = registry.clone();
    t.add::<ClientListMethod, _, _>(move |_, _| {
        let r = r.clone();
        async move {
            Ok(ClientList {
                clients: r.list()?.iter().map(ClientInfo::from).collect(),
            })
        }
    });
    let r = registry;
    t.add::<ClientRevoke, _, _>(move |caller, p| {
        let r = r.clone();
        async move {
            r.revoke(&p.client_id, &caller.actor())?;
            Ok(Done::yes())
        }
    });
    t
}

impl ClientApi {
    pub async fn start(o: ClientApiOptions) -> PortResult<Self> {
        let listener = tokio::net::TcpListener::bind(o.listen)
            .await
            .map_err(|_| unavailable("The Client API could not listen on its address."))?;
        let addr = listener
            .local_addr()
            .map_err(|_| unavailable("The Client API address is unavailable."))?;
        let mut methods = builtin(o.deps.registry.clone());
        methods.merge(o.methods);
        let mut names = methods.names();
        names.extend([EventsSubscribe::NAME, EventsUnsubscribe::NAME]);
        names.sort();
        let mut hosts = vec!["127.0.0.1".to_owned(), "localhost".to_owned(), "[::1]".to_owned()];
        let ip = match addr.ip() {
            std::net::IpAddr::V6(v6) => format!("[{v6}]"),
            v4 => v4.to_string(),
        };
        hosts.push(ip);
        hosts.extend(o.allowed_hosts.into_iter().map(|h| h.to_ascii_lowercase()));
        let (stop, shutdown) = watch::channel(false);
        let shared = Arc::new(Shared {
            deps: o.deps,
            methods,
            hosts,
            shutdown,
        });
        let router = Router::new()
            .route(CLIENT_API_PATH, get(upgrade))
            .fallback(|| async { (StatusCode::NOT_FOUND, "not found") })
            .with_state(shared);
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self {
            url: format!("ws://{addr}{CLIENT_API_PATH}"),
            methods: names,
            addr,
            stop,
            server,
        })
    }

    /// `ws://host:port/rpc`.
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Every method this endpoint serves, in name order.
    pub fn methods(&self) -> &[&'static str] {
        &self.methods
    }

    /// Close every connection and stop listening.
    pub async fn stop(&self) {
        let _ = self.stop.send(true);
        self.server.abort();
    }
}

impl Drop for ClientApi {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        self.server.abort();
    }
}

fn host_allowed(headers: &HeaderMap, hosts: &[String]) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    // Strip the port: `[::1]:4317`, `127.0.0.1:4317`, `name:4317`.
    let name = match host.rsplit_once(':') {
        Some((n, port)) if !n.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) && !n.ends_with(':') => {
            n
        }
        _ => host.as_str(),
    };
    hosts.iter().any(|h| h == name)
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

async fn upgrade(State(shared): State<Arc<Shared>>, headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    // A foreign Host means a rebinding page or a misrouted proxy; refuse before looking at credentials.
    if !host_allowed(&headers, &shared.hosts) {
        return (StatusCode::FORBIDDEN, "host not allowed").into_response();
    }
    let client = match bearer(&headers).map(|t| shared.deps.registry.authenticate(t)) {
        Some(Ok(Some(c))) => c,
        Some(Err(_)) => return (StatusCode::SERVICE_UNAVAILABLE, "unavailable").into_response(),
        _ => {
            return (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, "Bearer")],
                "a paired client token is required",
            )
                .into_response();
        }
    };
    ws.max_message_size(MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| connection(socket, Caller { client_id: client.id }, shared))
}

fn send(out: &mpsc::UnboundedSender<Message>, value: &impl serde::Serialize) {
    if let Ok(text) = serde_json::to_string(value) {
        let _ = out.send(Message::Text(text.into()));
    }
}

fn rpc_error(code: i64, message: impl Into<String>) -> RpcError {
    RpcError {
        code,
        message: message.into(),
        data: None,
    }
}

fn method_error(e: MethodError) -> RpcError {
    match e {
        MethodError::InvalidParams(m) => RpcError {
            code: rpc_code::INVALID_PARAMS,
            data: ErrorEnvelope::new(ErrorCode::InvalidArgument, m.clone()).ok(),
            message: m,
        },
        MethodError::Failed(envelope) => RpcError {
            code: rpc_code::APPLICATION_ERROR,
            message: openchums_util::redact(envelope.message()),
            data: Some(envelope),
        },
    }
}

fn close(out: &mpsc::UnboundedSender<Message>, code: u16, reason: &'static str) {
    let _ = out.send(Message::Close(Some(CloseFrame {
        code,
        reason: reason.into(),
    })));
}

/// The id of a request that failed validation, when it is readable, so the error can be correlated.
fn loose_id(v: &Value) -> Option<RpcId> {
    serde_json::from_value(v.get("id")?.clone()).ok()
}

enum Parsed {
    Request(RpcRequest),
    Invalid(Option<RpcId>, RpcError),
}

fn parse_request(v: Value) -> Parsed {
    let id = loose_id(&v);
    match serde_json::from_value::<RpcRequest>(v) {
        Ok(r) if r.jsonrpc == JSONRPC_VERSION => Parsed::Request(r),
        _ => Parsed::Invalid(
            id,
            rpc_error(rpc_code::INVALID_REQUEST, "Not a JSON-RPC 2.0 request."),
        ),
    }
}

struct Connection {
    caller: Caller,
    shared: Arc<Shared>,
    out: mpsc::UnboundedSender<Message>,
    subscriptions: HashMap<ChumId, tokio::task::JoinHandle<()>>,
}

/// Run one ordinary request to its response; None for notifications.
async fn call(caller: Caller, shared: Arc<Shared>, request: RpcRequest) -> Option<RpcResponse> {
    let id = request.id.clone();
    let params = request.params.unwrap_or(Value::Null);
    let outcome = match shared.methods.get(&request.method) {
        Some(handler) => handler(caller, params).await.map_err(method_error),
        None => Err(rpc_error(
            rpc_code::METHOD_NOT_FOUND,
            format!("There is no method {}.", openchums_util::redact(&request.method)),
        )),
    };
    id.as_ref()?;
    Some(match outcome {
        Ok(result) => RpcResponse::ok(id, result),
        Err(e) => RpcResponse::err(id, e),
    })
}

fn is_stream_method(m: &str) -> bool {
    m == EventsSubscribe::NAME || m == EventsUnsubscribe::NAME
}

impl Connection {
    /// Subscriptions are connection state, so `events.*` run here, in arrival order.
    fn stream_request(&mut self, request: RpcRequest) -> Option<RpcResponse> {
        let id = request.id.clone();
        let params = request.params.unwrap_or(Value::Null);
        let outcome = if request.method == EventsSubscribe::NAME {
            match self.prepare_subscribe(params) {
                Ok((result, start)) => {
                    // Respond first, then start streaming: the response precedes every event.
                    if let Some(id) = id.clone() {
                        send(&self.out, &RpcResponse::ok(Some(id), result));
                    }
                    start(self);
                    return None;
                }
                Err(e) => Err(e),
            }
        } else {
            self.unsubscribe(params)
        };
        id.as_ref()?;
        Some(match outcome {
            Ok(r) => RpcResponse::ok(id, r),
            Err(e) => RpcResponse::err(id, e),
        })
    }

    fn unsubscribe(&mut self, params: Value) -> Result<Value, RpcError> {
        let p: ChumRef = decode_params(EventsUnsubscribe::NAME, params).map_err(method_error)?;
        if let Some(task) = self.subscriptions.remove(&p.chum_id) {
            task.abort();
        }
        Ok(serde_json::to_value(Done::yes()).expect("encodes"))
    }

    #[allow(clippy::type_complexity)]
    fn prepare_subscribe(
        &mut self,
        params: Value,
    ) -> Result<(Value, Box<dyn FnOnce(&mut Connection) + Send>), RpcError> {
        let p: SubscribeParams = decode_params(EventsSubscribe::NAME, params).map_err(method_error)?;
        let fail = |e| method_error(MethodError::Failed(e));
        if self.shared.deps.chums.get(&p.chum_id).map_err(fail)?.is_none() {
            return Err(fail(
                ErrorEnvelope::new(ErrorCode::NotFound, format!("Chum {} does not exist.", p.chum_id))
                    .expect("non-empty message"),
            ));
        }
        let latest = self.shared.deps.feed.latest(&p.chum_id).map_err(fail)?;
        if let Some(old) = self.subscriptions.remove(&p.chum_id) {
            old.abort();
        }
        // The wake-up receiver exists before the first read, so no publication can fall between them.
        let signal = self.shared.deps.feed.signal();
        let result = serde_json::to_value(Subscribed {
            chum_id: p.chum_id.clone(),
            latest_seq: NonNegInt::new(latest).expect("sequence fits"),
        })
        .expect("encodes");
        let chum = p.chum_id;
        let after = p.after_seq.get();
        Ok((
            result,
            Box::new(move |c: &mut Connection| {
                let task = tokio::spawn(stream_events(
                    c.shared.deps.feed.clone(),
                    chum.clone(),
                    after,
                    signal,
                    c.out.clone(),
                ));
                c.subscriptions.insert(chum, task);
            }),
        ))
    }
}

/// Send every event after `after`, then each new one, in sequence order. Always reads the store.
async fn stream_events(
    feed: Arc<ChangeFeed>,
    chum: ChumId,
    mut last: u64,
    mut signal: broadcast::Receiver<ChumId>,
    out: mpsc::UnboundedSender<Message>,
) {
    loop {
        let Ok(events) = feed.since(&chum, last, CATCH_UP_BATCH) else {
            return;
        };
        let full = events.len() == CATCH_UP_BATCH;
        for e in events {
            last = e.seq.get();
            let note = RpcNotification {
                jsonrpc: JSONRPC_VERSION.into(),
                method: EVENT_NOTIFICATION.into(),
                params: serde_json::to_value(&e).expect("events encode"),
            };
            if out
                .send(Message::Text(
                    serde_json::to_string(&note).expect("encodes").into(),
                ))
                .is_err()
            {
                return;
            }
        }
        if full {
            continue;
        }
        loop {
            match signal.recv().await {
                Ok(id) if id != chum => continue,
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => break,
                Err(broadcast::error::RecvError::Closed) => return,
            }
        }
    }
}

async fn connection(socket: WebSocket, caller: Caller, shared: Arc<Shared>) {
    let (mut sink, mut stream) = socket.split();
    let (out, mut queue) = mpsc::unbounded_channel::<Message>();
    let writer = tokio::spawn(async move {
        while let Some(m) = queue.recv().await {
            let last = matches!(m, Message::Close(_));
            if sink.send(m).await.is_err() || last {
                break;
            }
        }
    });
    let mut revoked = shared.deps.registry.revocations();
    let mut shutdown = shared.shutdown.clone();
    let mut c = Connection {
        caller,
        shared: shared.clone(),
        out: out.clone(),
        subscriptions: HashMap::new(),
    };
    loop {
        tokio::select! {
            message = stream.next() => {
                let text = match message {
                    Some(Ok(Message::Text(t))) => t,
                    Some(Ok(Message::Binary(_))) => {
                        close(&out, 1003, "text frames only");
                        break;
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    _ => break,
                };
                // Revocation takes effect at the next request, even if the notice was missed.
                if !shared.deps.registry.is_active(&c.caller.client_id).unwrap_or(false) {
                    close(&out, 1008, "client revoked");
                    break;
                }
                let value: Value = match serde_json::from_str(text.as_str()) {
                    Ok(v) => v,
                    Err(_) => {
                        send(&out, &RpcResponse::err(None, rpc_error(rpc_code::PARSE_ERROR, "Parse error: not valid JSON.")));
                        continue;
                    }
                };
                match value {
                    Value::Array(items) if items.is_empty() => {
                        send(&out, &RpcResponse::err(None, rpc_error(rpc_code::INVALID_REQUEST, "An empty batch is not a request.")));
                    }
                    Value::Array(items) => {
                        // A batch runs in order in its own task and answers with one array.
                        let mut requests = vec![];
                        for item in items {
                            match parse_request(item) {
                                Parsed::Request(r) if is_stream_method(&r.method) => requests.push(Err(RpcResponse::err(
                                    r.id,
                                    rpc_error(rpc_code::INVALID_REQUEST, "events.* cannot be batched."),
                                ))),
                                Parsed::Request(r) => requests.push(Ok(r)),
                                Parsed::Invalid(id, e) => requests.push(Err(RpcResponse::err(id, e))),
                            }
                        }
                        let (caller, shared, out) = (c.caller.clone(), shared.clone(), out.clone());
                        tokio::spawn(async move {
                            let mut responses = vec![];
                            for r in requests {
                                match r {
                                    Ok(r) => responses.extend(call(caller.clone(), shared.clone(), r).await),
                                    Err(e) => responses.push(e),
                                }
                            }
                            if !responses.is_empty() {
                                send(&out, &responses);
                            }
                        });
                    }
                    single => match parse_request(single) {
                        Parsed::Invalid(id, e) => send(&out, &RpcResponse::err(id, e)),
                        Parsed::Request(r) if is_stream_method(&r.method) => {
                            if let Some(response) = c.stream_request(r) {
                                send(&out, &response);
                            }
                        }
                        Parsed::Request(r) => {
                            // Ordinary requests run concurrently; responses carry their ids.
                            let (caller, shared, out) = (c.caller.clone(), shared.clone(), out.clone());
                            tokio::spawn(async move {
                                if let Some(response) = call(caller, shared, r).await {
                                    send(&out, &response);
                                }
                            });
                        }
                    },
                }
            }
            id = revoked.recv() => {
                let check = match id {
                    Ok(id) => id == c.caller.client_id,
                    Err(broadcast::error::RecvError::Lagged(_)) => true,
                    Err(broadcast::error::RecvError::Closed) => false,
                };
                if check && !shared.deps.registry.is_active(&c.caller.client_id).unwrap_or(false) {
                    close(&out, 1008, "client revoked");
                    break;
                }
            }
            _ = shutdown.changed() => {
                close(&out, 1001, "runtime stopping");
                break;
            }
        }
    }
    for (_, task) in c.subscriptions.drain() {
        task.abort();
    }
    drop(c);
    drop(out);
    let _ = writer.await;
}
