//! SPEC §5 entities and their persisted supporting records.
//!
//! JSON is strict at every declared object boundary. Public fields ease pure domain transformations;
//! call `validate()` after changing a record's cross-field relationships. Deserialization always validates.
use std::collections::BTreeMap;

use crate::validation::{string_schema, validated_string};
use crate::*;
use schemars::{
    JsonSchema,
    schema::{RootSchema, Schema},
};
use serde::{Deserialize, Serialize};

/// A bounded string measured in JavaScript UTF-16 code units, retaining archive wire limits.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize)]
#[serde(transparent)]
pub struct Text<const MIN: usize, const MAX: usize>(String);
impl<const MIN: usize, const MAX: usize> Text<MIN, MAX> {
    pub fn new(value: impl Into<String>) -> Result<Self, PrimitiveError> {
        let value = value.into();
        if (MIN..=MAX).contains(&value.encode_utf16().count()) {
            Ok(Self(value))
        } else {
            Err(PrimitiveError(
                "string length is outside its allowed UTF-16 bounds",
            ))
        }
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl<const MIN: usize, const MAX: usize> std::fmt::Display for Text<MIN, MAX> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl<'de, const MIN: usize, const MAX: usize> Deserialize<'de> for Text<MIN, MAX> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::new(String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}
impl<const MIN: usize, const MAX: usize> JsonSchema for Text<MIN, MAX> {
    fn schema_name() -> String {
        format!("Text{MIN}To{MAX}")
    }
    fn json_schema(_: &mut schemars::r#gen::SchemaGenerator) -> Schema {
        let mut s = string_schema(None, None).into_object();
        if MIN > 0 {
            s.string().min_length = Some(MIN as u32);
        }
        if MAX < usize::MAX {
            s.string().max_length = Some(MAX as u32);
        }
        s.extensions
            .insert("x-length-unit".into(), serde_json::json!("utf16"));
        s.into()
    }
}
/// A nonnegative JavaScript safe integer (or a positive one when MIN is 1).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize)]
#[serde(transparent)]
pub struct SafeInteger<const MIN: u64>(u64);
impl<const MIN: u64> SafeInteger<MIN> {
    pub fn new(value: u64) -> Result<Self, PrimitiveError> {
        if (MIN..=MAX_SAFE_INTEGER as u64).contains(&value) {
            Ok(Self(value))
        } else {
            Err(PrimitiveError("expected a bounded safe integer"))
        }
    }
    pub const fn get(self) -> u64 {
        self.0
    }
}
impl<'de, const MIN: u64> Deserialize<'de> for SafeInteger<MIN> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = f64::deserialize(d)?;
        if value.is_finite()
            && value.fract() == 0.0
            && value >= MIN as f64
            && value <= MAX_SAFE_INTEGER as f64
        {
            Self::new(value as u64).map_err(serde::de::Error::custom)
        } else {
            Err(serde::de::Error::custom("expected a bounded safe integer"))
        }
    }
}
impl<const MIN: u64> JsonSchema for SafeInteger<MIN> {
    fn schema_name() -> String {
        format!("SafeInteger{MIN}")
    }
    fn json_schema(g: &mut schemars::r#gen::SchemaGenerator) -> Schema {
        let mut s = u64::json_schema(g).into_object();
        s.number().minimum = Some(MIN as f64);
        s.number().maximum = Some(MAX_SAFE_INTEGER as f64);
        s.into()
    }
}
pub type NonNegInt = SafeInteger<0>;
pub type PositiveInt = SafeInteger<1>;
pub type SkillVersionNumber = PositiveInt;
pub type Title = Text<1, 200>;
pub type NonEmpty = Text<1, { usize::MAX }>;
pub type JsonObject = serde_json::Map<String, serde_json::Value>;

// `.optional()` in the archive rejects explicit null; serde's ordinary Option accepts it.
pub(crate) fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

