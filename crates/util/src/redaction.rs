use regex::Regex;
use std::{
    collections::BTreeSet,
    sync::{Mutex, OnceLock},
};
fn known() -> &'static Mutex<BTreeSet<String>> {
    static KNOWN: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    KNOWN.get_or_init(|| Mutex::new(BTreeSet::new()))
}
pub fn register_secret(value: impl AsRef<[u8]>) {
    let text = String::from_utf8_lossy(value.as_ref());
    if text.encode_utf16().count() >= 6 {
        known()
            .lock()
            .expect("redaction registry")
            .insert(text.into_owned());
    }
}
pub fn redact(text: &str) -> String {
    let mut out = text.to_owned();
    let mut values: Vec<_> = known()
        .lock()
        .expect("redaction registry")
        .iter()
        .cloned()
        .collect();
    values.sort_by_key(|s| std::cmp::Reverse(s.len()));
    for secret in values {
        out = out.replace(&secret, "[REDACTED]")
    }
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    for p in PATTERNS.get_or_init(|| {
        [
            r"(?-u:\b)(sk|rk|pk)-[A-Za-z0-9_-]{16,}(?-u:\b)",
            r"(?i)(?-u:\b)Bearer\s+[A-Za-z0-9._~+/=-]{16,}",
            r"(?-u:\b)eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}(?-u:\b)",
        ]
        .map(|p| Regex::new(p).expect("credential pattern"))
        .into()
    }) {
        out = p.replace_all(&out, "[REDACTED]").into_owned()
    }
    out
}
pub fn clear_registered_secrets() {
    known().lock().expect("redaction registry").clear()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inv_05_registered_secrets_longest_first_and_minimum_utf16_length() {
        register_secret("prefix-secret-example");
        register_secret("secret-example");
        register_secret("abcde");
        assert_eq!(
            redact("prefix-secret-example secret-example abcde"),
            "[REDACTED] [REDACTED] abcde"
        );
        register_secret("😀😀😀");
        assert_eq!(redact("😀😀😀"), "[REDACTED]");
    }
    #[test]
    fn inv_05_unknown_credential_patterns_are_redacted() {
        for s in [
            "sk-abcdefghijklmnopqrstuvwx",
            "rk-abcdefghijklmnopqrstuvwx",
            "pk-abcdefghijklmnopqrstuvwx",
            "bEaReR abcdefghijklmnop1234",
            "eyJabcdefghijk.abcdefghijklm.abcdefghijklm",
        ] {
            assert_eq!(redact(s), "[REDACTED]")
        }
    }
}
