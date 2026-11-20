#![forbid(unsafe_code)]

mod mime;
mod provider;

use provider::{Failure, Gmail};
use reqwest::Url;
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ListToolsResult, MetaObject,
        PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
};
use serde_json::{Value, json};

const API: &str = "https://gmail.googleapis.com/gmail/v1/users/me/";

fn tool(name: &str, description: &str, required: &[&str]) -> Tool {
    let fields = required
        .iter()
        .map(|&name| (name.to_owned(), json!({"type": "string"})))
        .collect::<serde_json::Map<_, _>>();
    serde_json::from_value(json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "required": required, "properties": fields, "additionalProperties": false}
    })).expect("tool definition")
}

impl ServerHandler for Gmail {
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
                tool("new", "List recent unread messages in Gmail Inbox.", &[]),
                tool(
                    "read",
                    "Read the headers and available plain text for a Gmail message.",
                    &["messageId"],
                ),
                tool(
                    "draft.create",
                    "Create a Gmail draft for one recipient. Put the complete report in the body when applicable.",
                    &["to", "subject", "body"],
                ),
                tool(
                    "send",
                    "Send a draft returned by draft.create, with its original recipient and draft ID.",
                    &["to", "draftId"],
                ),
                tool(
                    "reconcile.send",
                    "Check Sent for the Message-ID associated with an uncertain send.",
                    &["idempotencyKey"],
                ),
            ],
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.unwrap_or_default();
        let expected: &[&str] = match request.name.as_ref() {
            "new" => &[],
            "read" => &["messageId"],
            "draft.create" => &["to", "subject", "body"],
            "send" => &["to", "draftId"],
            "reconcile.send" => &["idempotencyKey"],
            _ => return Err(ErrorData::invalid_params("Unknown tool.", None)),
        };
        if args.keys().any(|key| !expected.contains(&key.as_str())) {
            return Err(ErrorData::invalid_params("Unexpected tool arguments.", None));
        }
        let arg = |field| {
            args.get(field)
                .and_then(Value::as_str)
                .ok_or_else(|| ErrorData::invalid_params(format!("Missing or invalid {field}."), None))
        };
        let result = match request.name.as_ref() {
            "new" => self.new_mail().await,
            "read" => self.message(arg("messageId")?, true).await,
            "draft.create" => self.create_draft(arg("to")?, arg("subject")?, arg("body")?).await,
            "send" => {
                let key = context
                    .meta
                    .get("openchums/idempotencyKey")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ErrorData::invalid_params("Use a runtime-approved send.", None))?;
                self.send(arg("draftId")?, arg("to")?, key).await
            }
            "reconcile.send" => {
                let outcome = if self.reconciled(arg("idempotencyKey")?).await.unwrap_or(false) {
                    "succeeded"
                } else {
                    "unknown"
                };
                Ok(json!({"outcome": outcome}))
            }
            _ => return Err(ErrorData::invalid_params("Unknown tool.", None)),
        };
        let result = match result {
            Ok(value) => CallToolResult::structured(value),
            Err(Failure::Refused(message)) => CallToolResult::structured_error(json!({"message": message})),
            Err(Failure::Uncertain) => {
                let mut result =
                    CallToolResult::structured_error(json!({"message": "Gmail did not confirm the write."}));
                result.meta = Some(MetaObject(serde_json::Map::from_iter([(
                    "openchums/outcomeUnknown".into(),
                    json!(true),
                )])));
                result
            }
        };
        Ok(result.into())
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let token = std::env::var("GMAIL_TOKEN").map_err(|_| "Missing GMAIL_TOKEN.")?;
    let gmail = Gmail::new(Url::parse(API).expect("fixed provider URL"), token)?;
    let running = gmail.serve((tokio::io::stdin(), tokio::io::stdout())).await?;
    running.waiting().await?;
    Ok(())
}
