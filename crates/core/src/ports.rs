//! Object-safe ports: repositories are synchronous and async boundaries use boxed standard futures.
use crate::{AcquireResult, MemoryWrite};
use openchums_protocol::*;
use std::{collections::BTreeMap, future::Future, pin::Pin};
pub type PortResult<T> = Result<T, ErrorEnvelope>;
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub trait Transactor: Send + Sync {
    fn transaction(&self, operation: &mut dyn FnMut() -> PortResult<()>) -> PortResult<()>;
}
pub trait ChumRepository: Send + Sync {
    fn insert(&self, v: &Chum) -> PortResult<()>;
    fn update(&self, v: &Chum) -> PortResult<()>;
    fn get(&self, id: &ChumId) -> PortResult<Option<Chum>>;
    fn list(&self) -> PortResult<Vec<Chum>>;
}
pub trait ResponsibilityRepository: Send + Sync {
    fn insert(&self, v: &Responsibility) -> PortResult<()>;
    fn list_by_chum(&self, id: &ChumId) -> PortResult<Vec<Responsibility>>;
}
pub trait TriggerRepository: Send + Sync {
    fn insert(&self, v: &Trigger) -> PortResult<()>;
    fn update(&self, v: &Trigger) -> PortResult<()>;
    fn get(&self, id: &TriggerId) -> PortResult<Option<Trigger>>;
    fn list_by_chum(&self, id: &ChumId) -> PortResult<Vec<Trigger>>;
    fn list_enabled(&self) -> PortResult<Vec<Trigger>>;
    fn get_evaluated_until(&self, id: &TriggerId) -> PortResult<Option<EpochMs>>;
    fn set_evaluated_until(&self, id: &TriggerId, at: EpochMs) -> PortResult<()>;
}
pub trait EventRepository: Send + Sync {
    fn insert_if_new(&self, v: &Event) -> PortResult<bool>;
    fn get_by_source_external_id(&self, source: &str, external_id: &str) -> PortResult<Option<Event>>;
}
/// What ingesting one event did (§6.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IngestOutcome {
    /// The event was already known by `(source, externalId)`, so nothing was done (§15.1).
    pub duplicate: bool,
    /// The stored event: the earlier one for a duplicate.
    pub event_id: EventId,
    /// Tasks this event created.
    pub created: Vec<TaskId>,
    /// Queued tasks of the same trigger key that this event joined (batches, trigger dedupe keys).
    pub joined: Vec<TaskId>,
}
/// The trigger pipeline after the normalize stage: dedupe, filter, batch and create task (§6.2, ADR-0019).
/// Plain code (INV-15); ingesting the same event again changes nothing (INV-08).
pub trait EventSink: Send + Sync {
    fn ingest(&self, event: &Event) -> PortResult<IngestOutcome>;
}
#[derive(Clone, Debug)]
pub struct TaskInsertResult {
    pub task: Task,
    pub created: bool,
}
pub trait TaskRepository: Send + Sync {
    fn insert_if_new(&self, v: &Task) -> PortResult<TaskInsertResult>;
    fn update(&self, v: &Task) -> PortResult<()>;
    fn get(&self, id: &TaskId) -> PortResult<Option<Task>>;
    fn get_by_idempotency_key(&self, key: &str) -> PortResult<Option<Task>>;
    fn list_by_state(&self, states: &[TaskState], chum_id: Option<&ChumId>) -> PortResult<Vec<Task>>;
}
pub trait LeaseRepository: Send + Sync {
    fn acquire(
        &self,
        names: &[LeaseName],
        holder: &TaskId,
        now: EpochMs,
        ttl_ms: i64,
    ) -> PortResult<AcquireResult>;
    fn heartbeat(&self, holder: &TaskId, now: EpochMs, ttl_ms: i64) -> PortResult<bool>;
    fn release(&self, holder: &TaskId) -> PortResult<()>;
    fn expire(&self, now: EpochMs) -> PortResult<Vec<Lease>>;
    fn list(&self) -> PortResult<Vec<Lease>>;
}
pub trait SessionRepository: Send + Sync {
    fn insert(&self, v: &Session) -> PortResult<()>;
    /// Taint is sticky (§10.5, ADR-0016): an update never clears a stored `tainted` flag, so a writer holding
    /// an older copy cannot undo a concurrent mark.
    fn update(&self, v: &Session) -> PortResult<()>;
    /// Atomically marks the session tainted. Returns whether it was clean before; fails if it does not exist.
    fn mark_tainted(&self, id: &SessionId) -> PortResult<bool>;
    fn get(&self, id: &SessionId) -> PortResult<Option<Session>>;
    fn list_by_chum(&self, id: &ChumId) -> PortResult<Vec<Session>>;
    fn list_by_task(&self, id: &TaskId) -> PortResult<Vec<Session>>;
    fn get_foreground(&self, id: &ChumId) -> PortResult<Option<SessionId>>;
    fn set_foreground(&self, id: &ChumId, session: Option<&SessionId>) -> PortResult<()>;
}
/// `seq` is overwritten by the repository's atomic per-Chum sequence allocator.
pub trait MessageRepository: Send + Sync {
    fn append(&self, v: &Message) -> PortResult<Message>;
    fn list_by_chum(
        &self,
        id: &ChumId,
        after_seq: Option<u64>,
        limit: Option<usize>,
    ) -> PortResult<Vec<Message>>;
    fn list_by_session(&self, id: &SessionId) -> PortResult<Vec<Message>>;
    /// Delete a session's transcript (§15.4): its messages and the stream events that carried them.
    /// Returns how many messages were deleted.
    fn delete_transcript(&self, id: &SessionId) -> PortResult<u64>;
}
#[derive(Clone, Debug)]
pub struct StreamEvent {
    pub chum_id: ChumId,
    pub seq: u64,
    pub at: EpochMs,
    pub kind: String,
    pub data: JsonObject,
}
pub trait EventStream: Send + Sync {
    fn publish(&self, id: &ChumId, kind: &str, data: &JsonObject, at: EpochMs) -> PortResult<StreamEvent>;
    fn since(&self, id: &ChumId, after_seq: u64, limit: Option<usize>) -> PortResult<Vec<StreamEvent>>;
    /// The newest sequence number published for this Chum; 0 before the first event.
    fn latest_seq(&self, id: &ChumId) -> PortResult<u64>;
}
/// Paired Client API clients (§12.1, ADR-0027). Only token hashes are stored, never tokens (INV-05).
pub trait ClientRepository: Send + Sync {
    /// Fails with `AlreadyExists` when the id or the token hash is taken.
    fn insert(&self, v: &ClientRecord) -> PortResult<()>;
    fn get(&self, id: &ClientId) -> PortResult<Option<ClientRecord>>;
    fn get_by_token_hash(&self, hash: &Sha256) -> PortResult<Option<ClientRecord>>;
    fn list(&self) -> PortResult<Vec<ClientRecord>>;
    /// Mark the client revoked at `at`, once. Returns the record as revoked, or None if it does not exist.
    fn revoke(&self, id: &ClientId, at: EpochMs) -> PortResult<Option<ClientRecord>>;
}
pub trait MemoryRepository: Send + Sync {
    fn active_for(&self, id: &ChumId, key: &str) -> PortResult<Option<MemoryRecord>>;
    fn apply(&self, write: &MemoryWrite) -> PortResult<()>;
    fn search(&self, id: &ChumId, query: &str, limit: usize) -> PortResult<Vec<MemoryRecord>>;
    fn mark_used(&self, ids: &[MemoryId], at: EpochMs) -> PortResult<()>;
    fn history(&self, id: &ChumId, key: &str) -> PortResult<Vec<MemoryRecord>>;
    /// How many records (active or superseded) the Chum wrote at or after `at`.
    fn count_created_since(&self, id: &ChumId, at: EpochMs) -> PortResult<u64>;
    fn get(&self, id: &MemoryId) -> PortResult<Option<MemoryRecord>>;
    fn delete(&self, id: &MemoryId) -> PortResult<()>;
}
pub trait SkillStore: Send + Sync {
    fn put(&self, skill: &SkillVersion, files: &BTreeMap<String, Vec<u8>>) -> PortResult<()>;
    fn get(&self, id: &ChumId, name: &str, version: u64) -> PortResult<Option<SkillVersion>>;
    fn list(&self, id: &ChumId, name: Option<&str>) -> PortResult<Vec<SkillVersion>>;
    fn update_status(&self, skill: &SkillVersion) -> PortResult<()>;
    /// The version's files and their hashes, sorted by path.
    fn files(&self, id: &ChumId, name: &str, version: u64) -> PortResult<Vec<(String, Sha256)>>;
    fn read_file(&self, id: &ChumId, name: &str, version: u64, path: &str) -> PortResult<Vec<u8>>;
}
#[derive(Clone, Debug)]
pub struct ArtifactMetadata {
    pub media_type: MediaType,
    pub provenance: ArtifactProvenance,
    pub created_at: EpochMs,
}
#[derive(Clone, Debug)]
pub struct ArtifactValue {
    pub artifact: Artifact,
    pub bytes: Vec<u8>,
}
pub trait ArtifactStore: Send + Sync {
    fn put(&self, id: &ChumId, bytes: &[u8], meta: &ArtifactMetadata) -> PortResult<Artifact>;
    fn get(&self, id: &ChumId, hash: &Sha256) -> PortResult<Option<ArtifactValue>>;
}
pub trait ActionRepository: Send + Sync {
    fn insert(&self, v: &Action) -> PortResult<()>;
    /// Compare-and-set: writes `v` only while the stored action is still in state `from`, otherwise
    /// fails with `Conflict`. Action states form a DAG, so a matching state means no other writer moved
    /// the action since it was read; concurrent callers cannot both execute it (INV-08).
    fn update(&self, v: &Action, from: ActionState) -> PortResult<()>;
    fn get(&self, id: &ActionId) -> PortResult<Option<Action>>;
    fn list_by_state(&self, states: &[ActionState], chum_id: Option<&ChumId>) -> PortResult<Vec<Action>>;
    fn count_executed_under_grant(&self, id: &GrantId, since: i64) -> PortResult<u64>;
}
pub trait GrantRepository: Send + Sync {
    fn insert(&self, v: &Grant) -> PortResult<()>;
    fn update(&self, v: &Grant) -> PortResult<()>;
    fn get(&self, id: &GrantId) -> PortResult<Option<Grant>>;
    fn list_active(&self, id: &ChumId, now: EpochMs) -> PortResult<Vec<Grant>>;
    /// Revoke, for every Chum, each unrevoked grant whose tool is in `namespace` (`<namespace>.…`),
    /// atomically. Returns the grants as revoked. Used when a connector is removed (§11.6).
    fn revoke_namespace(&self, namespace: &str, at: EpochMs) -> PortResult<Vec<Grant>>;
}
pub trait AlertRepository: Send + Sync {
    fn insert(&self, v: &Alert) -> PortResult<()>;
    fn update(&self, v: &Alert) -> PortResult<()>;
    fn get(&self, id: &AlertId) -> PortResult<Option<Alert>>;
    fn list_by_chum(&self, id: &ChumId, states: Option<&[AlertState]>) -> PortResult<Vec<Alert>>;
}
pub trait ConnectorRepository: Send + Sync {
    fn insert(&self, v: &ConnectorInstall) -> PortResult<()>;
    fn update(&self, v: &ConnectorInstall) -> PortResult<()>;
    fn get(&self, id: &ConnectorInstallId) -> PortResult<Option<ConnectorInstall>>;
    fn list(&self) -> PortResult<Vec<ConnectorInstall>>;
}
#[derive(Clone, Debug, Default)]
pub struct AuditFilter {
    pub what: Option<String>,
    pub since: Option<EpochMs>,
}
pub trait AuditLog: Send + Sync {
    fn append(&self, v: &AuditEntry) -> PortResult<()>;
    fn list(&self, filter: Option<&AuditFilter>) -> PortResult<Vec<AuditEntry>>;
}
#[derive(Clone, Debug, Default)]
pub struct UsageRepositoryFilter {
    pub chum_id: Option<ChumId>,
    pub task_id: Option<TaskId>,
    pub since: Option<EpochMs>,
}
pub trait UsageRepository: Send + Sync {
    fn insert(&self, v: &UsageRecord) -> PortResult<()>;
    fn list(&self, filter: &UsageRepositoryFilter) -> PortResult<Vec<UsageRecord>>;
}
pub trait RoutingRepository: Send + Sync {
    fn insert_route(&self, v: &ModelRoute) -> PortResult<()>;
    fn routes_by_session(&self, id: &SessionId) -> PortResult<Vec<ModelRoute>>;
    fn routes_by_task(&self, id: &TaskId) -> PortResult<Vec<ModelRoute>>;
    fn intern_prefix_version(&self, v: &PromptPrefixVersion) -> PortResult<PromptPrefixVersion>;
    fn get_prefix_version(&self, id: &PrefixVersionId) -> PortResult<Option<PromptPrefixVersion>>;
    fn save_continuation(&self, v: &ContinuationState) -> PortResult<()>;
    fn continuations(&self, id: &SessionId) -> PortResult<Vec<ContinuationState>>;
}
pub trait SecretStore: Send + Sync {
    fn set(&self, key: &str, value: &[u8]) -> PortResult<()>;
    fn get(&self, key: &str) -> PortResult<Option<Vec<u8>>>;
    fn delete(&self, key: &str) -> PortResult<()>;
    fn has(&self, key: &str) -> PortResult<bool>;
}
/// Raw JSON is retained here so the runtime can reject malformed events from an engine adapter.
pub trait EngineEventStream: Send {
    fn next(&mut self) -> BoxFuture<'_, PortResult<Option<serde_json::Value>>>;
}
pub trait EngineSession: Send + Sync {
    fn send(&self, input: TurnInput) -> Box<dyn EngineEventStream>;
    fn answer_approval(&self, request_id: &str, decision: ApprovalDecision) -> BoxFuture<'_, PortResult<()>>;
    fn interrupt(&self) -> BoxFuture<'_, PortResult<()>>;
    fn close(&self) -> BoxFuture<'_, PortResult<()>>;
    /// Runs one command in the session's sandboxed worker for the runtime itself, after the runtime
    /// decided the run (ADR-0052, ADR-0053). Engines without workers refuse.
    fn run_worker(&self, command: Vec<String>) -> BoxFuture<'_, PortResult<WorkerResult>> {
        let _ = command;
        Box::pin(async {
            Err(
                ErrorEnvelope::new(ErrorCode::FailedPrecondition, "This engine runs no workers.")
                    .expect("static error"),
            )
        })
    }
}
/// What a live session gets from outside the runtime services: its own workspace and gateway endpoint
/// (§7.1, D-13). The composition root implements it over the home layout and the gateway.
#[derive(Clone, Debug)]
pub struct SessionEnvironment {
    pub gateway: GatewayEndpoint,
    pub workspace_dir: NonEmpty,
    /// The tools the gateway pinned for the session (its capability surface), for the context packet's
    /// tool list and policy summary (§7.4, §7.6).
    pub tools: Vec<crate::ToolDescriptor>,
}
pub trait SessionHost: Send + Sync {
    /// Prepare the session's workspace and open its gateway endpoint with a fresh token.
    fn open(&self, session: &Session) -> PortResult<SessionEnvironment>;
    /// Revoke the session's gateway token. Its workspace stays for the record.
    fn close(&self, id: &SessionId);
}
pub trait AgentEngine: Send + Sync {
    fn capabilities(&self) -> BoxFuture<'_, PortResult<EngineCapabilities>>;
    fn start_session(&self, spec: SessionSpec) -> BoxFuture<'_, PortResult<Box<dyn EngineSession>>>;
    /// Starts subscription sign-in and returns what the user enters, and where (ADR-0041).
    fn sign_in(&self) -> BoxFuture<'_, PortResult<EngineSignIn>> {
        Box::pin(async {
            Err(
                ErrorEnvelope::new(ErrorCode::FailedPrecondition, "This engine has no sign-in.")
                    .expect("static error"),
            )
        })
    }
    /// Forgets and revokes the subscription credentials.
    fn sign_out(&self) -> BoxFuture<'_, PortResult<()>> {
        Box::pin(async {
            Err(
                ErrorEnvelope::new(ErrorCode::FailedPrecondition, "This engine has no sign-in.")
                    .expect("static error"),
            )
        })
    }
}
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallResult {
    pub content: Vec<serde_json::Value>,
    pub is_error: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_content: Option<serde_json::Value>,
}
#[derive(Clone, Debug)]
pub struct ConnectorToolCall {
    pub connector: String,
    pub tool: String,
    pub arguments: JsonObject,
    pub idempotency_key: String,
    pub effect: EffectClass,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconcileOutcome {
    Succeeded,
    NotFound,
    Unknown,
}
/// Saves a version owned by the calling learning session.
pub trait SkillDrafts: Send + Sync {
    fn save(&self, session: &SessionId, request: crate::DraftSkillRequest) -> PortResult<SkillVersion>;
    fn read(&self, session: &SessionId, path: Option<&str>) -> PortResult<serde_json::Value>;
}

/// Copies a version into a new lesson with a standing correction attributed to the user.
pub trait SkillRevisions: Send + Sync {
    fn revise(&self, session: &SessionId, pin: &SkillPin, correction: &Message) -> PortResult<SkillVersion>;
}

/// Runs the calling session's pinned skill (`chum.skill.run`, ADR-0053). The composition root
/// implements it over the session manager and the worker gate.
pub trait SkillRuns: Send + Sync {
    fn try_draft(
        &self,
        _session: &SessionId,
        _pin: SkillPin,
    ) -> BoxFuture<'_, PortResult<Result<Vec<crate::FixtureCaseOutcome>, String>>> {
        Box::pin(async { Ok(Err("Draft checks are unavailable.".into())) })
    }

    fn run(
        &self,
        session: &SessionId,
        request: crate::SkillRunRequest,
    ) -> BoxFuture<'_, PortResult<crate::SkillRunOutcome>>;
}
/// Starts an attended skill task for the calling session (`chum.task.start`, ADR-0055). The composition
/// root implements it over the store and the coordinator.
pub trait TaskStarts: Send + Sync {
    /// The started task, or the plain-language reason none was started.
    fn start(
        &self,
        session: &SessionId,
        request: crate::TaskStartRequest,
    ) -> PortResult<Result<Task, String>>;
}
pub trait ConnectorClient: Send + Sync {
    fn call_tool(&self, call: ConnectorToolCall) -> BoxFuture<'_, PortResult<ToolCallResult>>;
    fn reconcile(&self, call: ConnectorToolCall) -> BoxFuture<'_, PortResult<ReconcileOutcome>>;
}
pub trait Notifier: Send + Sync {
    fn notify(&self, alert: Alert) -> BoxFuture<'_, PortResult<()>>;
}
