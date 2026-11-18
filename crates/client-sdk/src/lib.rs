#![forbid(unsafe_code)]
//! A typed Rust client for the OpenChums Client API (SPEC §12, ADR-0027). Every method is the protocol's
//! [`ClientMethod`] marker, so names, parameters and results come from the one table in
//! `openchums-protocol` that also generates the published schema: `client.call::<ChumCreate>(params)`.
//! Stream notifications arrive as [`ChumEvent`]s through [`Client::next_event`]. The SDK depends on the
//! protocol crate only, never on the runtime.
use futures_util::{SinkExt, StreamExt, stream::SplitSink};
use openchums_protocol::*;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::TcpStream,
    sync::{mpsc, oneshot},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest, http::HeaderValue},
};

pub use openchums_protocol;

type Sink = SplitSink<WebSocketStream<MaybeTlsStream<TcpStream>>, Message>;

/// Why a call failed.
#[derive(Debug, Clone, thiserror::Error)]
pub enum ClientError {
    /// The runtime could not be reached, or refused the connection (a wrong or revoked token).
    #[error("could not connect to the runtime: {0}")]
    Connect(String),
    /// The connection closed before the answer arrived.
    #[error("the connection to the runtime closed")]
    Closed,
    /// No answer within the client's timeout.
    #[error("the runtime did not answer {0} in time")]
    Timeout(String),
    /// The runtime refused or failed the call. `envelope` carries its plain-language reason, when it gave one.
    #[error("{message}")]
    Rpc {
        code: i64,
        message: String,
        envelope: Option<ErrorEnvelope>,
    },
    /// A message did not match the protocol.
    #[error("the runtime sent something unexpected: {0}")]
    Protocol(String),
}

impl ClientError {
    /// The runtime's error code (`not_found`, `failed_precondition`, …) for an application error.
    pub fn code(&self) -> Option<ErrorCode> {
        match self {
            Self::Rpc {
                envelope: Some(e), ..
            } => Some(e.code()),
            _ => None,
        }
    }
}

struct Shared {
    pending: Mutex<HashMap<i64, oneshot::Sender<RpcResponse>>>,
    closed: std::sync::atomic::AtomicBool,
}

/// A connection to one runtime as one paired client.
pub struct Client {
    sink: tokio::sync::Mutex<Sink>,
    shared: Arc<Shared>,
    next: AtomicI64,
    events: tokio::sync::Mutex<mpsc::UnboundedReceiver<ChumEvent>>,
    timeout: Duration,
    reader: tokio::task::JoinHandle<()>,
}

