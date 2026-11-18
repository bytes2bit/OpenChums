//! Extracted from codex-api/src/endpoint/responses.rs, codex-api/src/common.rs (`ResponsesApiRequest`),
//! codex-client/src/sse.rs and codex-api/src/sse/responses_error.rs at the pin in docs/upstream.
//!
//! OpenChums changes: one fixed subscription endpoint, no service tier field (D-38), no telemetry,
//! compression, websocket transport or provider selection; a bounded SSE decoder replaces
//! `eventsource-stream`; HTTP failures become content-free classes with the provider's reset and
//! retry guidance.
use crate::responses::{InvalidResponse, ResponseEvent, ResponsesStreamEvent};
use http::{HeaderMap, HeaderValue, StatusCode, header::ACCEPT};
use serde::Serialize;
use serde_json::Value;
use std::{collections::VecDeque, time::Duration};

const RESPONSES_URL: &str = "https://chatgpt.com/backend-api/codex/responses";
/// One SSE event larger than this ends the stream; the provider never needs more for one item.
pub const MAX_STREAM_EVENT_BYTES: usize = 8 * 1024 * 1024;
const MAX_ERROR_BODY_BYTES: usize = 64 * 1024;
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(300);

/// The reduced request. There is deliberately no `service_tier` field: the runtime never requests a
/// fast or priority tier (D-38), so the standard tier applies to every request.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResponsesRequest {
    pub model: String,
    pub stream: bool,
    pub input: Vec<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<Value>,
    pub tool_choice: &'static str,
    pub parallel_tool_calls: bool,
    pub reasoning: Reasoning,
    pub store: bool,
    pub include: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_cache_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reasoning {
    pub effort: String,
}

impl ResponsesRequest {
    /// The request shape upstream sends to the subscription endpoint: streamed, not stored, with
    /// encrypted reasoning returned so it can be replayed inside the turn.
    pub fn new(model: String, effort: String, input: Vec<Value>, tools: Vec<Value>) -> Self {
        Self {
            model,
            stream: true,
            input,
            tools,
            tool_choice: "auto",
            parallel_tool_calls: false,
            reasoning: Reasoning { effort },
            store: false,
            include: vec!["reasoning.encrypted_content".into()],
            prompt_cache_key: None,
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum ResponsesError {
    AuthRequired,
    AccessDenied,
    /// The subscription limit is reached. Reset times are Unix seconds from the provider.
    SubscriptionLimited {
        windows: Vec<crate::RateLimitSnapshot>,
        resets_at: Option<u64>,
        retry_after_seconds: Option<u64>,
    },
    /// A short-term rate limit with optional retry guidance.
    RateLimited {
        retry_after_seconds: Option<u64>,
    },
    /// The provider rejected the model or effort; the code is the provider's error code.
    Rejected {
        code: Option<String>,
    },
    Unavailable,
    InvalidStream,
}

pub struct ResponsesClient {
    client: reqwest::Client,
    auth: HeaderMap,
    url: String,
}

fn transport() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(30))
}

impl ResponsesClient {
    pub fn new(access_token: &str, account_id: &str) -> Result<Self, ResponsesError> {
        Ok(Self {
            client: transport()
                .https_only(true)
                .build()
                .map_err(|_| ResponsesError::Unavailable)?,
            auth: crate::models::account_headers(access_token, account_id)
                .map_err(|_| ResponsesError::AuthRequired)?,
            url: RESPONSES_URL.into(),
        })
    }

    /// A client for a synthetic loopback server. Only test builds can construct one.
    #[cfg(any(test, feature = "loopback"))]
    pub fn loopback(
        addr: std::net::SocketAddr,
        access_token: &str,
        account_id: &str,
    ) -> Result<Self, ResponsesError> {
        if !addr.ip().is_loopback() {
            return Err(ResponsesError::Unavailable);
        }
        Ok(Self {
            client: transport().build().map_err(|_| ResponsesError::Unavailable)?,
            auth: crate::models::account_headers(access_token, account_id)
                .map_err(|_| ResponsesError::AuthRequired)?,
            url: format!("http://{addr}/responses"),
        })
    }

