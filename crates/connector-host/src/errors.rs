use openchums_protocol::{ErrorCode, ErrorEnvelope};

pub use openchums_protocol::manifest_validation::{ValidationError, ValidationErrors};

pub(crate) fn envelope(code: ErrorCode, message: impl Into<String>) -> ErrorEnvelope {
    ErrorEnvelope::new(code, message).expect("messages are not empty")
}
