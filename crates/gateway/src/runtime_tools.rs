//! Session-scoped runtime tools. No secret, grant or policy repositories are reachable here.
use crate::{
    GatewaySession, TaintSource, TaintTracker,
    pipeline::{decode, fault, text},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use openchums_core::*;
use openchums_protocol::*;
use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc};
pub type UserMessageCheck = Arc<dyn Fn(&ChumId, &str) -> bool + Send + Sync>;
#[derive(Clone)]
pub struct RuntimeToolsDeps {
    pub clock: Arc<dyn Clock>,
    pub ids: Arc<dyn IdGen>,
    pub tx: Arc<dyn Transactor>,
    pub tasks: Arc<dyn TaskRepository>,
    pub leases: Arc<dyn LeaseRepository>,
    pub actions: Arc<dyn ActionRepository>,
    pub memories: Arc<dyn MemoryRepository>,
    pub artifacts: Arc<dyn ArtifactStore>,
    pub messages: Arc<dyn MessageRepository>,
    pub alerts: Arc<dyn AlertRepository>,
    /// Reads and records session taint (§10.5, ADR-0016); exposes no grant, policy or secret.
    pub taint: TaintTracker,
    pub is_user_message: UserMessageCheck,
    pub notifier: Option<Arc<dyn Notifier>>,
    /// Runs the session's pinned skill (`chum.skill.run`, ADR-0053); `None` where no engine runs.
    pub skill_runs: Option<Arc<dyn SkillRuns>>,
    pub skill_drafts: Option<Arc<dyn SkillDrafts>>,
    /// Starts attended skill tasks (`chum.task.start`, ADR-0055); `None` where no coordinator runs.
    pub task_starts: Option<Arc<dyn TaskStarts>>,
}
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
macro_rules! args {($name:ident{$($f:ident:$t:ty),*$(,)?})=>{#[derive(Serialize,Deserialize,JsonSchema)]#[serde(rename_all="camelCase",deny_unknown_fields)]struct $name{$($f:$t),*}}}
args!(GetArgs { sha256: Sha256 });
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PutArgs {
    media_type: MediaType,
    #[serde(default, deserialize_with = "present")]
    #[schemars(with = "String")]
    text: Option<String>,
    #[serde(default, deserialize_with = "present")]
    #[schemars(with = "String")]
    base64: Option<String>,
    #[serde(default, deserialize_with = "present")]
    #[schemars(with = "Vec<Sha256>")]
    inputs: Option<Vec<Sha256>>,
}
args!(AskArgs{question:Text<1,4000>});
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProposeArgs {
    kind: MemoryKind,
    subject_key: SubjectKey,
    statement: Text<1, 1000>,
    epistemic: EpistemicLabel,
    #[serde(default, deserialize_with = "present")]
    #[schemars(length(max = 20))]
    #[schemars(with = "Vec<ProvenanceRef>")]
    provenance: Option<Vec<ProvenanceRef>>,
    #[serde(default, deserialize_with = "present")]
    #[schemars(with = "MemoryScope")]
    scope: Option<MemoryScope>,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SearchArgs {
    query: Text<1, 500>,
    #[serde(default, deserialize_with = "present")]
    #[schemars(range(min = 1, max = 20))]
    #[schemars(with = "u64")]
    limit: Option<PositiveInt>,
}
#[derive(Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
enum UpdateStatus {
    Succeeded,
    Failed,
    WaitingInput,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateArgs {
    status: UpdateStatus,
    summary: Text<1, 4000>,
    #[serde(default, deserialize_with = "present")]
    #[schemars(length(max = 50))]
    #[schemars(with = "Vec<Sha256>")]
    artifacts: Option<Vec<Sha256>>,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SkillRunArgs {
    /// Each declared input of the pinned skill, bound to a file path relative to your workspace or to
    /// one of your artifacts as {"artifact": "<sha256>"}.
    #[schemars(length(max = 32))]
    inputs: std::collections::BTreeMap<String, SkillInputArg>,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
enum SkillInputArg {
    Path(Text<1, 512>),
    Artifact(ArtifactInputArg),
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ArtifactInputArg {
    artifact: Sha256,
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TaskStartArgs {
    /// The name of one of your skills.
    skill: Text<1, 128>,
    /// A short title for the task.
    title: Title,
    /// What the user asked for, in a sentence or two.
    request: Text<1, 2000>,
}
args!(DraftArgs {
    name: SkillName,
    description: Text<1,1000>,
    instructions: Text<1,64000>,
    inputs: Vec<NamedDescription>,
    outputs: Vec<NamedDescription>,
    checks: Vec<NamedDescription>,
    needed_tools: Vec<ToolName>,
    run: SkillRunSpec,
    files: std::collections::BTreeMap<String, String>
});
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReadDraftArgs {
    #[serde(default, deserialize_with = "present")]
    #[schemars(with = "Text<1,512>")]
    path: Option<Text<1, 512>>,
}
fn schema<T: JsonSchema>() -> Value {
    let mut v = serde_json::to_value(schema_for!(T)).expect("argument schema");
    v.as_object_mut().unwrap().remove("$schema");
    v
}
pub fn runtime_tools() -> Vec<ToolDescriptor> {
    [
        (
            "chum.artifact.get",
            "Read one of your stored artifacts by its sha256.",
            schema::<GetArgs>(),
            EffectClass::Read,
        ),
        (
            "chum.artifact.put",
            "Store content as an artifact in your private store; returns its sha256.",
            schema::<PutArgs>(),
            EffectClass::Internal,
        ),
        (
            "chum.ask_user",
            "Ask the user a question. The answer arrives later as a user message.",
            schema::<AskArgs>(),
            EffectClass::Internal,
        ),
        (
            "chum.memory.propose",
            "Propose a memory about a subject. It replaces the current one for that subject.",
            schema::<ProposeArgs>(),
            EffectClass::Internal,
        ),
        (
            "chum.memory.search",
            "Search your memories. Results carry how each one is known.",
            schema::<SearchArgs>(),
            EffectClass::Read,
        ),
        (
            "chum.skill.draft",
            "Save a new immutable draft of this lesson's skill. Include instructions, declared inputs and outputs, check commands, and UTF-8 files under scripts/, templates/, or fixtures/. Fixture files use fixtures/<case>/inputs/<name>, expected/<name>, and fixture.json with a source label.",
            schema::<DraftArgs>(),
            EffectClass::Internal,
        ),
        (
            "chum.skill.preview",
            "Run a draft owned by this lesson on its fixture cases in this session's sandbox.",
            schema::<SkillPin>(),
            EffectClass::Internal,
        ),
        (
            "chum.skill.read_draft",
            "List this lesson's latest draft metadata and file paths, or read one text file by path.",
            schema::<ReadDraftArgs>(),
            EffectClass::Read,
        ),
        (
            "chum.skill.run",
            "Run your task's pinned skill on files in your workspace: its checks on the inputs, its script, then its checks on the outputs. Outputs are stored as artifacts. A failing step stops the task.",
            schema::<SkillRunArgs>(),
            EffectClass::Internal,
        ),
        (
            "chum.task.start",
            "Start a task that runs one of your skills for work the user just asked for. The task runs in its own session on the skill's newest version that may run while the user watches; its result and every action it proposes reach the user.",
            schema::<TaskStartArgs>(),
            EffectClass::Internal,
        ),
        (
            "chum.task.update",
            "Report your task's outcome, or that it waits for the user's input.",
            schema::<UpdateArgs>(),
            EffectClass::Internal,
        ),
    ]
    .into_iter()
    .map(|(n, d, input_schema, effect)| ToolDescriptor {
        name: ToolName::new(n).unwrap(),
        description: d.into(),
        input_schema,
        effect: Some(effect),
        destination_params: None,
        account: None,
        // The runtime writes these results. `chum.artifact.get` records taint itself when it returns a
        // tainted artifact's content (ADR-0016).
        output_trust: Some(OutputTrust::Trusted),
    })
    .collect()
}
pub fn runtime_tool_client(deps: RuntimeToolsDeps, session: GatewaySession) -> Arc<dyn ConnectorClient> {
    Arc::new(RuntimeClient { d: deps, s: session })
}
struct RuntimeClient {
    d: RuntimeToolsDeps,
    s: GatewaySession,
}
fn fail(s: impl Into<String>) -> ToolCallResult {
    text(s, true, None)
}
fn parse<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T, ToolCallResult> {
    serde_json::from_value(v.clone())
        .map_err(|_| fail("Invalid arguments: the arguments do not match the tool schema."))
}
impl RuntimeClient {
    async fn run(&self, name: &str, args: Value) -> PortResult<ToolCallResult> {
        // Validation failures are ordinary MCP tool results, never transport failures.
        macro_rules! parse {
            ($t:ty) => {
                match parse::<$t>(&args) {
                    Ok(v) => v,
                    Err(r) => return Ok(r),
                }
            };
        }
        match name {
            "chum.artifact.get" => {
                let a = parse!(GetArgs);
                let Some(found) = self.d.artifacts.get(&self.s.chum_id, &a.sha256)? else {
                    return Ok(fail(format!("No artifact {} in your store.", a.sha256)));
                };
                let mut meta = json!({"sha256":found.artifact.sha256,"mediaType":found.artifact.media_type,"size":found.artifact.size});
                if found.bytes.len() > 256 * 1024 {
                    return Ok(text(
                        format!(
                            "Artifact {} is {} bytes; too large to return inline.",
                            a.sha256,
                            found.bytes.len()
                        ),
                        false,
                        Some(meta),
                    ));
                }
                let mt = found.artifact.media_type.as_str().to_ascii_lowercase();
                let textual = mt.starts_with("text/")
                    || mt.ends_with("/json")
                    || mt.ends_with("+json")
                    || mt.ends_with("/xml")
                    || mt.ends_with("+xml")
                    || mt == "application/csv";
                if found.artifact.provenance.tainted {
                    // Recorded before the content is returned; on failure the content is withheld.
                    self.d
                        .taint
                        .mark(&self.s.session_id, TaintSource::Artifact(&a.sha256))?;
                }
                let output = if textual {
                    String::from_utf8_lossy(&found.bytes).into_owned()
                } else {
                    meta["encoding"] = json!("base64");
                    STANDARD.encode(&found.bytes)
                };
                Ok(text(output, false, Some(meta)))
            }
            "chum.artifact.put" => {
                let a = parse!(PutArgs);
                let bytes = match (a.text, a.base64) {
                    (Some(t), None) => t.into_bytes(),
                    (None, Some(b)) => decode_node_base64(&b),
                    _ => return Ok(fail("Give exactly one of text or base64.")),
                };
                if bytes.len() > 8 * 1024 * 1024 {
                    return Ok(fail("Artifact too large."));
                }
                let mut provenance = json!({"inputs":a.inputs.unwrap_or_default(),"tainted":self.d.taint.is_tainted(&self.s.session_id)?});
                if let Some(t) = &self.s.task_id {
                    provenance["taskId"] = json!(t);
                }
                let artifact = self.d.artifacts.put(
                    &self.s.chum_id,
                    &bytes,
                    &ArtifactMetadata {
                        media_type: a.media_type,
                        provenance: decode(provenance)?,
                        created_at: self.d.clock.now(),
                    },
                )?;
                Ok(text(
                    format!("Stored as {}.", artifact.sha256),
                    false,
                    Some(json!({"sha256":artifact.sha256,"size":artifact.size})),
                ))
            }
            "chum.ask_user" => {
                let a = parse!(AskArgs);
                let now = self.d.clock.now();
                let mut alert_value = json!({"id":self.d.ids.next::<AlertId>().map_err(|_|fault("invalid id"))?,"chumId":self.s.chum_id,"kind":"blocker","state":"unread","title":"A question for you","body":a.question,"createdAt":now});
                if let Some(t) = &self.s.task_id {
                    alert_value["taskId"] = json!(t);
                }
                let alert: Alert = decode(alert_value)?;
                let message: Message = decode(
                    json!({"id":self.d.ids.next::<MessageId>().map_err(|_|fault("invalid id"))?,"chumId":self.s.chum_id,"sessionId":self.s.session_id,"seq":1,"role":"chum","content":{"text":a.question},"createdAt":now}),
                )?;
                self.d.tx.transaction(&mut || {
                    self.d.messages.append(&message)?;
                    self.d.alerts.insert(&alert)
                })?;
                if let Some(n) = &self.d.notifier {
                    let n = n.clone();
                    tokio::spawn(async move {
                        let _ = n.notify(alert).await;
                    });
                }
                Ok(text(
                    "Your question was sent. The answer will arrive as a user message.",
                    false,
                    None,
                ))
            }
            "chum.memory.propose" => {
                let a = parse!(ProposeArgs);
                if a.provenance.as_ref().is_some_and(|p| p.len() > 20) {
                    return Ok(fail("Invalid arguments: too many provenance references."));
                }
                let now = self.d.clock.now();
                let mut provenance = vec![decode(json!({"kind":"session","ref":self.s.session_id}))?];
                provenance.extend(a.provenance.unwrap_or_default());
                let user_message_ids = provenance
                    .iter()
                    .filter(|p: &&ProvenanceRef| {
                        p.kind == ProvenanceKind::Message
                            && (self.d.is_user_message)(&self.s.chum_id, p.r#ref.as_str())
                    })
                    .map(|p| p.r#ref.as_str().to_owned())
                    .collect::<BTreeSet<_>>();
                let proposal = MemoryProposal {
                    kind: a.kind,
                    subject_key: a.subject_key.clone(),
                    statement: a.statement.clone(),
                    epistemic: a.epistemic,
                    provenance,
                    scope: a
                        .scope
                        .unwrap_or(MemoryScope::new("chum").expect("default scope")),
                };
                let mut write = None;
                self.d.tx.transaction(&mut || {
                    let active = self
                        .d
                        .memories
                        .active_for(&self.s.chum_id, a.subject_key.as_str())?;
                    let w = plan_memory_write(
                        &self.s.chum_id,
                        active.as_ref(),
                        &proposal,
                        &ProposalSource {
                            tainted: self.d.taint.is_tainted(&self.s.session_id)?,
                            user_message_ids: user_message_ids.clone(),
                        },
                        self.d.ids.next::<MemoryId>().map_err(|_| fault("invalid id"))?,
                        now,
                    )?;
                    self.d.memories.apply(&w)?;
                    write = Some(w);
                    Ok(())
                })?;
                let w = write.unwrap();
                let label = w.record().epistemic;
                let kind = if matches!(w, MemoryWrite::Unchanged { .. }) {
                    "unchanged"
                } else {
                    "insert"
                };
                Ok(text(
                    format!(
                        "Memory {kind}: {}",
                        phrase_with_label(label, a.statement.as_str(), None)
                    ),
                    false,
                    Some(json!({"subjectKey":a.subject_key,"epistemic":label,"write":kind})),
                ))
            }
            "chum.memory.search" => {
                let a = parse!(SearchArgs);
                let limit = a.limit.map_or(8, PositiveInt::get);
                if !(1..=20).contains(&limit) {
                    return Ok(fail("Invalid arguments: limit must be between 1 and 20."));
                }
                let found = self
                    .d
                    .memories
                    .search(&self.s.chum_id, a.query.as_str(), limit as usize)?;
                self.d.memories.mark_used(
                    &found.iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
                    self.d.clock.now(),
                )?;
                let items=found.iter().map(|m|json!({"id":m.id,"subjectKey":m.subject_key,"kind":m.kind,"epistemic":m.epistemic,"statement":m.statement})).collect::<Vec<_>>();
                let lines = found
                    .iter()
                    .map(|m| {
                        format!(
                            "- {}: {}",
                            m.subject_key,
                            phrase_with_label(m.epistemic, m.statement.as_str(), None)
                        )
                    })
                    .collect::<Vec<_>>();
                Ok(text(
                    if lines.is_empty() {
                        "Nothing found.".into()
                    } else {
                        lines.join("\n")
                    },
                    false,
                    Some(json!({"memories":items})),
                ))
            }
            "chum.skill.draft" => {
                let a = parse!(DraftArgs);
                let Some(drafts) = &self.d.skill_drafts else {
                    return Ok(fail("Drafts are unavailable."));
                };
                let draft = drafts.save(
                    &self.s.session_id,
                    DraftSkillRequest {
                        name: a.name,
                        instructions: a.instructions,
                        files: a.files,
                        meta: SkillMeta {
                            description: a.description,
                            inputs: a.inputs,
                            outputs: a.outputs,
                            checks: a.checks,
                            needed_tools: a.needed_tools,
                            run: Some(a.run),
                            provenance: vec![],
                            status_history: vec![],
                        },
                    },
                )?;
                Ok(text(
                    format!("Saved draft {}@{}.", draft.name, draft.version.get()),
                    false,
                    Some(json!({"name": draft.name, "version": draft.version, "status": draft.status})),
                ))
            }
            "chum.skill.preview" => {
                let pin = parse!(SkillPin);
                let Some(runs) = &self.d.skill_runs else {
                    return Ok(fail("Draft checks are unavailable."));
                };
                Ok(match runs.try_draft(&self.s.session_id, pin).await? {
                    Ok(cases) => {
                        let passed = !cases.is_empty() && cases.iter().all(FixtureCaseOutcome::passed);
                        text(
                            format!("Checked {} fixture case(s) in this lesson.", cases.len()),
                            !passed,
                            Some(json!({"passed":passed,"cases":cases.iter().map(|c| json!({
                                "case":c.case,"checks":c.checks,"expectedMatched":c.expected_matched,"reason":c.reason,
                            })).collect::<Vec<_>>()})),
                        )
                    }
                    Err(reason) => fail(reason),
                })
            }
            "chum.skill.read_draft" => {
                let a = parse!(ReadDraftArgs);
                let Some(drafts) = &self.d.skill_drafts else {
                    return Ok(fail("Drafts are unavailable."));
                };
                let value = drafts.read(&self.s.session_id, a.path.as_ref().map(|p| p.as_str()))?;
                Ok(text(value.to_string(), false, Some(value)))
            }
            "chum.skill.run" => {
                let a = parse!(SkillRunArgs);
                if a.inputs.len() > 32 {
                    return Ok(fail("Invalid arguments: too many inputs."));
                }
                let Some(runs) = &self.d.skill_runs else {
                    return Ok(fail("Skills cannot run here: no engine runs workers."));
                };
                let mut request = SkillRunRequest::default();
                for (name, input) in a.inputs {
                    match input {
                        SkillInputArg::Path(p) => {
                            request.inputs.insert(name, p.as_str().to_owned());
                        }
                        SkillInputArg::Artifact(a) => {
                            request.artifacts.insert(name, a.artifact);
                        }
                    }
                }
                Ok(match runs.run(&self.s.session_id, request).await? {
                    SkillRunOutcome::Succeeded {
                        run_dir,
                        outputs,
                        checks,
                    } => {
                        let mut lines = vec![format!(
                            "The skill ran in {run_dir}; {} check(s) passed.",
                            checks.len()
                        )];
                        lines.extend(outputs.iter().map(|(n, h)| format!("- {n}: artifact {h}")));
                        // How an action takes an output exactly (ADR-0060).
                        lines.push(format!(
                            "To put an output into an action's arguments exactly as the skill wrote it, write {ARTIFACT_REF_PREFIX}<sha256>{ARTIFACT_REF_SUFFIX} where its text goes; the runtime puts the artifact's text there before you are asked to approve. Never retype an output."
                        ));
                        text(
                            lines.join("\n"),
                            false,
                            Some(json!({
                                "runDir": run_dir,
                                "checks": checks,
                                "outputs": outputs.iter().map(|(n, h)| json!({"name": n, "sha256": h})).collect::<Vec<_>>(),
                            })),
                        )
                    }
                    SkillRunOutcome::Failed { reason } => text(
                        format!("{reason} The task is stopped."),
                        true,
                        Some(json!({"taskStopped": true, "reason": reason})),
                    ),
                    SkillRunOutcome::Refused { reason } => fail(reason),
                })
            }
            "chum.task.start" => {
                let a = parse!(TaskStartArgs);
                let Some(starts) = &self.d.task_starts else {
                    return Ok(fail("Tasks cannot be started here."));
                };
                let request = TaskStartRequest {
                    skill: a.skill.to_string(),
                    title: a.title.to_string(),
                    request: a.request.to_string(),
                    // Filled by the runtime from its record of the calling turn (S-102b).
                    user_words: vec![],
                };
                Ok(match starts.start(&self.s.session_id, request)? {
                    Ok(task) => {
                        let pin = task.skill_pin.as_ref().expect("an attended task is pinned");
                        text(
                            format!(
                                "Started task {} ({}) with {}@{}. It runs in its own session; its result and any approval requests reach the user. Leave this work to the task: do not compute or state its results, or take its actions, yourself. Tell the user the task will show the result and ask before each action.",
                                task.id,
                                task.title,
                                pin.name,
                                pin.version.get()
                            ),
                            false,
                            Some(json!({"taskId": task.id, "skill": pin})),
                        )
                    }
                    Err(why) => fail(why),
                })
            }
            "chum.task.update" => {
                let a = parse!(UpdateArgs);
                if a.artifacts.as_ref().is_some_and(|a| a.len() > 50) {
                    return Ok(fail("Invalid arguments: too many artifacts."));
                }
                let Some(task_id) = &self.s.task_id else {
                    return Ok(fail("This session has no task to update."));
                };
                let Some(task) = self.d.tasks.get(task_id)?.filter(|t| t.chum_id == self.s.chum_id) else {
                    return Ok(fail("Your task was not found."));
                };
                if task.owner_session_id.as_ref() != Some(&self.s.session_id) {
                    return Ok(fail("This session does not own the task."));
                }
                let artifacts = a.artifacts.unwrap_or_default();
                for h in &artifacts {
                    if self.d.artifacts.get(&self.s.chum_id, h)?.is_none() {
                        return Ok(fail(format!("No artifact {h} in your store.")));
                    }
                }
                let unfinished: Vec<Action> = self
                    .d
                    .actions
                    .list_by_state(
                        &[
                            ActionState::Proposed,
                            ActionState::AwaitingApproval,
                            ActionState::Approved,
                            ActionState::Executing,
                            ActionState::InDoubt,
                        ],
                        Some(&self.s.chum_id),
                    )?
                    .into_iter()
                    .filter(|a| a.task_id == task.id)
                    .collect();
                if a.status == UpdateStatus::Succeeded && !unfinished.is_empty() {
                    return Ok(fail(format!(
                        "{} action(s) of this task are not finished; it cannot succeed yet.",
                        unfinished.len()
                    )));
                }
                // A task that waits while its own actions wait for the user's decision waits for those
                // decisions: they resume it (§6.1, §10.4). As `waiting_input` it would wait for an answer
                // that the approvals never give (S-105b).
                let awaiting = unfinished
                    .iter()
                    .filter(|a| matches!(a.state, ActionState::Proposed | ActionState::AwaitingApproval))
                    .count();
                let state = match a.status {
                    UpdateStatus::Succeeded => TaskState::Succeeded,
                    UpdateStatus::Failed => TaskState::Failed,
                    UpdateStatus::WaitingInput if awaiting > 0 => TaskState::WaitingApproval,
                    UpdateStatus::WaitingInput => TaskState::WaitingInput,
                };
                let transition = match transition_task(
                    &task,
                    state,
                    TransitionOptions {
                        at: self.d.clock.now(),
                        blocked: None,
                    },
                ) {
                    Ok(t) => t,
                    Err(e) => return Ok(fail(e.message())),
                };
                let mut next = transition.task;
                if !matches!(state, TaskState::WaitingInput | TaskState::WaitingApproval) {
                    next.outcome = Some(decode(json!({"summary":a.summary,"artifacts":artifacts}))?);
                }
                self.d.tx.transaction(&mut || {
                    self.d.tasks.update(&next)?;
                    if transition.effects.contains(&TaskTransitionEffect::ReleaseLeases) {
                        self.d.leases.release(&task.id)?;
                    }
                    Ok(())
                })?;
                let said = if state == TaskState::WaitingApproval {
                    format!(
                        "Task is now waiting_approval: {awaiting} action(s) wait for the user's decision. \
                         The task continues once they are decided; end your turn now."
                    )
                } else {
                    format!(
                        "Task is now {}.",
                        serde_json::to_value(state).unwrap().as_str().unwrap()
                    )
                };
                Ok(text(said, false, Some(json!({"taskId":task.id,"state":state}))))
            }
            _ => Ok(fail(format!("Unknown runtime tool {name}."))),
        }
    }
}
impl ConnectorClient for RuntimeClient {
    fn call_tool(&self, call: ConnectorToolCall) -> BoxFuture<'_, PortResult<ToolCallResult>> {
        Box::pin(async move {
            self.run(
                &format!("{}.{}", call.connector, call.tool),
                Value::Object(call.arguments),
            )
            .await
        })
    }
    fn reconcile(&self, _: ConnectorToolCall) -> BoxFuture<'_, PortResult<ReconcileOutcome>> {
        Box::pin(async { Ok(ReconcileOutcome::NotFound) })
    }
}
// Node Buffer.from(base64) ignores whitespace/non-alphabet and accepts URL-safe alphabet.
fn decode_node_base64(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut buf, mut bits) = (0u32, 0u8);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        buf = (buf << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn integral_json_limit_spellings_match_archived_number_schema() {
        for raw in [
            r#"{"query":"x","limit":1}"#,
            r#"{"query":"x","limit":1.0}"#,
            r#"{"query":"x","limit":1e0}"#,
        ] {
            assert!(serde_json::from_str::<SearchArgs>(raw).is_ok(), "{raw}");
        }
        for raw in [
            r#"{"query":"x","limit":null}"#,
            r#"{"query":"x","limit":1.5}"#,
            r#"{"query":"x","limit":"1"}"#,
        ] {
            assert!(serde_json::from_str::<SearchArgs>(raw).is_err(), "{raw}");
        }
    }
    #[test]
    fn optional_argument_schema_excludes_null_and_keeps_bounds() {
        let tools = runtime_tools();
        let put = tools
            .iter()
            .find(|t| t.name.as_str() == "chum.artifact.put")
            .unwrap();
        assert_eq!(put.input_schema["properties"]["text"]["type"], "string");
        assert_eq!(put.input_schema["additionalProperties"], false);
        let search = tools
            .iter()
            .find(|t| t.name.as_str() == "chum.memory.search")
            .unwrap();
        assert_eq!(search.input_schema["properties"]["limit"]["maximum"], 20.0);
        assert_eq!(search.input_schema["properties"]["limit"]["minimum"], 1.0);
        assert_eq!(search.input_schema["required"], json!(["query"]));
    }
    #[test]
    fn base64_matches_node_ignored_characters_and_url_safe_alphabet() {
        for (encoded, bytes) in [
            ("aG Vs!bG8=ignored", b"hello".as_slice()),
            ("aGVsbG8", b"hello".as_slice()),
            ("_w", &[255]),
            ("a", b"".as_slice()),
        ] {
            assert_eq!(decode_node_base64(encoded), bytes);
        }
    }
}
