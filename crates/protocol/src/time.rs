use schemars::{JsonSchema, schema::Schema};
use serde::{Deserialize, Serialize};

use crate::{
    PrimitiveError,
    validation::{string_schema, validated_string},
};

/// Upper bound of the archived JavaScript integer schema, retained for wire compatibility.
pub const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

macro_rules! milliseconds {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize)]
        #[serde(into = "i64")]
        pub struct $name(i64);

        impl $name {
            pub fn new(value: i64) -> Result<Self, PrimitiveError> {
                if (0..=MAX_SAFE_INTEGER).contains(&value) {
                    Ok(Self(value))
                } else {
                    Err(PrimitiveError(
                        "expected nonnegative safe integer milliseconds",
                    ))
                }
            }
            pub const fn get(self) -> i64 {
                self.0
            }
        }
        impl TryFrom<i64> for $name {
            type Error = PrimitiveError;
            fn try_from(value: i64) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }
        impl From<$name> for i64 {
            fn from(value: $name) -> Self {
                value.0
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                deserialize_milliseconds(deserializer).map(Self)
            }
        }
        impl JsonSchema for $name {
            fn schema_name() -> String {
                stringify!($name).into()
            }
            fn json_schema(generator: &mut schemars::r#gen::SchemaGenerator) -> Schema {
                let mut schema = i64::json_schema(generator).into_object();
                schema.number().minimum = Some(0.0);
                schema.number().maximum = Some(MAX_SAFE_INTEGER as f64);
                schema.into()
            }
        }
    };
}
milliseconds!(
    EpochMs,
    "An instant as integer milliseconds since the Unix epoch, stored as a JSON number."
);
milliseconds!(DurationMs, "A nonnegative duration in integer milliseconds.");

fn deserialize_milliseconds<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
    struct Milliseconds;
    impl serde::de::Visitor<'_> for Milliseconds {
        type Value = i64;
        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("nonnegative safe integer milliseconds")
        }
        fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<i64, E> {
            EpochMs::new(value).map(EpochMs::get).map_err(E::custom)
        }
        fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<i64, E> {
            let value =
                i64::try_from(value).map_err(|_| E::custom("milliseconds exceed safe integer range"))?;
            self.visit_i64(value)
        }
        fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<i64, E> {
            if value.is_finite() && value.fract() == 0.0 && (0.0..=MAX_SAFE_INTEGER as f64).contains(&value) {
                Ok(value as i64)
            } else {
                Err(E::custom("expected nonnegative safe integer milliseconds"))
            }
        }
    }
    deserializer.deserialize_any(Milliseconds)
}

fn validate_timezone(value: &str) -> Result<(), PrimitiveError> {
    parse_timezone(value).map(|_| ())
}

fn parse_timezone(value: &str) -> Result<jiff::tz::TimeZone, PrimitiveError> {
    let invalid = || PrimitiveError("expected an Intl-compatible named time zone or fixed UTC offset");
    let offset = value
        .strip_prefix('+')
        .map(|body| (1, body))
        .or_else(|| value.strip_prefix('-').map(|body| (-1, body)))
        .or_else(|| value.strip_prefix('−').map(|body| (-1, body)));
    if let Some((sign, body)) = offset {
        let pair = |a: u8, b: u8| -> Result<i32, PrimitiveError> {
            if a.is_ascii_digit() && b.is_ascii_digit() {
                Ok(i32::from(a - b'0') * 10 + i32::from(b - b'0'))
            } else {
                Err(invalid())
            }
        };
        let (hour, minute) = match *body.as_bytes() {
            [h0, h1] => (pair(h0, h1)?, 0),
            [h0, h1, m0, m1] | [h0, h1, b':', m0, m1] => (pair(h0, h1)?, pair(m0, m1)?),
            _ => return Err(invalid()),
        };
        if hour >= 24 || minute >= 60 {
            return Err(invalid());
        }
        let seconds = sign * (hour * 3600 + minute * 60);
        let offset = jiff::tz::Offset::from_seconds(seconds).map_err(|_| invalid())?;
        return Ok(jiff::tz::TimeZone::fixed(offset));
    }
    // Intl rejects this tzdb placeholder; all other names in the pinned bundle passed the Node oracle.
    if value.eq_ignore_ascii_case("Factory") {
        return Err(invalid());
    }
    jiff::tz::TimeZoneDatabase::bundled()
        .get(value)
        .map_err(|_| invalid())
}
validated_string!(TimeZone, validate_timezone, string_schema(None, None));

