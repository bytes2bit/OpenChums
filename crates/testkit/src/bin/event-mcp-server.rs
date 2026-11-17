#![forbid(unsafe_code)]

//! A test event-source connector (SPEC §11.2, ADR-0019): an ordinary stdio MCP server built with the
//! official Rust SDK that also uses the OpenChums event interface beside MCP.
//!
//! Configuration arrives as environment variables, as for any connector:
//! - `EMIT_BODY`: an emit request body posted on start to `OPENCHUMS_EVENTS_URL` with the bearer token in
//!   `OPENCHUMS_EVENTS_TOKEN`, `EMIT_TIMES` times (default 1). Each response is appended to
//!   `$HOME/emit.log` as `<status> <body>`.
//! - `POLL_EVENTS`: a JSON array of events the `poll` tool returns on every call, with cursor `c<n>`.
//!   Each call appends the cursor it received (or `-`) to `$HOME/polls.log`.
//! - `EMIT_TOKEN_FILE`: when set, the emit token is also written to `$HOME/<name>`, so a test can reuse a
//!   revoked token.
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ErrorCode, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Default)]
struct Events {
    polls: Arc<Mutex<u64>>,
}

fn home_file(name: &str) -> PathBuf {
    PathBuf::from(std::env::var("HOME").expect("HOME")).join(name)
}

fn append(name: &str, line: &str) {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(home_file(name))
        .expect("log file");
    writeln!(f, "{line}").expect("log line");
}

impl ServerHandler for Events {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tool: Tool = serde_json::from_value(json!({
            "name": "poll",
            "description": "Return new events.",
            "inputSchema": {"type": "object", "properties": {"cursor": {"type": "string"}}}
        }))
        .expect("tool");
        Ok(ListToolsResult {
            tools: vec![tool],
            ..Default::default()
        })
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if request.name != "poll" {
            return Err(ErrorData::new(ErrorCode::INVALID_PARAMS, "unknown tool", None));
        }
        let cursor = request
            .arguments
            .as_ref()
            .and_then(|a| a.get("cursor"))
            .and_then(Value::as_str)
            .unwrap_or("-")
            .to_owned();
        append("polls.log", &cursor);
        let n = {
            let mut polls = self.polls.lock().unwrap();
            *polls += 1;
            *polls
        };
        let events: Value = std::env::var("POLL_EVENTS")
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!([]));
        let body = json!({"events": events, "cursor": format!("c{n}")});
        let result: CallToolResult = serde_json::from_value(json!({
            "content": [{"type": "text", "text": body.to_string()}],
            "structuredContent": body,
            "isError": false
        }))
        .expect("result");
        Ok(result.into())
    }
}

/// One HTTP/1.1 request over a fresh loopback connection.
async fn post(url: &str, token: &str, body: &str) -> std::io::Result<String> {
    let rest = url.strip_prefix("http://").expect("http URL");
    let (authority, path) = rest.split_once('/').expect("URL path");
    let mut stream = tokio::net::TcpStream::connect(authority).await?;
    let request = format!(
        "POST /{path} HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {token}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await?;
    let mut response = vec![];
    stream.read_to_end(&mut response).await?;
    let text = String::from_utf8_lossy(&response);
    let status = text.split_whitespace().nth(1).unwrap_or("0").to_owned();
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or_default();
    Ok(format!("{status} {}", body.trim()))
}

async fn emit_on_start() {
    let (Ok(url), Ok(token)) = (
        std::env::var("OPENCHUMS_EVENTS_URL"),
        std::env::var("OPENCHUMS_EVENTS_TOKEN"),
    ) else {
        append("emit.log", "no endpoint");
        return;
    };
    if let Ok(name) = std::env::var("EMIT_TOKEN_FILE") {
        std::fs::write(home_file(&name), &token).expect("token file");
    }
    let Ok(body) = std::env::var("EMIT_BODY") else {
        return;
    };
    let times: u32 = std::env::var("EMIT_TIMES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    for _ in 0..times {
        let line = post(&url, &token, &body)
            .await
            .unwrap_or_else(|e| format!("error {e}"));
        append("emit.log", &line);
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    tokio::spawn(emit_on_start());
    let running = Events::default()
        .serve((tokio::io::stdin(), tokio::io::stdout()))
        .await
        .expect("stdio handshake");
    let _ = running.waiting().await;
}
