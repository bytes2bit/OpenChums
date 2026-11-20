//! Durable action outbox and policy pipeline (ADR-0011, INV-01/02/03/08).
use crate::{GatewayCall, GatewaySession, TaintSource, TaintTracker};
use openchums_core::*;
use openchums_protocol::*;
use openchums_util::Timers;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

pub trait PipelineControl: Send + Sync {
    fn runtime_paused(&self) -> bool;
    fn chum(&self, id: &ChumId) -> PortResult<Option<Chum>>;
    fn skill_status(&self, id: Option<&TaskId>) -> Option<SkillStatus>;
    /// Whether the task must still run its pinned skill before it proposes an external action
    /// ([`awaits_skill_run`], S-102i).
    fn awaits_skill_run(&self, id: &TaskId) -> PortResult<bool>;
    fn deny_rules(&self, id: &ChumId) -> Vec<DenyRule>;
    fn scope(&self, id: &ChumId, namespace: &str) -> AuthorizedScope;
}
pub type Executor = Arc<dyn Fn(&str, &GatewaySession) -> Option<Arc<dyn ConnectorClient>> + Send + Sync>;
pub type EffectObserver = Arc<
    dyn Fn(
            ToolDescriptor,
            ActionContent,
            GatewaySession,
        ) -> BoxFuture<'static, PortResult<Option<EffectClass>>>
        + Send
        + Sync,
