#![allow(dead_code)]
pub use openchums_core::*;
pub use openchums_gateway::*;
pub use openchums_protocol::*;
pub use openchums_testkit::*;
pub use serde_json::{Value, json};
pub use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
#[derive(Default)]
pub struct RecordingConnector {
    pub calls: Mutex<Vec<ConnectorToolCall>>,
    pub mode: Mutex<String>,
    /// Text returned instead of `did <tool>`, e.g. third-party content with an injected instruction.
    pub reply: Mutex<Option<String>>,
}
impl ConnectorClient for RecordingConnector {
    fn call_tool(&self, call: ConnectorToolCall) -> BoxFuture<'_, PortResult<ToolCallResult>> {
        Box::pin(async move {
            let tool = call.tool.clone();
            self.calls.lock().unwrap().push(call);
            let mode = self.mode.lock().unwrap().clone();
            let reply = self.reply.lock().unwrap().clone();
            if mode == "throw" {
                let msg = reply.unwrap_or_else(|| "connection reset".into());
                return Err(ErrorEnvelope::new(ErrorCode::Unavailable, msg).unwrap());
            }
            let text = match (mode.as_str(), reply) {
                (_, Some(r)) => r,
                ("error", None) => "provider refused".into(),
                _ => format!("did {tool}"),
            };
            Ok(ToolCallResult {
                content: vec![json!({"type":"text","text":text})],
                is_error: mode == "error",
                structured_content: None,
            })
        })
    }
    fn reconcile(&self, _: ConnectorToolCall) -> BoxFuture<'_, PortResult<ReconcileOutcome>> {
        Box::pin(async { Ok(ReconcileOutcome::Unknown) })
    }
}
pub struct ControlState {
    pub runtime_paused: bool,
    pub skill: Option<SkillStatus>,
    pub deny_rules: Vec<DenyRule>,
    pub destinations: Option<Vec<String>>,
}
pub struct Control {
    pub state: Mutex<ControlState>,
    pub chums: Arc<dyn ChumRepository>,
}
impl PipelineControl for Control {
    fn runtime_paused(&self) -> bool {
        self.state.lock().unwrap().runtime_paused
    }
    fn chum(&self, id: &ChumId) -> PortResult<Option<Chum>> {
        self.chums.get(id)
    }
    fn skill_status(&self, _: Option<&TaskId>) -> Option<SkillStatus> {
        self.state.lock().unwrap().skill
    }
    fn deny_rules(&self, _: &ChumId) -> Vec<DenyRule> {
        self.state.lock().unwrap().deny_rules.clone()
    }
    fn scope(&self, _: &ChumId, _: &str) -> AuthorizedScope {
        AuthorizedScope {
            accounts: Some(vec![AccountRef::new("acct:mail.work").unwrap()]),
            destinations: self.state.lock().unwrap().destinations.clone(),
        }
    }
}
pub struct Fixture {
    pub sc: Scenario,
    pub chum: Chum,
    pub task: Task,
    pub conn: Arc<RecordingConnector>,
    pub control: Arc<Control>,
    pub up: Arc<AtomicBool>,
    pub deps: ActionPipelineDeps,
    pub pipeline: Arc<ActionPipeline>,
}
pub fn parse<T: serde::de::DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).unwrap()
}
pub fn client_id() -> ClientId {
    ClientId::new("client_000001").unwrap()
}
pub fn ses() -> SessionId {
    SessionId::new("ses_000001").unwrap()
}
pub fn tool(name: &str, effect: Option<EffectClass>, dest: Option<&str>) -> ToolDescriptor {
    ToolDescriptor {
        name: ToolName::new(name).unwrap(),
        description: name.into(),
        input_schema: json!({"type":"object"}),
        effect,
        destination_params: dest.map(|x| vec![x.into()]),
        account: None,
        output_trust: None,
    }
}
/// Status-only results, so the fixture's write tools declare trusted output (ADR-0016).
pub fn write() -> ToolDescriptor {
    ToolDescriptor {
        output_trust: Some(OutputTrust::Trusted),
        ..tool("files.write", Some(EffectClass::ExternalReversible), Some("path"))
    }
}
pub fn read() -> ToolDescriptor {
    tool("files.read", Some(EffectClass::Read), Some("path"))
}
pub fn send() -> ToolDescriptor {
    ToolDescriptor {
        account: Some(AccountRef::new("acct:mail.work").unwrap()),
        output_trust: Some(OutputTrust::Trusted),
        ..tool("mail.send", Some(EffectClass::ExternalIrreversible), Some("to"))
    }
}
pub fn status(r: &ToolCallResult) -> Option<&str> {
    r.structured_content.as_ref().and_then(|v| v["status"].as_str())
}
pub fn text_of(r: &ToolCallResult) -> String {
    r.content
        .iter()
        .filter_map(|v| v["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
impl Fixture {
    pub fn new() -> Self {
        let sc = start_scenario(ScenarioOptions {
            start: Some(FakeClock::from_iso("2026-11-17T08:00:00Z").unwrap().now()),
            ..Default::default()
        })
        .unwrap();
        let chum = sc.add_chum().unwrap();
        let task: Task = parse(
            json!({"id":sc.ids.next::<TaskId>().unwrap(),"chumId":chum.id,"idempotencyKey":"k1","title":"Daily report","state":"running","ownerSessionId":ses(),"leases":["report:daily"],"budget":{},"routePolicy":{},"createdAt":sc.clock.now(),"updatedAt":sc.clock.now()}),
        );
        sc.repos.tasks.insert_if_new(&task).unwrap();
        for id in [ses(), SessionId::new("ses_000002").unwrap()] {
            sc.repos.sessions.insert(&parse(json!({"id":id,"chumId":chum.id,"kind":"task","taskId":task.id,"state":"active","tainted":false,"continuations":[],"turns":0,"createdAt":sc.clock.now()}))).unwrap();
        }
        let conn = Arc::new(RecordingConnector::default());
        let control = Arc::new(Control {
            chums: sc.repos.chums.clone(),
            state: Mutex::new(ControlState {
                runtime_paused: false,
                skill: Some(SkillStatus::Verified),
                deny_rules: vec![],
                destinations: None,
            }),
        });
        let up = Arc::new(AtomicBool::new(true));
        let cc = conn.clone();
        let is_up = up.clone();
        let deps = ActionPipelineDeps {
            clock: sc.clock.clone(),
            ids: sc.ids.clone(),
            tx: Arc::new(sc.db.clone()),
            actions: sc.repos.actions.clone(),
            grants: sc.repos.grants.clone(),
            alerts: sc.repos.alerts.clone(),
            audit: sc.repos.audit.clone(),
            artifacts: sc.repos.artifacts.clone(),
            control: control.clone(),
            taint: TaintTracker {
                clock: sc.clock.clone(),
                ids: sc.ids.clone(),
                tx: Arc::new(sc.db.clone()),
                sessions: sc.repos.sessions.clone(),
                audit: sc.repos.audit.clone(),
            },
            executor: Arc::new(move |ns, _| {
                if is_up.load(Ordering::SeqCst) && matches!(ns, "files" | "mail") {
                    Some(cc.clone() as Arc<dyn ConnectorClient>)
                } else {
                    None
                }
            }),
            observe_effect: None,
            notifier: None,
            approval_ttl_ms: None,
            approval_wait_ms: None,
            timers: Some(sc.clock.clone()),
        };
        let pipeline = Arc::new(ActionPipeline::new(deps.clone()));
        Self {
            sc,
            chum,
            task,
            conn,
            control,
            up,
            deps,
            pipeline,
        }
    }
    pub fn session(&self) -> GatewaySession {
        GatewaySession {
            session_id: ses(),
            chum_id: self.chum.id.clone(),
            task_id: Some(self.task.id.clone()),
        }
    }
    pub fn call(&self, tool: ToolDescriptor, args: Value) -> GatewayCall {
        GatewayCall {
            session: self.session(),
            tool,
            arguments: args,
            capability_version: 1,
        }
    }
    pub fn actions(&self) -> Vec<Action> {
        self.sc
            .repos
            .actions
            .list_by_state(
                &[
                    ActionState::Proposed,
                    ActionState::AwaitingApproval,
                    ActionState::Approved,
                    ActionState::Executing,
                    ActionState::Succeeded,
                    ActionState::Failed,
                    ActionState::InDoubt,
                    ActionState::Denied,
                    ActionState::Expired,
                ],
                None,
            )
            .unwrap()
    }
    pub fn alerts(&self) -> Vec<Alert> {
        self.sc.repos.alerts.list_by_chum(&self.chum.id, None).unwrap()
    }
    pub fn calls(&self) -> Vec<ConnectorToolCall> {
        self.conn.calls.lock().unwrap().clone()
    }
    pub fn grant(&self, over: Value) -> Grant {
        let mut g = json!({"id":self.sc.ids.next::<GrantId>().unwrap(),"chumId":self.chum.id,"tool":"files.write","constraints":{"destinations":["reports/daily.xlsx"]},"effectCeiling":"external.reversible","expiresAt":self.sc.clock.now().get()+86_400_000,"dailyLimit":5,"allowTainted":false,"createdByClientId":client_id(),"createdAt":self.sc.clock.now()});
        if let Some(over) = over.as_object() {
            g.as_object_mut().unwrap().extend(over.clone());
        }
        let g: Grant = parse(g);
        self.sc.repos.grants.insert(&g).unwrap();
        g
    }
    pub fn runtime_deps(&self) -> RuntimeToolsDeps {
        let messages = self.sc.repos.messages.clone();
        RuntimeToolsDeps {
            clock: self.sc.clock.clone(),
            ids: self.sc.ids.clone(),
            tx: Arc::new(self.sc.db.clone()),
            tasks: self.sc.repos.tasks.clone(),
            leases: self.sc.repos.leases.clone(),
            actions: self.sc.repos.actions.clone(),
            memories: self.sc.repos.memories.clone(),
            artifacts: self.sc.repos.artifacts.clone(),
            messages: self.sc.repos.messages.clone(),
            alerts: self.sc.repos.alerts.clone(),
            taint: self.deps.taint.clone(),
            is_user_message: Arc::new(move |chum, id| {
                messages
                    .list_by_chum(chum, None, None)
                    .unwrap()
                    .iter()
                    .any(|m| m.id.as_str() == id && m.role == MessageRole::User)
            }),
            notifier: None,
        }
    }
    pub fn runtime_client(&self) -> Arc<dyn ConnectorClient> {
        runtime_tool_client(self.runtime_deps(), self.session())
    }
    /// Marks a session tainted as if it had read untrusted content.
    pub fn taint(&self, id: &SessionId) {
        self.sc.repos.sessions.mark_tainted(id).unwrap();
    }
    pub fn is_tainted(&self, id: &SessionId) -> bool {
        self.sc.repos.sessions.get(id).unwrap().unwrap().tainted
    }
    pub fn taint_audits(&self) -> Vec<AuditEntry> {
        self.sc
            .repos
            .audit
            .list(None)
            .unwrap()
            .into_iter()
            .filter(|e| e.what.as_str() == "session.taint")
            .collect()
    }
}
pub async fn run(c: &dyn ConnectorClient, name: &str, args: Value) -> ToolCallResult {
    c.call_tool(ConnectorToolCall {
        connector: "chum".into(),
        tool: name.strip_prefix("chum.").unwrap().into(),
        arguments: args.as_object().unwrap().clone(),
        idempotency_key: "k".into(),
        effect: EffectClass::Internal,
    })
    .await
    .unwrap()
}
pub async fn approve(f: &Fixture, a: &Action) -> Action {
    f.pipeline
        .approve(
            &a.id,
            ApproveInput {
                client_id: client_id(),
                payload_hash: a.payload_hash.clone(),
                ttl_ms: None,
            },
        )
        .await
        .unwrap()
}
