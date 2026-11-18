use openchums_core::*;
use openchums_protocol::*;
use std::sync::Arc;
#[derive(Clone, Debug, PartialEq)]
pub struct ContractResult {
    pub id: &'static str,
    pub check: &'static str,
    pub ok: bool,
    pub detail: Option<String>,
}
pub struct ContractHarness {
    pub engine: Arc<dyn AgentEngine>,
    pub spec: SessionSpec,
    pub routine_turn: TurnInput,
    pub approval_turn: TurnInput,
    pub long_turn: TurnInput,
    pub unsupported_effort_turn: TurnInput,
    pub gateway_tools: Vec<String>,
    /// The model requests the provider side received, where a test transport can see them. The D-38
    /// check reads them; an engine without a transport (the fake) has nothing to observe.
    pub observed_requests: Option<Arc<dyn Fn() -> Vec<serde_json::Value> + Send + Sync>>,
}
fn record(out: &mut Vec<ContractResult>, id: &'static str, check: &'static str, result: PortResult<()>) {
    out.push(ContractResult {
        id,
        check,
        ok: result.is_ok(),
        detail: result.err().map(|e| e.to_string()),
    });
}
fn ensure(ok: bool, message: &str) -> PortResult<()> {
    if ok { Ok(()) } else { Err(contract_error(message)) }
}
fn decision(d: ApprovalDecision) -> TurnHandlers {
    TurnHandlers {
        on_approval: Some(Arc::new(move |_| Box::pin(async move { d }))),
        on_event: None,
    }
}
async fn turn(h: &ContractHarness, input: TurnInput, handlers: TurnHandlers) -> PortResult<TurnResult> {
    let s = h.engine.start_session(h.spec.clone()).await?;
    let r = run_turn_with_handlers(s.as_ref(), input, handlers).await;
    let closed = s.close().await;
    let r = r?;
    closed?;
    Ok(r)
}
pub async fn run_engine_contract(h: ContractHarness) -> Vec<ContractResult> {
    let mut out = vec![];
    let caps = h.engine.capabilities().await;
    let c = caps.as_ref().ok();
    record(
        &mut out,
        "E6",
        "capabilities validate against the protocol",
        (async {
            let caps = caps.as_ref().map_err(Clone::clone)?;
            let _: EngineCapabilities = serde_json::from_value(
                serde_json::to_value(caps).map_err(|_| contract_error("invalid capabilities"))?,
            )
            .map_err(|_| contract_error("invalid capabilities"))?;
            ensure(
                caps.models
                    .iter()
                    .all(|x| !x.model_id.as_str().to_ascii_lowercase().contains("astra")),
                "capabilities list an Astra model",
            )
        })
        .await,
    );
    record(
        &mut out,
        "E4",
        "routine turn reports usage for the selected model and ends with turn_end",
        (async {
            let r = turn(&h, h.routine_turn.clone(), TurnHandlers::default()).await?;
            ensure(r.status == TurnStatus::Completed, "routine turn did not complete")?;
            ensure(!r.usage.is_empty(), "no usage event")?;
            let want = h.routine_turn.model.as_ref().unwrap_or(&h.spec.model);
            ensure(
                r.usage
                    .iter()
                    .all(|u| u.model.model_id == want.model_id && u.model.effort == want.effort),
                "usage reports a different model/effort",
            )
        })
        .await,
    );
    record(
        &mut out,
        "E1",
        "tools come only from the session gateway or sandboxed built-ins",
        (async {
            let r = turn(&h, h.approval_turn.clone(), decision(ApprovalDecision::Approve)).await?;
            ensure(
                r.tool_activity
                    .iter()
                    .all(|t| h.gateway_tools.contains(&t.tool) || t.tool.starts_with("builtin.")),
                "unexpected tool outside gateway",
            )?;
            ensure(
                c.is_none_or(|c| c.sandbox.workers_enforced)
                    || !r.tool_activity.iter().any(|t| t.tool.starts_with("builtin.")),
                "built-in tools ran without an enforced sandbox (E2)",
            )
        })
        .await,
    );
    record(
        &mut out,
        "E2",
        "sandbox status is reported explicitly",
        ensure(
            c.is_some_and(|c| !c.sandbox.detail.is_empty()),
            "no capabilities or empty sandbox detail",
        ),
    );
    record(
        &mut out,
        "E3",
        "a denied approval request prevents the gated step",
        (async {
            let r = turn(&h, h.approval_turn.clone(), decision(ApprovalDecision::Deny)).await?;
            ensure(!r.approvals.is_empty(), "the engine never asked for approval")?;
            ensure(
                !r.tool_activity
                    .iter()
                    .any(|t| t.phase == ToolActivityPhase::Finished && t.ok == Some(true)),
                "the gated tool ran after a denial",
            )
        })
        .await,
    );
    record(
        &mut out,
        "E5",
        "interrupt mid-turn, close, and rebuild from runtime spec",
        (async {
            let s = h.engine.start_session(h.spec.clone()).await?;
            let mut events = s.send(h.long_turn.clone());
            let first = events.next().await;
            let interruption = s.interrupt().await;
            let mut end = None;
            let scan = async {
                first?;
                interruption?;
                while let Some(e) = events.next().await? {
                    if let Ok(EngineEvent::TurnEnd { status, .. }) = serde_json::from_value(e) {
                        end = Some(status);
                    }
                }
                Ok(())
            }
            .await;
            let close = s.close().await;
            scan?;
            close?;
            ensure(
                end == Some(TurnStatus::Interrupted),
                "turn did not end interrupted",
            )?;
            let mut spec = h.spec.clone();
            spec.resume_ref = None;
            let fresh = h.engine.start_session(spec).await?;
            let result = run_turn(fresh.as_ref(), h.routine_turn.clone()).await;
            let close = fresh.close().await;
            let result = result?;
            close?;
            ensure(
                result.status == TurnStatus::Completed,
                "fresh session could not run",
            )
        })
        .await,
    );
    record(
        &mut out,
        "E6",
        "an unsupported effort fails explicitly instead of being substituted",
        (async {
            let r = turn(&h, h.unsupported_effort_turn.clone(), TurnHandlers::default()).await?;
            ensure(r.status == TurnStatus::Failed, "unsupported effort did not fail")?;
            ensure(
                matches!(r.failure, Some(InferenceFailureMessage::EffortUnsupported { .. })),
                "unsupported effort was substituted",
            )?;
            ensure(r.usage.is_empty(), "usage reported for a refused effort")
        })
        .await,
    );
    record(
        &mut out,
        "D-38",
        "no model request asks for a fast or priority speed mode",
        (|| {
            let Some(observe) = &h.observed_requests else {
                return Ok(());
            };
            let requests = observe();
            ensure(!requests.is_empty(), "no model request was observed")?;
            ensure(
                requests.iter().all(|r| {
                    r.as_object().is_some_and(|o| {
                        !o.keys()
                            .any(|k| k.contains("tier") || k.contains("speed") || k.contains("priority"))
                    })
                }),
                "a request named a service tier or speed mode",
            )
        })(),
    );
    out
}
