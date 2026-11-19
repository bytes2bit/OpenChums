#![forbid(unsafe_code)]
//! SC-27: a headless turn through the extracted request and stream path, with gateway tool calls,
//! against a synthetic subscription transcript and a loopback MCP gateway. No `codex` executable,
//! account or network is involved.
use codex_api::responses_client::ResponsesClient;
use openchums_bridge::{Harness, serve};
use openchums_protocol::*;
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ListToolsResult, PaginatedRequestParams,
        ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    net::TcpListener,
};

const GATEWAY_TOKEN: &str = "synthetic-gateway-token";

#[derive(Clone, Default)]
struct Gateway {
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    /// Extra tool names listed after `chum.status`.
    extra: Vec<&'static str>,
}

impl ServerHandler for Gateway {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tool = |name: &str| -> Tool {
            serde_json::from_value(json!({
                "name": name,
                "description": "What the Chum is doing.",
                "inputSchema": {"type":"object","properties":{"detail":{"type":"string"}}}
            }))
            .unwrap()
        };
        let mut tools = vec![tool("chum.status")];
        tools.extend(self.extra.iter().map(|n| tool(n)));
        Ok(ListToolsResult {
            tools,
            ..Default::default()
        })
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = Value::Object(request.arguments.unwrap_or_default());
        self.calls.lock().unwrap().push((request.name.to_string(), args));
        let result = json!({"content":[{"type":"text","text":"quiet"}],"structuredContent":{"state":"quiet"},"isError":false});
        Ok(serde_json::from_value::<CallToolResult>(result).unwrap().into())
    }
}

async fn gateway() -> (GatewayEndpoint, Gateway) {
    gateway_with(Vec::new()).await
}

async fn gateway_with(extra: Vec<&'static str>) -> (GatewayEndpoint, Gateway) {
    let gateway = Gateway {
        extra,
        ..Default::default()
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let served = gateway.clone();
    let service: StreamableHttpService<Gateway, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(served.clone()),
        Default::default(),
        StreamableHttpServerConfig::default(),
    );
    let auth = |req: axum::extract::Request, next: axum::middleware::Next| async move {
        let given = req.headers().get("authorization").and_then(|v| v.to_str().ok());
        if given != Some(&format!("Bearer {GATEWAY_TOKEN}")) {
            return axum::response::IntoResponse::into_response(axum::http::StatusCode::UNAUTHORIZED);
        }
        next.run(req).await
    };
    let router = axum::Router::new()
        .nest_service("/mcp", service)
        .layer(axum::middleware::from_fn(auth));
    tokio::spawn(async move { axum::serve(listener, router).await });
    let endpoint =
        serde_json::from_value(json!({"url": format!("http://{addr}/mcp"), "token": GATEWAY_TOKEN})).unwrap();
    (endpoint, gateway)
}

/// Serves one scripted SSE body per request, in order, and records each request body.
async fn responses(script: Vec<Vec<Value>>) -> (std::net::SocketAddr, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    tokio::spawn(async move {
        for events in script {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(socket.read_u8().await.unwrap());
            }
            let head = String::from_utf8(head).unwrap();
            let length: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![0; length];
            socket.read_exact(&mut body).await.unwrap();
            seen.lock().unwrap().push(serde_json::from_slice(&body).unwrap());
            let mut sse = String::new();
            for e in &events {
                sse += &format!("data: {e}\n\n");
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nOpenAI-Model: served-luna\r\nx-codex-primary-used-percent: 10\r\nx-codex-primary-window-minutes: 300\r\nx-codex-primary-reset-at: 1795000000\r\nConnection: close\r\n\r\n{sse}"
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            if events.is_empty() {
                // A stalled stream: keep the connection open until the client drops it.
                let _ = socket.read_u8().await;
            }
        }
    });
    (addr, bodies)
}

struct Daemon {
    to_bridge: DuplexStream,
    from_bridge: DuplexStream,
}

impl Daemon {
    async fn send(&mut self, id: u64, body: Value) {
        let frame = json!({"version":1,"requestId":id,"body":body}).to_string();
        self.to_bridge
            .write_all(&(frame.len() as u32).to_be_bytes())
            .await
            .unwrap();
        self.to_bridge.write_all(frame.as_bytes()).await.unwrap();
    }
    async fn next(&mut self) -> BridgeFrame<BridgeReply> {
        let mut header = [0; 4];
        tokio::time::timeout(Duration::from_secs(10), self.from_bridge.read_exact(&mut header))
            .await
            .expect("bridge reply")
            .unwrap();
        let mut body = vec![0; bridge_body_length(header).unwrap()];
        self.from_bridge.read_exact(&mut body).await.unwrap();
        BridgeFrame::decode(header, &body).unwrap()
    }
    /// Collects the events of one send until its turn end.
    async fn turn(&mut self, id: u64) -> Vec<EngineEvent> {
        let mut events = Vec::new();
        loop {
            let frame = self.next().await;
            assert_eq!(frame.request_id.get(), id);
            let BridgeReply::Event { event, .. } = frame.body else {
                panic!("expected an event, got {:?}", frame.body)
            };
            let end = matches!(event, EngineEvent::TurnEnd { .. });
            events.push(event);
            if end {
                return events;
            }
        }
    }
}