pub(crate) fn check(valid: bool) -> Result<(), PrimitiveError> {
    if valid {
        Ok(())
    } else {
        Err(PrimitiveError("value does not match its required pattern"))
    }
}
pub(crate) fn lower_digit(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit()
}
pub(crate) fn slug(s: &str, min: usize, max: usize, first: fn(u8) -> bool, rest: fn(u8) -> bool) -> bool {
    (min..=max).contains(&s.len()) && s.bytes().next().is_some_and(first) && s.bytes().all(rest)
}
pub(crate) fn identifier(s: &str) -> bool {
    slug(
        s,
        1,
        usize::MAX,
        |b| b.is_ascii_lowercase(),
        |b| lower_digit(b) || b == b'_' || b == b'-',
    )
}
pub(crate) fn dotted(s: &str, segment: fn(&str) -> bool) -> bool {
    s.contains('.') && s.split('.').all(segment)
}
fn skill(s: &str) -> bool {
    slug(s, 1, 64, lower_digit, |b| lower_digit(b) || b == b'-')
}
fn subject(s: &str) -> bool {
    !s.is_empty()
        && s.split('.')
            .all(|v| !v.is_empty() && v.bytes().all(|b| lower_digit(b) || b == b'_'))
}
fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{000b}' | '\u{000c}' | '\r' | ' ' | '\u{00a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}
fn media(s: &str) -> bool {
    let parts: Vec<_> = s.split('/').collect();
    parts.len() == 2
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
        })
}

validated_string!(
    SkillName,
    |s: &str| check(skill(s)),
    string_schema(Some(r"^[a-z0-9][a-z0-9-]{0,63}$"), None)
);

validated_string!(
    ToolName,
    |s: &str| check(dotted(s, identifier)),
    string_schema(Some(r"^[a-z][a-z0-9_-]*(\.[a-z][a-z0-9_-]*)+$"), None)
);

