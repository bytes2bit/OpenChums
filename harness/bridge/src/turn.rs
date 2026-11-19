//! One turn: the reduced sampling loop and gateway tool dispatch.
//!
//! Adapted from the pinned `core/src/session/turn.rs` (sampling loop and follow-up after tool
//! calls), `core/src/tools/router.rs` and `core/src/tools/handlers/mcp.rs` (MCP dispatch). OpenChums
//! keeps no upstream tool registry: the session gateway's tools are the model's only functions.
use crate::{Out, Session};
use codex_api::{
    responses::{ResponseCompleted, ResponseEvent},
    responses_client::{ResponsesError, ResponsesRequest},
};
use openchums_protocol::*;
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, ClientCapabilities, ClientConfig, Implementation},
    transport::{StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig},
};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Duration};

/// The built-in worker's function name and the tool name reported for it.
pub const EXEC_FUNCTION: &str = "builtin__exec";
pub const EXEC_TOOL: &str = "builtin.exec";

/// Bounds one turn's model requests, as upstream bounds follow-up sampling.
pub const MAX_SAMPLING_REQUESTS: usize = 32;
const GATEWAY_TIMEOUT: Duration = Duration::from_secs(120);

type GatewayClient = rmcp::service::RunningService<rmcp::RoleClient, ClientConfig>;

/// The session gateway's tools as Responses functions, and the client that calls them.
pub struct GatewayTools {
    client: GatewayClient,
    functions: Vec<Value>,
    names: HashMap<String, String>,
}

/// The Responses function name for a gateway tool: dots become `__`, which the function-name
/// grammar (`[a-zA-Z0-9_-]{1,64}`) accepts and tool identifiers rarely contain.
pub fn function_name(tool: &str) -> Option<String> {
    let name = tool.replace('.', "__");
    let valid = !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    valid.then_some(name)
}

/// The output the model sees for one gateway tool result. A result may carry content blocks, a
/// structured result, or both, and both reach the model: `chum.artifact.get` returns the artifact's
/// text as content and its hash, media type and size as the structured result. Text alone or a
/// structured result alone passes as before. When both are present, the content is dropped only if it
/// is the structured result's own JSON serialization (MCP's backwards-compatible form); otherwise the
/// output is the JSON object `{"content": <text>, "structuredContent": <value>}`. The gateway has
/// already applied its size limit, taint record and redaction to both parts.
pub fn tool_output(content: &[String], structured: Option<&Value>) -> String {
    let text = content.join("\n");
    match structured {
        None => text,
        Some(value) if text.is_empty() => value.to_string(),
        Some(value) if serde_json::from_str::<Value>(&text).is_ok_and(|t| t == *value) => value.to_string(),
        Some(value) => json!({"content": text, "structuredContent": value}).to_string(),
    }
}