impl TimeZone {
    /// Convert a validated named zone or fixed offset without consulting host zoneinfo.
    ///
    /// The original wire spelling stays available through `as_str()`; scheduling uses this zone.
    pub fn to_jiff(&self) -> jiff::tz::TimeZone {
        parse_timezone(self.as_str())
            .expect("validated time zone must remain convertible with the pinned bundle")
    }
}

fn validate_locale(value: &str) -> Result<(), PrimitiveError> {
    if is_unicode_locale(value) {
        Ok(())
    } else {
        Err(PrimitiveError("expected a BCP 47 locale"))
    }
}
validated_string!(Locale, validate_locale, string_schema(None, Some("bcp47")));

fn alpha(value: &str) -> bool {
    value.bytes().all(|b| b.is_ascii_alphabetic())
}
fn digit(value: &str) -> bool {
    value.bytes().all(|b| b.is_ascii_digit())
}
fn language(value: &str) -> bool {
    matches!(value.len(), 2..=3 | 5..=8) && alpha(value)
}
fn variant(value: &str) -> bool {
    (5..=8).contains(&value.len()) || (value.len() == 4 && value.as_bytes()[0].is_ascii_digit())
}

// Unicode language identifiers deliberately exclude extlangs, grandfathered tags and private-only tags,
// matching Intl.getCanonicalLocales. The enclosing parser has already checked ASCII subtag characters.
fn consume_language(parts: &[&str], i: &mut usize) -> bool {
    if !parts.get(*i).is_some_and(|part| language(part)) {
        return false;
    }
    *i += 1;
    if parts.get(*i).is_some_and(|part| part.len() == 4 && alpha(part)) {
        *i += 1;
    }
    if parts
        .get(*i)
        .is_some_and(|part| (part.len() == 2 && alpha(part)) || (part.len() == 3 && digit(part)))
    {
        *i += 1;
    }
    let mut seen = std::collections::BTreeSet::new();
    while parts.get(*i).is_some_and(|part| variant(part)) {
        if !seen.insert(parts[*i].to_ascii_lowercase()) {
            return false;
        }
        *i += 1;
    }
    true
}

fn unicode_extension(parts: &[&str]) -> bool {
    let mut i = 0;
    while parts.get(i).is_some_and(|part| part.len() >= 3) {
        i += 1;
    }
    while i < parts.len() {
        // Unicode keys are alphanumeric + alphabetic, not arbitrary two-character subtags.
        if parts[i].len() != 2 || !parts[i].as_bytes()[1].is_ascii_alphabetic() {
            return false;
        }
        i += 1;
        while parts.get(i).is_some_and(|part| part.len() >= 3) {
            i += 1;
        }
    }
    // Duplicate attributes and keys are accepted by Intl; the archive retains their original spelling.
    true
}

fn transformed_extension(parts: &[&str]) -> bool {
    let mut i = 0;
    if parts.first().is_some_and(|part| language(part)) && !consume_language(parts, &mut i) {
        return false;
    }
    while i < parts.len() {
        let key = parts[i].as_bytes();
        if key.len() != 2 || !key[0].is_ascii_alphabetic() || !key[1].is_ascii_digit() {
            return false;
        }
        i += 1;
        let start = i;
        while parts.get(i).is_some_and(|part| part.len() >= 3) {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    true
}

fn is_unicode_locale(value: &str) -> bool {
    let parts: Vec<_> = value.split('-').collect();
    if parts
        .iter()
        .any(|part| part.is_empty() || part.len() > 8 || !part.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return false;
    }
    let mut i = 0;
    if !consume_language(&parts, &mut i) {
        return false;
    }
    let mut extensions = std::collections::BTreeSet::new();
    while i < parts.len() {
        if parts[i].len() != 1 {
            return false;
        }
        let singleton = parts[i].as_bytes()[0].to_ascii_lowercase();
        if !extensions.insert(singleton) {
            return false;
        }
        i += 1;
        if singleton == b'x' {
            return i < parts.len();
        }
        let start = i;
        while parts.get(i).is_some_and(|part| part.len() > 1) {
            i += 1;
        }
        if i == start {
            return false;
        }
        let extension = &parts[start..i];
        if (singleton == b'u' && !unicode_extension(extension))
            || (singleton == b't' && !transformed_extension(extension))
        {
            return false;
        }
    }
    true
}