validated_string!(
    LeaseName,
    |s: &str| check(s.split_once(':').is_some_and(|(a, b)| {
        identifier(a)
            && !b.is_empty()
            && !b
                .chars()
                .any(|c| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
    })),
    string_schema(Some(r"^[a-z][a-z0-9_-]*:.+$"), None)
);

validated_string!(
    SubjectKey,
    |s: &str| check(subject(s)),
    string_schema(Some(r"^[a-z0-9_]+(\.[a-z0-9_]+)*$"), None)
);

validated_string!(
    AccountRef,
    |s: &str| check(
        s.strip_prefix("acct:")
            .is_some_and(|v| slug(v, 1, 128, lower_digit, |b| lower_digit(b) || b"._:-".contains(&b)))
    ),
    string_schema(Some(r"^acct:[a-z0-9][a-z0-9._:-]{0,127}$"), None)
);

validated_string!(
    CronExpression,
    |s: &str| check(s.split(js_space).filter(|v| !v.is_empty()).count() == 5),
    string_schema(Some(r"^\s*\S+\s+\S+\s+\S+\s+\S+\s+\S+\s*$"), None)
);

validated_string!(
    Effort,
    |s: &str| check(slug(
        s,
        1,
        32,
        |b| b.is_ascii_lowercase(),
        |b| lower_digit(b) || b == b'_' || b == b'-'
    )),
    string_schema(Some(r"^[a-z][a-z0-9_-]{0,31}$"), None)
);

validated_string!(
    MemoryScope,
    |s: &str| check(
        s == "chum"
            || s.strip_prefix("responsibility:")
                .is_some_and(|v| ResponsibilityId::new(v).is_ok())
            || s.strip_prefix("skill:").is_some_and(skill)
    ),
    string_schema(
        Some(r"^(chum|responsibility:resp_[0-9a-z]{6,48}|skill:[a-z0-9][a-z0-9-]{0,63})$"),
        None
    )
);

validated_string!(
    MediaType,
    |s: &str| check(media(s)),
    string_schema(Some(r"^[a-zA-Z0-9!#$&^_.+-]+/[a-zA-Z0-9!#$&^_.+-]+$"), None)
);

validated_string!(
    ConnectorName,
    |s: &str| check(slug(
        s,
        1,
        64,
        |b| b.is_ascii_lowercase(),
        |b| lower_digit(b) || b == b'_' || b == b'-'
    )),
    string_schema(Some(r"^[a-z][a-z0-9_-]{0,63}$"), None)
);

validated_string!(
    AuditVerb,
    |s: &str| check(dotted(s, |v| slug(
        v,
        1,
        usize::MAX,
        |b| b.is_ascii_lowercase(),
        |b| lower_digit(b) || b == b'_'
    ))),
    string_schema(Some(r"^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$"), None)
);

validated_string!(
    CacheKey,
    |s: &str| check(s.strip_prefix("oc_").is_some_and(|v| {
        v.len() == 40
            && v.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })),
    string_schema(Some(r"^oc_[0-9a-f]{40}$"), None)
);

validated_string!(
    SelectableModelId,
    |s: &str| check(!s.is_empty() && !s.to_ascii_lowercase().contains("astra")),
    selectable_model_schema()
);

fn selectable_model_schema() -> Schema {
    let mut schema = string_schema(None, None).into_object();
    schema.string().min_length = Some(1);
    schema.subschemas().not = Some(Box::new(string_schema(Some("[aA][sS][tT][rR][aA]"), None)));
    schema.into()
}

// A record's wire twin is private so no caller can bypass cross-field deserialization checks.
macro_rules! record {
    ($name:ident, $wire:ident, $validate:expr, {$($(#[$attr:meta])* $field:ident : $ty:ty),* $(,)?}) => {
        #[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
        #[serde(rename_all="camelCase",deny_unknown_fields)]
        pub struct $name { $($(#[$attr])* pub $field:$ty),* }
        #[derive(Deserialize, JsonSchema)]
        #[serde(rename_all="camelCase",deny_unknown_fields)]
        struct $wire { $($(#[$attr])* $field:$ty),* }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D:serde::Deserializer<'de>>(d:D)->Result<Self,D::Error> {
                Self::try_from($wire::deserialize(d)?).map_err(serde::de::Error::custom)
            }
        }
        impl TryFrom<$wire> for $name {
            type Error=PrimitiveError;
            fn try_from(v:$wire)->Result<Self,Self::Error> {
                let value=Self{$($field:v.$field),*};value.validate()?;Ok(value)
            }
        }
        impl $name {
            /// Validate relationships after an in-memory domain transformation.
            pub fn validate(&self)->Result<(),PrimitiveError> {($validate)(self)}
        }
    };
}
pub(crate) use record;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EffectClass {
    Read,
    Internal,
    Egress,
    #[serde(rename = "external.reversible")]
    ExternalReversible,
    #[serde(rename = "external.irreversible")]
    ExternalIrreversible,
}

/// Whether a tool's output may carry third-party content (§10.5, ADR-0016). Undeclared means untrusted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutputTrust {
    /// Connector-authored status only (ids, "sent"), never third-party content.
    Trusted,
    Untrusted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKind {
    Schedule,
    Event,
    File,
    Deadline,
    Manual,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Triage {
    None,
    Model,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Queued,
    Ready,
    Running,
    WaitingInput,
    WaitingApproval,
    Blocked,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    Base,
    SpecialistCode,
    SpecialistAnalysis,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ModelFamily {
    Luna,
    Terra,
    Sol,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    Conversation,
    Learning,
    Task,
    Maintenance,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Active,
    Parked,
    Closed,
    Archived,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RouteReason {
    Routine,
    TaskRequirement,
    SkillRequirement,
    ValidationFailure,
    UserRequest,
    AmbiguousClassification,
    ReturnToBase,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UsageCategory {
    Execution,
    Learning,
    Maintenance,
    Routing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    Chum,
    System,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Fact,
    Preference,
    Episode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EpistemicLabel {
    Observed,
    UserStated,
    ExternalClaim,
    Inferred,
    Forecast,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProvenanceKind {
    Session,
    Message,
    Artifact,
    ConnectorResource,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillStatus {
    Draft,
    Provisional,
    Verified,
    Retired,
}

/// Why a turn's continuation starts cold for cache measurement (§7.6, ADR-0051).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CacheBoundary {
    NewContinuation,
    PrefixChange,
    ModelChange,
    EffortChange,
    Rotation,
    Rebuild,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActionState {
    Proposed,
    AwaitingApproval,
    Approved,
    Executing,
    Succeeded,
    Failed,
    InDoubt,
    Denied,
    Expired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    ApprovalRequest,
    ActionExecuted,
    ActionInDoubt,
    Finding,
    Blocker,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlertState {
    Unread,
    Seen,
    Resolved,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrustTier {
    Builtin,
    Pinned,
    Untrusted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorState {
    Installed,
    Validated,
    Configured,
    Enabled,
    Degraded,
    Disabled,
    Removed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuditActorKind {
    Client,
    Runtime,
    Chum,
    Connector,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum MatchValue {
    String(String),
    Number(f64),
    Bool(bool),
}
pub type Matchers = BTreeMap<String, MatchValue>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TriggerSpec {
    Schedule {
        cron: CronExpression,
    },
    Event {
        source: NonEmpty,
        #[serde(rename = "eventType")]
        event_type: NonEmpty,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        #[schemars(with = "Matchers")]
        filter: Option<Matchers>,
    },
    File {
        source: NonEmpty,
        pattern: NonEmpty,
    },
    Deadline {
        at: EpochMs,
        #[serde(rename = "leadMs")]
        lead_ms: DurationMs,
    },
    Manual {},
}
impl TriggerSpec {
    pub fn kind(&self) -> TriggerKind {
        match self {
            Self::Schedule { .. } => TriggerKind::Schedule,
            Self::Event { .. } => TriggerKind::Event,
            Self::File { .. } => TriggerKind::File,
            Self::Deadline { .. } => TriggerKind::Deadline,
            Self::Manual { .. } => TriggerKind::Manual,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "availability", rename_all = "snake_case", deny_unknown_fields)]
pub enum Metric {
    Provider { value: NonNegInt },
    Estimated { value: NonNegInt },
    Unavailable {},
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum MessageContent {
    Text {
        text: Text<0, 32000>,
    },
    Ref {
        #[serde(rename = "ref")]
        reference: Sha256,
    },
}

fn default_dedupe_key() -> NonEmpty {
    NonEmpty::new("externalId").expect("constant")
}
fn zero_duration() -> DurationMs {
    DurationMs::new(0).expect("constant")
}
fn default_triage() -> Triage {
    Triage::None
}
fn enabled() -> bool {
    true
}
fn default_roles() -> Vec<ModelRole> {
    vec![
        ModelRole::Base,
        ModelRole::SpecialistCode,
        ModelRole::SpecialistAnalysis,
    ]
}
fn two() -> NonNegInt {
    NonNegInt::new(2).expect("constant")
}

record!(SkillPin, SkillPinWire, |_:&SkillPin| Ok(()), {
    name:SkillName,
    version:SkillVersionNumber,
});

record!(Chum, ChumWire, |_:&Chum| Ok(()), {
    id:ChumId,
    name:Text<1,80>,
    timezone:TimeZone,
    locale:Locale,
    paused:bool,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="JsonObject")]
    appearance:Option<JsonObject>,
    created_at:EpochMs,
});

record!(Responsibility, ResponsibilityWire, |_:&Responsibility| Ok(()), {
    id:ResponsibilityId,
    chum_id:ChumId,
    title:Title,
    description:Text<0,4000>,
    trigger_ids:Vec<TriggerId>,
    skill_names:Vec<SkillName>,
});

record!(Trigger, TriggerWire, |_:&Trigger| Ok(()), {
    id:TriggerId,
    chum_id:ChumId,
    spec:TriggerSpec,
    #[serde(default="default_dedupe_key")]
    dedupe_key:NonEmpty,
    #[serde(default="zero_duration")]
    batch_window_ms:DurationMs,
    #[serde(default="default_triage")]
    triage:Triage,
    #[serde(default="enabled")]
    enabled:bool,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="SkillName")]
    skill:Option<SkillName>,
    title:Title,
});

record!(Event, EventWire, |_:&Event| Ok(()), {
    id:EventId,
    source:NonEmpty,
    r#type:NonEmpty,
    external_id:NonEmpty,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="JsonObject")]
    payload:Option<JsonObject>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Sha256")]
    payload_ref:Option<Sha256>,
    received_at:EpochMs,
});

record!(BlockedInfo, BlockedInfoWire, |_:&BlockedInfo| Ok(()), {
    reason:BlockedReason,
    message:NonEmpty,
    /// When the provider said work may resume (a subscription reset or retry guidance, ADR-0042).
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="EpochMs")]
    retry_at:Option<EpochMs>,
});

record!(TaskBudget, TaskBudgetWire, |_:&TaskBudget| Ok(()), {
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="NonNegInt")]
    tokens:Option<NonNegInt>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="NonNegInt")]
    specialist_calls:Option<NonNegInt>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="NonNegInt")]
    turns:Option<NonNegInt>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="NonNegInt")]
    retries:Option<NonNegInt>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="DurationMs")]
    wall_clock_ms:Option<DurationMs>,
});

record!(RoutePolicy, RoutePolicyWire, |v:&RoutePolicy| check(!v.allowed_roles.is_empty()), {
    #[serde(default="default_roles")]
    #[schemars(length(min=1))]
    allowed_roles:Vec<ModelRole>,
    #[serde(default="two")]
    max_escalations:NonNegInt,
});

record!(TaskOutcome, TaskOutcomeWire, |_:&TaskOutcome| Ok(()), {
    summary:String,
    #[serde(default)]
    artifacts:Vec<Sha256>,
});

record!(Task, TaskWire, |v:&Task| check((v.state==TaskState::Blocked)==v.blocked.is_some()), {
    id:TaskId,
    chum_id:ChumId,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="TriggerId")]
    trigger_id:Option<TriggerId>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="TaskId")]
    parent_id:Option<TaskId>,
    idempotency_key:Text<1,512>,
    title:Title,
    state:TaskState,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="BlockedInfo")]
    blocked:Option<BlockedInfo>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="SkillPin")]
    skill_pin:Option<SkillPin>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="SessionId")]
    owner_session_id:Option<SessionId>,
    leases:Vec<LeaseName>,
    budget:TaskBudget,
    route_policy:RoutePolicy,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="JsonObject")]
    input:Option<JsonObject>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="TaskOutcome")]
    outcome:Option<TaskOutcome>,
    created_at:EpochMs,
    updated_at:EpochMs,
});

