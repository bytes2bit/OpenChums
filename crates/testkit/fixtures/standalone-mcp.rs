#![forbid(unsafe_code)]

// A self-contained ordinary standard MCP server. Its package has only registry dependencies.
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ListToolsResult, PaginatedRequestParams,
        ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct Notes(AtomicUsize);

fn tool(name: &str, description: &str, properties: Value) -> Tool {
    serde_json::from_value(json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": properties}
    }))
    .unwrap()
}

fn result(text: String, structured: Option<Value>) -> CallToolResult {
    let mut payload = json!({
        "content": [{"type": "text", "text": text}],
        "isError": false
    });
    if let Some(structured) = structured {
        payload["structuredContent"] = structured;
    }
    serde_json::from_value(payload).unwrap()
}

impl ServerHandler for Notes {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult {
            tools: vec![
                tool("echo", "Echo text back.", json!({"text": {"type": "string"}})),
                tool(
                    "add_note",
                    "Remember a note.",
                    json!({"note": {"type": "string"}}),
                ),
                tool("env", "List environment variable names.", json!({})),
                tool("whoami", "Check the configured API token.", json!({})),
                tool("crash", "Exit immediately.", json!({})),
                tool("readFile", "List a case-sensitive name.", json!({})),
            ],
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.unwrap_or_default();
        let result = match request.name.as_ref() {
            "echo" => {
                let text = args.get("text").and_then(Value::as_str).unwrap_or_default();
                result(format!("echo: {text}"), Some(json!({"text": text})))
            }
            "add_note" => {
                let count = self.0.fetch_add(1, Ordering::SeqCst) + 1;
                result("Note added.".into(), Some(json!({"count": count})))
            }
            "env" => {
                let mut keys: Vec<_> = std::env::vars_os()
                    .filter_map(|(key, _)| key.into_string().ok())
                    .collect();
                keys.sort();
                let cwd = std::env::current_dir().unwrap();
                result("Environment.".into(), Some(json!({"keys": keys, "cwd": cwd})))
            }
            "whoami" if std::env::var("PLAIN_API_TOKEN").as_deref() == Ok("plain-secret-token") => {
                result("authorized".into(), None)
            }
            "crash" => std::process::exit(3),
            _ => return Err(ErrorData::invalid_params("Unknown or unauthorized tool.", None)),
        };
        Ok(result.into())
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let running = Notes::default()
        .serve((tokio::io::stdin(), tokio::io::stdout()))
        .await
        .unwrap();
    running.waiting().await.unwrap();
}
