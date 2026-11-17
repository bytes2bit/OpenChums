//! Event intake for event-source connectors (SPEC §11.2, §6.2, ADR-0019): the loopback emit endpoint and
//! the normalize stage that emitted and polled events share. Accepted events go to the trigger pipeline
//! through the `EventSink` port.
use crate::errors::envelope;
use crate::launch::EmitCredential;
use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use openchums_core::*;
use openchums_protocol::*;
use rand::RngCore;
use serde_json::json;
use sha2::{Digest, Sha256 as Hash};
use std::sync::{Arc, Mutex};
use subtle::ConstantTimeEq;

#[derive(Clone)]
pub struct EventIntakeDeps {
    pub sink: Arc<dyn EventSink>,
    pub ids: Arc<dyn IdGen>,
    pub clock: Arc<dyn Clock>,
}

/// What one emit request or poll did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IntakeSummary {
    /// Events recorded for the first time.
    pub accepted: u64,
    /// Events the runtime already had, by `(source, externalId)`.
    pub duplicates: u64,
}

struct Registration {
    digest: [u8; 32],
    manifest: Arc<ConnectorManifest>,
}

struct Shared {
    d: EventIntakeDeps,
    registrations: Mutex<Vec<Registration>>,
    port: u16,
}

/// The loopback emit endpoint. Each registered connection holds its own bearer token.
pub struct EventIntake {
    shared: Arc<Shared>,
    url: String,
    server: tokio::task::JoinHandle<()>,
}

fn digest(s: &str) -> [u8; 32] {
    Hash::digest(s.as_bytes()).into()
}

fn internal(message: &str) -> ErrorEnvelope {
    envelope(ErrorCode::Internal, message)
}

impl Shared {
    fn registrations(&self) -> std::sync::MutexGuard<'_, Vec<Registration>> {
        self.registrations.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The connection a presented token belongs to. Every registration is compared in constant time.
    fn find(&self, token: &str) -> Option<Arc<ConnectorManifest>> {
        let presented = digest(token);
        let mut found = None;
        for r in self.registrations().iter() {
            if bool::from(r.digest.ct_eq(&presented)) {
                found = Some(r.manifest.clone());
            }
        }
        found
    }

    async fn ingest(
        &self,
        manifest: &ConnectorManifest,
        events: &[ConnectorEvent],
    ) -> PortResult<IntakeSummary> {
        // Normalize every event first: an invalid one rejects the request before anything is recorded.
        let now = self.d.clock.now();
        let mut normalized = Vec::with_capacity(events.len());
        for e in events {
            let id = self
                .d
                .ids
                .next::<EventId>()
                .map_err(|_| internal("An event id could not be generated."))?;
            normalized.push(normalize_connector_event(manifest, e, id, now)?);
        }
        let sink = self.d.sink.clone();
        tokio::task::spawn_blocking(move || {
            let mut summary = IntakeSummary::default();
            for event in &normalized {
                if sink.ingest(event)?.duplicate {
                    summary.duplicates += 1;
                } else {
                    summary.accepted += 1;
                }
            }
            Ok(summary)
        })
        .await
        .map_err(|_| internal("Event ingestion was interrupted."))?
    }
}

impl EventIntake {
    /// Bind the endpoint on a free loopback port. Must be called inside a Tokio runtime.
    pub async fn start(d: EventIntakeDeps) -> PortResult<Arc<Self>> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|_| internal("The event endpoint could not listen."))?;
        let addr = listener
            .local_addr()
            .map_err(|_| internal("The event endpoint has no address."))?;
        let shared = Arc::new(Shared {
            d,
            registrations: Mutex::new(vec![]),
            port: addr.port(),
        });
        let router = Router::new().fallback(handle).with_state(shared.clone());
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Arc::new(Self {
            shared,
            url: format!("http://{addr}/events"),
            server,
        }))
    }

    /// The URL event sources post to.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// A fresh credential for one connection of this connector. It is registered for redaction and valid
    /// until revoked.
    pub fn register(&self, manifest: Arc<ConnectorManifest>) -> EmitCredential {
        let mut bytes = [0; 32];
        rand::rng().fill_bytes(&mut bytes);
        let token = URL_SAFE_NO_PAD.encode(bytes);
        openchums_util::register_secret(&token);
        self.shared.registrations().push(Registration {
            digest: digest(&token),
            manifest,
        });
        EmitCredential {
            url: self.url.clone(),
            token,
        }
    }

    /// Revoke a credential: its connection stopped.
    pub fn revoke(&self, credential: &EmitCredential) {
        let gone = digest(&credential.token);
        self.shared.registrations().retain(|r| r.digest != gone);
    }

    /// Normalize and ingest events from a connector, as the emit endpoint and polling do.
    pub async fn ingest(
        &self,
        manifest: &ConnectorManifest,
        events: &[ConnectorEvent],
    ) -> PortResult<IntakeSummary> {
        self.shared.ingest(manifest, events).await
    }

    pub fn stop(&self) {
        self.shared.registrations().clear();
        self.server.abort();
    }
}

impl Drop for EventIntake {
    fn drop(&mut self) {
        self.stop();
    }
}

fn plain(status: StatusCode, text: &'static str) -> Response {
    (status, [("content-type", "text/plain; charset=utf-8")], text).into_response()
}

fn rejected(message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        [("content-type", "application/json")],
        json!({"error": message}).to_string(),
    )
        .into_response()
}

async fn handle(State(shared): State<Arc<Shared>>, req: Request) -> Response {
    if req.uri().path() != "/events" {
        return plain(StatusCode::NOT_FOUND, "not found");
    }
    let token = req
        .headers()
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| {
            let mut parts = h.split_whitespace();
            match (parts.next(), parts.next(), parts.next()) {
                (Some("Bearer"), Some(t), None) => Some(t.to_owned()),
                _ => None,
            }
        });
    let Some(manifest) = token.as_deref().and_then(|t| shared.find(t)) else {
        let mut r = plain(StatusCode::UNAUTHORIZED, "unauthorized");
        r.headers_mut().insert(
            "www-authenticate",
            HeaderValue::from_static("Bearer realm=\"openchums-events\""),
        );
        return r;
    };
    if req.method() != Method::POST {
        let mut r = plain(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
        r.headers_mut().insert("allow", HeaderValue::from_static("POST"));
        return r;
    }
    let hosts = [
        format!("127.0.0.1:{}", shared.port),
        format!("localhost:{}", shared.port),
    ];
    if !req
        .headers()
        .get("host")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| hosts.iter().any(|h| h == s))
    {
        return plain(StatusCode::FORBIDDEN, "forbidden");
    }
    let Ok(body) = axum::body::to_bytes(req.into_body(), MAX_EMIT_BODY_BYTES).await else {
        return plain(StatusCode::PAYLOAD_TOO_LARGE, "request body too large");
    };
    let batch: ConnectorEventBatch = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(_) => {
            return rejected(
                "The body is not a valid event batch: {\"events\": [{\"type\", \"externalId\", \"payload\"?}], 1 to 100 events.",
            );
        }
    };
    match shared.ingest(&manifest, &batch.events).await {
        Ok(s) => (
            StatusCode::OK,
            [("content-type", "application/json")],
            json!({"accepted": s.accepted, "duplicates": s.duplicates}).to_string(),
        )
            .into_response(),
        Err(e) if e.code() == ErrorCode::InvalidArgument => rejected(e.message()),
        Err(_) => {
            let r: Response<Body> = plain(
                StatusCode::SERVICE_UNAVAILABLE,
                "events could not be recorded; retry later",
            );
            r
        }
    }
}