impl GatewayTools {
    pub async fn connect(gateway: &GatewayEndpoint) -> Result<Self, &'static str> {
        let config = StreamableHttpClientTransportConfig::with_uri(gateway.url.clone())
            .auth_header(gateway.token.to_string());
        let transport = StreamableHttpClientTransport::from_config(config);
        let connect = ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("openchums-bridge", env!("CARGO_PKG_VERSION")),
        )
        .serve(transport);
        let client = tokio::time::timeout(GATEWAY_TIMEOUT, connect)
            .await
            .map_err(|_| "The session gateway did not answer.")?
            .map_err(|_| "The session gateway is unreachable.")?;
        let listed = tokio::time::timeout(GATEWAY_TIMEOUT, client.list_all_tools()).await;
        let Ok(Ok(tools)) = listed else {
            let _ = client.cancel().await;
            return Err("The session gateway did not list its tools.");
        };
        let mut functions = Vec::new();
        let mut names = HashMap::new();
        for tool in tools {
            let Some(name) = function_name(&tool.name) else {
                let _ = client.cancel().await;
                return Err("A gateway tool name has no function form.");
            };
            if names.insert(name.clone(), tool.name.to_string()).is_some() {
                let _ = client.cancel().await;
                return Err("Two gateway tools share a function name.");
            }
            functions.push(json!({
                "type": "function",
                "name": name,
                "description": tool.description.as_deref().unwrap_or_default(),
                "strict": false,
                "parameters": Value::Object((*tool.input_schema).clone()),
            }));
        }
        Ok(Self {
            client,
            functions,
            names,
        })
    }

    pub fn has_function(&self, function: &str) -> bool {
        self.names.contains_key(function)
    }

    /// The gateway tool a function name stands for.
    pub fn tool_name<'a>(&'a self, function: &'a str) -> &'a str {
        self.names.get(function).map_or(function, String::as_str)
    }

    pub fn functions(&self) -> &[Value] {
        &self.functions
    }

    /// Calls the gateway tool behind `function`. Returns whether it succeeded and the output text
    /// the model sees. Nothing is called for an unknown function or malformed arguments.
    pub async fn call(&self, function: &str, arguments: &str) -> (bool, String) {
        let Some(tool) = self.names.get(function) else {
            return (false, "Unknown tool.".into());
        };
        let Ok(Value::Object(arguments)) = serde_json::from_str::<Value>(arguments) else {
            return (false, "The tool arguments must be a JSON object.".into());
        };
        let call = self
            .client
            .call_tool(CallToolRequestParams::new(tool.clone()).with_arguments(arguments));
        match tokio::time::timeout(GATEWAY_TIMEOUT, call).await {
            Ok(Ok(result)) => {
                let ok = result.is_error != Some(true);
                let parts: Vec<String> = result
                    .content
                    .iter()
                    .map(|c| match c.as_text() {
                        Some(t) => t.text.clone(),
                        None => serde_json::to_string(c).unwrap_or_default(),
                    })
                    .collect();
                (ok, tool_output(&parts, result.structured_content.as_ref()))
            }
            Ok(Err(_)) => (false, "The gateway refused the call.".into()),
            Err(_) => (false, "The gateway did not answer.".into()),
        }
    }

    pub async fn close(&self) {
        // Cancelling needs ownership; dropping the client's peer closes the transport instead.
        self.client.cancellation_token().cancel();
    }
}

pub(crate) struct Events {
    pub tx: Out,
    pub request_id: PositiveInt,
    pub turn_id: TurnId,
}

impl Events {
    async fn emit(&self, event: EngineEvent) {
        let frame = crate::reply(
            self.request_id,
            BridgeReply::Event {
                turn_id: self.turn_id.clone(),
                event,
            },
        );
        let _ = self.tx.send(frame).await;
    }
}

pub(crate) fn developer_message(text: &str) -> Value {
    json!({"type":"message","role":"developer","content":[{"type":"input_text","text":text}]})
}

fn exec_function() -> Value {
    json!({
        "type": "function",
        "name": EXEC_FUNCTION,
        "description": "Run a program in the task workspace. It has no network and no credentials, can write only inside the workspace, and stops after 60 seconds. The runtime approves each run.",
        "strict": false,
        "parameters": {
            "type": "object",
            "properties": {"command": {"type": "array", "items": {"type": "string"}, "minItems": 1}},
            "required": ["command"]
        }
    })
}

/// Asks the runtime to approve one worker run and waits for its answer (E3). Nothing runs unless
/// the answer is approve; an interrupted turn drops the wait and so runs nothing.
async fn approved(session: &Session, events: &Events, call_id: &str, argv: &[String]) -> bool {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let approval_id = format!("exec-{call_id}");
    *session.approval.lock().expect("approval lock") = Some((approval_id.clone(), tx));
    let mut summary = format!("Run {argv:?} in the task workspace.");
    if summary.len() > 400 {
        let mut end = 400;
        while !summary.is_char_boundary(end) {
            end -= 1;
        }
        summary.truncate(end);
    }
    events
        .emit(EngineEvent::ApprovalRequest {
            request_id: NonEmpty::new(approval_id).expect("non-empty"),
            kind: EngineApprovalKind::Exec,
            summary,
        })
        .await;
    matches!(rx.await, Ok(ApprovalDecision::Approve))
}