>;
#[derive(Clone)]
pub struct ActionPipelineDeps {
    pub clock: Arc<dyn Clock>,
    pub ids: Arc<dyn IdGen>,
    pub tx: Arc<dyn Transactor>,
    pub actions: Arc<dyn ActionRepository>,
    pub grants: Arc<dyn GrantRepository>,
    pub alerts: Arc<dyn AlertRepository>,
    pub audit: Arc<dyn AuditLog>,
    pub artifacts: Arc<dyn ArtifactStore>,
    pub control: Arc<dyn PipelineControl>,
    pub taint: TaintTracker,
    pub executor: Executor,
    pub observe_effect: Option<EffectObserver>,
    pub notifier: Option<Arc<dyn Notifier>>,
    pub approval_ttl_ms: Option<i64>,
    pub approval_wait_ms: Option<i64>,
    pub timers: Option<Arc<dyn Timers>>,
}
#[derive(Clone, Debug)]
pub struct ApproveInput {
    pub client_id: ClientId,
    pub payload_hash: Sha256,
    pub ttl_ms: Option<i64>,
}
/// A tool result and whether it carries connector-authored content (as opposed to runtime text).
type Reply = (ToolCallResult, bool);
struct ExecutionClaim {
    action: Action,
    alert: Option<Alert>,
}
pub struct ActionPipeline {
    d: ActionPipelineDeps,
    waiters: Mutex<BTreeMap<ActionId, tokio::sync::oneshot::Sender<Reply>>>,
}
pub(crate) fn fault(s: impl Into<String>) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::Internal, openchums_util::redact(&s.into())).expect("static error")
}
pub(crate) fn decode<T: serde::de::DeserializeOwned>(v: Value) -> PortResult<T> {
    serde_json::from_value(v).map_err(|_| fault("invalid runtime record"))
}
pub(crate) fn text(
    s: impl Into<String>,
    is_error: bool,
    structured_content: Option<Value>,
) -> ToolCallResult {
    ToolCallResult {
        content: vec![json!({"type":"text","text":s.into()})],
        is_error,
        structured_content,
    }
}
pub(crate) fn short(s: &str, max: usize) -> String {
    let mut n = 0;
    s.chars()
        .take_while(|c| {
            n += c.len_utf16();
            n <= max
        })
        .collect()
}
/// Replace every registered secret and credential-shaped string in a tool result with `[REDACTED]`, in
/// text and structured content alike (INV-05).
pub fn redact_result(mut r: ToolCallResult) -> ToolCallResult {
    fn walk(v: &mut Value) {
        match v {
            Value::String(s) => {
                let clean = openchums_util::redact(s);
                if clean != *s {
                    *s = clean;
                }
            }
            Value::Array(a) => a.iter_mut().for_each(walk),
            Value::Object(o) => o.values_mut().for_each(walk),
            _ => {}
        }
    }
    r.content.iter_mut().for_each(walk);
    if let Some(v) = r.structured_content.as_mut() {
        walk(v);
    }
    r
}
impl ActionPipeline {
    pub fn new(d: ActionPipelineDeps) -> Self {
        Self {
            d,
            waiters: Mutex::new(BTreeMap::new()),
        }
    }
    pub async fn handle(&self, mut call: GatewayCall) -> PortResult<ToolCallResult> {
        let ns = tool_namespace(&call.tool.name);
        let Some(client) = (self.d.executor)(ns, &call.session) else {
            return Ok(text(
                format!("{ns} is unavailable right now; nothing was done."),
                true,
                Some(json!({"status":"blocked","blockedReason":"connector_unavailable"})),
            ));
        };
        // A connector call may name the Chum's artifacts in its string arguments. Their text goes in before
        // the call is classified, hashed, shown and run, so a skill's output reaches the action byte for
        // byte (S-102j, ADR-0060).
        let referenced = if is_runtime_tool(&call.tool.name) {
            vec![]
        } else {
            artifact_references(&call.arguments)
        };
        if !referenced.is_empty() {
            match self.artifact_texts(&call.session, &referenced)? {
                Ok(texts) => call.arguments = resolve_artifact_references(&call.arguments, &texts),
                Err(why) => {
                    return Ok(text(
                        format!("Nothing was done: {why}"),
                        true,
                        Some(json!({"status":"refused","reason":"artifact_reference"})),
                    ));
                }
            }
        }
        let content = action_content_of(&call.tool, &call.arguments);
        let observed = if let Some(o) = &self.d.observe_effect {
            o(call.tool.clone(), content.clone(), call.session.clone()).await?
        } else {
            None
        };
        let effect = classify_effect(&ClassifyInput {
            declared: call.tool.effect,
            observed,
        });
        if is_external_effect(effect) && call.session.task_id.is_none() {
            return Ok(text(
                "External actions run inside a task. Nothing was done; ask the user to make this a task.",
                true,
                Some(json!({"status":"refused"})),
            ));
        }
        // A skill-pinned task acts on what its skill produced, so it proposes no external action before
        // the skill has run successfully (S-102i, ADR-0055).
        if is_external_effect(effect)
            && let Some(task) = &call.session.task_id
            && self.d.control.awaits_skill_run(task)?
        {
            return Ok(text(
                "Nothing was done: this task's pinned skill has not run successfully yet. Run it with chum.skill.run first, then propose actions from its outputs.",
                true,
                Some(json!({"status":"refused","reason":"skill_not_run"})),
            ));
        }
        // An identical action whose outcome is unknown is not repeated until it is settled: by the
        // connector's reconciliation or the user's answer (§10.6, INV-08, ADR-0033).
        if is_external_effect(effect) {
            let hash = payload_hash(&content);
            if let Some(doubt) = self
                .d
                .actions
                .list_by_state(&[ActionState::InDoubt], Some(&call.session.chum_id))?
                .into_iter()
                .find(|a| a.payload_hash == hash)
            {
                return Ok(text(
                    format!(
                        "Nothing was done: whether the identical {} ({}) happened is still unknown, so it is not repeated until that is settled. Do not retry.",
                        doubt.tool, doubt.id
                    ),
                    true,
                    Some(json!({"status":"refused","reason":"in_doubt","actionId":doubt.id})),
                ));
            }
        }
        let decision = self.decide(&call.session, &call.tool.name, &content, effect)?;
        let (result, from_connector) = if !is_external_effect(effect) {
            self.run_internal(&call.session, &call.tool, &content, effect, &decision, client)
                .await?
        } else {
            let action = self.record(&call.session, &call.tool, &content, effect, &referenced)?;
            self.advance(action, &call.tool, &content, decision, client, true)
                .await?
        };
        // No credential the runtime knows reaches a session, whichever tool echoes it (INV-05).
        Ok(redact_result(self.deliver(
            &call.session,
            &call.tool,
            result,
            from_connector,
        )))
    }
    /// Staging (§7.4, ADR-0021): each embedded resource blob in a connector result is stored as an
    /// artifact of the session's Chum and replaced by a text reference, so file contents land in the Chum's
    /// private storage instead of the context. The artifact is tainted when the output is untrusted or the
    /// session already is (ADR-0016). `structuredContent.staged` lists what was stored.
    fn stage_blobs(
        &self,
        s: &GatewaySession,
        mut r: ToolCallResult,
        untrusted: bool,
    ) -> PortResult<ToolCallResult> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        if !r
            .content
            .iter()
            .any(|b| b["type"] == "resource" && b["resource"]["blob"].is_string())
        {
            return Ok(r);
        }
        let tainted = untrusted || self.d.taint.is_tainted(&s.session_id)?;
        let mut staged = vec![];
        for block in r.content.iter_mut() {
            let Some(blob) = block["resource"]["blob"]
                .as_str()
                .filter(|_| block["type"] == "resource")
            else {
                continue;
            };
            let bytes = STANDARD
                .decode(blob)
                .map_err(|_| fault("a staged file is not valid base64"))?;
            let media = block["resource"]["mimeType"]
                .as_str()
                .and_then(|m| MediaType::new(m).ok())
                .unwrap_or_else(|| MediaType::new("application/octet-stream").expect("constant media type"));
            let uri: String = block["resource"]["uri"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(1024)
                .collect();
            let artifact = self.d.artifacts.put(
                &s.chum_id,
                &bytes,
                &ArtifactMetadata {
                    media_type: media.clone(),
                    provenance: ArtifactProvenance {
                        inputs: vec![],
                        skill: None,
                        script_hash: None,
                        task_id: s.task_id.clone(),
                        tainted,
                    },
                    created_at: self.d.clock.now(),
                },
            )?;
            *block = json!({"type": "text", "text": format!(
                "Staged {uri} as artifact {} ({media}, {} bytes). Read it with chum.artifact.get.",
                artifact.sha256, bytes.len()
            )});
            staged.push(
                json!({"uri": uri, "artifact": artifact.sha256, "mediaType": media, "size": bytes.len()}),
            );
        }
        let mut structured = match r.structured_content.take() {
            Some(Value::Object(o)) => o,
            Some(other) => JsonObject::from_iter([("value".to_owned(), other)]),
            None => JsonObject::new(),
        };
        structured.insert("staged".into(), Value::Array(staged));
        r.structured_content = Some(Value::Object(structured));
        Ok(r)
    }
    /// The only place results reach the calling session. Untrusted connector content is first recorded as
    /// taint; if that fails, the content is withheld (§10.5, ADR-0016).
    fn deliver(
        &self,
        s: &GatewaySession,
        t: &ToolDescriptor,
        r: ToolCallResult,
        from_connector: bool,
    ) -> ToolCallResult {
        if !from_connector {
            return r;
        }
        let untrusted = output_taints_session(t);
        let withheld = |why: &str| {
            text(
                format!(
                    "The {} call completed, but its output was withheld: {why}. Do not retry.",
                    t.name
                ),
                true,
                Some(json!({"status":"withheld"})),
            )
        };
        if untrusted
            && self
                .d
                .taint
                .mark(&s.session_id, TaintSource::ToolOutput(&t.name))
                .is_err()
        {
            return withheld("the runtime could not record that this session read untrusted content");
        }
        self.stage_blobs(s, r, untrusted)
            .unwrap_or_else(|_| withheld("its files could not be staged"))
    }
    pub async fn approve(&self, id: &ActionId, input: ApproveInput) -> PortResult<Action> {
        let now = self.d.clock.now();
        let action = self.get(id)?;
        let expiry = EpochMs::new(now.get() + input.ttl_ms.or(self.d.approval_ttl_ms).unwrap_or(86_400_000))
            .map_err(|_| fault("invalid approval expiry"))?;
        let approved = approve_action(
            &action,
            &Approval {
                payload_hash: input.payload_hash,
                client_id: input.client_id,
                approved_at: now,
                expires_at: expiry,
            },
        )?;
        let (content, tool) = self.load(&approved)?;
        let client = (self.d.executor)(tool_namespace(&approved.tool), &Self::session_of(&approved));
        let (result, from_connector) = self
            .execute(approved, &tool, &content, client, action.state)
            .await?;
        self.wake(id, result, from_connector);
        self.get(id)
    }
    pub fn deny(&self, id: &ActionId, client_id: &ClientId) -> PortResult<Action> {
        let a = self.get(id)?;
        let denied = transition_action(
            &a,
            ActionState::Denied,
            self.d.clock.now(),
            Some("denied by the user".into()),
        )?;
        self.d.tx.transaction(&mut || {
            self.d.actions.update(&denied, a.state)?;
            self.resolve_approval_alert(&denied)?;
            self.audit_action(&denied, "action.deny", json!({"kind":"client","id":client_id}))
        })?;
        self.wake(
            id,
            text(
                "The user declined this action. Nothing was done.",
                true,
                Some(json!({"status":"denied"})),
            ),
            false,
        );
        Ok(denied)
    }
    /// Settle an `in_doubt` action with its connector's `reconcile` (§10.6, INV-08): `succeeded` when the
    /// provider has the effect, `failed` when it has no record of it. When the connector cannot tell or is
    /// unavailable, the action stays `in_doubt` and the user is asked; it is never retried.
    pub async fn reconcile(&self, id: &ActionId) -> PortResult<Action> {
        let a = self.get(id)?;
        if a.state != ActionState::InDoubt {
            return Ok(a);
        }
        let (content, tool) = self.load(&a)?;
        let outcome = match (self.d.executor)(tool_namespace(&a.tool), &Self::session_of(&a)) {
            Some(client) => client
                .reconcile(ConnectorToolCall {
                    connector: tool_namespace(&tool.name).into(),
                    tool: tool.name.as_str().split_once('.').unwrap().1.into(),
                    arguments: content.payload.as_object().cloned().unwrap_or_default(),
                    idempotency_key: a.idempotency_key.as_str().into(),
                    effect: a.effect_class,
                })
                .await
                .unwrap_or(ReconcileOutcome::Unknown),
            None => ReconcileOutcome::Unknown,
        };
        let (to, why) = match outcome {
            ReconcileOutcome::Succeeded => (
                ActionState::Succeeded,
                "reconciled: the provider has it, so it happened",
            ),
            ReconcileOutcome::NotFound => (
                ActionState::Failed,
                "reconciled: the provider has no record of it, so it did not happen",
            ),
            ReconcileOutcome::Unknown => {
                self.ask_about(&a)?;
                return Ok(a);
            }
        };
        let settled = transition_action(&a, to, self.d.clock.now(), Some(why.into()))?;
        self.d
            .tx
            .transaction(&mut || {
                self.d.actions.update(&settled, a.state)?;
                self.resolve_alerts_of(&settled)?;
                self.audit_action(&settled, "action.reconcile", json!({"kind":"runtime"}))
            })
            .or_else(|e| self.settled_elsewhere(id, a.state, e).map(|_| ()))?;
        self.get(id)
    }

