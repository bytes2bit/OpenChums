//! A WebSocket JSON-RPC client for daemon tests that holds every exchange to the published Client API
//! schema (`docs/generated/client-api.schema.json`, ADR-0027).
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{collections::VecDeque, sync::OnceLock, time::Duration};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest, http::HeaderValue},
};

pub fn published() -> &'static Value {
    static DOC: OnceLock<Value> = OnceLock::new();
    DOC.get_or_init(|| {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/generated/client-api.schema.json"
        );
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    })
}

fn conforms(schema: &Value, value: &Value, what: &str) {
    if let Err(e) = openchums_testkit::check_schema(schema, value) {
        panic!("{what} does not match the published schema: {e}\n{value:#}");
    }
}

pub struct Rpc {
    ws: WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
    next: i64,
    pub events: VecDeque<Value>,
}

impl Rpc {
    pub async fn connect(url: &str, token: &str) -> Self {
        let mut request = url.into_client_request().unwrap();
        request.headers_mut().insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        let (ws, _) = connect_async(request).await.unwrap();
        Self {
            ws,
            next: 1,
            events: VecDeque::new(),
        }
    }

    /// Call `method`; the params, and the result or error, must match the published schemas.
    pub async fn raw(&mut self, method: &str, params: Value) -> Value {
        let m = &published()["methods"][method];
        assert!(m.is_object(), "{method} is not published");
        let id = self.next;
        self.next += 1;
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        conforms(&published()["schemas"]["RpcRequest"], &request, "the request");
        self.ws
            .send(Message::Text(request.to_string().into()))
            .await
            .unwrap();
        loop {
            let v = self.read(Duration::from_secs(10)).await.expect("a response");
            if v["id"] == json!(id) {
                conforms(&published()["schemas"]["RpcResponse"], &v, "the response");
                if v.get("error").is_some() {
                    if let Some(data) = v["error"].get("data") {
                        conforms(&published()["schemas"]["ErrorEnvelope"], data, "the error data");
                    }
                } else {
                    conforms(&m["result"], &v["result"], &format!("the {method} result"));
                }
                return v;
            }
            self.events.push_back(v);
        }
    }

    /// Call `method` with params that must match its schema, and return its result.
    pub async fn call(&mut self, method: &str, params: Value) -> Value {
        conforms(
            &published()["methods"][method]["params"],
            &params,
            &format!("the {method} params"),
        );
        let v = self.raw(method, params).await;
        assert!(v.get("error").is_none(), "{method} failed: {v}");
        v["result"].clone()
    }

    /// Call `method` and return its error envelope.
    pub async fn fail(&mut self, method: &str, params: Value) -> Value {
        let v = self.raw(method, params).await;
        assert!(v.get("result").is_none(), "{method} succeeded: {v}");
        v["error"].clone()
    }

    async fn read(&mut self, wait: Duration) -> Option<Value> {
        loop {
            match tokio::time::timeout(wait, self.ws.next()).await {
                Ok(Some(Ok(Message::Text(t)))) => return Some(serde_json::from_str(t.as_str()).unwrap()),
                Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
                _ => return None,
            }
        }
    }

    /// The next `event` notification (each checked against `ChumEvent`), waiting up to ten seconds.
    pub async fn event(&mut self) -> Value {
        let v = match self.events.pop_front() {
            Some(v) => v,
            None => self.read(Duration::from_secs(10)).await.expect("an event"),
        };
        assert_eq!(v["method"], "event", "{v}");
        conforms(&published()["schemas"]["ChumEvent"], &v["params"], "the event");
        v["params"].clone()
    }

    /// Events until one of `kind` arrives; returns it.
    pub async fn event_of(&mut self, kind: &str) -> Value {
        loop {
            let e = self.event().await;
            if e["kind"] == kind {
                return e;
            }
        }
    }

    /// Whether any notification arrives within `ms`.
    pub async fn quiet(&mut self, ms: u64) -> bool {
        self.events.is_empty() && self.read(Duration::from_millis(ms)).await.is_none()
    }
}