/// A signed-in bridge without the built-in worker: these tests are about the gateway path.
fn bridge(addr: std::net::SocketAddr) -> Daemon {
    let client = ResponsesClient::loopback(addr, "synthetic-access-token", "synthetic-account").unwrap();
    bridge_with(Harness::with_client(client).without_workers())
}

fn bridge_with(harness: Harness) -> Daemon {
    let (to_bridge, bridge_in) = tokio::io::duplex(1 << 20);
    let (bridge_out, from_bridge) = tokio::io::duplex(1 << 20);
    tokio::spawn(serve(bridge_in, bridge_out, harness));
    Daemon {
        to_bridge,
        from_bridge,
    }
}

fn spec(gateway: &GatewayEndpoint) -> Value {
    spec_in(gateway, "/tmp/openchums-fixture-workspace")
}

fn spec_in(gateway: &GatewayEndpoint, workspace: &str) -> Value {
    json!({
        "sessionId": "ses_000001",
        "chumId": "chum_000001",
        "kind": "task",
        "model": {"family": "luna", "modelId": "fixture-luna", "effort": "medium"},
        "prefix": {"text": "You are a Chum.", "hash": "0".repeat(64)},
        "gateway": gateway,
        "workspaceDir": workspace,
    })
}

fn completed(id: &str, input: u64) -> Value {
    json!({"type":"response.completed","response":{"id":id,"usage":{"input_tokens":input,"input_tokens_details":{"cached_tokens":0},"output_tokens":3}}})
}