    /// Reconcile every `in_doubt` action; at boot, before any task runs again.
    pub async fn reconcile_in_doubt(&self) -> PortResult<Vec<Action>> {
        let mut out = vec![];
        for a in self.d.actions.list_by_state(&[ActionState::InDoubt], None)? {
            out.push(self.reconcile(&a.id).await?);
        }
        Ok(out)
    }

    /// The user's answer for an `in_doubt` action no reconciliation settled: it happened or it did not.
    pub fn resolve(&self, id: &ActionId, happened: bool, client_id: &ClientId) -> PortResult<Action> {
        let a = self.get(id)?;
        let settled = transition_action(
            &a,
            if happened {
                ActionState::Succeeded
            } else {
                ActionState::Failed
            },
            self.d.clock.now(),
            Some(
                if happened {
                    "the user confirmed it happened"
                } else {
                    "the user confirmed it did not happen"
                }
                .into(),
            ),
        )?;
        self.d.tx.transaction(&mut || {
            self.d.actions.update(&settled, a.state)?;
            self.resolve_alerts_of(&settled)?;
            self.audit_action(
                &settled,
                "action.resolve",
                json!({"kind":"client","id":client_id}),
            )
        })?;
        Ok(settled)
    }

    /// Raise an `action_in_doubt` alert unless one is already open for the action.
    fn ask_about(&self, a: &Action) -> PortResult<()> {
        let open = self
            .d
            .alerts
            .list_by_chum(&a.chum_id, Some(&[AlertState::Unread, AlertState::Seen]))?
            .iter()
            .any(|x| x.kind == AlertKind::ActionInDoubt && x.action_id.as_ref() == Some(&a.id));
        if open {
            return Ok(());
        }
        let alert = self.make_alert(
            a,
            "action_in_doubt",
            &format!("Did {} happen?", a.tool),
            "Its outcome is unknown and the connector cannot check. Nothing will be retried until you say whether it happened.",
        )?;
        self.d.tx.transaction(&mut || self.d.alerts.insert(&alert))
    }

