//! Client API wire types (SPEC §12, ADR-0027): JSON-RPC 2.0 envelopes, the per-Chum event stream, paired
//! clients and the typed method table. Clients in any language speak these JSON shapes; Rust clients use
//! the [`ClientMethod`] markers so a method's name, parameters and result are declared once, here.
use crate::entities::{check, present, record};
use crate::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// The only JSON-RPC version spoken.
pub const JSONRPC_VERSION: &str = "2.0";
/// The WebSocket path of the Client API.
pub const CLIENT_API_PATH: &str = "/rpc";
/// The largest message a client may send, in bytes.
pub const MAX_CLIENT_MESSAGE_BYTES: usize = 1024 * 1024;
/// The method name of the server's stream notifications; their params are a [`ChumEvent`].
pub const EVENT_NOTIFICATION: &str = "event";

/// JSON-RPC 2.0 error codes, plus one application code whose `data` is an [`ErrorEnvelope`].
pub mod rpc_code {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL_ERROR: i64 = -32603;
    /// A runtime refusal or failure, described by the `ErrorEnvelope` in `data`.
    pub const APPLICATION_ERROR: i64 = -32000;
}

/// A request identifier: a JSON number or string, echoed in the response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum RpcId {
    Number(i64),
    String(String),
}

/// A request (with `id`) or a notification (without). Unknown members are rejected.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RpcRequest {
    pub jsonrpc: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "RpcId")]
    pub id: Option<RpcId>,
    pub method: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "serde_json::Value")]
    pub params: Option<serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "ErrorEnvelope")]
    pub data: Option<ErrorEnvelope>,
}

/// A response: exactly one of `result` and `error`. `id` is null only when the request's id was unreadable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RpcResponse {
    pub jsonrpc: String,
    pub id: Option<RpcId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "RpcError")]
    pub error: Option<RpcError>,
}

impl RpcResponse {
    pub fn ok(id: Option<RpcId>, result: serde_json::Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.into(),
            id,
            result: Some(result),
            error: None,
        }
    }
    pub fn err(id: Option<RpcId>, error: RpcError) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.into(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

/// A server-to-client notification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RpcNotification {
    pub jsonrpc: String,
    pub method: String,
    pub params: serde_json::Value,
}

record!(ChumEvent, ChumEventWire, |_:&ChumEvent| Ok(()), {
    chum_id:ChumId,
    /// Gap-free and increasing per Chum; a client resumes after the last one it saw (§12.2).
    seq:PositiveInt,
    at:EpochMs,
    /// What changed, as `<entity>.<change>` (for example `task.updated`).
    kind:Text<1,64>,
    /// Identifiers and the changed record; never secrets or payload content (INV-05).
    data:JsonObject,
});

record!(ClientRecord, ClientRecordWire, |v:&ClientRecord| check(v.revoked_at.is_none_or(|r| r >= v.created_at)), {
    id:ClientId,
    name:Text<1,80>,
    /// SHA-256 of the client's bearer token. The token itself is shown once, at pairing, and never stored.
    token_hash:Sha256,
    created_at:EpochMs,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="EpochMs")]
    revoked_at:Option<EpochMs>,
});

record!(ClientInfo, ClientInfoWire, |_:&ClientInfo| Ok(()), {
    id:ClientId,
    name:Text<1,80>,
    created_at:EpochMs,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="EpochMs")]
    revoked_at:Option<EpochMs>,
});

impl From<&ClientRecord> for ClientInfo {
    fn from(c: &ClientRecord) -> Self {
        Self {
            id: c.id.clone(),
            name: c.name.clone(),
            created_at: c.created_at,
            revoked_at: c.revoked_at,
        }
    }
}

/// Parameters of a method that takes none; an omitted `params` means the same.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoParams {}
record!(Done, DoneWire, |_:&Done| Ok(()), { ok:bool });
impl Done {
    pub fn yes() -> Self {
        Self { ok: true }
    }
}