#[tokio::test]
async fn sc_27_a_headless_turn_streams_calls_the_gateway_and_samples_again() {
    let (endpoint, gateway_state) = gateway().await;
    let (addr, bodies) = responses(vec![
        vec![
            json!({"type":"response.output_item.done","item":{"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"opaque"}}),
            json!({"type":"response.output_item.done","item":{"type":"function_call","id":"fc_1","call_id":"call-1","name":"chum__status","arguments":"{\"detail\":\"brief\"}"}}),
            completed("resp-1", 40),
        ],
        vec![
            json!({"type":"codex.rate_limits","rate_limits":{"primary":{"used_percent":11.5,"window_minutes":300,"reset_at":1795000000},"secondary":{"used_percent":250}}}),
            json!({"type":"response.output_text.delta","delta":"All "}),
            json!({"type":"response.output_text.delta","delta":"quiet."}),
            json!({"type":"response.output_item.done","item":{"type":"message","id":"msg_1","role":"assistant","content":[{"type":"output_text","text":"All quiet."}]}}),
            json!({"type":"response.completed","response":{"id":"resp-2"}}),
        ],
    ])
    .await;
    let mut daemon = bridge(addr);
    daemon.send(1, json!({"op":"start","spec":spec(&endpoint)})).await;
    assert!(matches!(daemon.next().await.body, BridgeReply::Ack {}));
    daemon
        .send(2, json!({"op":"send","sessionId":"ses_000001","input":{"turnId":"turn_000001","text":"How are things?"}}))
        .await;
    let events = daemon.turn(2).await;
    let kinds: Vec<_> = events
        .iter()
        .map(|e| {
            serde_json::to_value(e).unwrap()["type"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "usage",
            "tool_activity",
            "tool_activity",
            "text_delta",
            "text_delta",
            "usage",
            "message",
            "turn_end"
        ]
    );
    assert!(
        matches!(&events[1], EngineEvent::ToolActivity { tool, phase: ToolActivityPhase::Started, .. } if tool.as_str() == "chum.status")
    );
    assert!(matches!(
        &events[2],
        EngineEvent::ToolActivity {
            ok: Some(true),
            phase: ToolActivityPhase::Finished,
            ..
        }
    ));
    assert!(matches!(&events[6], EngineEvent::Message { text } if text == "All quiet."));
    assert!(matches!(
        &events[7],
        EngineEvent::TurnEnd {
            status: TurnStatus::Completed,
            failure: None,
            continuation_ref: None
        }
    ));
    // E4: reported counters pass through; absent ones stay absent.
    let EngineEvent::Usage {
        model,
        usage,
        served_model,
        quota,
    } = &events[0]
    else {
        panic!()
    };
    assert_eq!(model.model_id.as_str(), "fixture-luna");
    assert_eq!(usage.input_tokens.map(|n| n.get()), Some(40));
    assert_eq!(usage.cached_input_tokens.map(|n| n.get()), Some(0));
    assert_eq!(usage.reasoning_tokens, None);
    // S-092: the model the provider served and the quota its headers reported travel with the usage.
    assert_eq!(served_model.as_ref().map(|m| m.as_str()), Some("served-luna"));
    let window = |percent: f64| {
        serde_json::from_value::<QuotaWindow>(
            json!({"usedPercent": percent, "windowMinutes": 300, "resetsAt": 1_795_000_000_000u64}),
        )
        .unwrap()
    };
    let limits = &quota.as_ref().unwrap().limits;
    assert_eq!(limits.len(), 1);
    assert_eq!(limits[0].limit_id.as_ref().unwrap().as_str(), "codex");
    assert_eq!(limits[0].primary, Some(window(10.0)));
    // A snapshot inside the stream replaces the headers' one; an impossible window is left out.
    let EngineEvent::Usage {
        usage,
        served_model,
        quota,
        ..
    } = &events[5]
    else {
        panic!()
    };
    assert_eq!(*usage, RawUsage::default());
    assert_eq!(served_model.as_ref().map(|m| m.as_str()), Some("served-luna"));
    let limits = &quota.as_ref().unwrap().limits;
    assert_eq!(limits.len(), 1);
    assert_eq!(limits[0].primary, Some(window(11.5)));
    assert_eq!(limits[0].secondary, None);

    // E1: the gateway received the call with the session token; nothing else was called.
    assert_eq!(
        *gateway_state.calls.lock().unwrap(),
        [("chum.status".to_owned(), json!({"detail":"brief"}))]
    );
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 2);
    let first = &bodies[0];
    assert_eq!(first["model"], "fixture-luna");
    assert_eq!(first["reasoning"]["effort"], "medium");
    assert_eq!(first["tools"].as_array().unwrap().len(), 1);
    assert_eq!(first["tools"][0]["name"], "chum__status");
    assert_eq!(first["input"][0]["role"], "developer");
    assert_eq!(first["input"][0]["content"][0]["text"], "You are a Chum.");
    assert_eq!(first["input"][1]["content"][0]["text"], "How are things?");
    for body in &bodies {
        assert!(body.get("service_tier").is_none());
    }
    // The follow-up replays the reasoning and call without provider IDs, then the gateway output.
    let second = bodies[1]["input"].as_array().unwrap();
    assert_eq!(second.len(), 5);
    assert_eq!(second[2]["type"], "reasoning");
    assert_eq!(second[2]["encrypted_content"], "opaque");
    assert!(second[2].get("id").is_none());
    assert_eq!(second[3]["type"], "function_call");
    assert_eq!(
        second[4],
        json!({"type":"function_call_output","call_id":"call-1","output":json!({"content":"quiet","structuredContent":{"state":"quiet"}}).to_string()})
    );
}

#[tokio::test]
async fn s_110_routing_has_no_tools_or_follow_up_sample() {
    let (endpoint, gateway_state) = gateway().await;
    let (addr, bodies) = responses(vec![vec![
        json!({"type":"response.output_item.done","item":{"type":"function_call","call_id":"a","name":"chum__status","arguments":"{}"}}),
        completed("r1", 1),
    ]])
    .await;
    let mut daemon = bridge(addr);
    let mut routing = spec(&endpoint);
    routing.as_object_mut().unwrap().remove("gateway");
    routing["kind"] = json!("conversation");
    daemon.send(1, json!({"op":"start","spec":routing})).await;
    assert!(matches!(daemon.next().await.body, BridgeReply::Ack {}));
    daemon
        .send(2, json!({"op":"send","sessionId":"ses_000001","input":{"turnId":"turn_000001","text":"Classify me"}}))
        .await;
    let events = daemon.turn(2).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnEnd {
            status: TurnStatus::Failed,
            ..
        })
    ));
    assert!(gateway_state.calls.lock().unwrap().is_empty());
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].get("tools").is_none());
}