record!(ContinuationRef, ContinuationRefWire, |_:&ContinuationRef| Ok(()), {
    family:ModelFamily,
    r#ref:Text<1,512>,
});

record!(HandoffNote, HandoffNoteWire, |_:&HandoffNote| Ok(()), {
    goal:String,
    state:String,
    decisions:Vec<String>,
    open_questions:Vec<String>,
});

record!(Session, SessionWire, |v:&Session| check(v.kind!=SessionKind::Task||v.task_id.is_some()), {
    id:SessionId,
    chum_id:ChumId,
    kind:SessionKind,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="TaskId")]
    task_id:Option<TaskId>,
    state:SessionState,
    tainted:bool,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<0,512>")]
    engine_ref:Option<Text<0,512>>,
    continuations:Vec<ContinuationRef>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="PrefixVersionId")]
    prefix_version_id:Option<PrefixVersionId>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="SessionId")]
    previous_session_id:Option<SessionId>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="HandoffNote")]
    handoff:Option<HandoffNote>,
    turns:NonNegInt,
    created_at:EpochMs,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="EpochMs")]
    closed_at:Option<EpochMs>,
});

record!(ModelRoute, ModelRouteWire, |_:&ModelRoute| Ok(()), {
    id:RouteId,
    session_id:SessionId,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="TaskId")]
    task_id:Option<TaskId>,
    role:ModelRole,
    family:ModelFamily,
    resolved_model_id:SelectableModelId,
    effort:Effort,
    reason:RouteReason,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<0,1000>")]
    detail:Option<Text<0,1000>>,
    budget:TaskBudget,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<0,512>")]
    continuation_ref:Option<Text<0,512>>,
    created_at:EpochMs,
});