/// The built-in worker: parse, ask, then run sandboxed in the session's workspace.
async fn exec(session: &Session, events: &Events, call_id: &str, arguments: &str) -> (bool, String) {
    let Some(worker) = &session.worker else {
        return (false, "Unknown tool.".into());
    };
    let argv: Option<Vec<String>> = serde_json::from_str::<Value>(arguments)
        .ok()
        .and_then(|v| serde_json::from_value(v.get("command")?.clone()).ok())
        .filter(|a: &Vec<String>| !a.is_empty());
    let Some(argv) = argv else {
        return (false, "The command must be a non-empty list of strings.".into());
    };
    let workspace = std::path::Path::new(session.spec.workspace_dir.as_str());
    if !workspace.is_dir() {
        return (false, "The task workspace does not exist.".into());
    }
    if !approved(session, events, call_id, &argv).await {
        return (false, "The runtime declined to run this command.".into());
    }
    let out = worker.run(workspace, &argv, crate::worker::WORKER_TIMEOUT).await;
    let ok = out.exit_code == Some(0);
    let report = json!({"exitCode": out.exit_code, "stdout": out.stdout, "stderr": out.stderr, "timedOut": out.timed_out});
    (ok, report.to_string())
}

fn user_message(text: &str) -> Value {
    json!({"type":"message","role":"user","content":[{"type":"input_text","text":text}]})
}

pub(crate) fn turn_end(status: TurnStatus, failure: Option<InferenceFailureMessage>) -> EngineEvent {
    EngineEvent::TurnEnd {
        status,
        failure,
        // Requests are not stored with the provider (`store: false`), so there is no provider
        // continuation to name; the runtime rebuilds from its own records (E5).
        continuation_ref: None,
    }
}

fn failed(failure: InferenceFailureMessage) -> EngineEvent {
    turn_end(TurnStatus::Failed, Some(failure))
}

fn engine_error(message: &str) -> EngineEvent {
    failed(InferenceFailureMessage::EngineError {
        message: message.into(),
    })
}

fn count(value: Option<u64>) -> Option<NonNegInt> {
    value.and_then(|v| NonNegInt::new(v).ok())
}

/// Reported counters only; an absent counter stays absent (E4).
pub(crate) fn raw_usage(completed: &ResponseCompleted) -> RawUsage {
    let Some(usage) = &completed.usage else {
        return RawUsage::default();
    };
    let input = usage.input_tokens_details.as_ref();
    RawUsage {
        input_tokens: count(usage.input_tokens),
        cached_input_tokens: count(input.and_then(|d| d.cached_tokens)),
        cache_write_tokens: count(input.and_then(|d| d.cache_write_tokens)),
        output_tokens: count(usage.output_tokens),
        reasoning_tokens: count(
            usage
                .output_tokens_details
                .as_ref()
                .and_then(|d| d.reasoning_tokens),
        ),
    }
}

/// The quota windows a response reported, in the bridge contract's shape (§15.2). Malformed windows
/// (a percentage outside 0 to 100) are left out rather than reported wrong; account details never cross.
pub(crate) fn quota_snapshot(limits: &[codex_api::RateLimitSnapshot]) -> Option<QuotaSnapshot> {
    let window = |w: &Option<codex_api::RateLimitWindow>| {
        let w = w.as_ref()?;
        (w.used_percent.is_finite() && (0.0..=100.0).contains(&w.used_percent)).then(|| QuotaWindow {
            used_percent: w.used_percent,
            window_minutes: w
                .window_minutes
                .and_then(|m| u64::try_from(m).ok())
                .and_then(|m| PositiveInt::new(m).ok()),
            resets_at: w
                .resets_at
                .and_then(|s| s.checked_mul(1000))
                .and_then(|ms| EpochMs::new(ms).ok()),
        })
    };
    let limits: Vec<QuotaLimit> = limits
        .iter()
        .map(|l| QuotaLimit {
            limit_id: l.limit_id.clone().and_then(|v| Text::new(v).ok()),
            limit_name: l.limit_name.clone().and_then(|v| Text::new(v).ok()),
            primary: window(&l.primary),
            secondary: window(&l.secondary),
            has_credits: l.credits.as_ref().map(|c| c.has_credits || c.unlimited),
        })
        .filter(|l| l.primary.is_some() || l.secondary.is_some() || l.has_credits.is_some())
        .take(MAX_QUOTA_LIMITS)
        .collect();
    (!limits.is_empty()).then_some(QuotaSnapshot { limits })
}

