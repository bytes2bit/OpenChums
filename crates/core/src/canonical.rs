//! Stable JSON bytes for approval and prefix hashes (INV-03, INV-17).
use openchums_protocol::Sha256;
use serde_json::Value;
use sha2::{Digest, Sha256 as Hasher};

pub(crate) fn utf16_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}
/// Rust's JSON value excludes undefined, non-finite numbers and exotic objects by construction.
pub fn canonical_json(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(v) => v.to_string(),
        Value::String(v) => serde_json::to_string(v).expect("JSON string"),
        Value::Number(v) => crate::trigger::js_number_string(v.as_f64().expect("JSON number")),
        Value::Array(v) => format!("[{}]", v.iter().map(canonical_json).collect::<Vec<_>>().join(",")),
        Value::Object(v) => {
            let mut entries: Vec<_> = v.iter().collect();
            entries.sort_by(|(a, _), (b, _)| utf16_cmp(a, b));
            format!(
                "{{{}}}",
                entries
                    .into_iter()
                    .map(|(k, v)| format!("{}:{}", serde_json::to_string(k).expect("key"), canonical_json(v)))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
    }
}
pub fn sha256_hex(data: impl AsRef<[u8]>) -> Sha256 {
    Sha256::new(hex::encode(Hasher::digest(data.as_ref()))).expect("SHA-256")
}
pub fn hash_canonical(value: &Value) -> Sha256 {
    sha256_hex(canonical_json(value))
}
#[cfg(test)]
#[path = "canonical_tests.rs"]
mod tests;