record!(SubscribeParams, SubscribeParamsWire, |_:&SubscribeParams| Ok(()), {
    chum_id:ChumId,
    /// The last sequence number the client has; 0 for everything.
    after_seq:NonNegInt,
});
record!(Subscribed, SubscribedWire, |_:&Subscribed| Ok(()), {
    chum_id:ChumId,
    /// The newest sequence number when the subscription started; every later event follows as a notification.
    latest_seq:NonNegInt,
});
record!(ChumRef, ChumRefWire, |_:&ChumRef| Ok(()), { chum_id:ChumId });
record!(PairParams, PairParamsWire, |_:&PairParams| Ok(()), { name:Text<1,80> });
record!(Paired, PairedWire, |_:&Paired| Ok(()), {
    client:ClientInfo,
    /// The new client's bearer token. Shown once; the runtime keeps only its hash.
    token:Text<1,256>,
});
record!(ClientList, ClientListWire, |_:&ClientList| Ok(()), { clients:Vec<ClientInfo> });
record!(ClientRef, ClientRefWire, |_:&ClientRef| Ok(()), { client_id:ClientId });

// ---- runtime.* (S-071) ----
record!(RuntimeInfo, RuntimeInfoWire, |_:&RuntimeInfo| Ok(()), {
    version:Text<1,64>,
    /// The whole runtime is paused (§10.7): no task starts and external actions are held.
    paused:bool,
    /// The client making this call.
    client_id:ClientId,
    now:EpochMs,
    /// Whether a model engine is configured; without one, tasks wait with `model_unavailable`.
    engine:bool,
});

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HealthStatus {
    Ok,
    Warn,
    Fail,
    /// The capability does not exist on this engine or account; not a failure and not a measured zero.
    Unsupported,
}

record!(HealthCheck, HealthCheckWire, |_:&HealthCheck| Ok(()), {
    /// `engine`, `auth`, `models`, `cache`, `connectors`, `store` or `clock` (§15.3).
    name:Text<1,64>,
    status:HealthStatus,
    detail:Text<0,1000>,
});
record!(Health, HealthWire, |_:&Health| Ok(()), { checks:Vec<HealthCheck> });
record!(PauseParams, PauseParamsWire, |_:&PauseParams| Ok(()), { paused:bool });
record!(RuntimePaused, RuntimePausedWire, |_:&RuntimePaused| Ok(()), { paused:bool });

record!(UsageParams, UsageParamsWire, |_:&UsageParams| Ok(()), {
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="ChumId")]
    chum_id:Option<ChumId>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="TaskId")]
    task_id:Option<TaskId>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="EpochMs")]
    since:Option<EpochMs>,
});
record!(UsageTotalsReport, UsageTotalsReportWire, |_:&UsageTotalsReport| Ok(()), {
    turns:NonNegInt,
    /// Input, cache read/write and output tokens without double counting (§15.2).
    tokens:NonNegInt,
    reasoning_tokens:NonNegInt,
    cache_read_tokens:NonNegInt,
    /// Counters some turn did not report: unmeasured, not zero.
    unmeasured:Vec<String>,
    /// Whether any counter is a local estimate rather than a provider figure.
    estimated:bool,
});
// One counter summed over turns: its value and how many turns the provider reported it, a local
// estimate gave it, or nothing reported it (unmeasured, not zero).
record!(MetricSum, MetricSumWire, |_:&MetricSum| Ok(()), {
    value:NonNegInt,
    provider_turns:NonNegInt,
    estimated_turns:NonNegInt,
    unavailable_turns:NonNegInt,
});
// Usage of one category on one model at one effort (§15.2, ADR-0049).
record!(UsageGroupReport, UsageGroupReportWire, |_:&UsageGroupReport| Ok(()), {
    category:UsageCategory,
    family:ModelFamily,
    model_id:NonEmpty,
    effort:Effort,
    /// The models the provider said served these turns (`OpenAI-Model`).
    served_models:Vec<NonEmpty>,
    turns:NonNegInt,
    /// Turns that started their continuation cold (a recorded cache boundary); the rest appended warm.
    cold_turns:NonNegInt,
    /// Uncached input, cache reads, cache writes and output; reasoning is inside output.
    tokens:NonNegInt,
    uncached_input:MetricSum,
    cache_read:MetricSum,
    cache_write:MetricSum,
    output:MetricSum,
    reasoning:MetricSum,
});
record!(UsageReport, UsageReportWire, |_:&UsageReport| Ok(()), {
    totals:UsageTotalsReport,
    /// By category, model and effort, so routine and specialist work and cold and warm runs compare.
    groups:Vec<UsageGroupReport>,
    /// The newest subscription quota the provider reported, as it reported it. OpenChums computes no
    /// price or savings from it.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="QuotaSnapshot")]
    quota:Option<QuotaSnapshot>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="EpochMs")]
    quota_reported_at:Option<EpochMs>,
    /// The newest records first, at most 500.
    records:Vec<UsageRecord>,
});

