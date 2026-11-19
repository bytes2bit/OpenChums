use openchums_core::*;
use openchums_gateway::*;
use openchums_protocol::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
fn tool(name: &str) -> ToolDescriptor {
    ToolDescriptor {
        name: ToolName::new(name).unwrap(),
        description: format!("{name} tool"),
        input_schema: json!({"type":"object","properties":{"path":{"type":"string"}}}),
        effect: Some(EffectClass::Read),
        destination_params: None,
        account: None,
        output_trust: None,
    }
}
fn session(n: u8) -> GatewaySession {
    GatewaySession {
        session_id: SessionId::new(format!("ses_00000{n}")).unwrap(),
        chum_id: ChumId::new(format!("chum_00000{n}")).unwrap(),
        kind: openchums_protocol::SessionKind::Conversation,
        task_id: None,
    }
}
struct Test {
    g: Gateway,
    permitted: Arc<Mutex<BTreeMap<SessionId, Vec<ToolDescriptor>>>>,
    calls: Arc<Mutex<Vec<GatewayCall>>>,
}
async fn fixture() -> Test {
    let permitted = Arc::new(Mutex::new(BTreeMap::from([
        (
            session(1).session_id,
            vec![
                tool("files.write"),
                tool("chum.memory.search"),
                tool("files.read"),
            ],
        ),
        (session(2).session_id, vec![tool("mail.read")]),
    ])));
    let calls = Arc::new(Mutex::new(vec![]));
    let p = permitted.clone();
    let c = calls.clone();
    let g = Gateway::start(GatewayOptions::new(
        Arc::new(move |s| p.lock().unwrap().get(&s.session_id).cloned().unwrap_or_default()),
        Arc::new(move |call| {
            let c = c.clone();
            Box::pin(async move {
                let r = ToolCallResult {
                    content: vec![json!({"type":"text","text":format!("ran {}",call.tool.name)})],
                    is_error: false,
                    structured_content: None,
                };
                c.lock().unwrap().push(call);
                Ok(r)
            })
        }),
    ))
    .await
    .unwrap();
    Test { g, permitted, calls }
}
async fn request(o: &OpenedGatewaySession, method: &str, params: Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(&o.url)
        .bearer_auth(&o.token)
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2025-11-25")
        .json(&json!({"jsonrpc":"2.0","id":2,"method":method,"params":params}))
        .send()
        .await
        .unwrap()
}
async fn rpc(o: &OpenedGatewaySession, method: &str, params: Value) -> Value {
    let r = request(o, method, params).await;
    let status = r.status();
    let body = r.text().await.unwrap();
    assert_eq!(status, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}
async fn names(o: &OpenedGatewaySession) -> Vec<String> {
    let v = rpc(o, "tools/list", json!({})).await;
    v["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("{v}"))
        .iter()
        .map(|t| t["name"].as_str().unwrap().into())
        .collect()
}
#[tokio::test]
async fn binds_loopback_only() {
    let f = fixture().await;
    assert!(f.g.url().starts_with("http://127.0.0.1:"));
    let mut opts = GatewayOptions::new(
        Arc::new(|_| vec![]),
        Arc::new(|_| Box::pin(async { unreachable!() })),
    );
    opts.host = "0.0.0.0".into();
    assert!(Gateway::start(opts).await.is_err());
}
#[tokio::test]
async fn standard_mcp_lists_isolated_sorted_dotted_tools_and_dispatches() {
    let f = fixture().await;
    let a = f.g.open_session(session(1)).unwrap();
    let b = f.g.open_session(session(2)).unwrap();
    assert_eq!(
        names(&a).await,
        ["chum.memory.search", "files.read", "files.write"]
    );
    assert_eq!(names(&b).await, ["mail.read"]);
    let r = rpc(
        &a,
        "tools/call",
        json!({"name":"files.read","arguments":{"path":"a.txt"}}),
    )
    .await;
    assert_eq!(r["result"]["isError"], false);
    let calls = f.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].session, session(1));
    assert_eq!(calls[0].arguments, json!({"path":"a.txt"}));
    assert_eq!(calls[0].capability_version, 1);
}
#[tokio::test]
async fn invisible_call_never_dispatches() {
    let f = fixture().await;
    let a = f.g.open_session(session(1)).unwrap();
    assert_eq!(
        rpc(&a, "tools/call", json!({"name":"mail.read"})).await["result"]["isError"],
        true
    );
    assert!(f.calls.lock().unwrap().is_empty());
}
#[tokio::test]
async fn listing_bytes_stable_across_requests() {
    let f = fixture().await;
    let a = f.g.open_session(session(1)).unwrap();
    let a1 = request(&a, "tools/list", json!({})).await.bytes().await.unwrap();
    let a2 = request(&a, "tools/list", json!({})).await.bytes().await.unwrap();
    assert_eq!(a1, a2);
}
#[tokio::test]
async fn missing_wrong_other_and_unknown_session_tokens_all_401() {
    let f = fixture().await;
    let a = f.g.open_session(session(1)).unwrap();
    let b = f.g.open_session(session(2)).unwrap();
    let c = reqwest::Client::new();
    for token in [None, Some("wrong-token-wrong-token"), Some(b.token.as_str())] {
        let mut r = c.post(&a.url);
        if let Some(token) = token {
            r = r.bearer_auth(token);
        }
        let response = r.send().await.unwrap();
        assert_eq!(response.status(), 401);
        assert_eq!(
            response.headers()["www-authenticate"],
            "Bearer realm=\"openchums-gateway\""
        );
    }
    assert_eq!(
        c.post(format!("{}/mcp/ses_999999", f.g.url()))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        c.get(format!("{}/other", f.g.url()))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    let r = c.get(&a.url).bearer_auth(a.token).send().await.unwrap();
    assert_eq!(r.status(), 405);
    assert_eq!(r.headers()["allow"], "POST");
}
#[tokio::test]
async fn non_loopback_host_is_403() {
    let f = fixture().await;
    let a = f.g.open_session(session(1)).unwrap();
    let r = reqwest::Client::new()
        .post(&a.url)
        .bearer_auth(a.token)
        .header("Host", "evil.example")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
}
#[tokio::test]
async fn close_revokes_immediately() {
    let f = fixture().await;
    let a = f.g.open_session(session(1)).unwrap();
    assert_eq!(names(&a).await.len(), 3);
    f.g.close_session(&session(1).session_id);
    assert_eq!(request(&a, "tools/list", json!({})).await.status(), 401);
}
#[tokio::test]
async fn revoked_tool_disappears_while_prefix_version_stays() {
    let f = fixture().await;
    let a = f.g.open_session(session(1)).unwrap();
    f.permitted
        .lock()
        .unwrap()
        .get_mut(&session(1).session_id)
        .unwrap()
        .retain(|t| t.name.as_str() != "files.write");
    assert_eq!(
        rpc(
            &a,
            "tools/call",
            json!({"name":"files.write","arguments":{"path":"x"}})
        )
        .await["result"]["isError"],
        true
    );
    assert!(f.calls.lock().unwrap().is_empty());
    assert!(!names(&a).await.contains(&"files.write".into()));
    assert_eq!(f.g.surface(&session(1).session_id).unwrap().version, 1);
    assert_eq!(a.surface.tools.len(), 3);
}
#[tokio::test]
async fn additions_require_refresh_and_unchanged_refresh_reuses_version() {
    let f = fixture().await;
    let a = f.g.open_session(session(1)).unwrap();
    f.permitted
        .lock()
        .unwrap()
        .get_mut(&session(1).session_id)
        .unwrap()
        .push(tool("calendar.list"));
    assert!(!names(&a).await.contains(&"calendar.list".into()));
    assert_eq!(
        rpc(&a, "tools/call", json!({"name":"calendar.list"})).await["result"]["isError"],
        true
    );
    let v2 = f.g.refresh_capabilities(&session(1).session_id).unwrap();
    assert_eq!(v2.version, 2);
    assert_ne!(v2.schema_hash, a.surface.schema_hash);
    assert!(names(&a).await.contains(&"calendar.list".into()));
    assert_eq!(
        rpc(&a, "tools/call", json!({"name":"calendar.list"})).await["result"]["isError"],
        false
    );
    assert_eq!(f.calls.lock().unwrap().last().unwrap().capability_version, 2);
    assert_eq!(f.g.refresh_capabilities(&session(1).session_id).unwrap(), v2);
}
#[tokio::test]
async fn inv_05_token_registered_for_redaction() {
    let f = fixture().await;
    let a = f.g.open_session(session(1)).unwrap();
    assert_eq!(
        openchums_util::redact(&format!("token={}", a.token)),
        "token=[REDACTED]"
    );
    assert_eq!(
        base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, &a.token)
            .unwrap()
            .len(),
        32
    );
}
#[tokio::test]
async fn stateless_json_and_no_tool_list_notifications() {
    let f = fixture().await;
    let a = f.g.open_session(session(1)).unwrap();
    let r = request(
        &a,
        "initialize",
        json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}),
    )
    .await;
    assert_eq!(r.status(), 200);
    assert!(
        r.headers()["content-type"]
            .to_str()
            .unwrap()
            .contains("application/json")
    );
    assert!(!r.headers().contains_key("mcp-session-id"));
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["result"]["capabilities"]["tools"]["listChanged"], false);
}
