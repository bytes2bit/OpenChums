//! The turn runner: drives one engine turn over the `EngineSession` port, validating every event and
//! answering approval requests through a handler (SPEC §4.3). Plain async code with no runtime of its own.
use crate::*;
use openchums_protocol::*;
use std::sync::Arc;
#[derive(Clone, Debug, PartialEq)]
pub struct ToolActivity {
    pub tool: String,
    pub phase: ToolActivityPhase,
    pub ok: Option<bool>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TurnUsage {
    pub model: ModelSelection,
    pub usage: RawUsage,
    /// The model the provider reported serving (`OpenAI-Model`), when it did (S-092).
    pub served_model: Option<String>,
    /// The subscription quota the response reported, when it did.
    pub quota: Option<QuotaSnapshot>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ApprovalAnswer {
    pub request_id: String,
    pub decision: ApprovalDecision,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TurnResult {
    pub text: String,
    pub tool_activity: Vec<ToolActivity>,
    pub usage: Vec<TurnUsage>,
    pub approvals: Vec<ApprovalAnswer>,
    pub status: TurnStatus,
    pub failure: Option<InferenceFailureMessage>,
    pub continuation_ref: Option<String>,
}
pub type ApprovalHandler = Arc<dyn Fn(EngineEvent) -> BoxFuture<'static, ApprovalDecision> + Send + Sync>;
pub type EventHandler = Arc<dyn Fn(&EngineEvent) + Send + Sync>;
#[derive(Clone, Default)]
pub struct TurnHandlers {
    pub on_approval: Option<ApprovalHandler>,
    pub on_event: Option<EventHandler>,
}
pub fn contract_error(message: &str) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::FailedPrecondition, message).expect("static contract error")
}
pub async fn validated_event(source: &mut dyn EngineEventStream) -> PortResult<Option<EngineEvent>> {
    source
        .next()
        .await?
        .map(|v| serde_json::from_value(v).map_err(|_| contract_error("engine emitted an invalid event")))
        .transpose()
}
pub async fn run_turn(session: &dyn EngineSession, input: TurnInput) -> PortResult<TurnResult> {
    run_turn_with_handlers(session, input, TurnHandlers::default()).await
}
pub async fn run_turn_with_handlers(
    session: &dyn EngineSession,
    input: TurnInput,
    handlers: TurnHandlers,
) -> PortResult<TurnResult> {
    let mut text = String::new();
    let mut deltas = String::new();
    let mut tool_activity = vec![];
    let mut usage = vec![];
    let mut approvals = vec![];
    let mut events = session.send(input);
    while let Some(e) = validated_event(events.as_mut()).await? {
        if let Some(f) = &handlers.on_event {
            f(&e)
        }
        match e {
            EngineEvent::TextDelta { text } => deltas.push_str(&text),
            EngineEvent::Message { text: t } => text.push_str(&t),
            EngineEvent::ToolActivity { tool, phase, ok, .. } => tool_activity.push(ToolActivity {
                tool: tool.to_string(),
                phase,
                ok,
            }),
            EngineEvent::Usage {
                model,
                usage: u,
                served_model,
                quota,
            } => usage.push(TurnUsage {
                model,
                usage: u,
                served_model: served_model.map(|m| m.to_string()),
                quota,
            }),
            e @ EngineEvent::ApprovalRequest { .. } => {
                let EngineEvent::ApprovalRequest { request_id, .. } = &e else {
                    unreachable!()
                };
                let request_id = request_id.to_string();
                let decision = match &handlers.on_approval {
                    Some(f) => f(e).await,
                    None => ApprovalDecision::Deny,
                };
                approvals.push(ApprovalAnswer {
                    request_id: request_id.clone(),
                    decision,
                });
                session.answer_approval(&request_id, decision).await?;
            }
            EngineEvent::TurnEnd {
                status,
                failure,
                continuation_ref,
            } => {
                return Ok(TurnResult {
                    text: if text.is_empty() { deltas } else { text },
                    tool_activity,
                    usage,
                    approvals,
                    status,
                    failure,
                    continuation_ref: continuation_ref
                        .filter(|x| !x.as_str().is_empty())
                        .map(|x| x.to_string()),
                });
            }
        }
    }
    Err(contract_error("the turn ended without a turn_end event"))
}