// ---- chum.* (S-071) ----
record!(ChumList, ChumListWire, |_:&ChumList| Ok(()), { chums:Vec<Chum> });
record!(ChumCreateParams, ChumCreateParamsWire, |_:&ChumCreateParams| Ok(()), {
    name:Text<1,80>,
    timezone:TimeZone,
    locale:Locale,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="JsonObject")]
    appearance:Option<JsonObject>,
});
record!(ChumConfigureParams, ChumConfigureParamsWire, |_:&ChumConfigureParams| Ok(()), {
    chum_id:ChumId,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<1,80>")]
    name:Option<Text<1,80>>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="TimeZone")]
    timezone:Option<TimeZone>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Locale")]
    locale:Option<Locale>,
    /// Client-owned data the runtime stores but never interprets.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="JsonObject")]
    appearance:Option<JsonObject>,
});
record!(ChumPauseParams, ChumPauseParamsWire, |_:&ChumPauseParams| Ok(()), { chum_id:ChumId, paused:bool });

// ---- task.* (S-071) ----
record!(TaskListParams, TaskListParamsWire, |_:&TaskListParams| Ok(()), {
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="ChumId")]
    chum_id:Option<ChumId>,
    /// Defaults to every state.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Vec<TaskState>")]
    states:Option<Vec<TaskState>>,
});
record!(TaskList, TaskListWire, |_:&TaskList| Ok(()), { tasks:Vec<Task> });
record!(TaskRef, TaskRefWire, |_:&TaskRef| Ok(()), { task_id:TaskId });
record!(TimelineEntry, TimelineEntryWire, |_:&TimelineEntry| Ok(()), {
    at:EpochMs,
    /// `task.created`, `trigger`, `session.started`, `session.closed`, `model.selected`, `turn`, `action`,
    /// `alert` or `task.finished` (§15.3).
    kind:Text<1,64>,
    summary:Text<0,1000>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<1,128>")]
    r#ref:Option<Text<1,128>>,
});
record!(TaskDetail, TaskDetailWire, |_:&TaskDetail| Ok(()), {
    task:Task,
    sessions:Vec<Session>,
    actions:Vec<Action>,
    alerts:Vec<Alert>,
    routes:Vec<ModelRoute>,
    usage:Vec<UsageRecord>,
    /// Everything above in time order (§15.3).
    timeline:Vec<TimelineEntry>,
});

// ---- activity.* (S-071) ----
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKindWire {
    Working,
    Learning,
    WaitingInput,
    WaitingApproval,
    Blocked,
    Available,
}
record!(ActivityEntry, ActivityEntryWire, |_:&ActivityEntry| Ok(()), {
    kind:ActivityKindWire,
    title:Text<0,1000>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="TaskId")]
    task_id:Option<TaskId>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="SessionId")]
    session_id:Option<SessionId>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="BlockedInfo")]
    blocked:Option<BlockedInfo>,
    /// A parked learning session: listed, never the headline (§7.3).
    parked:bool,
});
record!(ActivityStatus, ActivityStatusWire, |_:&ActivityStatus| Ok(()), {
    chum_id:ChumId,
    /// The Chum's own pause flag; `runtime.info` reports the runtime's.
    paused:bool,
    /// Derived from runtime state only (§12.3, INV-14).
    headline:ActivityKindWire,
    activities:Vec<ActivityEntry>,
    /// Tasks that finished most recently, newest first, at most 20.
    recent:Vec<Task>,
});

// ---- conversation.* (S-072) ----
/// Where `conversation.send` took a message (§7.3, ADR-0028).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConversationRoute {
    /// To the foreground session; its reply follows as a `message.created` event.
    Session,
    /// The answer to a task waiting for input; the task runs again.
    Task,
    /// Answered from the store with no model call (status questions, lesson choices).
    Answered,
    /// A parked learning session was resumed and is now the foreground session.
    Resumed,
    /// The learning session in the foreground was parked; the message went to the conversation session.
    Parked,
}
record!(ConversationSendParams, ConversationSendParamsWire, |_:&ConversationSendParams| Ok(()), {
    chum_id:ChumId,
    text:Text<1,32000>,
    /// Answer this task's question; the task must be waiting for input.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="TaskId")]
    task_id:Option<TaskId>,
});
/// The target the user selected for a correction (SPEC §9.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CorrectionTarget {
    Task { task_id: TaskId },
    Skill { skill: SkillPin },
    Preference { subject_key: SubjectKey },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CorrectionScope {
    Once,
    Standing,
}