record!(PromptPrefixVersion, PromptPrefixVersionWire, |_:&PromptPrefixVersion| Ok(()), {
    id:PrefixVersionId,
    chum_id:ChumId,
    profile_hash:Sha256,
    instructions_hash:Sha256,
    skill_pins:Vec<SkillPin>,
    tool_schema_hash:Sha256,
    serialization_version:PositiveInt,
    created_at:EpochMs,
});

record!(UsageRecord, UsageRecordWire, |_:&UsageRecord| Ok(()), {
    turn_id:TurnId,
    session_id:SessionId,
    chum_id:ChumId,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="TaskId")]
    task_id:Option<TaskId>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="TriggerId")]
    routine_id:Option<TriggerId>,
    category:UsageCategory,
    family:ModelFamily,
    model_id:NonEmpty,
    /// The model the provider reported serving, when it differs or says so (S-092).
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="NonEmpty")]
    served_model_id:Option<NonEmpty>,
    effort:Effort,
    input_tokens:Metric,
    output_tokens:Metric,
    cache_read_tokens:Metric,
    cache_write_tokens:Metric,
    reasoning_tokens:Metric,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="JsonObject")]
    quota_snapshot:Option<JsonObject>,
    /// The opaque key of the continuation this turn extended (ADR-0051), recorded whether or not it was sent.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="CacheKey")]
    continuation_key:Option<CacheKey>,
    /// Set when the turn started its continuation cold: its cache figures measure a cold start.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="CacheBoundary")]
    cache_boundary:Option<CacheBoundary>,
    recorded_at:EpochMs,
});

