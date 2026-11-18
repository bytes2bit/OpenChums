use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
fn spec() -> SessionSpec {
    serde_json::from_value(json!({"sessionId":"ses_000001","chumId":"chum_000001","kind":"task","model":{"family":"luna","modelId":"gpt-6-luna","effort":"medium"},"prefix":{"text":"# Runtime instructions\nBe careful.","hash":"a".repeat(64)},"gateway":{"url":"http://127.0.0.1:1/mcp/ses_000001","token":"t".repeat(32)},"workspaceDir":"/tmp/ws"})).unwrap()
}
fn turn(text: &str) -> TurnInput {
    TurnInput {
        turn_id: TurnId::new("turn_000001").unwrap(),
        text: text.into(),
        model: None,
        cache_key: None,
    }
}
fn script() -> FakeScript {
    Arc::new(|input, _| match input.text.as_str() {
        "approval" => vec![FakeStep::Approve {
            kind: EngineApprovalKind::Exec,
            summary: "write report".into(),
            on_approve: vec![FakeStep::Call {
                tool: "files.write".into(),
                args: JsonObject::new(),
            }],
        }],
        "long" => vec![FakeStep::Say("x".repeat(400))],
        _ => vec![FakeStep::Say("Twelve reports have arrived.".into())],
    })
}
fn engine() -> FakeEngine {
    FakeEngine::new(FakeEngineOptions {
        script: script(),
        invoke_tool: Some(Arc::new(|_, _, _| {
            Box::pin(async {
                InvocationResult {
                    ok: true,
                    result: json!("written"),
                }
            })
        })),
        ..Default::default()
    })
}
fn harness(engine: Arc<dyn AgentEngine>) -> ContractHarness {
    let mut unsupported = turn("hello");
    unsupported.model = Some(ModelSelection {
        effort: Effort::new("ultra").unwrap(),
        ..spec().model
    });
    ContractHarness {
        engine,
        spec: spec(),
        routine_turn: turn("hello"),
        approval_turn: turn("approval"),
        long_turn: turn("long"),
        unsupported_effort_turn: unsupported,
        gateway_tools: vec!["files.write".into()],
        observed_requests: None,
    }
}
#[tokio::test]
async fn conforming_engine_passes_all_e1_through_e6_checks() {
    let r = run_engine_contract(harness(Arc::new(engine()))).await;
    assert!(r.iter().all(|x| x.ok), "{r:#?}");
    let mut ids = r.iter().map(|r| r.id).collect::<Vec<_>>();
    ids.sort();
    ids.dedup();
    assert_eq!(ids, vec!["D-38", "E1", "E2", "E3", "E4", "E5", "E6"]);
}
#[derive(Clone, Copy)]
enum Defect {
    Invalid,
    SelfApprove,
    Substitute,
    Foreign,
}
struct Defective {
    inner: FakeEngine,
    defect: Defect,
}
struct DefectiveSession {
    inner: Box<dyn EngineSession>,
    defect: Defect,
}
struct DefectiveStream {
    inner: Box<dyn EngineEventStream>,
    defect: Defect,
    first: bool,
}
impl AgentEngine for Defective {
    fn capabilities(&self) -> BoxFuture<'_, PortResult<EngineCapabilities>> {
        self.inner.capabilities()
    }
    fn start_session(&self, s: SessionSpec) -> BoxFuture<'_, PortResult<Box<dyn EngineSession>>> {
        Box::pin(async move {
            Ok(Box::new(DefectiveSession {
                inner: self.inner.start_session(s).await?,
                defect: self.defect,
            }) as Box<dyn EngineSession>)
        })
    }
}
impl EngineSession for DefectiveSession {
    fn send(&self, mut t: TurnInput) -> Box<dyn EngineEventStream> {
        if matches!(self.defect, Defect::Substitute)
            && t.model.as_ref().is_some_and(|m| m.effort.as_str() == "ultra")
        {
            t.model.as_mut().unwrap().effort = Effort::new("medium").unwrap();
        }
        Box::new(DefectiveStream {
            inner: self.inner.send(t),
            defect: self.defect,
            first: true,
        })
    }
    fn answer_approval(&self, id: &str, d: ApprovalDecision) -> BoxFuture<'_, PortResult<()>> {
        self.inner.answer_approval(
            id,
            if matches!(self.defect, Defect::SelfApprove) {
                ApprovalDecision::Approve
            } else {
                d
            },
        )
    }
    fn interrupt(&self) -> BoxFuture<'_, PortResult<()>> {
        self.inner.interrupt()
    }
    fn close(&self) -> BoxFuture<'_, PortResult<()>> {
        self.inner.close()
    }
}
impl EngineEventStream for DefectiveStream {
    fn next(&mut self) -> BoxFuture<'_, PortResult<Option<Value>>> {
        Box::pin(async move {
            if self.first && matches!(self.defect, Defect::Invalid) {
                self.first = false;
                return Ok(Some(json!({"type":"telepathy"})));
            }
            let mut e = self.inner.next().await?;
            if matches!(self.defect, Defect::Foreign)
                && let Some(v) = e.as_mut()
                && v["type"] == "tool_activity"
            {
                v["tool"] = json!("shell.exec");
            }
            Ok(e)
        })
    }
}
async fn catches(defect: Defect, id: &str) {
    let r = run_engine_contract(harness(Arc::new(Defective {
        inner: engine(),
        defect,
    })))
    .await;
    assert!(r.iter().any(|r| r.id == id && !r.ok), "{r:#?}");
}
#[tokio::test]
async fn defective_invalid_event_fails_e4() {
    catches(Defect::Invalid, "E4").await
}
#[tokio::test]
async fn defective_self_approval_fails_e3() {
    catches(Defect::SelfApprove, "E3").await
}
#[tokio::test]
async fn defective_effort_substitution_fails_e6() {
    catches(Defect::Substitute, "E6").await
}
#[tokio::test]
async fn defective_foreign_tool_fails_e1() {
    catches(Defect::Foreign, "E1").await
}
#[tokio::test]
async fn runner_denies_approval_by_default_and_folds_deltas() {
    let e = engine();
    let s = e.start_session(spec()).await.unwrap();
    let r = run_turn(s.as_ref(), turn("approval")).await.unwrap();
    assert_eq!(
        r.approvals,
        vec![ApprovalAnswer {
            request_id: "turn_000001-a1".into(),
            decision: ApprovalDecision::Deny
        }]
    );
    assert!(r.tool_activity.is_empty());
    let r = run_turn(s.as_ref(), turn("hello")).await.unwrap();
    assert_eq!(r.text, "Twelve reports have arrived.");
    let deltas = RawSession(vec![
        json!({"type":"text_delta","text":"chunk0 "}),
        json!({"type":"turn_end","status":"completed"}),
    ]);
    assert_eq!(run_turn(&deltas, turn("hello")).await.unwrap().text, "chunk0 ");
}
#[tokio::test]
async fn injected_tools_receive_args_and_record_turns() {
    let invoked = Arc::new(Mutex::new(vec![]));
    let saved = invoked.clone();
    let e = FakeEngine::new(FakeEngineOptions {
        script: constant_script(vec![
            FakeStep::Call {
                tool: "chum.memory.search".into(),
                args: json!({"query":"inputs"}).as_object().unwrap().clone(),
            },
            FakeStep::Say("done".into()),
        ]),
        invoke_tool: Some(Arc::new(move |s, t, a| {
            saved.lock().unwrap().push((s.session_id, t, a));
            Box::pin(async {
                InvocationResult {
                    ok: true,
                    result: json!([]),
                }
            })
        })),
        ..Default::default()
    });
    let s = e.start_session(spec()).await.unwrap();
    let r = run_turn(s.as_ref(), turn("go")).await.unwrap();
    assert_eq!(
        *invoked.lock().unwrap(),
        vec![(
            spec().session_id,
            "chum.memory.search".into(),
            json!({"query":"inputs"}).as_object().unwrap().clone()
        )]
    );
    assert_eq!(
        r.tool_activity.iter().map(|t| t.phase).collect::<Vec<_>>(),
        vec![ToolActivityPhase::Started, ToolActivityPhase::Finished]
    );
    assert_eq!(r.text, "done");
    assert_eq!(
        e.calls(),
        vec![FakeCall {
            session_id: spec().session_id,
            turn_id: turn("go").turn_id,
            text: "go".into(),
            model_id: "gpt-6-luna".into(),
            effort: Effort::new("medium").unwrap()
        }]
    );
    s.close().await.unwrap();
    assert!(e.closed_sessions().contains(&spec().session_id));
}
#[tokio::test]
async fn e4_unreported_counters_are_absent() {
    let e = engine();
    let s = e.start_session(spec()).await.unwrap();
    let r = run_turn(s.as_ref(), turn("hello")).await.unwrap();
    let u = &r.usage[0].usage;
    assert!(u.input_tokens.unwrap().get() > 0);
    assert!(u.cached_input_tokens.is_none());
    assert!(u.reasoning_tokens.is_none());
    assert!(u.cache_write_tokens.is_none());
}
#[tokio::test]
async fn sc_31_expired_auth_unentitled_model_and_limits_fail_explicitly() {
    let mut caps = fake_capabilities();
    caps.auth = EngineAuth {
        method: AuthMethod::Chatgpt,
        state: AuthState::Expired,
    };
    let e = FakeEngine::new(FakeEngineOptions {
        capabilities: Some(caps),
        ..Default::default()
    });
    let s = e.start_session(spec()).await.unwrap();
    assert_eq!(
        run_turn(s.as_ref(), turn("hello")).await.unwrap().failure,
        Some(InferenceFailureMessage::AuthRequired { detail: None })
    );
    let e = engine();
    let s = e.start_session(spec()).await.unwrap();
    let mut t = turn("hello");
    t.model = Some(ModelSelection {
        family: ModelFamily::Sol,
        model_id: NonEmpty::new("gpt-6.1-astra").unwrap(),
        effort: Effort::new("high").unwrap(),
    });
    assert_eq!(
        run_turn(s.as_ref(), t).await.unwrap().failure,
        Some(InferenceFailureMessage::ModelNotEntitled {
            model: "gpt-6.1-astra".into()
        })
    );
    let e = FakeEngine::new(FakeEngineOptions {
        script: constant_script(vec![FakeStep::Fail(InferenceFailureMessage::UsageLimit {
            resets_at: Some(NonNegInt::new(5).unwrap()),
        })]),
        ..Default::default()
    });
    let s = e.start_session(spec()).await.unwrap();
    let r = run_turn(s.as_ref(), turn("x")).await.unwrap();
    assert_eq!(r.status, TurnStatus::Failed);
    assert_eq!(
        r.failure,
        Some(InferenceFailureMessage::UsageLimit {
            resets_at: Some(NonNegInt::new(5).unwrap())
        })
    );
}
#[tokio::test]
async fn e3_answers_are_buffered_before_engine_starts_waiting() {
    let e = engine();
    let s = e.start_session(spec()).await.unwrap();
    let mut events = s.send(turn("approval"));
    assert_eq!(events.next().await.unwrap().unwrap()["type"], "approval_request");
    s.answer_approval("turn_000001-a1", ApprovalDecision::Approve)
        .await
        .unwrap();
    let remaining = tokio::time::timeout(std::time::Duration::from_millis(100), async {
        let mut e = vec![];
        while let Some(v) = events.next().await.unwrap() {
            e.push(v);
        }
        e
    })
    .await
    .unwrap();
    assert!(
        remaining
            .iter()
            .any(|x| x["type"] == "tool_activity" && x["phase"] == "finished" && x["ok"] == true)
    );
}
#[tokio::test]
async fn reported_cache_and_reasoning_counters_and_usage_override_are_preserved() {
    let e = FakeEngine::new(FakeEngineOptions {
        reports: FakeReports {
            cached_input_tokens: true,
            reasoning_tokens: true,
        },
        ..Default::default()
    });
    let s = e.start_session(spec()).await.unwrap();
    let first = run_turn(s.as_ref(), turn("one")).await.unwrap();
    let second = run_turn(s.as_ref(), turn("two")).await.unwrap();
    assert_eq!(first.usage[0].usage.cached_input_tokens.unwrap().get(), 0);
    assert!(second.usage[0].usage.cached_input_tokens.unwrap().get() > 0);
    assert_eq!(second.usage[0].usage.reasoning_tokens.unwrap().get(), 0);
    let override_usage = RawUsage {
        output_tokens: Some(NonNegInt::new(7).unwrap()),
        ..Default::default()
    };
    let e = FakeEngine::new(FakeEngineOptions {
        script: constant_script(vec![FakeStep::Wait(0), FakeStep::Usage(override_usage.clone())]),
        ..Default::default()
    });
    let s = e.start_session(spec()).await.unwrap();
    assert_eq!(
        run_turn(s.as_ref(), turn("go")).await.unwrap().usage[0].usage,
        override_usage
    );
}
struct Endless;
impl EngineEventStream for Endless {
    fn next(&mut self) -> BoxFuture<'_, PortResult<Option<Value>>> {
        Box::pin(async { Ok(None) })
    }
}
struct NoEnd;
impl EngineSession for NoEnd {
    fn send(&self, _: TurnInput) -> Box<dyn EngineEventStream> {
        Box::new(Endless)
    }
    fn answer_approval(&self, _: &str, _: ApprovalDecision) -> BoxFuture<'_, PortResult<()>> {
        Box::pin(async { Ok(()) })
    }
    fn interrupt(&self) -> BoxFuture<'_, PortResult<()>> {
        Box::pin(async { Ok(()) })
    }
    fn close(&self) -> BoxFuture<'_, PortResult<()>> {
        Box::pin(async { Ok(()) })
    }
}
#[tokio::test]
async fn runner_rejects_stream_missing_turn_end() {
    assert_eq!(
        run_turn(&NoEnd, turn("x")).await.unwrap_err().code(),
        ErrorCode::FailedPrecondition
    );
}

