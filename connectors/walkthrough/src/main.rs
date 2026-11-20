#![forbid(unsafe_code)]

use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ListToolsResult, PaginatedRequestParams,
        ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
};
use serde_json::{Value, json};

struct Walkthrough;

fn tool(name: &str, description: &str, properties: Value) -> Tool {
    serde_json::from_value(json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": properties, "additionalProperties": false}
    }))
    .expect("tool definition")
}

impl ServerHandler for Walkthrough {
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
                tool("read", "Read the current status.", json!({})),
                tool(
                    "poll",
                    "Read status changes.",
                    json!({"cursor": {"type": "string"}}),
                ),
            ],
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let data = match request.name.as_ref() {
            "read" => json!({"status": "ready"}),
            "poll" => {
                let cursor = request.arguments.as_ref().and_then(|args| args.get("cursor"));
                match cursor {
                    None => json!({
                        "events": [{
                            "type": "status.changed",
                            "externalId": "sample-1",
                            "payload": {"status": "ready"}
                        }],
                        "cursor": "sample-1"
                    }),
                    Some(value) if value.as_str() == Some("sample-1") => {
                        json!({"events": [], "cursor": "sample-1"})
                    }
                    _ => return Err(ErrorData::invalid_params("Unknown cursor.", None)),
                }
            }
            _ => return Err(ErrorData::invalid_params("Unknown tool.", None)),
        };
        Ok(CallToolResult::structured(data).into())
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Walkthrough
        .serve((tokio::io::stdin(), tokio::io::stdout()))
        .await?;
    server.waiting().await?;
    Ok(())
}