record!(Message, MessageWire, |_:&Message| Ok(()), {
    id:MessageId,
    chum_id:ChumId,
    seq:PositiveInt,
    session_id:SessionId,
    role:MessageRole,
    content:MessageContent,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="ClientId")]
    client_id:Option<ClientId>,
    created_at:EpochMs,
});

record!(ProvenanceRef, ProvenanceRefWire, |_:&ProvenanceRef| Ok(()), {
    kind:ProvenanceKind,
    r#ref:Text<1,1024>,
});

record!(MemoryRecord, MemoryRecordWire, |v:&MemoryRecord| check(!v.provenance.is_empty()), {
    id:MemoryId,
    chum_id:ChumId,
    kind:MemoryKind,
    subject_key:SubjectKey,
    statement:Text<1,1000>,
    epistemic:EpistemicLabel,
    #[schemars(length(min=1))]
    provenance:Vec<ProvenanceRef>,
    scope:MemoryScope,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="MemoryId")]
    superseded_by:Option<MemoryId>,
    created_at:EpochMs,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="EpochMs")]
    last_used_at:Option<EpochMs>,
});

record!(NamedDescription, NamedDescriptionWire, |_:&NamedDescription| Ok(()), {
    name:NonEmpty,
    description:String,
});

record!(SkillStatusEntry, SkillStatusEntryWire, |_:&SkillStatusEntry| Ok(()), {
    status:SkillStatus,
    at:EpochMs,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="String")]
    note:Option<String>,
});

/// When a skill check runs: on the inputs before the script, or on its outputs after it (§9.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillCheckPhase {
    Before,
    After,
}

record!(SkillCheckCommand, SkillCheckCommandWire, |v:&SkillCheckCommand| check(!v.command.is_empty()), {
    phase:SkillCheckPhase,
    #[schemars(length(min=1))]
    command:Vec<Text<1,1024>>,
});

// How a skill runs in the task workspace (ADR-0053). Arguments may name `{skill}` (the staged
// version), `{run}` (the run's folder), `{input:NAME}` and `{output:NAME}`.
record!(SkillRunSpec, SkillRunSpecWire, |v:&SkillRunSpec| check(!v.command.is_empty() && v.checks.keys().all(|k| !k.is_empty())), {
    #[schemars(length(min=1))]
    command:Vec<Text<1,1024>>,
    /// One command per declared check, by its name.
    #[serde(default)]
    checks:BTreeMap<String,SkillCheckCommand>,
});

record!(SkillMeta, SkillMetaWire, |_:&SkillMeta| Ok(()), {
    description:Text<1,1000>,
    inputs:Vec<NamedDescription>,
    outputs:Vec<NamedDescription>,
    checks:Vec<NamedDescription>,
    needed_tools:Vec<ToolName>,
    status_history:Vec<SkillStatusEntry>,
    provenance:Vec<ProvenanceRef>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="SkillRunSpec")]
    run:Option<SkillRunSpec>,
});

