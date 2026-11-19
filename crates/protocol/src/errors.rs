use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{EpochMs, PrimitiveError};

/// Shared machine-readable failure codes (SPEC §4.6).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidArgument,
    NotFound,
    AlreadyExists,
    Conflict,
    FailedPrecondition,
    PermissionDenied,
    Unauthenticated,
    ResourceExhausted,
    Unavailable,
    Cancelled,
    DeadlineExceeded,
    Blocked,
    Internal,
}

/// Why a request is blocked, always paired with a plain-language message (SPEC §6.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BlockedReason {
    ConnectorUnavailable,
    DeviceOffline,
    LeaseHeld,
    BudgetExhausted,
    MissingInput,
    AuthRequired,
    ModelUnavailable,
    SubscriptionLimited,
    SkillVerificationRequired,
}

/// Plain-language failure. Details must contain neither secrets nor payload content (INV-05).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "ErrorEnvelopeWire", into = "ErrorEnvelopeWire")]
pub struct ErrorEnvelope {
    code: ErrorCode,
    message: String,
    blocked_reason: Option<BlockedReason>,
    retryable: Option<bool>,
    retry_after_ms: Option<EpochMs>,
    details: Option<serde_json::Map<String, serde_json::Value>>,
}

// The published schema is the wire form (camelCase), not the in-memory struct.
impl JsonSchema for ErrorEnvelope {
    fn schema_name() -> String {
        "ErrorEnvelope".into()
    }
    fn json_schema(generator: &mut schemars::r#gen::SchemaGenerator) -> schemars::schema::Schema {
        ErrorEnvelopeWire::json_schema(generator)
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ErrorEnvelopeWire {
    code: ErrorCode,
    #[schemars(length(min = 1))]
    message: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    blocked_reason: Option<BlockedReason>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    retryable: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    retry_after_ms: Option<EpochMs>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    details: Option<serde_json::Map<String, serde_json::Value>>,
}

// Optional in the archived schema means absent or a valid value, never explicit JSON null.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

impl ErrorEnvelope {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Result<Self, PrimitiveError> {
        Self::try_from(ErrorEnvelopeWire {
            code,
            message: message.into(),
            blocked_reason: None,
            retryable: None,
            retry_after_ms: None,
            details: None,
        })
    }
    pub fn blocked(reason: BlockedReason, message: impl Into<String>) -> Result<Self, PrimitiveError> {
        Self::try_from(ErrorEnvelopeWire {
            code: ErrorCode::Blocked,
            message: message.into(),
            blocked_reason: Some(reason),
            retryable: None,
            retry_after_ms: None,
            details: None,
        })
    }
    pub fn code(&self) -> ErrorCode {
        self.code
    }
    pub fn message(&self) -> &str {
        &self.message
    }
    pub fn blocked_reason(&self) -> Option<BlockedReason> {
        self.blocked_reason
    }
    pub fn retryable(&self) -> Option<bool> {
        self.retryable
    }
    pub fn retry_after_ms(&self) -> Option<EpochMs> {
        self.retry_after_ms
    }
    pub fn details(&self) -> Option<&serde_json::Map<String, serde_json::Value>> {
        self.details.as_ref()
    }
    pub fn with_retryable(mut self, retryable: bool) -> Self {
        self.retryable = Some(retryable);
        self
    }
    pub fn with_retry_after_ms(mut self, instant: EpochMs) -> Self {
        self.retry_after_ms = Some(instant);
        self
    }
    /// Caller must redact details before construction (INV-05); the registry belongs to the outer runtime.
    pub fn with_details(mut self, details: serde_json::Map<String, serde_json::Value>) -> Self {
        self.details = Some(details);
        self
    }
}

impl TryFrom<ErrorEnvelopeWire> for ErrorEnvelope {
    type Error = PrimitiveError;
    fn try_from(value: ErrorEnvelopeWire) -> Result<Self, Self::Error> {
        if value.message.is_empty() {
            return Err(PrimitiveError("expected a nonempty error message"));
        }
        if (value.code == ErrorCode::Blocked) != value.blocked_reason.is_some() {
            return Err(PrimitiveError(
                "blockedReason is required exactly when code is 'blocked'",
            ));
        }
        Ok(Self {
            code: value.code,
            message: value.message,
            blocked_reason: value.blocked_reason,
            retryable: value.retryable,
            retry_after_ms: value.retry_after_ms,
            details: value.details,
        })
    }
}

impl From<ErrorEnvelope> for ErrorEnvelopeWire {
    fn from(value: ErrorEnvelope) -> Self {
        Self {
            code: value.code,
            message: value.message,
            blocked_reason: value.blocked_reason,
            retryable: value.retryable,
            retry_after_ms: value.retry_after_ms,
            details: value.details,
        }
    }
}

impl std::fmt::Display for ErrorEnvelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ErrorEnvelope {}