    /// Resolve the open alerts about an action once it is settled.
    fn resolve_alerts_of(&self, a: &Action) -> PortResult<()> {
        for mut alert in self
            .d
            .alerts
            .list_by_chum(&a.chum_id, Some(&[AlertState::Unread, AlertState::Seen]))?
        {
            if alert.action_id.as_ref() == Some(&a.id) && alert.kind == AlertKind::ActionInDoubt {
                alert.state = AlertState::Resolved;
                self.d.alerts.update(&alert)?;
            }
        }
        Ok(())
    }

    pub async fn reconsider(&self, id: &ActionId) -> PortResult<Action> {
        let a = self.get(id)?;
        if !matches!(a.state, ActionState::Proposed | ActionState::Approved) {
            return Ok(a);
        }
        let read = a.state;
        match self.reconsider_read(a).await {
            Ok(a) => Ok(a),
            Err(e) => self.settled_elsewhere(id, read, e),
        }
    }
    /// A `Conflict` from a compare-and-set action write means another caller moved the action after this
    /// one read it. That caller owns the next step, so report the current action instead of failing.
    fn settled_elsewhere(&self, id: &ActionId, read: ActionState, e: ErrorEnvelope) -> PortResult<Action> {
        if e.code() == ErrorCode::Conflict {
            let current = self.get(id)?;
            if current.state != read {
                return Ok(current);
            }
        }
        Err(e)
    }
    async fn reconsider_read(&self, a: Action) -> PortResult<Action> {
        let id = &a.id.clone();
        let (content, tool) = self.load(&a)?;
        let session = Self::session_of(&a);
        let Some(client) = (self.d.executor)(tool_namespace(&a.tool), &session) else {
            return Ok(a);
        };
        if a.state == ActionState::Approved {
            let (r, from_connector) = self
                .execute(a, &tool, &content, Some(client), ActionState::Approved)
                .await?;
            self.wake(id, r, from_connector);
        } else {
            let decision = self.decide(&session, &a.tool, &content, a.effect_class)?;
            self.advance(a, &tool, &content, decision, client, false).await?;
        }
        self.get(id)
    }
    fn decide(
        &self,
        s: &GatewaySession,
        tool: &ToolName,
        c: &ActionContent,
        effect: EffectClass,
    ) -> PortResult<PolicyDecision> {
        let now = self.d.clock.now();
        let chum = self.d.control.chum(&s.chum_id)?;
        let tainted = self.d.taint.is_tainted(&s.session_id)?;
        let scope = check_scope(
            &ScopeRequest {
                account: c.account.clone(),
                destination: c.destination.clone(),
            },
            &self.d.control.scope(&s.chum_id, tool_namespace(tool)),
        );
        let mut grant = None;
        if let Some(chum) = &chum
            && is_external_effect(effect)
        {
            let day = local_day_start(now, chum.timezone.as_str())?;
            let grants = self.d.grants.list_active(&s.chum_id, now)?;
            let mut counts = BTreeMap::new();
            for g in &grants {
                counts.insert(
                    g.id.clone(),
                    self.d.actions.count_executed_under_grant(&g.id, day)?,
                );
            }
            grant = find_matching_grant(
                &grants,
                &GrantRequest {
                    chum_id: s.chum_id.clone(),
                    tool: tool.clone(),
                    effect,
                    account: c.account.clone(),
                    destination: c.destination.clone(),
                    filename: c
                        .destination
                        .as_ref()
                        .map(|d| d.rsplit('/').next().unwrap_or("").to_owned()),
                    params: c.payload.as_object().cloned(),
                    tainted,
                    now,
                    used_today: 0,
                },
                |g| counts[&g.id],
            )
            .grant;
        }
        Ok(evaluate_policy(&PolicyInput {
            runtime_paused: self.d.control.runtime_paused(),
            chum_paused: chum.as_ref().is_none_or(|c| c.paused),
            tool: tool.clone(),
            effect,
            deny_rules: self.d.control.deny_rules(&s.chum_id),
            scope,
            skill_status: self.d.control.skill_status(s.task_id.as_ref()),
            tainted,
            grant,
        }))
    }
    async fn run_internal(
        &self,
        s: &GatewaySession,
        t: &ToolDescriptor,
        c: &ActionContent,
        effect: EffectClass,
        d: &PolicyDecision,
        client: Arc<dyn ConnectorClient>,
    ) -> PortResult<Reply> {
        if d.mode == PolicyMode::Hold {
            return Ok((
                text(
                    format!("Paused ({}); nothing was done.", d.reason),
                    true,
                    Some(json!({"status":"held"})),
                ),
                false,
            ));
        }
        if d.mode == PolicyMode::Deny {
            self.d.audit.append(&decode(json!({"id":self.d.ids.next::<AuditId>().map_err(|_|fault("invalid id"))?,"at":self.d.clock.now(),"actor":{"kind":"runtime"},"what":"tool.deny","refs":{"sessionId":s.session_id,"tool":t.name,"rule":d.rule.to_string()},"hashes":[]}))?)?;
            return Ok((
                text(
                    format!("Not allowed: {}. Nothing was done.", d.reason),
                    true,
                    Some(json!({"status":"denied"})),
                ),
                false,
            ));
        }
        let call = ConnectorToolCall {
            connector: tool_namespace(&t.name).into(),
            tool: t.name.as_str().split_once('.').unwrap().1.into(),
            arguments: c.payload.as_object().cloned().unwrap_or_default(),
            idempotency_key: action_idempotency_key(
                &self.d.ids.next::<ActionId>().map_err(|_| fault("invalid id"))?,
            ),
            effect,
        };
        // Connector error text is connector content too (ADR-0016).
        let r = match client.call_tool(call).await {
            Ok(r) => r,
            Err(e) => text(
                format!(
                    "The {} call failed: {}",
                    t.name,
                    openchums_util::redact(e.message())
                ),
                true,
                Some(json!({"status":"failed"})),
            ),
        };
        Ok((r, true))
    }
    fn record(
        &self,
        s: &GatewaySession,
        t: &ToolDescriptor,
        c: &ActionContent,
        effect: EffectClass,
        inputs: &[Sha256],
    ) -> PortResult<Action> {
        let now = self.d.clock.now();
        let id = self.d.ids.next::<ActionId>().map_err(|_| fault("invalid id"))?;
        let hash = payload_hash(c);
        let tainted = self.d.taint.is_tainted(&s.session_id)?;
        let mut value = json!({"id":id,"chumId":s.chum_id,"taskId":s.task_id,"sessionId":s.session_id,"tool":t.name,"effectClass":effect,"payloadHash":hash,"idempotencyKey":action_idempotency_key(&id),"state":"proposed","tainted":tainted,"createdAt":now,"updatedAt":now});
        if let Some(a) = &c.account {
            value["account"] = json!(a);
        }
        if let Some(d) = &c.destination {
            value["destination"] = json!(if d.encode_utf16().count() > 4000 {
                format!("{}…", short(d, 3999))
            } else {
                d.clone()
            });
        }
        let a: Action = decode(value)?;
        self.d.tx.transaction(&mut || {
            let bytes = canonical_json(
                &serde_json::to_value(payload_document(c)).map_err(|_| fault("invalid payload"))?,
            )
            .into_bytes();
            let stored = self.d.artifacts.put(
                &s.chum_id,
                &bytes,
                &ArtifactMetadata {
                    media_type: MediaType::new("application/json").unwrap(),
                    provenance: decode(json!({"inputs":inputs,"taskId":s.task_id,"tainted":tainted}))?,
                    created_at: now,
                },
            )?;
            if stored.sha256 != hash {
                return Err(fault("outbox payload hash mismatch"));
            }
            self.d.actions.insert(&a)?;
            // The artifacts the payload took in follow its hash (ADR-0060).
            let mut hashes = vec![a.payload_hash.clone()];
            hashes.extend(inputs.iter().cloned());
            self.d.audit.append(&decode(json!({"id":self.d.ids.next::<AuditId>().map_err(|_|fault("invalid id"))?,"at":self.d.clock.now(),"actor":{"kind":"chum","id":s.session_id},"what":"action.propose","refs":{"actionId":a.id,"taskId":a.task_id,"sessionId":a.session_id,"tool":a.tool,"state":a.state},"hashes":hashes}))?)
        })?;
        Ok(a)
    }
    async fn advance(
        &self,
        a: Action,
        t: &ToolDescriptor,
        c: &ActionContent,
        d: PolicyDecision,
        client: Arc<dyn ConnectorClient>,
        may_wait: bool,
    ) -> PortResult<Reply> {
        let now = self.d.clock.now();
        match d.mode {
            PolicyMode::Hold => return Ok(Self::held(&a, &d.reason)),
            PolicyMode::Deny => {
                let denied = transition_action(
                    &a,
                    ActionState::Denied,
                    now,
                    Some(format!("policy: {}", d.reason)),
                )?;
                self.d.tx.transaction(&mut || {
                    self.d.actions.update(&denied, a.state)?;
                    self.audit_action(&denied, "action.deny", json!({"kind":"runtime"}))
                })?;
                return Ok((
                    text(
                        format!("Not allowed: {}. Nothing was done.", d.reason),
                        true,
                        Some(json!({"status":"denied","actionId":a.id})),
                    ),
                    false,
                ));
            }
            PolicyMode::Notify => {
                let mut approved = transition_action(&a, ActionState::Approved, now, None)?;
                approved.grant_id = d.grant_id;
                return self.execute(approved, t, c, Some(client), a.state).await;
            }
            PolicyMode::Allow => return Err(fault("external action cannot be allowed silently")),
            PolicyMode::Ask => {}
        }
        let waiting = transition_action(&a, ActionState::AwaitingApproval, now, None)?;
        let title = format!(
            "Approve {}{}?",
            a.tool,
            a.destination
                .as_ref()
                .map(|d| format!(" → {d}"))
                .unwrap_or_default()
        );
        let mut body = format!(
            "Task {} wants to run {} ({}). ",
            a.task_id,
            a.tool,
            serde_json::to_value(a.effect_class).unwrap().as_str().unwrap()
        );
        if let Some(acc) = &a.account {
            body += &format!("Account: {acc}. ");
        }
        body += &format!("Payload hash: {}. ", a.payload_hash);
        if d.taint_flag {
            body += "Tainted: this session read untrusted content. ";
        }
        body += &format!("Why approval is needed: {}.", d.reason);
        let alert = self.make_alert(&a, "approval_request", &title, &body)?;
        self.d.tx.transaction(&mut || {
            self.d.actions.update(&waiting, a.state)?;
            self.d.alerts.insert(&alert)?;
            self.audit_action(&waiting, "action.request_approval", json!({"kind":"runtime"}))
        })?;
        self.notify(alert).await;
        let pending = text(
            format!(
                "Waiting for the user's approval of {}. Nothing has been done yet. Do not retry: the runtime runs it once approved and records the outcome.",
                a.id
            ),
            false,
            Some(json!({"status":"awaiting_approval","actionId":a.id,"payloadHash":a.payload_hash})),
        );
        if may_wait
            && self.d.approval_wait_ms.unwrap_or(0) > 0
            && let Some(timers) = &self.d.timers
        {
            let (tx, rx) = tokio::sync::oneshot::channel();
            self.waiters.lock().unwrap().insert(a.id.clone(), tx);
            let at = EpochMs::new(now.get() + self.d.approval_wait_ms.unwrap())
                .map_err(|_| fault("invalid wait time"))?;
            let (done, timeout) = tokio::sync::oneshot::channel();
            let timer = timers.at(
                at,
                Box::new(move || {
                    let _ = done.send(());
                }),
            );
            let result = tokio::select! {r=rx=>r.unwrap_or_else(|_|(pending.clone(),false)),_=timeout=>(pending,false)};
            timer.cancel();
            self.waiters.lock().unwrap().remove(&a.id);
            return Ok(result);
        }
        Ok((pending, false))
    }
    /// Called inside the outbox transaction. Reevaluate policy and claim the action together,
    /// so revocations and other executions under the same grant see a single order.
    fn claim_execution(
        &self,
        a: &Action,
        c: &ActionContent,
        available: bool,
        previous: ActionState,
    ) -> PortResult<Result<ExecutionClaim, Reply>> {
        let decision = self.decide(&Self::session_of(a), &a.tool, c, a.effect_class)?;
        let now = self.d.clock.now();
        if decision.mode == PolicyMode::Hold {
            if previous == ActionState::AwaitingApproval {
                return Err(ErrorEnvelope::new(
                    ErrorCode::FailedPrecondition,
                    format!(
                        "Approval could not be recorded: {}. Resume before approving this action.",
                        decision.reason
                    ),
                )
                .expect("nonempty error"));
            }
            return Ok(Err(Self::held(a, &decision.reason)));
        }
        if previous != ActionState::Approved {
            self.d.actions.update(a, previous)?;
        }
        if previous == ActionState::AwaitingApproval {
            let approval = a
                .approval
                .as_ref()
                .expect("awaiting approval requires a client decision");
            self.resolve_approval_alert(a)?;
            self.audit_action(
                a,
                "action.approve",
                json!({"kind":"client","id":approval.client_id}),
            )?;
        }

        let refusal = match check_approval(a, c, now) {
            ApprovalCheck::Expired => Some((ActionState::Expired, "approval expired".to_owned())),
            ApprovalCheck::ContentChanged => {
                Some((ActionState::Denied, "approval content changed".to_owned()))
            }
            _ if decision.mode == PolicyMode::Deny => {
                Some((ActionState::Denied, format!("policy: {}", decision.reason)))
            }
            ApprovalCheck::Valid if matches!(decision.mode, PolicyMode::Ask | PolicyMode::Notify) => None,
            ApprovalCheck::Missing
                if decision.mode == PolicyMode::Notify && a.grant_id == decision.grant_id =>
            {
                None
            }
            ApprovalCheck::Missing if a.grant_id.is_some() => Some((
                ActionState::Denied,
                format!("grant no longer applies: {}", decision.reason),
            )),
            _ => return Err(fault("action has no authority to execute")),
        };
        if let Some((state, reason)) = refusal {
            let voided = transition_action(a, state, now, Some(reason.clone()))?;
            self.d.actions.update(&voided, a.state)?;
            self.audit_action(&voided, "action.void", json!({"kind":"runtime"}))?;
            return Ok(Err((
                text(
                    format!("The action cannot run ({reason}); nothing was done."),
                    true,
                    Some(json!({"status":state,"actionId":a.id})),
                ),
                false,
            )));
        }
        if !available {
            return Ok(Err((self.unavailable(a), false)));
        }
        let executing = transition_action(a, ActionState::Executing, now, None)?;
        let alert = if let Some(grant) = &a.grant_id {
            Some(self.make_alert(
                a,
                "action_executed",
                &format!(
                        "Ran {}{}",
                        a.tool,
                        a.destination
                            .as_ref()
                            .map(|d| format!(" → {d}"))
                            .unwrap_or_default()
                    ),
                &format!(
                    "Executed under grant {}. Payload hash: {}.",
                    grant, a.payload_hash
                ),
            )?)
        } else {
            None
        };
        self.d.actions.update(&executing, a.state)?;
        if let Some(alert) = &alert {
            self.d.alerts.insert(alert)?;
        }
        self.audit_action(&executing, "action.execute", json!({"kind":"runtime"}))?;
        Ok(Ok(ExecutionClaim {
            action: executing,
            alert,
        }))
    }