impl Client {
    /// Connect to the Client API at `url` (`ws://…/rpc`) with a paired client's token.
    pub async fn connect(url: &str, token: &str) -> Result<Self, ClientError> {
        let mut request = url
            .into_client_request()
            .map_err(|e| ClientError::Connect(e.to_string()))?;
        request.headers_mut().insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| ClientError::Connect("the token is not a valid header value".into()))?,
        );
        let (ws, _) = connect_async(request)
            .await
            .map_err(|e| ClientError::Connect(e.to_string()))?;
        let (sink, mut stream) = ws.split();
        let shared = Arc::new(Shared {
            pending: Mutex::new(HashMap::new()),
            closed: false.into(),
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let s = shared.clone();
        let reader = tokio::spawn(async move {
            while let Some(Ok(frame)) = stream.next().await {
                let Message::Text(text) = frame else { continue };
                let Ok(v) = serde_json::from_str::<Value>(text.as_str()) else {
                    continue;
                };
                if v.get("method").and_then(Value::as_str) == Some(EVENT_NOTIFICATION) {
                    if let Some(e) = v
                        .get("params")
                        .and_then(|p| serde_json::from_value::<ChumEvent>(p.clone()).ok())
                    {
                        let _ = tx.send(e);
                    }
                } else if let Ok(r) = serde_json::from_value::<RpcResponse>(v)
                    && let Some(RpcId::Number(id)) = r.id
                    && let Some(waiter) = s.pending.lock().expect("pending").remove(&id)
                {
                    let _ = waiter.send(r);
                }
            }
            s.closed.store(true, Ordering::SeqCst);
            s.pending.lock().expect("pending").clear();
        });
        Ok(Self {
            sink: tokio::sync::Mutex::new(sink),
            shared,
            next: AtomicI64::new(1),
            events: tokio::sync::Mutex::new(rx),
            timeout: Duration::from_secs(60),
            reader,
        })
    }

    /// How long a call waits for its answer (60 s by default).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Call method `M` with typed parameters and get its typed result.
    pub async fn call<M: ClientMethod>(&self, params: M::Params) -> Result<M::Result, ClientError> {
        let params = serde_json::to_value(params).map_err(|e| ClientError::Protocol(e.to_string()))?;
        let result = self.call_value(M::NAME, params).await?;
        serde_json::from_value(result).map_err(|e| ClientError::Protocol(format!("{}: {e}", M::NAME)))
    }

    /// Call a method by name with JSON parameters (for tools that read the method table at run time).
    pub async fn call_value(&self, method: &str, params: Value) -> Result<Value, ClientError> {
        if self.shared.closed.load(Ordering::SeqCst) {
            return Err(ClientError::Closed);
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.shared.pending.lock().expect("pending").insert(id, tx);
        let request = RpcRequest {
            jsonrpc: JSONRPC_VERSION.into(),
            id: Some(RpcId::Number(id)),
            method: method.into(),
            params: Some(params),
        };
        let text = serde_json::to_string(&request).map_err(|e| ClientError::Protocol(e.to_string()))?;
        if self
            .sink
            .lock()
            .await
            .send(Message::Text(text.into()))
            .await
            .is_err()
        {
            self.shared.pending.lock().expect("pending").remove(&id);
            return Err(ClientError::Closed);
        }
        let response = match tokio::time::timeout(self.timeout, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => return Err(ClientError::Closed),
            Err(_) => {
                self.shared.pending.lock().expect("pending").remove(&id);
                return Err(ClientError::Timeout(method.into()));
            }
        };
        match (response.result, response.error) {
            (Some(v), None) => Ok(v),
            (None, Some(e)) => Err(ClientError::Rpc {
                code: e.code,
                message: e
                    .data
                    .as_ref()
                    .map_or(e.message.clone(), |d| d.message().to_owned()),
                envelope: e.data,
            }),
            _ => Err(ClientError::Protocol(format!("{method}: a malformed response"))),
        }
    }

    /// Stream a Chum's events after `after_seq`; they arrive through [`Client::next_event`].
    pub async fn subscribe(&self, chum: &ChumId, after_seq: u64) -> Result<Subscribed, ClientError> {
        self.call::<EventsSubscribe>(SubscribeParams {
            chum_id: chum.clone(),
            after_seq: NonNegInt::new(after_seq).map_err(|e| ClientError::Protocol(e.to_string()))?,
        })
        .await
    }

    /// The next stream event, waiting up to `wait`; `None` on timeout or when the connection closed.
    pub async fn next_event(&self, wait: Duration) -> Option<ChumEvent> {
        let mut rx = self.events.lock().await;
        tokio::time::timeout(wait, rx.recv()).await.ok().flatten()
    }

    /// Events until one of `kind` arrives (within `wait` overall); the others are dropped.
    pub async fn event_of(&self, kind: &str, wait: Duration) -> Option<ChumEvent> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            let e = self.next_event(left).await?;
            if e.kind.as_str() == kind {
                return Some(e);
            }
        }
    }

    /// Whether the connection has closed (the runtime stopped, or this client was revoked).
    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst)
    }

    /// Close the connection.
    pub async fn close(self) {
        let _ = self.sink.lock().await.close().await;
        self.reader.abort();
    }
}