#[tokio::test]
async fn s_102l_text_said_before_a_tool_call_stays_in_the_turns_message() {
    let (endpoint, _gateway) = gateway().await;
    let (addr, _) = responses(vec![
        vec![
            json!({"type":"response.output_text.delta","delta":"The report: 204 in, 176 out.\n"}),
            json!({"type":"response.output_item.done","item":{"type":"message","id":"msg_1","role":"assistant","content":[{"type":"output_text","text":"The report: 204 in, 176 out.\n"}]}}),
            json!({"type":"response.output_item.done","item":{"type":"function_call","id":"fc_1","call_id":"call-1","name":"chum__status","arguments":"{}"}}),
            completed("resp-1", 40),
        ],
        vec![
            json!({"type":"response.output_item.done","item":{"type":"function_call","id":"fc_2","call_id":"call-2","name":"chum__status","arguments":"{}"}}),
            completed("resp-2", 50),
        ],
        vec![
            json!({"type":"response.output_text.delta","delta":"Saving it waits for your approval."}),
            json!({"type":"response.completed","response":{"id":"resp-3"}}),
        ],
    ])
    .await;
    let mut daemon = bridge(addr);
    daemon.send(1, json!({"op":"start","spec":spec(&endpoint)})).await;
    assert!(matches!(daemon.next().await.body, BridgeReply::Ack {}));
    daemon
        .send(2, json!({"op":"send","sessionId":"ses_000001","input":{"turnId":"turn_000001","text":"Report, please."}}))
        .await;
    let messages: Vec<String> = daemon
        .turn(2)
        .await
        .into_iter()
        .filter_map(|e| match e {
            EngineEvent::Message { text } => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(
        messages,
        ["The report: 204 in, 176 out.\n\nSaving it waits for your approval."]
    );
}

#[tokio::test]
async fn e5_interrupt_ends_the_turn_and_the_session_continues() {
    let (endpoint, _) = gateway().await;
    let (addr, bodies) = responses(vec![
        vec![],
        vec![
            json!({"type":"response.output_text.delta","delta":"Back."}),
            json!({"type":"response.completed","response":{"id":"r"}}),
        ],
    ])
    .await;
    let mut daemon = bridge(addr);
    daemon.send(1, json!({"op":"start","spec":spec(&endpoint)})).await;
    daemon.next().await;
    daemon
        .send(
            2,
            json!({"op":"send","sessionId":"ses_000001","input":{"turnId":"turn_000001","text":"Wait"}}),
        )
        .await;
    daemon
        .send(
            3,
            json!({"op":"send","sessionId":"ses_000001","input":{"turnId":"turn_000002","text":"Twice"}}),
        )
        .await;
    let busy = daemon.next().await;
    assert_eq!(busy.request_id.get(), 3);
    assert!(matches!(busy.body, BridgeReply::Error { error } if error.code() == ErrorCode::Conflict));
    while bodies.lock().unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    daemon
        .send(
            4,
            json!({"op":"interrupt","sessionId":"ses_000001","turnId":"turn_000001"}),
        )
        .await;
    let end = daemon.next().await;
    assert_eq!(end.request_id.get(), 2);
    assert!(matches!(
        end.body,
        BridgeReply::Event {
            event: EngineEvent::TurnEnd {
                status: TurnStatus::Interrupted,
                ..
            },
            ..
        }
    ));
    let ack = daemon.next().await;
    assert_eq!(ack.request_id.get(), 4);
    assert!(matches!(ack.body, BridgeReply::Ack {}));
    // Interrupting again is harmless; the next turn runs.
    daemon
        .send(
            5,
            json!({"op":"interrupt","sessionId":"ses_000001","turnId":"turn_000001"}),
        )
        .await;
    assert!(matches!(daemon.next().await.body, BridgeReply::Ack {}));
    daemon
        .send(
            6,
            json!({"op":"send","sessionId":"ses_000001","input":{"turnId":"turn_000003","text":"Again"}}),
        )
        .await;
    let events = daemon.turn(6).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnEnd {
            status: TurnStatus::Completed,
            ..
        })
    ));
    daemon
        .send(7, json!({"op":"close","sessionId":"ses_000001"}))
        .await;
    assert!(matches!(daemon.next().await.body, BridgeReply::Ack {}));
    daemon
        .send(
            8,
            json!({"op":"send","sessionId":"ses_000001","input":{"turnId":"turn_000004","text":"Gone"}}),
        )
        .await;
    assert!(
        matches!(daemon.next().await.body, BridgeReply::Error { error } if error.code() == ErrorCode::NotFound)
    );
}

