use openchums_protocol::{ErrorCode, ErrorEnvelope};
use serde_json::json;

/// One problem, located by a JSON Pointer (RFC 6901) into the document that was checked. An empty
/// pointer means the whole document.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidationError {
    pub pointer: String,
    pub message: String,
}

impl ValidationError {
    pub fn new(pointer: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            pointer: pointer.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.pointer.is_empty() {
            f.write_str(&self.message)
        } else {
            write!(f, "{}: {}", self.pointer, self.message)
        }
    }
}

/// Every problem found, in document order. Never empty.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidationErrors(pub Vec<ValidationError>);

impl std::fmt::Display for ValidationErrors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts: Vec<_> = self.0.iter().map(ToString::to_string).collect();
        f.write_str(&parts.join("; "))
    }
}

impl std::error::Error for ValidationErrors {}

impl ValidationErrors {
    /// An `invalid_argument` envelope naming the first problem; `details.errors` lists all of them.
    pub fn into_envelope(self, subject: &str) -> ErrorEnvelope {
        let first = self.0.first().map(ToString::to_string).unwrap_or_default();
        let more = match self.0.len() {
            0 | 1 => String::new(),
            2 => " (and 1 more problem)".into(),
            n => format!(" (and {} more problems)", n - 1),
        };
        let errors = self
            .0
            .iter()
            .map(|e| json!({"pointer": e.pointer, "message": e.message}))
            .collect::<Vec<_>>();
        let mut details = serde_json::Map::new();
        details.insert("errors".into(), errors.into());
        envelope(
            ErrorCode::InvalidArgument,
            format!("The {subject} is invalid: {first}{more}."),
        )
        .with_details(details)
    }
}

pub(crate) fn envelope(code: ErrorCode, message: impl Into<String>) -> ErrorEnvelope {
    ErrorEnvelope::new(code, message).expect("messages are not empty")
}

/// Escape one JSON Pointer reference token.
pub(crate) fn token(s: &str) -> String {
    s.replace('~', "~0").replace('/', "~1")
}