/// Provider reset times are Unix seconds; the runtime counts milliseconds.
fn reset_ms(seconds: Option<u64>) -> Option<NonNegInt> {
    seconds
        .and_then(|s| s.checked_mul(1000))
        .and_then(|ms| NonNegInt::new(ms).ok())
}

pub(crate) fn transport_failure(error: ResponsesError, model: &ModelSelection) -> InferenceFailureMessage {
    let model_id = model.model_id.to_string();
    match error {
        ResponsesError::AuthRequired => InferenceFailureMessage::AuthRequired { detail: None },
        ResponsesError::AccessDenied => InferenceFailureMessage::ModelNotEntitled { model: model_id },
        ResponsesError::SubscriptionLimited {
            windows,
            resets_at,
            retry_after_seconds,
        } => {
            let window_reset = windows
                .iter()
                .flat_map(|w| [w.primary.as_ref(), w.secondary.as_ref()])
                .flatten()
                .filter(|w| w.used_percent >= 100.0)
                .filter_map(|w| w.resets_at)
                .filter_map(|r| u64::try_from(r).ok())
                .max();
            // Retry-After is relative; the bridge turns it into the reset time the runtime waits for.
            let retry = retry_after_seconds.and_then(|s| {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?;
                now.as_secs().checked_add(s)
            });
            InferenceFailureMessage::UsageLimit {
                resets_at: reset_ms(resets_at.or(window_reset).or(retry)),
            }
        }
        ResponsesError::RateLimited { retry_after_seconds } => InferenceFailureMessage::RateLimited {
            retry_after_ms: retry_after_seconds
                .and_then(|s| s.checked_mul(1000))
                .and_then(|ms| NonNegInt::new(ms).ok()),
        },
        ResponsesError::Rejected { code } => match code.as_deref() {
            Some(c) if c.contains("effort") || c.contains("reasoning") => {
                InferenceFailureMessage::EffortUnsupported {
                    model: model_id,
                    effort: model.effort.to_string(),
                }
            }
            Some(c) if c.contains("model") => InferenceFailureMessage::ModelNotEntitled { model: model_id },
            _ => InferenceFailureMessage::EngineError {
                message: "The model request was rejected.".into(),
            },
        },
        ResponsesError::Unavailable => InferenceFailureMessage::EngineError {
            message: "The model service is unavailable.".into(),
        },
        ResponsesError::InvalidStream => InferenceFailureMessage::EngineError {
            message: "The model stream was invalid.".into(),
        },
    }
}

/// A terminal `response.failed` or `error` event, by provider code (upstream `responses_error.rs`).
fn stream_failure(
    code: Option<&str>,
    resets_at: Option<u64>,
    model: &ModelSelection,
) -> InferenceFailureMessage {
    match code {
        Some("usage_limit_reached") => InferenceFailureMessage::UsageLimit {
            resets_at: reset_ms(resets_at),
        },
        Some("rate_limit_exceeded" | "slow_down") => {
            InferenceFailureMessage::RateLimited { retry_after_ms: None }
        }
        Some("usage_not_included") => InferenceFailureMessage::ModelNotEntitled {
            model: model.model_id.to_string(),
        },
        _ => InferenceFailureMessage::EngineError {
            message: "The model request failed.".into(),
        },
    }
}