#[tokio::test]
async fn sc_31_a_usage_limit_ends_the_turn_with_the_reset_time_in_milliseconds() {
    let (endpoint, _) = gateway().await;
    let (addr, _) = responses(vec![vec![
        json!({"type":"response.failed","response":{"error":{"type":"usage_limit_reached","resets_at":1_900_000_000u64,"message":"private prose"}}}),
    ]])
    .await;
    let mut daemon = bridge(addr);
    daemon.send(1, json!({"op":"start","spec":spec(&endpoint)})).await;
    daemon.next().await;
    daemon
        .send(
            2,
            json!({"op":"send","sessionId":"ses_000001","input":{"turnId":"turn_000001","text":"Go"}}),
        )
        .await;
    let events = daemon.turn(2).await;
    assert_eq!(
        events,
        [EngineEvent::TurnEnd {
            status: TurnStatus::Failed,
            failure: Some(InferenceFailureMessage::UsageLimit {
                resets_at: Some(NonNegInt::new(1_900_000_000_000).unwrap())
            }),
            continuation_ref: None,
        }]
    );
}

#[tokio::test]
async fn inv_01_unknown_functions_and_bad_arguments_never_reach_the_gateway() {
    let (endpoint, gateway_state) = gateway().await;
    let (addr, bodies) = responses(vec![
        vec![
            json!({"type":"response.output_item.done","item":{"type":"function_call","call_id":"a","name":"shell","arguments":"{}"}}),
            json!({"type":"response.output_item.done","item":{"type":"function_call","call_id":"b","name":"chum__status","arguments":"[1]"}}),
            completed("r1", 1),
        ],
        vec![json!({"type":"response.completed","response":{"id":"r2"}})],
    ])
    .await;
    let mut daemon = bridge(addr);
    daemon.send(1, json!({"op":"start","spec":spec(&endpoint)})).await;
    daemon.next().await;
    daemon
        .send(
            2,
            json!({"op":"send","sessionId":"ses_000001","input":{"turnId":"turn_000001","text":"Go"}}),
        )
        .await;
    let events = daemon.turn(2).await;
    let finished: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ToolActivity { ok: Some(ok), .. } => Some(*ok),
            _ => None,
        })
        .collect();
    assert_eq!(finished, [false, false]);
    assert!(gateway_state.calls.lock().unwrap().is_empty());
    let input = bodies.lock().unwrap()[1]["input"].clone();
    assert_eq!(input[4]["output"], "Unknown tool.");
}

#[tokio::test]
async fn inv_05_the_gateway_rejects_a_session_without_its_token() {
    let (mut endpoint, _) = gateway().await;
    endpoint.token = Text::new("wrong-token-of-sixteen").unwrap();
    let (addr, _) = responses(Vec::new()).await;
    let mut daemon = bridge(addr);
    daemon.send(1, json!({"op":"start","spec":spec(&endpoint)})).await;
    assert!(
        matches!(daemon.next().await.body, BridgeReply::Error { error } if error.code() == ErrorCode::Unavailable)
    );
}

#[tokio::test]
async fn e1_gateway_tools_whose_function_names_collide_refuse_the_session() {
    let (addr, _) = responses(Vec::new()).await;
    for (extra, ok) in [(vec!["mail.send_now"], true), (vec!["a.b__c", "a__b.c"], false)] {
        let (endpoint, _) = gateway_with(extra).await;
        let mut daemon = bridge(addr);
        daemon.send(1, json!({"op":"start","spec":spec(&endpoint)})).await;
        let started = matches!(daemon.next().await.body, BridgeReply::Ack {});
        assert_eq!(started, ok);
    }
}

#[cfg(any(target_os = "linux", windows))]
/// A signed-in bridge that probes for the worker sandbox, as production does.
fn bridge_with_workers(addr: std::net::SocketAddr) -> Daemon {
    let client = ResponsesClient::loopback(addr, "synthetic-access-token", "synthetic-account").unwrap();
    bridge_with(Harness::with_client(client))
}

fn exec_call(command: &[&str]) -> Vec<Value> {
    vec![
        json!({"type":"response.output_item.done","item":{"type":"function_call","call_id":"call-x","name":"builtin__exec","arguments":json!({"command":command}).to_string()}}),
        completed("r1", 1),
    ]
}

#[cfg(any(target_os = "linux", windows))]
/// Reads frames of the send `turn` until an approval request, answering nothing.
async fn until_approval(daemon: &mut Daemon) -> (String, EngineApprovalKind) {
    loop {
        let frame = daemon.next().await;
        if let BridgeReply::Event {
            event: EngineEvent::ApprovalRequest { request_id, kind, .. },
            ..
        } = frame.body
        {
            return (request_id.to_string(), kind);
        }
    }
}

