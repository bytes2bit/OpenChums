use openchums_core::*;
use openchums_protocol::*;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex},
};
use tokio::sync::Notify;
#[derive(Clone, Debug)]
pub enum FakeStep {
    Say(String),
    Call {
        tool: String,
        args: JsonObject,
    },
    Approve {
        kind: EngineApprovalKind,
        summary: String,
        on_approve: Vec<FakeStep>,
    },
    Fail(InferenceFailureMessage),
    Usage(RawUsage),
    /// Usage with what the provider adds: the model it served and the quota it reported.
    Served {
        usage: RawUsage,
        served_model: Option<String>,
        quota: Option<QuotaSnapshot>,
    },
    Wait(u64),
}
#[derive(Clone, Debug)]
pub struct FakeTurnContext {
    pub spec: SessionSpec,
    pub turn_index: usize,
    pub tool_results: Vec<Value>,
}
pub type FakeScript = Arc<dyn Fn(&TurnInput, &FakeTurnContext) -> Vec<FakeStep> + Send + Sync>;
#[derive(Clone, Debug)]
pub struct InvocationResult {
    pub ok: bool,
    pub result: Value,
}
pub type ToolInvoker =
    Arc<dyn Fn(SessionSpec, String, JsonObject) -> BoxFuture<'static, InvocationResult> + Send + Sync>;