struct RawSession(Vec<Value>);
struct RawStream(std::collections::VecDeque<Value>);
impl EngineEventStream for RawStream {
    fn next(&mut self) -> BoxFuture<'_, PortResult<Option<Value>>> {
        Box::pin(async move { Ok(self.0.pop_front()) })
    }
}
impl EngineSession for RawSession {
    fn send(&self, _: TurnInput) -> Box<dyn EngineEventStream> {
        Box::new(RawStream(self.0.clone().into()))
    }
    fn answer_approval(&self, _: &str, _: ApprovalDecision) -> BoxFuture<'_, PortResult<()>> {
        Box::pin(async { Ok(()) })
    }
    fn interrupt(&self) -> BoxFuture<'_, PortResult<()>> {
        Box::pin(async { Ok(()) })
    }
    fn close(&self) -> BoxFuture<'_, PortResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn inv_07_interrupt_and_close_unblock_pending_approval_without_external_steps() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for close in [false, true] {
        let calls = Arc::new(AtomicUsize::new(0));
        let recorded = calls.clone();
        let engine = FakeEngine::new(FakeEngineOptions {
            script: constant_script(vec![FakeStep::Approve {
                kind: EngineApprovalKind::Exec,
                summary: "write report".into(),
                on_approve: vec![FakeStep::Call {
                    tool: "files.write".into(),
                    args: JsonObject::new(),
                }],
            }]),
            invoke_tool: Some(Arc::new(move |_, _, _| {
                recorded.fetch_add(1, Ordering::SeqCst);
                Box::pin(async {
                    InvocationResult {
                        ok: true,
                        result: json!("ran"),
                    }
                })
            })),
            ..Default::default()
        });
        let session = engine.start_session(spec()).await.unwrap();
        let mut events = session.send(turn("approval"));
        assert_eq!(events.next().await.unwrap().unwrap()["type"], "approval_request");
        let waiting = tokio::spawn(async move { events.next().await });
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert!(!waiting.is_finished());
        if close {
            session.close().await.unwrap();
        } else {
            session.interrupt().await.unwrap();
        }
        let event = tokio::time::timeout(std::time::Duration::from_millis(100), waiting)
            .await
            .expect("approval waiter must stop after interruption or close")
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(event["type"], "turn_end");
        assert_eq!(event["status"], "interrupted");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }
}
#[tokio::test]
async fn d_38_a_request_naming_a_speed_tier_fails_the_contract() {
    let mut h = harness(Arc::new(engine()));
    h.observed_requests = Some(Arc::new(|| {
        vec![json!({"model": "gpt-6-luna", "service_tier": "priority", "reasoning": {"effort": "medium"}})]
    }));
    let r = run_engine_contract(h).await;
    let d38 = r.iter().find(|x| x.id == "D-38").unwrap();
    assert!(!d38.ok);
    let mut h = harness(Arc::new(engine()));
    h.observed_requests = Some(Arc::new(|| {
        vec![json!({"model": "gpt-6-luna", "reasoning": {"effort": "medium"}})]
    }));
    assert!(run_engine_contract(h).await.iter().all(|x| x.ok));
}
