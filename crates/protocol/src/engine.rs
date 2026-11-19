//! Validated, language-neutral engine bridge boundary (SPEC §4.3).
use crate::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub const ENGINE_PROTOCOL_VERSION: u64 = 1;
/// Engine capability revision for gateway-free routing sessions. Frame encoding stays at version 1.
pub const ISOLATED_ROUTING_ENGINE_VERSION: u64 = 2;
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
macro_rules! object { ($name:ident {$($field:ident:$ty:ty),* $(,)?}) => { #[derive(Clone,Debug,PartialEq,Serialize,Deserialize,JsonSchema)] #[serde(rename_all="camelCase",deny_unknown_fields)] pub struct $name { $(pub $field:$ty),* } }; }
object!(ModelSelection {
    family: ModelFamily,
    model_id: NonEmpty,
    effort: Effort
});
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    Supported,
    Unsupported,
    Unverified,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    Chatgpt,
    None,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuthState {
    SignedIn,
    SignedOut,
    Expired,
    NotApplicable,
}
object!(EngineAuth {
    method: AuthMethod,
    state: AuthState
});
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AvailableModel {
    pub family: ModelFamily,
    pub model_id: NonEmpty,
    #[serde(deserialize_with = "nonempty_efforts")]
    #[schemars(length(min = 1))]
    pub efforts: Vec<Effort>,
    pub default_effort: Effort,
}
fn nonempty_efforts<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Effort>, D::Error> {
    let x = Vec::<Effort>::deserialize(d)?;
    if x.is_empty() {
        Err(serde::de::Error::custom("at least one effort required"))
    } else {
        Ok(x)
    }
}
object!(EngineCacheCapabilities {
    prompt_cache_key: Support,
    explicit_breakpoints: Support,
    retention: Support,
    appended_effort_update: Support
});
object!(UsageMetrics {
    input_tokens: bool,
    cached_input_tokens: bool,
    cache_write_tokens: bool,
    output_tokens: bool,
    reasoning_tokens: bool,
    quota: bool
});
object!(SandboxCapabilities {
    workers_enforced: bool,
    detail: String
});
/// How the engine's last read of the account's model catalog ended (ADR-0044).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryOutcome {
    Listed,
    NotAttempted,
    AuthRequired,
    AccessDenied,
    SubscriptionLimited,
    Rejected,
    Unavailable,
    InvalidCatalog,
}
/// The catalog read behind `models`: its outcome, the HTTP status when the provider answered with
/// an error, and the model IDs the catalog listed (never Astra, at most 64).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelDiscovery {
    pub outcome: DiscoveryOutcome,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub http_status: Option<PositiveInt>,
    #[serde(deserialize_with = "bounded_catalog")]
    #[schemars(length(max = 64))]
    pub catalog: Vec<NonEmpty>,
}
pub const MAX_DISCOVERY_CATALOG: usize = 64;
fn bounded_catalog<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<NonEmpty>, D::Error> {
    let x = Vec::<NonEmpty>::deserialize(d)?;
    if x.len() > MAX_DISCOVERY_CATALOG {
        Err(serde::de::Error::custom("at most 64 catalog entries"))
    } else {
        Ok(x)
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EngineCapabilities {
    pub engine: NonEmpty,
    /// Engine contract revision, independent of the private frame version.
    pub protocol_version: PositiveInt,
    pub auth: EngineAuth,
    pub models: Vec<AvailableModel>,
    pub cache: EngineCacheCapabilities,
    pub usage_metrics: UsageMetrics,
    pub sandbox: SandboxCapabilities,
    /// Absent from engines that read no catalog (the fake engine) and from older bridges.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "ModelDiscovery")]
    pub discovery: Option<ModelDiscovery>,
}
object!(EnginePrefix {
    text: String,
    hash: Sha256
});
/// URL validation is performed before the transport can consume the endpoint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "GatewayEndpointWire", into = "GatewayEndpointWire")]
pub struct GatewayEndpoint {
    pub url: String,
    pub token: Text<16, { usize::MAX }>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GatewayEndpointWire {
    #[schemars(schema_with = "gateway_url_schema")]
    url: String,
    token: Text<16, { usize::MAX }>,
}
fn gateway_url_schema(_: &mut schemars::r#gen::SchemaGenerator) -> schemars::schema::Schema {
    crate::validation::string_schema(None, Some("uri"))
}
impl TryFrom<GatewayEndpointWire> for GatewayEndpoint {
    type Error = PrimitiveError;
    fn try_from(x: GatewayEndpointWire) -> Result<Self, Self::Error> {
        url::Url::parse(&x.url).map_err(|_| PrimitiveError("invalid gateway URL"))?;
        Ok(Self {
            url: x.url,
            token: x.token,
        })
    }
}
impl From<GatewayEndpoint> for GatewayEndpointWire {
    fn from(x: GatewayEndpoint) -> Self {
        Self {
            url: x.url,
            token: x.token,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionSpec {
    pub session_id: SessionId,
    pub chum_id: ChumId,
    pub kind: SessionKind,
    pub model: ModelSelection,
    pub prefix: EnginePrefix,
    /// Present for ordinary sessions. The runtime omits it for isolated routing inference,
    /// which has no gateway, workers or usable workspace.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "GatewayEndpoint")]
    pub gateway: Option<GatewayEndpoint>,
    pub workspace_dir: NonEmpty,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Text<0, 512>")]
    pub resume_ref: Option<Text<0, 512>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Text<0, 256>")]
    pub cache_key: Option<Text<0, 256>>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TurnInput {
    pub turn_id: TurnId,
    pub text: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "ModelSelection")]
    pub model: Option<ModelSelection>,
    /// The opaque cache key for this turn's continuation (§7.6, ADR-0051). Present only when the engine
    /// reports the provider control as supported; the engine sends it with every request of the turn.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Text<0, 256>")]
    pub cache_key: Option<Text<0, 256>>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RawUsage {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "NonNegInt")]
    pub input_tokens: Option<NonNegInt>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "NonNegInt")]
    pub cached_input_tokens: Option<NonNegInt>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "NonNegInt")]
    pub cache_write_tokens: Option<NonNegInt>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "NonNegInt")]
    pub output_tokens: Option<NonNegInt>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "NonNegInt")]
    pub reasoning_tokens: Option<NonNegInt>,
}
/// One rolling subscription quota window as the provider reports it (§15.2). `usedPercent` is the
/// provider's figure, 0 to 100.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuotaWindow {
    #[serde(deserialize_with = "percent")]
    #[schemars(range(min = 0, max = 100))]
    pub used_percent: f64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "PositiveInt")]
    pub window_minutes: Option<PositiveInt>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "EpochMs")]
    pub resets_at: Option<EpochMs>,
}
fn percent<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    let x = f64::deserialize(d)?;
    if x.is_finite() && (0.0..=100.0).contains(&x) {
        Ok(x)
    } else {
        Err(serde::de::Error::custom("a percentage from 0 to 100"))
    }
}
/// One metered subscription limit: its id and name, its primary and secondary windows, and whether
/// credits are available. Never an account identifier or credential.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuotaLimit {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Text<1, 64>")]
    pub limit_id: Option<Text<1, 64>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Text<1, 128>")]
    pub limit_name: Option<Text<1, 128>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "QuotaWindow")]
    pub primary: Option<QuotaWindow>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "QuotaWindow")]
    pub secondary: Option<QuotaWindow>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "bool")]
    pub has_credits: Option<bool>,
}
pub const MAX_QUOTA_LIMITS: usize = 8;
/// The subscription quota a model response reported (rate-limit headers or events), at most eight limits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuotaSnapshot {
    #[serde(deserialize_with = "bounded_limits")]
    #[schemars(length(min = 1, max = 8))]
    pub limits: Vec<QuotaLimit>,
}
fn bounded_limits<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<QuotaLimit>, D::Error> {
    let x = Vec::<QuotaLimit>::deserialize(d)?;
    if x.is_empty() || x.len() > MAX_QUOTA_LIMITS {
        Err(serde::de::Error::custom("one to eight quota limits"))
    } else {
        Ok(x)
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum InferenceFailureMessage {
    AuthRequired {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        #[schemars(with = "String")]
        detail: Option<String>,
    },
    ModelNotEntitled {
        model: String,
    },
    EffortUnsupported {
        model: String,
        effort: String,
    },
    UsageLimit {
        #[serde(
            rename = "resetsAt",
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        #[schemars(with = "NonNegInt")]
        resets_at: Option<NonNegInt>,
    },
    RateLimited {
        #[serde(
            rename = "retryAfterMs",
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        #[schemars(with = "NonNegInt")]
        retry_after_ms: Option<NonNegInt>,
    },
    EngineError {
        message: String,
    },
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToolActivityPhase {
    Started,
    Finished,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EngineApprovalKind {
    Exec,
    Patch,
    Network,
    Other,
}
/// What one sandboxed worker run returned (ADR-0040): its exit code (none when it was stopped), its
/// bounded output and whether it ran out of time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerResult {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "i32")]
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TurnStatus {
    Completed,
    Interrupted,
    Failed,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    Approve,
    Deny,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum EngineEvent {
    TextDelta {
        text: String,
    },
    Message {
        text: String,
    },
    ToolActivity {
        #[serde(rename = "callId")]
        call_id: NonEmpty,
        tool: NonEmpty,
        phase: ToolActivityPhase,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        #[schemars(with = "bool")]
        ok: Option<bool>,
    },
    ApprovalRequest {
        #[serde(rename = "requestId")]
        request_id: NonEmpty,
        kind: EngineApprovalKind,
        summary: String,
    },
    Usage {
        model: ModelSelection,
        usage: RawUsage,
        /// The model the provider says served the request (`OpenAI-Model`), when it says so.
        #[serde(
            rename = "servedModel",
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        #[schemars(with = "Text<1, 128>")]
        served_model: Option<Text<1, 128>>,
        /// The subscription quota the response reported, when it reported one.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        #[schemars(with = "QuotaSnapshot")]
        quota: Option<QuotaSnapshot>,
    },
    TurnEnd {
        status: TurnStatus,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        #[schemars(with = "InferenceFailureMessage")]
        failure: Option<InferenceFailureMessage>,
        #[serde(
            rename = "continuationRef",
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        #[schemars(with = "Text<0, 512>")]
        continuation_ref: Option<Text<0, 512>>,
    },
}
#[cfg(test)]
mod tests;