/// Removes provider item IDs and status before replay: requests are not stored, so the provider
/// cannot resolve them.
fn replayable(mut item: Value) -> Value {
    if let Some(object) = item.as_object_mut() {
        object.remove("id");
        object.remove("status");
    }
    item
}

/// Runs one turn and returns its terminal event. History keeps every appended item, so a later
/// turn continues the same conversation while the bridge lives.
pub(crate) async fn run(
    session: &Session,
    auth: &crate::auth::Auth,
    input: TurnInput,
    events: &Events,
) -> EngineEvent {
    let turn = sample(session, auth, input, events);
    if session.tools.is_some() {
        return turn.await;
    }
    tokio::time::timeout(Duration::from_secs(10), turn)
        .await
        .unwrap_or_else(|_| engine_error("Routing inference reached its time limit."))
}

async fn sample(
    session: &Session,
    auth: &crate::auth::Auth,
    input: TurnInput,
    events: &Events,
) -> EngineEvent {
    let model = input.model.clone().unwrap_or_else(|| session.spec.model.clone());
    let mut histories = session.history.lock().await;
    let history = histories
        .entry(model.model_id.to_string())
        .or_insert_with(|| vec![developer_message(&session.spec.prefix.text)]);
    history.push(user_message(&input.text));
    let mut functions = session
        .tools
        .as_ref()
        .map_or_else(Vec::new, |t| t.functions().to_vec());
    if session.worker.is_some() {
        functions.push(exec_function());
    }
    // What the model said across the turn's samples: text before a tool call is part of the turn's
    // message too, so nothing it showed the user is lost (S-102l, ADR-0038).
    let mut said = String::new();
    for _ in 0..MAX_SAMPLING_REQUESTS {
        let mut request = ResponsesRequest::new(
            model.model_id.to_string(),
            model.effort.to_string(),
            history.clone(),
            functions.clone(),
        );
        // The runtime's opaque key for this continuation, only when it decided to send one (ADR-0051).
        request.prompt_cache_key = input.cache_key.as_ref().map(|k| k.to_string());
        let replies = crate::auth::Replies {
            tx: &events.tx,
            request_id: events.request_id,
        };
        let mut retried = false;
        let mut stream = loop {
            let (client, used) = match auth.responses(&replies).await {
                Ok(c) => c,
                Err(e) => return failed(transport_failure(e, &model)),
            };
            match client.stream(&request, session.spec.session_id.as_str()).await {
                Ok(stream) => break stream,
                // An expired access token: refresh once and send again; nothing was processed.
                Err(ResponsesError::AuthRequired) if !retried && used.is_some() => {
                    retried = true;
                    if auth
                        .refresh(&replies, used.as_ref().expect("tokens"))
                        .await
                        .is_err()
                    {
                        return failed(transport_failure(ResponsesError::AuthRequired, &model));
                    }
                }
                Err(e) => return failed(transport_failure(e, &model)),
            }
        };
        let mut text = String::new();
        let mut items = Vec::new();
        let mut calls = Vec::new();
        let mut quota = stream.rate_limits().to_vec();
        let completed = loop {
            match stream.next().await {
                None => return engine_error("The model stream ended early."),
                Some(Err(e)) => return failed(transport_failure(e, &model)),
                Some(Ok(event)) => match event {
                    ResponseEvent::TextDelta(delta) => {
                        if session.tools.is_none() && text.len().saturating_add(delta.len()) > 64 {
                            return engine_error("Routing inference reached its response limit.");
                        }
                        text.push_str(&delta);
                        events.emit(EngineEvent::TextDelta { text: delta }).await;
                    }
                    ResponseEvent::OutputItem(item) => items.push(replayable(item)),
                    ResponseEvent::FunctionCall {
                        call_id,
                        name,
                        arguments,
                    } => {
                        items.push(json!({"type":"function_call","call_id":call_id,"name":name,"arguments":arguments}));
                        calls.push((call_id, name, arguments));
                    }
                    ResponseEvent::Completed(completed) => break completed,
                    ResponseEvent::Interrupted(_) => return turn_end(TurnStatus::Interrupted, None),
                    ResponseEvent::Incomplete(_) => {
                        return engine_error("The model stopped before finishing.");
                    }
                    ResponseEvent::Failed { code, resets_at } => {
                        return failed(stream_failure(code.as_deref(), resets_at, &model));
                    }
                    // A snapshot in the stream replaces the headers' one for the same limit.
                    ResponseEvent::RateLimits(snapshot) => {
                        quota.retain(|q| q.limit_id != snapshot.limit_id);
                        quota.push(snapshot);
                    }
                },
            }
        };
        events
            .emit(EngineEvent::Usage {
                model: model.clone(),
                usage: raw_usage(&completed),
                served_model: stream.server_model().and_then(|m| Text::new(m).ok()),
                quota: quota_snapshot(&quota),
            })
            .await;
        history.extend(items);
        let text = text.trim();
        if !text.is_empty() {
            if !said.is_empty() {
                said.push_str("\n\n");
            }
            said.push_str(text);
        }
        if calls.is_empty() {
            if !said.is_empty() {
                events.emit(EngineEvent::Message { text: said }).await;
            }
            return turn_end(TurnStatus::Completed, None);
        }
        let Some(tools) = &session.tools else {
            return engine_error("Routing inference attempted to call a tool.");
        };
        for (call_id, name, arguments) in calls {
            let call =
                NonEmpty::new(call_id.clone()).unwrap_or_else(|_| NonEmpty::new("call").expect("static"));
            let reported = if name == EXEC_FUNCTION && session.worker.is_some() {
                EXEC_TOOL
            } else {
                tools.tool_name(&name)
            };
            let tool = NonEmpty::new(reported).unwrap_or_else(|_| NonEmpty::new("tool").expect("static"));
            events
                .emit(EngineEvent::ToolActivity {
                    call_id: call.clone(),
                    tool: tool.clone(),
                    phase: ToolActivityPhase::Started,
                    ok: None,
                })
                .await;
            let (ok, output) = if name == EXEC_FUNCTION {
                exec(session, events, &call_id, &arguments).await
            } else {
                tools.call(&name, &arguments).await
            };
            events
                .emit(EngineEvent::ToolActivity {
                    call_id: call,
                    tool,
                    phase: ToolActivityPhase::Finished,
                    ok: Some(ok),
                })
                .await;
            history.push(json!({"type":"function_call_output","call_id":call_id,"output":output}));
        }
    }
    engine_error("The turn reached its model request limit.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_with_content_and_a_structured_value_keeps_both_for_the_model() {
        let meta = json!({"sha256": "ab", "mediaType": "text/csv", "size": 9});
        let output = tool_output(&["item,in\nbolts,5\n".into()], Some(&meta));
        let parsed: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(
            parsed,
            json!({"content": "item,in\nbolts,5\n", "structuredContent": meta})
        );
        // Several blocks are joined in order.
        let output = tool_output(&["first".into(), "second".into()], Some(&json!({"n": 2})));
        let parsed: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(parsed["content"], "first\nsecond");
    }

    #[test]
    fn text_only_and_structured_only_results_pass_unchanged() {
        assert_eq!(tool_output(&["Stored as ab.".into()], None), "Stored as ab.");
        assert_eq!(tool_output(&[], None), "");
        assert_eq!(
            tool_output(&[], Some(&json!({"state": "quiet"}))),
            r#"{"state":"quiet"}"#
        );
        // Content that only serializes the structured value is not repeated.
        assert_eq!(
            tool_output(
                &[r#"{ "state": "quiet" }"#.into()],
                Some(&json!({"state": "quiet"}))
            ),
            r#"{"state":"quiet"}"#
        );
        // Content that is other JSON is still kept.
        let output = tool_output(&[r#"{"state":"busy"}"#.into()], Some(&json!({"state": "quiet"})));
        assert_eq!(
            serde_json::from_str::<Value>(&output).unwrap()["content"],
            r#"{"state":"busy"}"#
        );
    }
}