    async fn execute(
        &self,
        a: Action,
        t: &ToolDescriptor,
        c: &ActionContent,
        client: Option<Arc<dyn ConnectorClient>>,
        previous: ActionState,
    ) -> PortResult<Reply> {
        let mut claim = None;
        self.d.tx.transaction(&mut || {
            claim = Some(self.claim_execution(&a, c, client.is_some(), previous)?);
            Ok(())
        })?;
        let ExecutionClaim {
            action: executing,
            alert: execution_alert,
        } = match claim.expect("claim transaction ran") {
            Ok(claim) => claim,
            Err(reply) => return Ok(reply),
        };
        // The alert is already durable. Dispatch before awaiting notification delivery.
        let result = client
            .expect("claim requires a connector")
            .call_tool(ConnectorToolCall {
                connector: tool_namespace(&t.name).into(),
                tool: t.name.as_str().split_once('.').unwrap().1.into(),
                arguments: c.payload.as_object().cloned().unwrap_or_default(),
                idempotency_key: a.idempotency_key.as_str().into(),
                effect: a.effect_class,
            })
            .await;
        let r = match result {
            Ok(r) => r,
            Err(_) => {
                let doubt = transition_action(
                    &executing,
                    ActionState::InDoubt,
                    self.d.clock.now(),
                    Some("outcome unknown: the call did not complete".into()),
                )?;
                let alert = self.make_alert(
                    &a,
                    "action_in_doubt",
                    &format!("Unsure whether {} happened", a.tool),
                    "The call did not complete. It will be checked before anything is retried.",
                )?;
                self.d.tx.transaction(&mut || {
                    self.d.actions.update(&doubt, executing.state)?;
                    self.d.alerts.insert(&alert)?;
                    self.audit_action(&doubt, "action.in_doubt", json!({"kind":"runtime"}))
                })?;
                if let Some(execution_alert) = execution_alert {
                    self.notify(execution_alert).await;
                }
                self.notify(alert).await;
                return Ok((
                    text(
                        format!(
                            "The outcome of {} is unknown. Do not retry: the runtime will check whether it happened.",
                            a.id
                        ),
                        true,
                        Some(json!({"status":"in_doubt","actionId":a.id})),
                    ),
                    false,
                ));
            }
        };
        let mut final_action = transition_action(
            &executing,
            if r.is_error {
                ActionState::Failed
            } else {
                ActionState::Succeeded
            },
            self.d.clock.now(),
            Some(
                if r.is_error {
                    "the connector reported an error"
                } else {
                    "completed"
                }
                .into(),
            ),
        )?;
        final_action.result_hash = self.keep_result(&a, t, &r);
        self.d.tx.transaction(&mut || {
            self.d.actions.update(&final_action, executing.state)?;
            self.audit_action(
                &final_action,
                if r.is_error {
                    "action.fail"
                } else {
                    "action.succeed"
                },
                json!({"kind":"runtime"}),
            )
        })?;
        if let Some(execution_alert) = execution_alert {
            self.notify(execution_alert).await;
        }
        Ok((r, true))
    }
    /// Keeps the connector's result with the action that ran (S-102c): an approval usually arrives after
    /// the proposing turn ended, so nobody waits for the result, and the task that resumes reads it from
    /// here. It is redacted (INV-05) and its embedded files are staged, as delivery would do. It is
    /// tainted when the tool's output is untrusted or the session already is (ADR-0016); the task's
    /// session records that taint when it reads the result. The effect already happened, so a result
    /// that cannot be kept never changes the action's outcome: the action then has no result.
    fn keep_result(&self, a: &Action, t: &ToolDescriptor, r: &ToolCallResult) -> Option<Sha256> {
        let untrusted = output_taints_session(t);
        let staged = self
            .stage_blobs(&Self::session_of(a), redact_result(r.clone()), untrusted)
            .ok()?;
        let bytes = serde_json::to_vec(&staged).ok()?;
        let tainted = untrusted || self.d.taint.is_tainted(&a.session_id).unwrap_or(true);
        self.d
            .artifacts
            .put(
                &a.chum_id,
                &bytes,
                &ArtifactMetadata {
                    media_type: MediaType::new("application/json").expect("constant media type"),
                    provenance: ArtifactProvenance {
                        inputs: vec![a.payload_hash.clone()],
                        skill: None,
                        script_hash: None,
                        task_id: Some(a.task_id.clone()),
                        tainted,
                    },
                    created_at: self.d.clock.now(),
                },
            )
            .ok()
            .map(|stored| stored.sha256)
    }
    fn make_alert(&self, a: &Action, kind: &str, title: &str, body: &str) -> PortResult<Alert> {
        decode(
            json!({"id":self.d.ids.next::<AlertId>().map_err(|_|fault("invalid id"))?,"chumId":a.chum_id,"kind":kind,"actionId":a.id,"taskId":a.task_id,"state":"unread","title":short(title,200),"body":short(body,4000),"createdAt":self.d.clock.now()}),
        )
    }
    fn get(&self, id: &ActionId) -> PortResult<Action> {
        self.d
            .actions
            .get(id)?
            .ok_or_else(|| fault(format!("no action {id}")))
    }
    fn load(&self, a: &Action) -> PortResult<(ActionContent, ToolDescriptor)> {
        let stored = self
            .d
            .artifacts
            .get(&a.chum_id, &a.payload_hash)?
            .ok_or_else(|| fault("outbox payload missing"))?;
        let doc: PayloadDocument =
            serde_json::from_slice(&stored.bytes).map_err(|_| fault("invalid outbox payload"))?;
        let c = content_of_document(&doc);
        if payload_hash(&c) != a.payload_hash {
            return Err(fault("outbox payload differs"));
        }
        let t = ToolDescriptor {
            name: a.tool.clone(),
            description: String::new(),
            input_schema: json!({"type":"object"}),
            effect: Some(a.effect_class),
            account: a.account.clone(),
            output_trust: None,
            destination_params: None,
        };
        Ok((c, t))
    }
    fn resolve_approval_alert(&self, a: &Action) -> PortResult<()> {
        for mut alert in self
            .d
            .alerts
            .list_by_chum(&a.chum_id, Some(&[AlertState::Unread, AlertState::Seen]))?
        {
            if alert.action_id.as_ref() == Some(&a.id) && alert.kind == AlertKind::ApprovalRequest {
                alert.state = AlertState::Resolved;
                self.d.alerts.update(&alert)?;
            }
        }
        Ok(())
    }
    /// The text of each referenced artifact of the session's Chum, or why the call cannot take them in
    /// (ADR-0060). A tainted artifact taints the session first (§10.5).
    fn artifact_texts(
        &self,
        s: &GatewaySession,
        refs: &[Sha256],
    ) -> PortResult<Result<BTreeMap<Sha256, String>, String>> {
        if refs.len() > MAX_ARTIFACT_REFS {
            return Ok(Err(format!(
                "a call may name at most {MAX_ARTIFACT_REFS} artifacts."
            )));
        }
        let mut texts = BTreeMap::new();
        let mut total = 0;
        for h in refs {
            let Some(v) = self.d.artifacts.get(&s.chum_id, h)? else {
                return Ok(Err(format!(
                    "{ARTIFACT_REF_PREFIX}{h}{ARTIFACT_REF_SUFFIX} names no artifact of yours."
                )));
            };
            let Ok(t) = String::from_utf8(v.bytes) else {
                return Ok(Err(format!(
                    "artifact {h} is not text, so it cannot go into an argument."
                )));
            };
            total += t.len();
            if total > MAX_RESOLVED_ARTIFACT_BYTES {
                return Ok(Err(format!(
                    "the named artifacts hold more than {MAX_RESOLVED_ARTIFACT_BYTES} bytes of text."
                )));
            }
            if v.artifact.provenance.tainted {
                self.d.taint.mark(&s.session_id, TaintSource::Artifact(h))?;
            }
            texts.insert(h.clone(), t);
        }
        Ok(Ok(texts))
    }
    fn audit_action(&self, a: &Action, what: &str, actor: Value) -> PortResult<()> {
        self.d.audit.append(&decode(json!({"id":self.d.ids.next::<AuditId>().map_err(|_|fault("invalid id"))?,"at":self.d.clock.now(),"actor":actor,"what":what,"refs":{"actionId":a.id,"taskId":a.task_id,"sessionId":a.session_id,"tool":a.tool,"state":a.state},"hashes":[a.payload_hash]}))?)
    }
    async fn notify(&self, a: Alert) {
        if let Some(n) = &self.d.notifier {
            let _ = n.notify(a).await;
        }
    }
    /// Hands a result to a call still waiting for this action; that call delivers it (and records any taint).
    fn wake(&self, id: &ActionId, r: ToolCallResult, from_connector: bool) {
        if let Some(tx) = self.waiters.lock().unwrap().remove(id) {
            let _ = tx.send((r, from_connector));
        }
    }
    fn session_of(a: &Action) -> GatewaySession {
        GatewaySession {
            session_id: a.session_id.clone(),
            chum_id: a.chum_id.clone(),
            kind: openchums_protocol::SessionKind::Task,
            task_id: Some(a.task_id.clone()),
        }
    }
    fn held(a: &Action, reason: &str) -> Reply {
        (
            text(
                format!("Paused ({reason}); action {} is held and nothing was done.", a.id),
                true,
                Some(json!({"status":"held","actionId":a.id})),
            ),
            false,
        )
    }
    fn unavailable(&self, a: &Action) -> ToolCallResult {
        text(
            format!(
                "{} is unavailable; {} stays approved.",
                tool_namespace(&a.tool),
                a.id
            ),
            true,
            Some(json!({"status":"blocked","blockedReason":"connector_unavailable","actionId":a.id})),
        )
    }
}
