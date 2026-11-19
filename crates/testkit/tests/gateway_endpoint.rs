//! The original S-050 E1 assertion crosses the real MCP endpoint independently of the policy pipeline.
use openchums_core::*;
use openchums_engine::*;
use openchums_gateway::*;
use openchums_protocol::*;
use serde_json::json;
use std::sync::{Arc, Mutex};
#[tokio::test]
async fn inv_01_e1_fake_engine_reaches_read_tool_only_through_gateway() {
    let calls = Arc::new(Mutex::new(Vec::<GatewayCall>::new()));
    let recorded = calls.clone();
    let tool = ToolDescriptor {
        name: ToolName::new("files.read").unwrap(),
        description: "read file".into(),
        input_schema: json!({"type":"object","properties":{"path":{"type":"string"}}}),
        effect: Some(EffectClass::Read),
        destination_params: Some(vec!["path".into()]),
        account: None,
        output_trust: None,
    };
    let gateway = Gateway::start(GatewayOptions::new(
        Arc::new(move |_| vec![tool.clone()]),
        Arc::new(move |call| {
            recorded.lock().unwrap().push(call);
            Box::pin(async {
                Ok(ToolCallResult {
                    content: vec![json!({"type":"text","text":"read in.csv"})],
                    is_error: false,
                    structured_content: Some(json!({"rows":12})),
                })
            })
        }),
    ))
    .await
    .unwrap();
    let session = GatewaySession {
        session_id: SessionId::new("ses_000001").unwrap(),
        chum_id: ChumId::new("chum_000001").unwrap(),
        kind: openchums_protocol::SessionKind::Task,
        task_id: Some(TaskId::new("task_000001").unwrap()),
    };
    let opened = gateway.open_session(session.clone()).unwrap();
    let engine = FakeEngine::new(FakeEngineOptions {
        script: constant_script(vec![
            FakeStep::Call {
                tool: "files.read".into(),
                args: json!({"path":"in.csv"}).as_object().unwrap().clone(),
            },
            FakeStep::Say("done".into()),
        ]),
        invoke_tool: Some(mcp_tool_invoker()),
        ..Default::default()
    });
    let spec:SessionSpec=serde_json::from_value(json!({"sessionId":session.session_id,"chumId":session.chum_id,"kind":"task","model":{"family":"luna","modelId":"gpt-6-luna","effort":"medium"},"prefix":{"text":"p","hash":"a".repeat(64)},"gateway":{"url":opened.url,"token":opened.token},"workspaceDir":"/tmp/ws"})).unwrap();
    let engine_session = engine.start_session(spec).await.unwrap();
    let result = run_turn(
        engine_session.as_ref(),
        TurnInput {
            turn_id: TurnId::new("turn_000001").unwrap(),
            text: "go".into(),
            model: None,
            cache_key: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        result.tool_activity.last(),
        Some(&ToolActivity {
            tool: "files.read".into(),
            phase: ToolActivityPhase::Finished,
            ok: Some(true)
        })
    );
    assert!(result.text.contains("done"));
    {
        let calls = calls.lock().unwrap();
        assert_eq!(
            calls.iter().map(|c| c.tool.name.as_str()).collect::<Vec<_>>(),
            vec!["files.read"]
        );
        assert_eq!(calls[0].arguments, json!({"path":"in.csv"}));
        assert_eq!(calls[0].capability_version, 1);
        assert_eq!(calls[0].session, session);
    }
    engine_session.close().await.unwrap();
    gateway.stop().await;
}