#[cfg(any(target_os = "linux", windows))]
/// Collects the remaining frames: the answer's acknowledgement and the turn's events.
async fn rest_of_turn(daemon: &mut Daemon, send: u64) -> (Vec<BridgeReply>, Vec<EngineEvent>) {
    let (mut others, mut events) = (Vec::new(), Vec::new());
    loop {
        let frame = daemon.next().await;
        if frame.request_id.get() != send {
            others.push(frame.body);
            continue;
        }
        let BridgeReply::Event { event, .. } = frame.body else {
            panic!("{:?}", frame.body)
        };
        let end = matches!(event, EngineEvent::TurnEnd { .. });
        events.push(event);
        if end {
            return (others, events);
        }
    }
}

#[cfg(any(target_os = "linux", windows))]
#[tokio::test]
async fn sc_06_an_approved_worker_cannot_reach_the_gateway_while_the_model_transport_works() {
    let (endpoint, gateway_state) = gateway().await;
    let port = endpoint
        .url
        .split(':')
        .nth(2)
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .to_owned();
    #[cfg(target_os = "linux")]
    let command = [
        "bash".into(),
        "-c".into(),
        format!("exec 3<>/dev/tcp/127.0.0.1/{port} && echo connected"),
    ];
    #[cfg(windows)]
    let command = [
        format!(
            "{}/System32/WindowsPowerShell/v1.0/powershell.exe",
            std::env::var("SystemRoot").unwrap()
        ),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-Command".into(),
        format!(
            "try {{ [Net.Sockets.TcpClient]::new('127.0.0.1',{port}); 'connected' }} catch {{ $_.Exception.GetBaseException().SocketErrorCode; exit 1 }}"
        ),
    ];
    let (addr, bodies) = responses(vec![
        exec_call(&command.iter().map(String::as_str).collect::<Vec<_>>()),
        vec![
            json!({"type":"response.output_text.delta","delta":"Done."}),
            json!({"type":"response.completed","response":{"id":"r2"}}),
        ],
    ])
    .await;
    let workspace = tempfile::tempdir().unwrap();
    let mut daemon = bridge_with_workers(addr);
    daemon.send(1, json!({"op":"capabilities"})).await;
    let BridgeReply::Capabilities { capabilities } = daemon.next().await.body else {
        panic!()
    };
    assert!(
        capabilities.sandbox.workers_enforced,
        "{:?}",
        capabilities.sandbox
    );
    daemon
        .send(
            2,
            json!({"op":"start","spec":spec_in(&endpoint, workspace.path().to_str().unwrap())}),
        )
        .await;
    assert!(matches!(daemon.next().await.body, BridgeReply::Ack {}));
    daemon
        .send(
            3,
            json!({"op":"send","sessionId":"ses_000001","input":{"turnId":"turn_000001","text":"Try it"}}),
        )
        .await;
    let (approval, kind) = until_approval(&mut daemon).await;
    assert_eq!(kind, EngineApprovalKind::Exec);
    daemon
        .send(4, json!({"op":"answer","sessionId":"ses_000001","turnId":"turn_000001","approvalId":approval,"decision":"approve"}))
        .await;
    let (others, events) = rest_of_turn(&mut daemon, 3).await;
    assert!(matches!(others.as_slice(), [BridgeReply::Ack {}]));
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ToolActivity { tool, ok: Some(false), .. } if tool.as_str() == "builtin.exec")));
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnEnd {
            status: TurnStatus::Completed,
            ..
        })
    ));
    // The follow-up request reached the model transport, which stays outside the sandbox.
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 2);
    let output = bodies[1]["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["type"] == "function_call_output")
        .unwrap()["output"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!output.contains("connected"), "{output}");
    #[cfg(windows)]
    assert!(output.contains("AccessDenied"), "{output}");
    assert!(gateway_state.calls.lock().unwrap().is_empty());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn e3_a_denied_or_interrupted_approval_runs_nothing() {
    let (endpoint, _) = gateway().await;
    let workspace = tempfile::tempdir().unwrap();
    let touch = ["sh", "-c", "echo ran > marker.txt"];
    let (addr, bodies) = responses(vec![
        exec_call(&touch),
        vec![json!({"type":"response.completed","response":{"id":"r2"}})],
        exec_call(&touch),
    ])
    .await;
    let mut daemon = bridge_with_workers(addr);
    daemon
        .send(
            1,
            json!({"op":"start","spec":spec_in(&endpoint, workspace.path().to_str().unwrap())}),
        )
        .await;
    daemon.next().await;
    daemon
        .send(
            2,
            json!({"op":"send","sessionId":"ses_000001","input":{"turnId":"turn_000001","text":"Deny it"}}),
        )
        .await;
    let (approval, _) = until_approval(&mut daemon).await;
    // An answer for another approval or turn is refused and decides nothing.
    daemon
        .send(3, json!({"op":"answer","sessionId":"ses_000001","turnId":"turn_000009","approvalId":approval,"decision":"approve"}))
        .await;
    assert!(
        matches!(daemon.next().await.body, BridgeReply::Error { error } if error.code() == ErrorCode::NotFound)
    );
    daemon
        .send(4, json!({"op":"answer","sessionId":"ses_000001","turnId":"turn_000001","approvalId":approval,"decision":"deny"}))
        .await;
    let (_, events) = rest_of_turn(&mut daemon, 2).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnEnd {
            status: TurnStatus::Completed,
            ..
        })
    ));
    let output = bodies.lock().unwrap()[1]["input"][3]["output"].clone();
    assert_eq!(output, "The runtime declined to run this command.");
    assert!(!workspace.path().join("marker.txt").exists());
    // Interrupted while waiting: the turn ends and a late approval finds nothing to approve.
    daemon
        .send(
            5,
            json!({"op":"send","sessionId":"ses_000001","input":{"turnId":"turn_000002","text":"Again"}}),
        )
        .await;
    let (approval, _) = until_approval(&mut daemon).await;
    daemon
        .send(
            6,
            json!({"op":"interrupt","sessionId":"ses_000001","turnId":"turn_000002"}),
        )
        .await;
    let end = daemon.next().await;
    assert!(matches!(
        end.body,
        BridgeReply::Event {
            event: EngineEvent::TurnEnd {
                status: TurnStatus::Interrupted,
                ..
            },
            ..
        }
    ));
    assert!(matches!(daemon.next().await.body, BridgeReply::Ack {}));
    daemon
        .send(7, json!({"op":"answer","sessionId":"ses_000001","turnId":"turn_000002","approvalId":approval,"decision":"approve"}))
        .await;
    assert!(
        matches!(daemon.next().await.body, BridgeReply::Error { error } if error.code() == ErrorCode::NotFound)
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!workspace.path().join("marker.txt").exists());
}