record!(ConversationCorrectParams, ConversationCorrectParamsWire, |_:&ConversationCorrectParams| Ok(()), {
    chum_id:ChumId,
    target:CorrectionTarget,
    text:Text<1,1000>,
    /// The user's explicit choice, including after a clarification question.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="CorrectionScope")]
    scope:Option<CorrectionScope>,
});

record!(ConversationSent, ConversationSentWire, |_:&ConversationSent| Ok(()), {
    /// The stored user message.
    message:Message,
    route:ConversationRoute,
    /// The session the message went to.
    session_id:SessionId,
    /// A reply the runtime wrote from the store.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Message")]
    reply:Option<Message>,
    /// The learning session this message parked.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="SessionId")]
    parked_session_id:Option<SessionId>,
    /// Why no session will reply for now (`model_unavailable` without an engine).
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="BlockedInfo")]
    blocked:Option<BlockedInfo>,
});
record!(ConversationHistoryParams, ConversationHistoryParamsWire, |_:&ConversationHistoryParams| Ok(()), {
    chum_id:ChumId,
    /// Only messages after this sequence number; 0 or absent for the oldest.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="NonNegInt")]
    after_seq:Option<NonNegInt>,
    /// At most this many messages (default and maximum 500), oldest first.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="PositiveInt")]
    limit:Option<PositiveInt>,
});
record!(ConversationHistory, ConversationHistoryWire, |_:&ConversationHistory| Ok(()), {
    /// Every session's messages of the Chum in sequence order: one conversation across sessions and clients.
    messages:Vec<Message>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="SessionId")]
    foreground_session_id:Option<SessionId>,
});
record!(ConversationResumeParams, ConversationResumeParamsWire, |_:&ConversationResumeParams| Ok(()), {
    chum_id:ChumId,
    /// A parked session of this Chum.
    session_id:SessionId,
});
record!(ConversationResumed, ConversationResumedWire, |_:&ConversationResumed| Ok(()), {
    /// The resumed session, now active and in the foreground.
    session:Session,
    /// The learning session it replaced in the foreground, now parked.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="SessionId")]
    parked_session_id:Option<SessionId>,
});

// ---- action.*, grant.*, alert.* (S-073) ----
record!(ActionListParams, ActionListParamsWire, |_:&ActionListParams| Ok(()), {
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="ChumId")]
    chum_id:Option<ChumId>,
    /// Defaults to the pending states, `proposed` and `awaiting_approval`.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Vec<ActionState>")]
    states:Option<Vec<ActionState>>,
});
record!(ActionList, ActionListWire, |_:&ActionList| Ok(()), { actions:Vec<Action> });
record!(ActionRef, ActionRefWire, |_:&ActionRef| Ok(()), { action_id:ActionId });
// What an approval card shows (§10.4): the action (tool, account, destination, payload hash, taint flag),
// its task and the exact content the approval would cover.
record!(ActionCard, ActionCardWire, |_:&ActionCard| Ok(()), {
    action:Action,
    task_title:Title,
    /// The stored payload document whose SHA-256 is the action's `payloadHash`.
    #[schemars(with="JsonObject")]
    preview:serde_json::Value,
});
record!(ActionApproveParams, ActionApproveParamsWire, |_:&ActionApproveParams| Ok(()), {
    action_id:ActionId,
    /// The payload hash the user saw; an approval covers exactly this content (INV-03).
    payload_hash:Sha256,
});
/// The user's answer about an action whose outcome is unknown (§10.6).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActionResolution {
    /// It happened.
    Succeeded,
    /// It did not happen.
    Failed,
}
record!(ActionResolveParams, ActionResolveParamsWire, |_:&ActionResolveParams| Ok(()), {
    action_id:ActionId,
    /// Absent: ask the connector again. Present: the user's word settles it.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="ActionResolution")]
    outcome:Option<ActionResolution>,
});
record!(GrantListParams, GrantListParamsWire, |_:&GrantListParams| Ok(()), { chum_id:ChumId });
record!(GrantList, GrantListWire, |_:&GrantList| Ok(()), {
    /// Grants that are neither revoked nor expired.
    grants:Vec<Grant>,
});
record!(GrantCreateParams, GrantCreateParamsWire, |_:&GrantCreateParams| Ok(()), {
    chum_id:ChumId,
    tool:ToolName,
    constraints:GrantConstraints,
    /// `egress`, `external.reversible` or `external.irreversible` (which needs exact destinations).
    effect_ceiling:EffectClass,
    /// Defaults to 90 days from now.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="EpochMs")]
    expires_at:Option<EpochMs>,
    /// Defaults to 10 executions per local day.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="PositiveInt")]
    daily_limit:Option<PositiveInt>,
    /// Defaults to false: the grant does not apply in tainted sessions (§10.5).
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="bool")]
    allow_tainted:Option<bool>,
});
record!(GrantRef, GrantRefWire, |_:&GrantRef| Ok(()), { grant_id:GrantId });
record!(AlertListParams, AlertListParamsWire, |_:&AlertListParams| Ok(()), {
    chum_id:ChumId,
    /// Defaults to `unread` and `seen`.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Vec<AlertState>")]
    states:Option<Vec<AlertState>>,
});
record!(AlertList, AlertListWire, |_:&AlertList| Ok(()), { alerts:Vec<Alert> });
record!(AlertRef, AlertRefWire, |_:&AlertRef| Ok(()), { alert_id:AlertId });