#[derive(Clone, Default)]
pub struct FakeReports {
    pub cached_input_tokens: bool,
    pub reasoning_tokens: bool,
}
/// Stands in for the sandboxed worker: what a run of `command` in the session's workspace returns.
pub type FakeWorker = Arc<dyn Fn(&SessionSpec, &[String]) -> WorkerResult + Send + Sync>;
#[derive(Clone)]
pub struct FakeEngineOptions {
    pub script: FakeScript,
    pub invoke_tool: Option<ToolInvoker>,
    pub capabilities: Option<EngineCapabilities>,
    pub reports: FakeReports,
    /// `None`: the fake engine runs no workers, as its capabilities say.
    pub worker: Option<FakeWorker>,
}
impl Default for FakeEngineOptions {
    fn default() -> Self {
        Self {
            script: constant_script(vec![FakeStep::Say("ok".into())]),
            invoke_tool: None,
            capabilities: None,
            reports: FakeReports::default(),
            worker: None,
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct FakeCall {
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub text: String,
    pub model_id: String,
    pub effort: Effort,
}
#[derive(Clone)]
pub struct FakeEngine {
    opts: FakeEngineOptions,
    caps: EngineCapabilities,
    calls: Arc<Mutex<Vec<FakeCall>>>,
    closed_sessions: Arc<Mutex<BTreeSet<SessionId>>>,
}
pub fn fake_capabilities() -> EngineCapabilities {
    serde_json::from_value(json!({"engine":"fake","protocolVersion":ISOLATED_ROUTING_ENGINE_VERSION,"auth":{"method":"none","state":"not_applicable"},"models":[{"family":"luna","modelId":"gpt-6-luna","efforts":["low","medium","high"],"defaultEffort":"medium"},{"family":"terra","modelId":"gpt-6.1-terra","efforts":["medium","high","xhigh"],"defaultEffort":"high"},{"family":"sol","modelId":"gpt-6.1-sol","efforts":["medium","high","xhigh"],"defaultEffort":"high"}],"cache":{"promptCacheKey":"unsupported","explicitBreakpoints":"unsupported","retention":"unsupported","appendedEffortUpdate":"unsupported"},"usageMetrics":{"inputTokens":true,"cachedInputTokens":false,"cacheWriteTokens":false,"outputTokens":true,"reasoningTokens":false,"quota":false},"sandbox":{"workersEnforced":false,"detail":"fake engine: no shell, file or script workers; built-in tools are disabled"}})).expect("fake capabilities")
}
pub fn constant_script(steps: Vec<FakeStep>) -> FakeScript {
    Arc::new(move |_, _| steps.clone())
}
impl FakeEngine {
    pub fn new(opts: FakeEngineOptions) -> Self {
        let caps = opts.capabilities.clone().unwrap_or_else(fake_capabilities);
        Self {
            opts,
            caps,
            calls: Default::default(),
            closed_sessions: Default::default(),
        }
    }
    pub fn calls(&self) -> Vec<FakeCall> {
        self.calls.lock().unwrap().clone()
    }
    pub fn closed_sessions(&self) -> BTreeSet<SessionId> {
        self.closed_sessions.lock().unwrap().clone()
    }
}
impl AgentEngine for FakeEngine {
    fn capabilities(&self) -> BoxFuture<'_, PortResult<EngineCapabilities>> {
        Box::pin(async { Ok(self.caps.clone()) })
    }
    fn start_session(&self, spec: SessionSpec) -> BoxFuture<'_, PortResult<Box<dyn EngineSession>>> {
        Box::pin(async move {
            Ok(Box::new(FakeSession {
                engine: self.clone(),
                spec,
                state: Default::default(),
                notify: Arc::new(Notify::new()),
            }) as Box<dyn EngineSession>)
        })
    }
}
#[derive(Default)]
struct SessionState {
    turn_index: usize,
    interrupted: bool,
    closed: bool,
    answers: BTreeMap<String, ApprovalDecision>,
}
struct FakeSession {
    engine: FakeEngine,
    spec: SessionSpec,
    state: Arc<Mutex<SessionState>>,
    notify: Arc<Notify>,
}
impl EngineSession for FakeSession {
    fn send(&self, input: TurnInput) -> Box<dyn EngineEventStream> {
        Box::new(FakeStream {
            engine: self.engine.clone(),
            spec: self.spec.clone(),
            input,
            state: self.state.clone(),
            notify: self.notify.clone(),
            started: false,
            ended: false,
            items: VecDeque::new(),
            output: String::new(),
            usage_override: None,
            served: (None, None),
            tool_results: vec![],
            approvals: 0,
            index: 0,
            final_phase: 0,
        })
    }
    fn answer_approval(&self, id: &str, d: ApprovalDecision) -> BoxFuture<'_, PortResult<()>> {
        self.state.lock().unwrap().answers.insert(id.into(), d);
        self.notify.notify_waiters();
        Box::pin(async { Ok(()) })
    }
    fn interrupt(&self) -> BoxFuture<'_, PortResult<()>> {
        self.state.lock().unwrap().interrupted = true;
        self.notify.notify_waiters();
        Box::pin(async { Ok(()) })
    }
    fn run_worker(&self, command: Vec<String>) -> BoxFuture<'_, PortResult<WorkerResult>> {
        let result = match &self.engine.opts.worker {
            Some(worker) if !self.state.lock().unwrap().closed => Ok(worker(&self.spec, &command)),
            Some(_) => {
                Err(ErrorEnvelope::new(ErrorCode::NotFound, "Engine session is unavailable.").unwrap())
            }
            None => Err(
                ErrorEnvelope::new(ErrorCode::FailedPrecondition, "This engine runs no workers.").unwrap(),
            ),
        };
        Box::pin(async move { result })
    }
    fn close(&self) -> BoxFuture<'_, PortResult<()>> {
        self.state.lock().unwrap().closed = true;
        self.engine
            .closed_sessions
            .lock()
            .unwrap()
            .insert(self.spec.session_id.clone());
        self.notify.notify_waiters();
        Box::pin(async { Ok(()) })
    }
}
enum Item {
    Step(FakeStep),
    Event(EngineEvent),
    Invoke {
        tool: String,
        args: JsonObject,
        call_id: String,
    },
    Decision {
        id: String,
        steps: Vec<FakeStep>,
    },
}
struct FakeStream {
    engine: FakeEngine,
    spec: SessionSpec,
    input: TurnInput,
    state: Arc<Mutex<SessionState>>,
    notify: Arc<Notify>,
    started: bool,
    ended: bool,
    items: VecDeque<Item>,
    output: String,
    usage_override: Option<RawUsage>,
    served: (Option<String>, Option<QuotaSnapshot>),
    tool_results: Vec<Value>,
    approvals: usize,
    index: usize,
    final_phase: u8,
}
fn estimate(x: &str) -> NonNegInt {
    NonNegInt::new(x.encode_utf16().count().div_ceil(3) as u64).unwrap()
}
impl FakeStream {
    fn model(&self) -> ModelSelection {
        self.input
            .model
            .clone()
            .unwrap_or_else(|| self.spec.model.clone())
    }
    fn emit(&mut self, event: EngineEvent) -> PortResult<Option<Value>> {
        if matches!(event, EngineEvent::TurnEnd { .. }) {
            self.ended = true;
        }
        Ok(Some(serde_json::to_value(event).expect("valid event")))
    }
    fn end(
        &mut self,
        status: TurnStatus,
        failure: Option<InferenceFailureMessage>,
    ) -> PortResult<Option<Value>> {
        self.emit(EngineEvent::TurnEnd {
            status,
            failure,
            continuation_ref: None,
        })
    }
    async fn next_event(&mut self) -> PortResult<Option<Value>> {
        if self.ended {
            return Ok(None);
        }
        if !self.started {
            self.started = true;
            {
                let mut s = self.state.lock().unwrap();
                if s.closed {
                    return Err(crate::contract_error("session closed"));
                }
                s.interrupted = false;
                self.index = s.turn_index;
                s.turn_index += 1;
            }
            let model = self.model();
            self.engine.calls.lock().unwrap().push(FakeCall {
                session_id: self.spec.session_id.clone(),
                turn_id: self.input.turn_id.clone(),
                text: self.input.text.clone(),
                model_id: model.model_id.to_string(),
                effort: model.effort.clone(),
            });
            if matches!(
                self.engine.caps.auth.state,
                AuthState::SignedOut | AuthState::Expired
            ) {
                return self.end(
                    TurnStatus::Failed,
                    Some(InferenceFailureMessage::AuthRequired { detail: None }),
                );
            }
            let available = self
                .engine
                .caps
                .models
                .iter()
                .find(|x| x.model_id == model.model_id && x.family == model.family);
            match available {
                None => {
                    return self.end(
                        TurnStatus::Failed,
                        Some(InferenceFailureMessage::ModelNotEntitled {
                            model: model.model_id.to_string(),
                        }),
                    );
                }
                Some(m) if !m.efforts.contains(&model.effort) => {
                    return self.end(
                        TurnStatus::Failed,
                        Some(InferenceFailureMessage::EffortUnsupported {
                            model: model.model_id.to_string(),
                            effort: model.effort.to_string(),
                        }),
                    );
                }
                _ => {}
            }
            let steps = (self.engine.opts.script)(
                &self.input,
                &FakeTurnContext {
                    spec: self.spec.clone(),
                    turn_index: self.index,
                    tool_results: vec![],
                },
            );
            self.items.extend(steps.into_iter().map(Item::Step));
        }
        loop {
            if self.state.lock().unwrap().interrupted {
                return self.end(TurnStatus::Interrupted, None);
            }
            if let Some(item) = self.items.pop_front() {
                match item {
                    Item::Event(e) => return self.emit(e),
                    Item::Step(FakeStep::Say(text)) => {
                        self.output.push_str(&text);
                        let chars: Vec<_> = text.chars().collect();
                        if chars.is_empty() {
                            self.items
                                .push_front(Item::Event(EngineEvent::TextDelta { text: String::new() }));
                        } else {
                            for chunk in chars.chunks(24).rev() {
                                self.items.push_front(Item::Event(EngineEvent::TextDelta {
                                    text: chunk.iter().collect(),
                                }));
                            }
                        }
                    }
                    Item::Step(FakeStep::Call { tool, args }) => {
                        let call_id = format!("{}-c{}", self.input.turn_id, self.tool_results.len() + 1);
                        self.items.push_front(Item::Invoke {
                            tool: tool.clone(),
                            args,
                            call_id: call_id.clone(),
                        });
                        return self.emit(EngineEvent::ToolActivity {
                            call_id: NonEmpty::new(call_id).unwrap(),
                            tool: NonEmpty::new(tool).unwrap(),
                            phase: ToolActivityPhase::Started,
                            ok: None,
                        });
                    }
                    Item::Invoke { tool, args, call_id } => {
                        let result = if let Some(invoke) = &self.engine.opts.invoke_tool {
                            invoke(self.spec.clone(), tool.clone(), args).await
                        } else {
                            InvocationResult {
                                ok: false,
                                result: json!("no tool invoker configured"),
                            }
                        };
                        self.tool_results.push(result.result);
                        return self.emit(EngineEvent::ToolActivity {
                            call_id: NonEmpty::new(call_id).unwrap(),
                            tool: NonEmpty::new(tool).unwrap(),
                            phase: ToolActivityPhase::Finished,
                            ok: Some(result.ok),
                        });
                    }
                    Item::Step(FakeStep::Approve {
                        kind,
                        summary,
                        on_approve,
                    }) => {
                        self.approvals += 1;
                        let id = format!("{}-a{}", self.input.turn_id, self.approvals);
                        self.items.push_front(Item::Decision {
                            id: id.clone(),
                            steps: on_approve,
                        });
                        return self.emit(EngineEvent::ApprovalRequest {
                            request_id: NonEmpty::new(id).unwrap(),
                            kind,
                            summary,
                        });
                    }
                    Item::Decision { id, steps } => {
                        let answer = loop {
                            let notify = self.notify.clone();
                            let notified = notify.notified();
                            tokio::pin!(notified);
                            notified.as_mut().enable();
                            let (answer, interrupted) = {
                                let state = self.state.lock().unwrap();
                                (state.answers.get(&id).copied(), state.interrupted || state.closed)
                            };
                            if let Some(d) = answer {
                                break d;
                            }
                            if interrupted {
                                return self.end(TurnStatus::Interrupted, None);
                            }
                            notified.await;
                        };
                        if answer == ApprovalDecision::Approve {
                            for step in steps.into_iter().rev() {
                                self.items.push_front(Item::Step(step));
                            }
                        }
                    }
                    Item::Step(FakeStep::Fail(f)) => return self.end(TurnStatus::Failed, Some(f)),
                    Item::Step(FakeStep::Usage(u)) => self.usage_override = Some(u),
                    Item::Step(FakeStep::Served {
                        usage,
                        served_model,
                        quota,
                    }) => {
                        self.usage_override = Some(usage);
                        self.served = (served_model, quota);
                    }
                    Item::Step(FakeStep::Wait(ms)) => {
                        tokio::time::sleep(std::time::Duration::from_millis(ms)).await
                    }
                }
                continue;
            }
            match self.final_phase {
                0 => {
                    self.final_phase = 1;
                    if !self.output.is_empty() {
                        return self.emit(EngineEvent::Message {
                            text: self.output.clone(),
                        });
                    }
                }
                1 => {
                    self.final_phase = 2;
                    let u = self.usage_override.clone().unwrap_or_else(|| RawUsage {
                        input_tokens: Some(
                            NonNegInt::new(
                                estimate(&self.spec.prefix.text).get() + estimate(&self.input.text).get(),
                            )
                            .unwrap(),
                        ),
                        output_tokens: Some(estimate(&self.output)),
                        cached_input_tokens: self.engine.opts.reports.cached_input_tokens.then(|| {
                            if self.index > 0 {
                                estimate(&self.spec.prefix.text)
                            } else {
                                NonNegInt::new(0).unwrap()
                            }
                        }),
                        reasoning_tokens: self
                            .engine
                            .opts
                            .reports
                            .reasoning_tokens
                            .then(|| NonNegInt::new(0).unwrap()),
                        cache_write_tokens: None,
                    });
                    let (served_model, quota) = std::mem::take(&mut self.served);
                    return self.emit(EngineEvent::Usage {
                        model: self.model(),
                        usage: u,
                        served_model: served_model.and_then(|m| Text::new(m).ok()),
                        quota,
                    });
                }
                _ => {
                    return self.emit(EngineEvent::TurnEnd {
                        status: TurnStatus::Completed,
                        failure: None,
                        continuation_ref: Some(
                            Text::new(format!("fake-{}-{}", self.spec.session_id, self.index)).unwrap(),
                        ),
                    });
                }
            }
        }
    }
}
impl EngineEventStream for FakeStream {
    fn next(&mut self) -> BoxFuture<'_, PortResult<Option<Value>>> {
        Box::pin(self.next_event())
    }
}