#[tokio::test]
async fn e2_without_a_worker_sandbox_the_built_in_is_not_offered() {
    let (endpoint, _) = gateway().await;
    let (addr, bodies) = responses(vec![
        exec_call(&["true"]),
        vec![json!({"type":"response.completed","response":{"id":"r2"}})],
    ])
    .await;
    let mut daemon = bridge(addr);
    daemon.send(1, json!({"op":"capabilities"})).await;
    let BridgeReply::Capabilities { capabilities } = daemon.next().await.body else {
        panic!()
    };
    assert!(!capabilities.sandbox.workers_enforced);
    assert!(capabilities.sandbox.detail.contains("disabled"));
    daemon.send(2, json!({"op":"start","spec":spec(&endpoint)})).await;
    daemon.next().await;
    daemon
        .send(
            3,
            json!({"op":"send","sessionId":"ses_000001","input":{"turnId":"turn_000001","text":"Go"}}),
        )
        .await;
    let events = daemon.turn(3).await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::ApprovalRequest { .. }))
    );
    let bodies = bodies.lock().unwrap().clone();
    assert!(
        bodies[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["name"] != "builtin__exec")
    );
    assert_eq!(bodies[1]["input"][3]["output"], "Unknown tool.");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn e1_a_gateway_tool_cannot_shadow_the_built_in_worker() {
    let (addr, _) = responses(Vec::new()).await;
    let (endpoint, _) = gateway_with(vec!["builtin.exec"]).await;
    let mut daemon = bridge_with_workers(addr);
    daemon.send(1, json!({"op":"start","spec":spec(&endpoint)})).await;
    assert!(
        matches!(daemon.next().await.body, BridgeReply::Error { error } if error.code() == ErrorCode::Conflict)
    );
}