// ---- skill.*, memory.*, connector.* (S-074) ----
record!(SkillListParams, SkillListParamsWire, |_:&SkillListParams| Ok(()), {
    chum_id:ChumId,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="SkillName")]
    name:Option<SkillName>,
});
record!(SkillList, SkillListWire, |_:&SkillList| Ok(()), { skills:Vec<SkillVersion> });
record!(SkillRef, SkillRefWire, |_:&SkillRef| Ok(()), {
    chum_id:ChumId,
    name:SkillName,
    version:SkillVersionNumber,
});
record!(SkillFixtureAttestParams, SkillFixtureAttestParamsWire, |_:&SkillFixtureAttestParams| Ok(()), {
    skill:SkillRef,
    case:Text<1,128>,
    /// The source label in fixture.json. This call attests that the case is from that real run.
    source:Text<1,200>,
});
record!(SkillFixtureReport, SkillFixtureReportWire, |_:&SkillFixtureReport| Ok(()), {
    passed:bool,
    cases:Vec<SkillFixtureResult>,
});
record!(SkillFixtureResult, SkillFixtureResultWire, |_:&SkillFixtureResult| Ok(()), {
    case:String,
    source:String,
    passed:bool,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="bool")]
    expected_matched:Option<bool>,
    checks:std::collections::BTreeMap<String,String>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="String")]
    reason:Option<String>,
});
record!(SkillReadiness, SkillReadinessWire, |_:&SkillReadiness| Ok(()), {
    /// Whether the version passes the readiness gate once the user confirms it (§9.2, D-14).
    ready:bool,
    /// What is still missing, in plain language.
    missing:Vec<String>,
});
record!(SkillDetail, SkillDetailWire, |_:&SkillDetail| Ok(()), {
    skill:SkillVersion,
    /// The version's `SKILL.md`.
    instructions:Text<0,64000>,
    readiness:SkillReadiness,
});
record!(MemorySearchParams, MemorySearchParamsWire, |_:&MemorySearchParams| Ok(()), {
    chum_id:ChumId,
    query:Text<1,500>,
    /// At most this many records (default 20, at most 100).
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="PositiveInt")]
    limit:Option<PositiveInt>,
});
record!(MemoryList, MemoryListWire, |_:&MemoryList| Ok(()), { memories:Vec<MemoryRecord> });
record!(MemoryCorrectParams, MemoryCorrectParamsWire, |_:&MemoryCorrectParams| Ok(()), {
    memory_id:MemoryId,
    /// What is true instead, in the user's words.
    statement:Text<1,1000>,
});
record!(MemoryRef, MemoryRefWire, |_:&MemoryRef| Ok(()), { memory_id:MemoryId });
/// The trust a client may give a connector it installs (§11.5): never `builtin`, which only the runtime's
/// shipped packages have.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClientTrust {
    Pinned,
    Untrusted,
}
impl From<ClientTrust> for TrustTier {
    fn from(t: ClientTrust) -> Self {
        match t {
            ClientTrust::Pinned => TrustTier::Pinned,
            ClientTrust::Untrusted => TrustTier::Untrusted,
        }
    }
}
record!(ConnectorView, ConnectorViewWire, |_:&ConnectorView| Ok(()), {
    install:ConnectorInstall,
    /// Whether the runtime holds a live connection now.
    connected:bool,
    /// The tools the connection offers, by runtime name.
    tools:Vec<ToolName>,
    /// Why the last start or call failed, redacted.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<0,2000>")]
    last_error:Option<Text<0,2000>>,
});
record!(ConnectorList, ConnectorListWire, |_:&ConnectorList| Ok(()), { connectors:Vec<ConnectorView> });
record!(ConnectorInstallParams, ConnectorInstallParamsWire, |_:&ConnectorInstallParams| Ok(()), {
    /// A connector package directory on the runtime's machine.
    source:Text<1,4096>,
    trust:ClientTrust,
});
record!(ConnectorRef, ConnectorRefWire, |_:&ConnectorRef| Ok(()), { connector_id:ConnectorInstallId });
record!(ConnectorConfigureParams, ConnectorConfigureParamsWire, |_:&ConnectorConfigureParams| Ok(()), {
    connector_id:ConnectorInstallId,
    /// Values by configuration key; secret values go to the secret store and are never returned.
    values:JsonObject,
    /// The tools to enable; absent keeps the current set.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Vec<ToolName>")]
    enabled_tools:Option<Vec<ToolName>>,
});
record!(ConnectorEnableParams, ConnectorEnableParamsWire, |_:&ConnectorEnableParams| Ok(()), {
    connector_id:ConnectorInstallId,
    /// The user's explicit decision to run an `untrusted` connector.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="bool")]
    allow_untrusted:Option<bool>,
});
record!(ConnectorUpdateParams, ConnectorUpdateParamsWire, |_:&ConnectorUpdateParams| Ok(()), {
    connector_id:ConnectorInstallId,
    /// The new package directory on the runtime's machine.
    source:Text<1,4096>,
    /// The user's decision for exactly this package, needed to update a running connector; a refusal's
    /// details carry the hash and the changes to decide on.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Sha256")]
    package_hash:Option<Sha256>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="JsonObject")]
    values:Option<JsonObject>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Vec<ToolName>")]
    enabled_tools:Option<Vec<ToolName>>,
});
record!(ConnectorClassifyParams, ConnectorClassifyParamsWire, |_:&ConnectorClassifyParams| Ok(()), {
    connector_id:ConnectorInstallId,
    tool:ToolName,
    /// The effect class for a tool its manifest does not declare; absent clears it (`external.irreversible`).
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="EffectClass")]
    effect:Option<EffectClass>,
});

