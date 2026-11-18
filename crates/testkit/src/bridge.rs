//! The real bridge process for offline tests: built with its test-only `synthetic` feature and
//! pointed at a scripted loopback Responses server (ADR-0039). No account, network or `codex`.
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, OnceLock},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// Builds `openchums-bridge --features synthetic` into its own target folder once per test process
/// and returns the executable. Cargo's own lock serialises concurrent test binaries.
pub fn synthetic_bridge() -> PathBuf {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let harness = root.join("harness");
            let target = harness.join("target/synthetic");
            let status = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
                .args([
                    "build",
                    "--offline",
                    "--locked",
                    "-p",
                    "openchums-bridge",
                    "--features",
                    "synthetic",
                ])
                .arg("--target-dir")
                .arg(&target)
                .current_dir(&harness)
                .env_remove("RUSTFLAGS")
                .status()
                .expect("cargo runs");
            assert!(status.success(), "the synthetic bridge did not build");
            target
                .join("debug")
                .join(format!("openchums-bridge{}", std::env::consts::EXE_SUFFIX))
        })
        .clone()
}

/// The bridge arguments that select a synthetic Responses server.
pub fn synthetic_args(addr: SocketAddr) -> Vec<OsString> {
    vec!["--synthetic-responses".into(), addr.to_string().into()]
}

/// What the synthetic server answers to one request.
pub enum Reply {
    /// A streamed response made of these event objects.
    Events(Vec<Value>),
    /// An HTTP failure with this status line and JSON body.
    Http(&'static str, Value),
    /// Streams these events, then never completes.
    Stall(Vec<Value>),
}

pub type Responder = Arc<dyn Fn(&Value) -> Reply + Send + Sync>;

/// A scripted loopback Responses endpoint that records every request body.
pub struct SyntheticResponses {
    pub addr: SocketAddr,
    pub requests: Arc<Mutex<Vec<Value>>>,
}

impl SyntheticResponses {
    pub async fn start(responder: Responder) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let responder = responder.clone();
                let seen = seen.clone();
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") {
                        let Ok(byte) = socket.read_u8().await else { return };
                        head.push(byte);
                    }
                    let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
                    let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
                    if let Some(body) = sign_in_answer(&path) {
                        // Sign-in requests answer at once, approved; they are not model requests.
                        let mut rest = vec![0; content_length(&head)];
                        let _ = socket.read_exact(&mut rest).await;
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = socket.write_all(response.as_bytes()).await;
                        return;
                    }
                    if head.starts_with("get /models") {
                        // The catalog is not a model request and is not recorded.
                        let body = catalog().to_string();
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = socket.write_all(response.as_bytes()).await;
                        return;
                    }
                    let length: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "))
                        .and_then(|n| n.trim().parse().ok())
                        .unwrap_or(0);
                    let mut body = vec![0; length];
                    if socket.read_exact(&mut body).await.is_err() {
                        return;
                    }
                    let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let reply = responder(&request);
                    seen.lock().unwrap().push(request);
                    let (status, body, stall) = match reply {
                        Reply::Events(events) => ("200 OK", sse(&events), false),
                        Reply::Stall(events) => ("200 OK", sse(&events), true),
                        Reply::Http(status, body) => {
                            let body = body.to_string();
                            let response = format!(
                                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = socket.write_all(response.as_bytes()).await;
                            return;
                        }
                    };
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                    if stall {
                        let _ = socket.read_u8().await;
                    }
                });
            }
        });
        Self { addr, requests }
    }

    pub fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }
}

/// The synthetic account's ID token (account `synthetic-account`) and an access token that expires in
/// 2100, so no refresh happens during a test.
pub const SYNTHETIC_ID_TOKEN: &str = "e30.eyJodHRwczovL2FwaS5vcGVuYWkuY29tL2F1dGgiOnsiY2hhdGdwdF9hY2NvdW50X2lkIjoic3ludGhldGljLWFjY291bnQifX0.sig";
pub const SYNTHETIC_ACCESS_TOKEN: &str = "e30.eyJleHAiOjQxMDI0NDQ4MDB9.sig";
pub const SYNTHETIC_REFRESH_TOKEN: &str = "synthetic-refresh-token-0001";
pub const SYNTHETIC_USER_CODE: &str = "SYNT-0001";

fn content_length(head: &str) -> usize {
    head.lines()
        .find_map(|l| l.strip_prefix("content-length: "))
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or(0)
}

/// The synthetic issuer: a device code approved at once, then the synthetic tokens.
fn sign_in_answer(path: &str) -> Option<String> {
    Some(match path {
        "/api/accounts/deviceauth/usercode" => {
            json!({"device_auth_id": "synthetic-device", "user_code": SYNTHETIC_USER_CODE, "interval": "1"})
        }
        "/api/accounts/deviceauth/token" => {
            json!({"authorization_code": "synthetic-code", "code_challenge": "c", "code_verifier": "v"})
        }
        "/oauth/token" => json!({
            "id_token": SYNTHETIC_ID_TOKEN,
            "access_token": SYNTHETIC_ACCESS_TOKEN,
            "refresh_token": SYNTHETIC_REFRESH_TOKEN
        }),
        "/oauth/revoke" => json!({}),
        _ => return None,
    }
    .to_string())
}

/// The synthetic account's catalog: the default model IDs with every effort the provider might
/// advertise, so the runtime's own ceiling is what limits requests.
pub fn catalog() -> Value {
    let efforts = json!([{"effort":"low"},{"effort":"medium"},{"effort":"high"},{"effort":"xhigh"}]);
    let models = ["gpt-luna-6", "gpt-6.1-terra", "gpt-6.2-sol"]
        .map(|slug| json!({"slug": slug, "default_reasoning_level": "medium", "supported_reasoning_levels": efforts}));
    json!({ "models": models })
}

fn sse(events: &[Value]) -> String {
    events.iter().map(|e| format!("data: {e}\n\n")).collect()
}

/// A completed response with these reported counters.
pub fn completed(id: &str, usage: Value) -> Value {
    json!({"type":"response.completed","response":{"id":id,"usage":usage}})
}

/// A model answer streamed as one delta and completed.
pub fn answer(text: &str) -> Vec<Value> {
    vec![
        json!({"type":"response.output_text.delta","delta":text}),
        json!({"type":"response.output_item.done","item":{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}}),
        completed(
            "resp",
            json!({"input_tokens":10,"input_tokens_details":{"cached_tokens":4},"output_tokens":2,"output_tokens_details":{"reasoning_tokens":1}}),
        ),
    ]
}

/// A response that ends with one function call.
pub fn function_call(call_id: &str, name: &str, arguments: Value) -> Vec<Value> {
    vec![
        json!({"type":"response.output_item.done","item":{"type":"function_call","call_id":call_id,"name":name,"arguments":arguments.to_string()}}),
        completed(
            "resp",
            json!({"input_tokens":8,"input_tokens_details":{"cached_tokens":0},"output_tokens":1,"output_tokens_details":{"reasoning_tokens":0}}),
        ),
    ]
}

/// The text of the last user message in a request.
pub fn last_user_text(request: &Value) -> String {
    request["input"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .find(|i| i["role"] == "user")
        .and_then(|i| i["content"][0]["text"].as_str())
        .unwrap_or_default()
        .to_owned()
}