#[tokio::test]
async fn sc_30_each_model_keeps_its_own_continuation_and_the_base_survives_a_specialist_turn() {
    let (endpoint, _) = gateway().await;
    let done = |id: &str| {
        vec![
            json!({"type":"response.output_text.delta","delta":id}),
            json!({"type":"response.output_item.done","item":{"type":"message","role":"assistant","content":[{"type":"output_text","text":id}]}}),
            json!({"type":"response.completed","response":{"id":id}}),
        ]
    };
    let (addr, bodies) = responses(vec![done("base-1"), done("sol-1"), done("base-2")]).await;
    let mut daemon = bridge(addr);
    daemon.send(1, json!({"op":"start","spec":spec(&endpoint)})).await;
    daemon.next().await;
    let sol = json!({"family":"sol","modelId":"fixture-sol","effort":"high"});
    let base_key = format!("oc_{}", "a".repeat(40));
    let sol_key = format!("oc_{}", "b".repeat(40));
    for (id, turn, text, model, key) in [
        (2, "turn_000001", "Routine one", None, Some(base_key.clone())),
        (
            3,
            "turn_000002",
            "Analyse deeply",
            Some(sol),
            Some(sol_key.clone()),
        ),
        (4, "turn_000003", "Routine two", None, None),
    ] {
        let mut input = json!({"turnId": turn, "text": text});
        if let Some(m) = model {
            input["model"] = m;
        }
        if let Some(k) = key {
            input["cacheKey"] = json!(k);
        }
        daemon
            .send(id, json!({"op":"send","sessionId":"ses_000001","input":input}))
            .await;
        daemon.turn(id).await;
    }
    let bodies = bodies.lock().unwrap().clone();
    let texts = |b: &Value| -> Vec<String> {
        b["input"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|i| i["content"][0]["text"].as_str().map(str::to_owned))
            .collect()
    };
    assert_eq!(
        (
            bodies[1]["model"].as_str(),
            bodies[1]["reasoning"]["effort"].as_str()
        ),
        (Some("fixture-sol"), Some("high"))
    );
    assert_eq!(
        texts(&bodies[1]),
        ["You are a Chum.", "Analyse deeply"],
        "the specialist starts its own continuation"
    );
    assert_eq!(bodies[2]["model"], "fixture-luna");
    assert_eq!(
        texts(&bodies[2]),
        ["You are a Chum.", "Routine one", "base-1", "Routine two"],
        "the base continuation is intact and holds no specialist turn"
    );
    // SC-29: the base continuation only appends; its earlier input is resent unchanged, in order.
    let first = bodies[0]["input"].as_array().unwrap();
    let later = bodies[2]["input"].as_array().unwrap();
    assert_eq!(&later[..first.len()], &first[..]);
    // ADR-0051: each turn carries the runtime's key for its own continuation, and none when not given.
    assert_eq!(bodies[0]["prompt_cache_key"], base_key.as_str());
    assert_eq!(bodies[1]["prompt_cache_key"], sol_key.as_str());
    assert!(bodies[2].get("prompt_cache_key").is_none());
}

#[tokio::test]
async fn a_runtime_worker_run_needs_a_live_session_and_a_confining_host() {
    let (endpoint, _) = gateway().await;
    let (addr, _) = responses(Vec::new()).await;
    let workspace = tempfile::tempdir().unwrap();
    let mut daemon = bridge(addr);
    daemon
        .send(
            1,
            json!({"op":"run_worker","sessionId":"ses_000001","command":["true"]}),
        )
        .await;
    let BridgeReply::Error { error } = daemon.next().await.body else {
        panic!()
    };
    assert_eq!(error.code(), ErrorCode::NotFound);
    daemon
        .send(
            2,
            json!({"op":"start","spec":spec_in(&endpoint, workspace.path().to_str().unwrap())}),
        )
        .await;
    assert!(matches!(daemon.next().await.body, BridgeReply::Ack {}));
    daemon
        .send(
            3,
            json!({"op":"run_worker","sessionId":"ses_000001","command":["true"]}),
        )
        .await;
    let BridgeReply::Error { error } = daemon.next().await.body else {
        panic!()
    };
    assert_eq!(error.code(), ErrorCode::FailedPrecondition);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_runtime_worker_run_executes_in_the_workspace_without_an_approval_request() {
    let (endpoint, _) = gateway().await;
    let (addr, _) = responses(Vec::new()).await;
    let workspace = tempfile::tempdir().unwrap();
    let mut daemon = bridge_with_workers(addr);
    daemon
        .send(
            1,
            json!({"op":"start","spec":spec_in(&endpoint, workspace.path().to_str().unwrap())}),
        )
        .await;
    assert!(matches!(daemon.next().await.body, BridgeReply::Ack {}));
    daemon
        .send(
            2,
            json!({"op":"run_worker","sessionId":"ses_000001","command":
                ["sh","-c","echo made > out.txt; echo hello; echo warn >&2; echo x > /tmp/x || echo TMP_DENIED; exit 3"]}),
        )
        .await;
    let frame = daemon.next().await;
    assert_eq!(frame.request_id.get(), 2);
    let BridgeReply::WorkerResult { result } = frame.body else {
        panic!("{:?}", frame.body)
    };
    assert_eq!(result.exit_code, Some(3));
    assert!(!result.timed_out);
    assert_eq!(result.stdout, "hello\nTMP_DENIED\n");
    assert!(result.stderr.starts_with("warn\n"), "{}", result.stderr);
    assert_eq!(
        std::fs::read_to_string(workspace.path().join("out.txt")).unwrap(),
        "made\n"
    );
}