/// One Client API method: its name, parameters and result, declared once for server and clients.
pub trait ClientMethod {
    const NAME: &'static str;
    type Params: Serialize + DeserializeOwned + JsonSchema + Send + 'static;
    type Result: Serialize + DeserializeOwned + JsonSchema + Send + 'static;
}

/// A method's published contract, for documentation and contract tests.
pub struct MethodSchema {
    pub name: &'static str,
    pub summary: &'static str,
    /// JSON Schema of the parameters.
    pub params: serde_json::Value,
    /// JSON Schema of the result.
    pub result: serde_json::Value,
}

macro_rules! client_methods {
    ($($(#[doc = $doc:literal])+ $marker:ident = $name:literal ($params:ty) -> $result:ty;)*) => {
        $(
            $(#[doc = $doc])+
            pub struct $marker;
            impl ClientMethod for $marker {
                const NAME: &'static str = $name;
                type Params = $params;
                type Result = $result;
            }
        )*
        /// Every Client API method, in name order.
        pub fn client_methods() -> Vec<MethodSchema> {
            let mut all = vec![$(MethodSchema {
                name: $name,
                summary: concat!($($doc),+).trim_ascii(),
                params: schema_json(schemars::schema_for!($params)),
                result: schema_json(schemars::schema_for!($result)),
            }),*];
            all.sort_by_key(|m| m.name);
            all
        }
    };
}

client_methods! {
    /// Stream a Chum's events after `afterSeq`, then every new one, as `event` notifications.
    EventsSubscribe = "events.subscribe" (SubscribeParams) -> Subscribed;
    /// Stop streaming a Chum's events on this connection.
    EventsUnsubscribe = "events.unsubscribe" (ChumRef) -> Done;
    /// Pair a new client and return its token, shown once.
    ClientPair = "client.pair" (PairParams) -> Paired;
    /// List paired clients, revoked ones included.
    ClientListMethod = "client.list" (NoParams) -> ClientList;
    /// Revoke a client's token; its open connections close.
    ClientRevoke = "client.revoke" (ClientRef) -> Done;
    /// The runtime's version, pause flag, clock and the calling client.
    RuntimeInfoMethod = "runtime.info" (NoParams) -> RuntimeInfo;
    /// Health checks (`doctor`): engine, auth, model mappings, cache telemetry, connectors, store, clock.
    RuntimeHealth = "runtime.health" (NoParams) -> Health;
    /// Pause or resume the whole runtime: no task starts and external actions are held while paused.
    RuntimePause = "runtime.pause" (PauseParams) -> RuntimePaused;
    /// Usage records and totals, raw provider counters kept apart from estimates and unmeasured counters.
    RuntimeUsage = "runtime.usage" (UsageParams) -> UsageReport;
    /// Start ChatGPT sign-in: open the URL in any browser and enter the code (ADR-0041). The
    /// `auth` health check turns ok once the user approves.
    EngineSignInMethod = "engine.signIn" (NoParams) -> EngineSignIn;
    /// Sign out of ChatGPT: the stored credentials are deleted and revoked.
    EngineSignOutMethod = "engine.signOut" (NoParams) -> Done;
    /// Every Chum.
    ChumListMethod = "chum.list" (NoParams) -> ChumList;
    /// Create a Chum with its private directories.
    ChumCreate = "chum.create" (ChumCreateParams) -> Chum;
    /// Change a Chum's name, time zone, locale or appearance.
    ChumConfigure = "chum.configure" (ChumConfigureParams) -> Chum;
    /// Pause or resume one Chum.
    ChumPause = "chum.pause" (ChumPauseParams) -> Chum;
    /// Tasks, optionally of one Chum and in some states, newest first.
    TaskListMethod = "task.list" (TaskListParams) -> TaskList;
    /// One task with its sessions, actions, alerts, model routes, usage and timeline.
    TaskGet = "task.get" (TaskRef) -> TaskDetail;
    /// Cancel a task: its leases are released and its pending approvals voided.
    TaskCancel = "task.cancel" (TaskRef) -> Task;
    /// What a Chum is doing now (headline and activities) and what it finished recently.
    ActivityList = "activity.list" (ChumRef) -> ActivityStatus;
    /// Send the user's message: status questions are answered from the store, lesson requests park or
    /// resume learning, an answer with `taskId` resumes that task, everything else goes to the foreground session.
    ConversationSend = "conversation.send" (ConversationSendParams) -> ConversationSent;
    /// Apply a correction to a task, skill or preference, or ask the user to choose its scope.
    ConversationCorrect = "conversation.correct" (ConversationCorrectParams) -> ConversationSent;
    /// A Chum's messages across all its sessions, oldest first, after a sequence number.
    ConversationHistoryMethod = "conversation.history" (ConversationHistoryParams) -> ConversationHistory;
    /// Resume a parked session and make it the foreground session.
    ConversationResume = "conversation.resume" (ConversationResumeParams) -> ConversationResumed;
    /// Actions, by default those waiting for the user, oldest first.
    ActionListMethod = "action.list" (ActionListParams) -> ActionList;
    /// One action as an approval card: tool, account, destination, payload preview and hash, task, taint.
    ActionGet = "action.get" (ActionRef) -> ActionCard;
    /// Approve an action for exactly the payload hash shown; it runs now and its task continues.
    ActionApprove = "action.approve" (ActionApproveParams) -> Action;
    /// Decline (or void) an action that has not run; its task continues without it.
    ActionDeny = "action.deny" (ActionRef) -> Action;
    /// Settle an action whose outcome is unknown: reconcile it again, or take the user's word.
    ActionResolve = "action.resolve" (ActionResolveParams) -> Action;
    /// A Chum's grants in force.
    GrantListMethod = "grant.list" (GrantListParams) -> GrantList;
    /// Create a standing grant. Grants originate only here, from the user (INV-04).
    GrantCreate = "grant.create" (GrantCreateParams) -> Grant;
    /// Revoke a grant; it stops applying before the next action runs.
    GrantRevoke = "grant.revoke" (GrantRef) -> Grant;
    /// A Chum's alerts, by default unread and seen ones, newest first.
    AlertListMethod = "alert.list" (AlertListParams) -> AlertList;
    /// Mark an alert seen.
    AlertAck = "alert.ack" (AlertRef) -> Alert;
    /// Resolve an alert; an approval request is resolved by approving or denying its action.
    AlertDismiss = "alert.dismiss" (AlertRef) -> Alert;
    /// A Chum's skill versions, optionally of one skill.
    SkillListMethod = "skill.list" (SkillListParams) -> SkillList;
    /// One skill version with its instructions and what its readiness gate still misses.
    SkillInspect = "skill.inspect" (SkillRef) -> SkillDetail;
    /// Run a published version's fixture cases in a confined maintenance session.
    SkillCheck = "skill.check" (SkillRef) -> SkillFixtureReport;
    /// Check the latest draft in its active lesson and publish it for attended use if all fixtures pass.
    SkillPublish = "skill.publish" (SkillRef) -> SkillVersion;
    /// Attest that a fixture is based on its named real run. The attestation covers its exact files.
    SkillFixtureAttest = "skill.fixture.attest" (SkillFixtureAttestParams) -> Done;
    /// The user's confirmation: the version becomes `verified` if it passes the readiness gate.
    SkillConfirm = "skill.confirm" (SkillRef) -> SkillVersion;
    /// Retire a skill version; running tasks keep their pinned version.
    SkillRetire = "skill.retire" (SkillRef) -> SkillVersion;
    /// Search a Chum's active memories.
    MemorySearch = "memory.search" (MemorySearchParams) -> MemoryList;
    /// Correct a memory: the user's statement supersedes it, labelled as the user's.
    MemoryCorrect = "memory.correct" (MemoryCorrectParams) -> MemoryRecord;
    /// Delete a memory now.
    MemoryDelete = "memory.delete" (MemoryRef) -> Done;
    /// Installed connectors with their connection state and tools.
    ConnectorListMethod = "connector.list" (NoParams) -> ConnectorList;
    /// Install a connector package as `pinned` or `untrusted`.
    ConnectorInstallMethod = "connector.install" (ConnectorInstallParams) -> ConnectorInstall;
    /// Configure a connector: values (secrets to the secret store) and enabled tools.
    ConnectorConfigure = "connector.configure" (ConnectorConfigureParams) -> ConnectorInstall;
    /// Enable a connector and start its connection; an untrusted one needs `allowUntrusted`.
    ConnectorEnable = "connector.enable" (ConnectorEnableParams) -> ConnectorInstall;
    /// Stop a connector's connection and disable it.
    ConnectorDisable = "connector.disable" (ConnectorRef) -> ConnectorInstall;
    /// Remove a connector; its grants are revoked.
    ConnectorRemove = "connector.remove" (ConnectorRef) -> ConnectorInstall;
    /// Update a connector to a new package; a running one needs the user's decision for its hash.
    ConnectorUpdate = "connector.update" (ConnectorUpdateParams) -> ConnectorInstall;
    /// Set or clear the effect class of a tool the connector's manifest does not declare.
    ConnectorClassify = "connector.classify" (ConnectorClassifyParams) -> ConnectorInstall;
}

fn schema_json(schema: schemars::schema::RootSchema) -> serde_json::Value {
    serde_json::to_value(schema).expect("schemas serialize")
}

/// Schemas published beside the methods: the stream notification and the stored client record.
pub fn client_api_supporting_schemas() -> Vec<(&'static str, serde_json::Value)> {
    vec![
        ("ChumEvent", schema_json(schemars::schema_for!(ChumEvent))),
        ("ClientRecord", schema_json(schemars::schema_for!(ClientRecord))),
        ("ErrorEnvelope", schema_json(schemars::schema_for!(ErrorEnvelope))),
        ("RpcRequest", schema_json(schemars::schema_for!(RpcRequest))),
        ("RpcResponse", schema_json(schemars::schema_for!(RpcResponse))),
    ]
}
