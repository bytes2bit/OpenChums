#![forbid(unsafe_code)]

use reqwest::{Client, Url};
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ListToolsResult, PaginatedRequestParams,
        ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
};
use serde::Deserialize;
use serde_json::json;
use std::{env, net::IpAddr, time::Duration};

struct Ntfy {
    client: Client,
    url: Url,
    topic: String,
    token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Notice {
    alert_id: String,
    kind: Kind,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    ApprovalRequest,
    ActionExecuted,
    ActionInDoubt,
    Finding,
    Blocker,
}

impl Kind {
    fn title(&self) -> &'static str {
        match self {
            Self::ApprovalRequest => "OpenChums approval requested",
            Self::ActionExecuted => "OpenChums action completed",
            Self::ActionInDoubt => "OpenChums action needs review",
            Self::Finding => "OpenChums finding",
            Self::Blocker => "OpenChums task blocked",
        }
    }
}

impl Ntfy {
    fn new(url: &str, topic: String, token: String) -> Result<Self, &'static str> {
        let url = Url::parse(url).map_err(|_| "Invalid ntfy root URL.")?;
        let is_loopback = url.host_str().is_some_and(|host| {
            host.trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
        });
        if !url.has_host()
            || !(url.scheme() == "https" || (url.scheme() == "http" && is_loopback))
            || url.path() != "/"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("Use an HTTPS ntfy root URL or an HTTP loopback test URL.");
        }
        if topic.is_empty()
            || topic.len() > 64
            || !topic
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("Invalid ntfy topic.");
        }
        if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("Invalid ntfy access token.");
        }
        let client = Client::builder()
            .no_proxy()
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| "Could not initialize the ntfy HTTP client.")?;
        Ok(Self {
            client,
            url,
            topic,
            token,
        })
    }

    async fn send(&self, notice: Notice) -> CallToolResult {
        let id = notice.alert_id.strip_prefix("alert_");
        if !id.is_some_and(|id| {
            (6..=48).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        }) {
            return CallToolResult::structured_error(json!({"message": "Invalid alert ID."}));
        }
        let sent = self
            .client
            .post(self.url.clone())
            .bearer_auth(&self.token)
            .json(&json!({
                "topic": self.topic,
                "title": notice.kind.title(),
                "message": format!("Open OpenChums to review alert {}.", notice.alert_id)
            }))
            .send()
            .await
            .is_ok_and(|response| response.status().is_success());
        if sent {
            CallToolResult::structured(json!({"delivered": true}))
        } else {
            CallToolResult::structured_error(json!({"message": "ntfy did not confirm delivery."}))
        }
    }
}

impl ServerHandler for Ntfy {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tool: Tool = serde_json::from_value(json!({
            "name": "notify.send",
            "description": "Send an OpenChums alert reference to the configured ntfy topic.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["alertId", "kind"],
                "properties": {
                    "alertId": {"type": "string"},
                    "kind": {"type": "string", "enum": ["approval_request", "action_executed", "action_in_doubt", "finding", "blocker"]}
                }
            }
        })).expect("tool definition");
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
        if request.name != "notify.send" {
            return Err(ErrorData::invalid_params("Unknown tool.", None));
        }
        let notice = serde_json::from_value(request.arguments.unwrap_or_default().into())
            .map_err(|_| ErrorData::invalid_params("Invalid notification arguments.", None))?;
        Ok(self.send(notice).await.into())
    }
}

fn required(name: &'static str) -> Result<String, String> {
    env::var(name).map_err(|_| format!("Missing {name}."))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let ntfy = Ntfy::new(
        &required("NTFY_URL")?,
        required("NTFY_TOPIC")?,
        required("NTFY_TOKEN")?,
    )?;
    let running = ntfy.serve((tokio::io::stdin(), tokio::io::stdout())).await?;
    running.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        extract::State,
        http::{HeaderMap, StatusCode},
        routing::post,
    };
    use serde_json::Value;
    use std::sync::{Arc, Mutex};

    type Deliveries = Arc<Mutex<Vec<(String, Value)>>>;

    #[tokio::test]
    async fn sends_an_approval_reference_and_reports_provider_failure() {
        let seen = Deliveries::default();
        let app = Router::new()
            .route(
                "/",
                post(
                    |State(seen): State<Deliveries>, headers: HeaderMap, Json(body): Json<Value>| async move {
                        let mut seen = seen.lock().unwrap();
                        let token = headers["authorization"].to_str().unwrap().to_owned();
                        seen.push((token, body));
                        if seen.len() == 1 {
                            StatusCode::OK
                        } else {
                            StatusCode::SERVICE_UNAVAILABLE
                        }
                    },
                ),
            )
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let ntfy = Ntfy::new(&url, "private-topic".into(), "test-token".into()).unwrap();
        let make = || Notice {
            alert_id: "alert_000001".into(),
            kind: Kind::ApprovalRequest,
        };
        assert_eq!(
            ntfy.send(make()).await.structured_content,
            Some(json!({"delivered": true}))
        );
        assert_eq!(ntfy.send(make()).await.is_error, Some(true));
        assert_eq!(
            seen.lock().unwrap()[0],
            (
                "Bearer test-token".into(),
                json!({
                    "topic": "private-topic",
                    "title": "OpenChums approval requested",
                    "message": "Open OpenChums to review alert alert_000001."
                })
            )
        );
        server.abort();
    }
}
