//! One short-lived official MCP client per tool invocation, surviving gateway restarts between calls.
use crate::{InvocationResult, ToolInvoker};
use openchums_protocol::*;
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, ClientCapabilities, ClientConfig, Implementation},
    transport::{StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig},
};
use serde_json::json;
use std::sync::Arc;
pub type GatewayClient = rmcp::service::RunningService<rmcp::RoleClient, ClientConfig>;
/// The caller owns the returned MCP client's lifecycle and closes it with `cancel`.
pub async fn connect_gateway(spec: &SessionSpec) -> openchums_core::PortResult<GatewayClient> {
    let gateway = spec.gateway.as_ref().ok_or_else(|| {
        ErrorEnvelope::new(ErrorCode::FailedPrecondition, "This session has no gateway.")
            .expect("static error")
    })?;
    let config = StreamableHttpClientTransportConfig::with_uri(gateway.url.clone())
        .auth_header(gateway.token.to_string());
    let transport = StreamableHttpClientTransport::with_client(reqwest::Client::new(), config);
    ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new("openchums-engine", "0.0.0"),
    )
    .serve(transport)
    .await
    .map_err(|_| ErrorEnvelope::new(ErrorCode::Unavailable, "gateway unreachable").expect("static error"))
}
pub async fn invoke_gateway(spec: SessionSpec, tool: String, args: JsonObject) -> InvocationResult {
    let client = match connect_gateway(&spec).await {
        Ok(c) => c,
        Err(_) => {
            return InvocationResult {
                ok: false,
                result: json!("gateway unreachable"),
            };
        }
    };
    let response = client
        .call_tool(CallToolRequestParams::new(tool).with_arguments(args))
        .await;
    let _ = client.cancel().await;
    match response {
        Ok(r) => InvocationResult {
            ok: r.is_error != Some(true),
            result: r
                .structured_content
                .unwrap_or_else(|| serde_json::to_value(r.content).unwrap_or_default()),
        },
        Err(_) => InvocationResult {
            ok: false,
            result: json!("gateway unreachable"),
        },
    }
}
pub fn mcp_tool_invoker() -> ToolInvoker {
    Arc::new(|spec, tool, args| Box::pin(invoke_gateway(spec, tool, args)))
}