record!(SkillVersion, SkillVersionWire, |_:&SkillVersion| Ok(()), {
    chum_id:ChumId,
    name:SkillName,
    version:SkillVersionNumber,
    content_hash:Sha256,
    status:SkillStatus,
    meta:SkillMeta,
    created_at:EpochMs,
});

record!(ArtifactProvenance, ArtifactProvenanceWire, |_:&ArtifactProvenance| Ok(()), {
    inputs:Vec<Sha256>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="SkillPin")]
    skill:Option<SkillPin>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Sha256")]
    script_hash:Option<Sha256>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="TaskId")]
    task_id:Option<TaskId>,
    tainted:bool,
});

record!(Artifact, ArtifactWire, |_:&Artifact| Ok(()), {
    sha256:Sha256,
    chum_id:ChumId,
    media_type:MediaType,
    size:NonNegInt,
    provenance:ArtifactProvenance,
    created_at:EpochMs,
});

record!(Approval, ApprovalWire, |_:&Approval| Ok(()), {
    payload_hash:Sha256,
    client_id:ClientId,
    approved_at:EpochMs,
    expires_at:EpochMs,
});

record!(Action, ActionWire, |_:&Action| Ok(()), {
    id:ActionId,
    chum_id:ChumId,
    task_id:TaskId,
    session_id:SessionId,
    tool:ToolName,
    effect_class:EffectClass,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="AccountRef")]
    account:Option<AccountRef>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<0,2048>")]
    destination:Option<Text<0,2048>>,
    payload_hash:Sha256,
    idempotency_key:Text<1,512>,
    state:ActionState,
    tainted:bool,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Approval")]
    approval:Option<Approval>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="GrantId")]
    grant_id:Option<GrantId>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<0,4000>")]
    outcome:Option<Text<0,4000>>,
    /// The connector's result once the action ran, stored as an artifact of the Chum (redacted, staged,
    /// tainted when the tool's output is untrusted), so the task that resumes after the approval reads
    /// it (S-102c).
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Sha256")]
    result_hash:Option<Sha256>,
    created_at:EpochMs,
    updated_at:EpochMs,
});

record!(GrantConstraints, GrantConstraintsWire, |_:&GrantConstraints| Ok(()), {
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Vec<NonEmpty>")]
    destinations:Option<Vec<NonEmpty>>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="AccountRef")]
    account:Option<AccountRef>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="NonEmpty")]
    filename_pattern:Option<NonEmpty>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Matchers")]
    params:Option<Matchers>,
});

record!(Grant, GrantWire, |v:&Grant| check(v.effect_ceiling!=EffectClass::ExternalIrreversible||v.constraints.destinations.as_ref().is_some_and(|d|!d.is_empty())), {
    id:GrantId,
    chum_id:ChumId,
    tool:ToolName,
    constraints:GrantConstraints,
    effect_ceiling:EffectClass,
    expires_at:EpochMs,
    daily_limit:PositiveInt,
    allow_tainted:bool,
    created_by_client_id:ClientId,
    created_at:EpochMs,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="EpochMs")]
    revoked_at:Option<EpochMs>,
});

record!(Alert, AlertWire, |v:&Alert| check(!matches!(v.kind,AlertKind::ApprovalRequest|AlertKind::ActionExecuted|AlertKind::ActionInDoubt)||v.action_id.is_some()), {
    id:AlertId,
    chum_id:ChumId,
    kind:AlertKind,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="ActionId")]
    action_id:Option<ActionId>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="TaskId")]
    task_id:Option<TaskId>,
    state:AlertState,
    title:Title,
    body:Text<0,4000>,
    created_at:EpochMs,
});

fn in_namespace(connector: &ConnectorName, tool: &ToolName) -> bool {
    tool.as_str()
        .strip_prefix(connector.as_str())
        .is_some_and(|rest| rest.starts_with('.'))
}