    pub async fn stream(
        &self,
        request: &ResponsesRequest,
        session_id: &str,
    ) -> Result<ResponseStream, ResponsesError> {
        let mut headers = self.auth.clone();
        headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
        if let Ok(value) = HeaderValue::from_str(session_id) {
            headers.insert("session-id", value);
        }
        let mut response = self
            .client
            .post(&self.url)
            .headers(headers)
            .json(request)
            .send()
            .await
            .map_err(|_| ResponsesError::Unavailable)?;
        let status = response.status();
        if !status.is_success() {
            return Err(http_failure(status, &mut response).await);
        }
        let server_model = response
            .headers()
            .get("openai-model")
            .or_else(|| response.headers().get("x-openai-model"))
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let rate_limits = crate::parse_all_rate_limits(response.headers())
            .into_iter()
            .filter(crate::rate_limits::has_rate_limit_data)
            .collect();
        Ok(ResponseStream {
            response,
            decoder: SseDecoder::default(),
            pending: VecDeque::new(),
            server_model,
            rate_limits,
            done: false,
        })
    }
}

async fn http_failure(status: StatusCode, response: &mut reqwest::Response) -> ResponsesError {
    let retry_after_seconds = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok());
    let windows: Vec<_> = crate::parse_all_rate_limits(response.headers())
        .into_iter()
        .filter(crate::rate_limits::has_rate_limit_data)
        .collect();
    let mut body = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        if chunk.len() > MAX_ERROR_BODY_BYTES - body.len() {
            break;
        }
        body.extend_from_slice(&chunk);
    }
    let error = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|v| v.get("error").cloned());
    let code = error.as_ref().and_then(|e| {
        e.get("type")
            .or_else(|| e.get("code"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    });
    let resets_at = error
        .as_ref()
        .and_then(|e| e.get("resets_at"))
        .and_then(Value::as_u64);
    match status {
        StatusCode::UNAUTHORIZED => ResponsesError::AuthRequired,
        StatusCode::FORBIDDEN => ResponsesError::AccessDenied,
        StatusCode::TOO_MANY_REQUESTS
            if code.as_deref() == Some("usage_limit_reached") || !windows.is_empty() =>
        {
            ResponsesError::SubscriptionLimited {
                windows,
                resets_at,
                retry_after_seconds,
            }
        }
        StatusCode::TOO_MANY_REQUESTS => ResponsesError::RateLimited { retry_after_seconds },
        StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::UNPROCESSABLE_ENTITY => {
            ResponsesError::Rejected { code }
        }
        _ => ResponsesError::Unavailable,
    }
}

/// The decoded events of one streamed response, read on demand.
pub struct ResponseStream {
    response: reqwest::Response,
    decoder: SseDecoder,
    pending: VecDeque<Vec<u8>>,
    server_model: Option<String>,
    rate_limits: Vec<crate::RateLimitSnapshot>,
    done: bool,
}

impl ResponseStream {
    /// The model the provider reports serving, when it says so (`OpenAI-Model`).
    pub fn server_model(&self) -> Option<&str> {
        self.server_model.as_deref()
    }

    /// The subscription quota windows the response headers reported (OpenChums addition, S-092).
    pub fn rate_limits(&self) -> &[crate::RateLimitSnapshot] {
        &self.rate_limits
    }

    /// The next event OpenChums consumes. `None` means the transport closed; a well-formed
    /// response always ends with a terminal event first.
    pub async fn next(&mut self) -> Option<Result<ResponseEvent, ResponsesError>> {
        loop {
            while let Some(data) = self.pending.pop_front() {
                let parsed = ResponsesStreamEvent::parse(&data).and_then(|event| {
                    if let Some(model) = event.response_model() {
                        self.server_model = Some(model.to_owned());
                    }
                    event.into_event()
                });
                match parsed {
                    Ok(Some(event)) => return Some(Ok(event)),
                    Ok(None) => continue,
                    Err(InvalidResponse) => return self.fail(),
                }
            }
            if self.done {
                return None;
            }
            match tokio::time::timeout(STREAM_IDLE_TIMEOUT, self.response.chunk()).await {
                Ok(Ok(Some(chunk))) => match self.decoder.feed(&chunk) {
                    Ok(events) => self.pending.extend(events),
                    Err(InvalidResponse) => return self.fail(),
                },
                Ok(Ok(None)) => {
                    self.done = true;
                    match self.decoder.finish() {
                        Ok(events) => self.pending.extend(events),
                        Err(InvalidResponse) => return self.fail(),
                    }
                }
                Ok(Err(_)) | Err(_) => {
                    self.done = true;
                    return Some(Err(ResponsesError::Unavailable));
                }
            }
        }
    }

    fn fail(&mut self) -> Option<Result<ResponseEvent, ResponsesError>> {
        self.done = true;
        self.pending.clear();
        Some(Err(ResponsesError::InvalidStream))
    }
}

/// A bounded `text/event-stream` decoder that yields the joined `data` of each event.
#[derive(Default)]
pub struct SseDecoder {
    line: Vec<u8>,
    data: Vec<u8>,
    has_data: bool,
}

impl SseDecoder {
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, InvalidResponse> {
        let mut events = Vec::new();
        for &byte in bytes {
            if byte == b'\n' {
                let mut line = std::mem::take(&mut self.line);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                self.line_done(&line, &mut events);
            } else {
                if self.line.len() + self.data.len() >= MAX_STREAM_EVENT_BYTES {
                    return Err(InvalidResponse);
                }
                self.line.push(byte);
            }
        }
        Ok(events)
    }

    /// End of input: a final event without its blank line still counts.
    pub fn finish(&mut self) -> Result<Vec<Vec<u8>>, InvalidResponse> {
        let mut events = Vec::new();
        if !self.line.is_empty() {
            let line = std::mem::take(&mut self.line);
            self.line_done(&line, &mut events);
        }
        self.line_done(&[], &mut events);
        Ok(events)
    }

    fn line_done(&mut self, line: &[u8], events: &mut Vec<Vec<u8>>) {
        if line.is_empty() {
            if self.has_data {
                events.push(std::mem::take(&mut self.data));
            }
            self.data.clear();
            self.has_data = false;
            return;
        }
        if let Some(rest) = line.strip_prefix(b"data") {
            let value = match rest {
                [] => &[][..],
                [b':', b' ', value @ ..] | [b':', value @ ..] => value,
                _ => return,
            };
            if self.has_data {
                self.data.push(b'\n');
            }
            self.data.extend_from_slice(value);
            self.has_data = true;
        }
        // `event`, `id`, `retry` and comments carry nothing OpenChums uses: the JSON `type` is
        // authoritative, as upstream.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    async fn serve(response: String) -> (std::net::SocketAddr, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            let head = String::from_utf8(request.clone()).unwrap();
            let length: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![0; length];
            socket.read_exact(&mut body).await.unwrap();
            socket.write_all(response.as_bytes()).await.unwrap();
            head + &String::from_utf8(body).unwrap()
        });
        (addr, server)
    }

    fn sse(events: &[Value]) -> String {
        let mut body = String::new();
        for e in events {
            body += &format!("event: {}\ndata: {}\n\n", e["type"].as_str().unwrap(), e);
        }
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nOpenAI-Model: served-model\r\nx-codex-primary-used-percent: 12.5\r\nx-codex-primary-window-minutes: 300\r\nx-codex-primary-reset-at: 1795000000\r\nConnection: close\r\n\r\n{body}"
        )
    }

    fn request() -> ResponsesRequest {
        ResponsesRequest::new(
            "fixture-model".into(),
            "medium".into(),
            vec![json!({"type":"message","role":"user","content":[{"type":"input_text","text":"hi"}]})],
            Vec::new(),
        )
    }

    #[tokio::test]
    async fn sc_27_streams_a_synthetic_response_through_the_extracted_request_path() {
        let (addr, server) = serve(sse(&[
            json!({"type":"response.created","response":{"id":"r1","headers":{"OpenAI-Model":"routed-model"}}}),
            json!({"type":"response.output_text.delta","delta":"Hel"}),
            json!({"type":"response.output_text.delta","delta":"lo"}),
            json!({"type":"response.output_item.done","item":{"type":"function_call","call_id":"c1","name":"chum_status","arguments":"{}"}}),
            json!({"type":"response.completed","response":{"id":"r1","usage":{"input_tokens":5,"output_tokens":2}}}),
        ]))
        .await;
        let client = ResponsesClient::loopback(addr, "synthetic-token", "fixture-account").unwrap();
        let mut stream = client.stream(&request(), "ses_000001").await.unwrap();
        assert_eq!(stream.server_model(), Some("served-model"));
        // Quota windows on a successful response are kept for usage reporting (S-092).
        let limits = stream.rate_limits();
        assert_eq!(limits.len(), 1);
        let primary = limits[0].primary.as_ref().unwrap();
        assert_eq!(primary.used_percent, 12.5);
        assert_eq!(primary.window_minutes, Some(300));
        assert_eq!(primary.resets_at, Some(1_795_000_000));
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event.unwrap());
        }
        // A model named inside the stream supersedes the HTTP header, as upstream.
        assert_eq!(stream.server_model(), Some("routed-model"));
        assert_eq!(events[0], ResponseEvent::TextDelta("Hel".into()));
        assert_eq!(events[1], ResponseEvent::TextDelta("lo".into()));
        assert!(matches!(&events[2], ResponseEvent::FunctionCall { name, .. } if name == "chum_status"));
        assert!(matches!(&events[3], ResponseEvent::Completed(c) if c.id == "r1"));
        let sent = server.await.unwrap();
        assert!(sent.starts_with("POST /responses HTTP/1.1\r\n"));
        assert!(sent.contains("\r\nauthorization: Bearer synthetic-token\r\n"));
        assert!(sent.contains("\r\nchatgpt-account-id: fixture-account\r\n"));
        assert!(sent.contains("\r\naccept: text/event-stream\r\n"));
        assert!(sent.contains("\r\nsession-id: ses_000001\r\n"));
        let body: Value = serde_json::from_str(sent.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["model"], "fixture-model");
        assert_eq!(body["reasoning"], json!({"effort":"medium"}));
        assert_eq!(body["stream"], true);
        assert_eq!(body["store"], false);
    }

    #[test]
    fn inv_18_requests_never_carry_a_service_tier() {
        let body = serde_json::to_value(request()).unwrap();
        let keys: Vec<_> = body.as_object().unwrap().keys().cloned().collect();
        assert!(
            !keys
                .iter()
                .any(|k| k.contains("tier") || k.contains("speed") || k.contains("priority"))
        );
        assert!(
            body.get("prompt_cache_key").is_none(),
            "unverified cache control stays off"
        );
        assert_eq!(RESPONSES_URL, "https://chatgpt.com/backend-api/codex/responses");
    }

    #[tokio::test]
    async fn sc_31_http_failures_keep_reset_and_retry_guidance_without_provider_prose() {
        let limited = r#"{"error":{"type":"usage_limit_reached","resets_at":4321,"message":"secret prose"}}"#;
        for (status, body, expected) in [
            ("401 Unauthorized", "{}", ResponsesError::AuthRequired),
            ("403 Forbidden", "{}", ResponsesError::AccessDenied),
            (
                "429 Too Many Requests",
                limited,
                ResponsesError::SubscriptionLimited {
                    windows: Vec::new(),
                    resets_at: Some(4321),
                    retry_after_seconds: Some(9),
                },
            ),
            (
                "429 Too Many Requests",
                "{}",
                ResponsesError::RateLimited {
                    retry_after_seconds: Some(9),
                },
            ),
            (
                "400 Bad Request",
                r#"{"error":{"code":"unsupported_model"}}"#,
                ResponsesError::Rejected {
                    code: Some("unsupported_model".into()),
                },
            ),
            ("503 Service Unavailable", "{}", ResponsesError::Unavailable),
        ] {
            let (addr, _server) = serve(format!(
                "HTTP/1.1 {status}\r\nRetry-After: 9\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ))
            .await;
            let client = ResponsesClient::loopback(addr, "t", "a").unwrap();
            assert_eq!(client.stream(&request(), "s").await.err(), Some(expected));
        }
    }

    #[tokio::test]
    async fn inv_05_redirects_and_plain_http_never_receive_the_account_headers() {
        let client = ResponsesClient::new("marker", "private-account").unwrap();
        assert!(client.auth.values().all(HeaderValue::is_sensitive));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mut plain = client;
        plain.url = format!("http://{addr}/responses");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), plain.stream(&request(), "s"))
                .await
                .unwrap()
                .err(),
            Some(ResponsesError::Unavailable)
        );
        let (target, receiver) = serve(sse(&[])).await;
        let (addr, _server) = serve(format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{target}/x\r\nContent-Length: 0\r\n\r\n"
        ))
        .await;
        let client = ResponsesClient::loopback(addr, "t", "a").unwrap();
        assert_eq!(
            client.stream(&request(), "s").await.err(),
            Some(ResponsesError::Unavailable)
        );
        assert!(!receiver.is_finished(), "the redirect target was contacted");
        receiver.abort();
        assert!(ResponsesClient::loopback("10.0.0.1:1".parse().unwrap(), "t", "a").is_err());
    }

    #[test]
    fn sse_decoder_joins_lines_ignores_other_fields_and_bounds_events() {
        let mut d = SseDecoder::default();
        let mut out = d
            .feed(b": comment\nevent: x\ndata: {\"a\":\r\ndata:1}\r\n\r\ndata: tail")
            .unwrap();
        assert_eq!(out, vec![b"{\"a\":\n1}".to_vec()]);
        out = d.finish().unwrap();
        assert_eq!(out, vec![b"tail".to_vec()]);
        let mut d = SseDecoder::default();
        assert!(d.feed(&vec![b'x'; MAX_STREAM_EVENT_BYTES + 1]).is_err());
    }

    #[tokio::test]
    async fn malformed_or_oversized_stream_data_ends_the_stream() {
        let (addr, _server) = serve(
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\ndata: {\"type\":\"x\",\"v\":\"\\ud800\"}\n\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"late\"}\n\n".into(),
        )
        .await;
        let client = ResponsesClient::loopback(addr, "t", "a").unwrap();
        let mut stream = client.stream(&request(), "s").await.unwrap();
        assert_eq!(stream.next().await, Some(Err(ResponsesError::InvalidStream)));
        assert_eq!(stream.next().await, None);
    }
}