record!(ConnectorInstall, ConnectorInstallWire, |v:&ConnectorInstall| check(
    v.enabled_tools.iter().chain(v.tool_effects.keys()).all(|t| in_namespace(&v.connector, t))
), {
    id:ConnectorInstallId,
    connector:ConnectorName,
    version:Text<1,64>,
    package_hash:Sha256,
    trust_tier:TrustTier,
    state:ConnectorState,
    enabled_tools:Vec<ToolName>,
    account_refs:Vec<AccountRef>,
    /// Non-secret configuration values keyed by manifest field; secret values live only in the secret
    /// store (INV-05, ADR-0017).
    config:JsonObject,
    /// The user's effect classes for tools the manifest does not declare; any other undeclared tool is
    /// `external.irreversible` (§10.1, ADR-0018).
    tool_effects:BTreeMap<ToolName,EffectClass>,
    installed_at:EpochMs,
});

record!(AuditActor, AuditActorWire, |_:&AuditActor| Ok(()), {
    kind:AuditActorKind,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<1,256>")]
    id:Option<Text<1,256>>,
});

record!(AuditEntry, AuditEntryWire, |_:&AuditEntry| Ok(()), {
    id:AuditId,
    at:EpochMs,
    actor:AuditActor,
    what:AuditVerb,
    refs:BTreeMap<String,Text<0,512>>,
    #[serde(default)]
    hashes:Vec<Sha256>,
});

record!(Lease, LeaseWire, |v:&Lease| check(v.expires_at>v.heartbeat_at&&v.heartbeat_at>=v.acquired_at), {
    name:LeaseName,
    lease_id:LeaseId,
    holder_task_id:TaskId,
    acquired_at:EpochMs,
    heartbeat_at:EpochMs,
    expires_at:EpochMs,
});

record!(ContinuationState, ContinuationStateWire, |_:&ContinuationState| Ok(()), {
    session_id:SessionId,
    family:ModelFamily,
    model_id:NonEmpty,
    prefix_hash:Sha256,
    effort:Effort,
    cache_key:CacheKey,
    turns:NonNegInt,
    tokens:NonNegInt,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<0,512>")]
    r#ref:Option<Text<0,512>>,
    generation:NonNegInt,
});

/// Schemas keyed by the eighteen stable SPEC §5 entity names. S-012 consumes these for documentation.
pub fn entity_schemas() -> BTreeMap<String, RootSchema> {
    BTreeMap::from([
        ("Chum".into(), schemars::schema_for!(Chum)),
        ("Responsibility".into(), schemars::schema_for!(Responsibility)),
        ("Trigger".into(), schemars::schema_for!(Trigger)),
        ("Event".into(), schemars::schema_for!(Event)),
        ("Task".into(), schemars::schema_for!(Task)),
        ("Session".into(), schemars::schema_for!(Session)),
        ("ModelRoute".into(), schemars::schema_for!(ModelRoute)),
        (
            "PromptPrefixVersion".into(),
            schemars::schema_for!(PromptPrefixVersion),
        ),
        ("UsageRecord".into(), schemars::schema_for!(UsageRecord)),
        ("Message".into(), schemars::schema_for!(Message)),
        ("MemoryRecord".into(), schemars::schema_for!(MemoryRecord)),
        ("SkillVersion".into(), schemars::schema_for!(SkillVersion)),
        ("Artifact".into(), schemars::schema_for!(Artifact)),
        ("Action".into(), schemars::schema_for!(Action)),
        ("Grant".into(), schemars::schema_for!(Grant)),
        ("Alert".into(), schemars::schema_for!(Alert)),
        ("ConnectorInstall".into(), schemars::schema_for!(ConnectorInstall)),
        ("AuditEntry".into(), schemars::schema_for!(AuditEntry)),
    ])
}
/// Persisted support records and connector-facing formats are documented separately from the eighteen
/// entities. The connector manifest is stored with its installed package (§4.5, §11.3); the event batch
/// and poll result are the event interface of event-source connectors (§11.2, ADR-0019).
pub fn supporting_schemas() -> BTreeMap<String, RootSchema> {
    BTreeMap::from([
        ("Lease".into(), schemars::schema_for!(Lease)),
        (
            "ConnectorEventBatch".into(),
            schemars::schema_for!(ConnectorEventBatch),
        ),
        ("PollResult".into(), schemars::schema_for!(PollResult)),
        (
            "ConnectorManifest".into(),
            schemars::schema_for!(ConnectorManifest),
        ),
        (
            "ContinuationState".into(),
            schemars::schema_for!(ContinuationState),
        ),
    ])
}
