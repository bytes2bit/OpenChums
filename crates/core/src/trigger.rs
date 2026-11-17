//! Pure trigger pipeline (SPEC §6.2, INV-08, INV-15).
use crate::{fire_times_between, next_fire_time, parse_cron};
use openchums_protocol::{
    DurationMs, EpochMs, ErrorEnvelope, Event, JsonObject, MatchValue, TimeZone, Trigger, TriggerId,
    TriggerSpec,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DueFire {
    pub fire_at: EpochMs,
    pub idempotency_key: String,
}

fn key_part(s: &str) -> String {
    if !s.is_empty()
        && s.encode_utf16().count() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.@-".contains(&b))
    {
        s.into()
    } else {
        format!("h{}", hex::encode(Sha256::digest(s.as_bytes())))
    }
}
pub fn schedule_idempotency_key(id: &TriggerId, at: EpochMs) -> String {
    format!("sched:{id}:{}", at.get())
}
pub fn deadline_idempotency_key(id: &TriggerId, at: EpochMs) -> String {
    format!("deadline:{id}:{}", at.get())
}
pub fn manual_idempotency_key(scope: &str, request_id: &str) -> String {
    format!("manual:{}:{}", key_part(scope), key_part(request_id))
}

// The shortest round-tripping decimal uses JS's fixed/exponential cutoffs and explicit exponent sign.
pub(crate) fn js_number_string(n: f64) -> String {
    if n == 0.0 {
        return "0".into();
    }
    // serde_json's pinned shortest-decimal formatter uses ties-to-even, like JS; std Display
    // chooses a different last digit at exact decimal midpoints.
    let raw = serde_json::Number::from_f64(n.abs())
        .expect("finite JSON number")
        .to_string();
    let (body, exponent) = raw.split_once('e').map_or((raw.as_str(), 0), |(body, e)| {
        (body, e.parse::<i32>().expect("numeric exponent"))
    });
    let point = body.find('.').unwrap_or(body.len()) as i32 + exponent;
    let digits: String = body.chars().filter(|c| *c != '.').collect();
    let first = digits.find(|c| c != '0').expect("nonzero number");
    let digits = digits[first..].trim_end_matches('0');
    let point = point - first as i32;
    let exp = point - 1;
    let sign = if n < 0.0 { "-" } else { "" };
    if !(-6..21).contains(&exp) {
        let tail = if digits.len() > 1 {
            format!(".{}", &digits[1..])
        } else {
            String::new()
        };
        format!(
            "{sign}{}{tail}e{}{exp}",
            &digits[..1],
            if exp >= 0 { "+" } else { "" }
        )
    } else if point <= 0 {
        format!("{sign}0.{}{digits}", "0".repeat((-point) as usize))
    } else if point as usize >= digits.len() {
        format!("{sign}{digits}{}", "0".repeat(point as usize - digits.len()))
    } else {
        format!(
            "{sign}{}.{}",
            &digits[..point as usize],
            &digits[point as usize..]
        )
    }
}
/// Read `externalId` or a dotted payload path, converting primitive values as JavaScript String does.
pub fn dedupe_value(trigger: &Trigger, event: &Event) -> Option<String> {
    dedupe_value_at(
        trigger.dedupe_key.as_str(),
        event.external_id.as_str(),
        event.payload.as_ref(),
    )
}
/// [`dedupe_value`] for any dedupe key: `externalId`, or a dotted `payload.` path.
pub fn dedupe_value_at(path: &str, external_id: &str, payload: Option<&JsonObject>) -> Option<String> {
    if path == "externalId" {
        return Some(external_id.into());
    }
    let mut parts = path.strip_prefix("payload.")?.split('.').peekable();
    let mut cur = payload?.get(parts.next()?)?;
    while let Some(part) = parts.next() {
        cur = match cur {
            Value::Object(map) => map.get(part)?,
            // Array.prototype is an object with its own primitive length (zero); all other
            // inherited built-in properties resolve to objects/functions or missing values.
            Value::Array(_) if part == "__proto__" => {
                return if parts.next() == Some("length") && parts.peek().is_none() {
                    Some("0".into())
                } else {
                    None
                };
            }
            Value::Array(array) if part == "length" => {
                return if parts.peek().is_none() {
                    Some(array.len().to_string())
                } else {
                    None
                };
            }
            Value::Array(array) => {
                let i = part.parse::<u32>().ok()?;
                if i == u32::MAX || i.to_string() != part {
                    return None;
                }
                array.get(i as usize)?
            }
            _ => return None,
        };
    }
    match cur {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(js_number_string(n.as_f64()?)),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}
/// Epoch-aligned window start as a JS-compatible number: a zero window produces NaN.
/// Numeric output keeps NaN out of validated EpochMs values without turning it into an error.
pub fn batch_window_start(at: EpochMs, window: DurationMs) -> f64 {
    let at = at.get() as f64;
    at - at % (window.get() as f64)
}

pub fn event_idempotency_key(trigger: &Trigger, event: &Event) -> String {
    if trigger.batch_window_ms.get() > 0 {
        return format!(
            "evt:{}:batch:{}",
            trigger.id,
            js_number_string(batch_window_start(event.received_at, trigger.batch_window_ms))
        );
    }
    let dedupe = dedupe_value(trigger, event).unwrap_or_else(|| event.external_id.as_str().into());
    format!("evt:{}:{}", trigger.id, key_part(&dedupe))
}

#[derive(Clone, Copy)]
enum GlobToken {
    Literal(u16),
    One,
    Star,
    DoubleStar,
}
/// Archived minimal glob: `**` consumes an optional following slash and crosses directories;
/// `*` and `?` exclude slash. Matching retains JS RegExp's UTF-16 units and dot line exclusions.
pub fn glob_matches(glob: &str, path: &str) -> bool {
    let source: Vec<_> = glob.encode_utf16().collect();
    let mut tokens = vec![];
    let mut i = 0;
    while i < source.len() {
        let c = source[i];
        if c == 42 && source.get(i + 1) == Some(&42) {
            tokens.push(GlobToken::DoubleStar);
            i += 2;
            if source.get(i) == Some(&47) {
                i += 1;
            }
        } else {
            tokens.push(match c {
                42 => GlobToken::Star,
                63 => GlobToken::One,
                _ => GlobToken::Literal(c),
            });
            i += 1;
        }
    }
    let text: Vec<_> = path.encode_utf16().collect();
    let mut previous = vec![false; text.len() + 1];
    previous[0] = true;
    for token in tokens {
        let mut current = vec![false; text.len() + 1];
        if matches!(token, GlobToken::Star | GlobToken::DoubleStar) {
            current[0] = previous[0];
        }
        for j in 1..=text.len() {
            let c = text[j - 1];
            current[j] = match token {
                GlobToken::Literal(want) => previous[j - 1] && c == want,
                GlobToken::One => previous[j - 1] && c != 47,
                GlobToken::Star => previous[j] || (current[j - 1] && c != 47),
                GlobToken::DoubleStar => {
                    previous[j] || (current[j - 1] && !matches!(c, 10 | 13 | 0x2028 | 0x2029))
                }
            };
        }
        previous = current;
    }
    previous[text.len()]
}
fn exact_match(value: Option<&Value>, expected: &MatchValue) -> bool {
    match (value, expected) {
        (Some(Value::String(a)), MatchValue::String(b)) => a == b,
        (Some(Value::Number(a)), MatchValue::Number(b)) => a.as_f64() == Some(*b),
        (Some(Value::Bool(a)), MatchValue::Bool(b)) => a == b,
        _ => false,
    }
}
pub fn event_matches_trigger(trigger: &Trigger, event: &Event) -> bool {
    if !trigger.enabled {
        return false;
    }
    match &trigger.spec {
        TriggerSpec::Event {
            source,
            event_type,
            filter,
        } => {
            source == &event.source
                && event_type == &event.r#type
                && filter.as_ref().is_none_or(|f| {
                    f.iter().all(|(field, expected)| {
                        exact_match(event.payload.as_ref().and_then(|p| p.get(field)), expected)
                    })
                })
        }
        TriggerSpec::File { source, pattern } => {
            source == &event.source
                && event
                    .payload
                    .as_ref()
                    .and_then(|p| p.get("path"))
                    .and_then(Value::as_str)
                    .is_some_and(|path| glob_matches(pattern.as_str(), path))
        }
        _ => false,
    }
}
/// Occurrences in `(last, now]`; defaults to the most recent missed schedule and catches up at least one.
pub fn due_fires(
    trigger: &Trigger,
    tz: &TimeZone,
    last: EpochMs,
    now: EpochMs,
    max_catch_up: Option<usize>,
) -> Result<Vec<DueFire>, ErrorEnvelope> {
    if !trigger.enabled {
        return Ok(vec![]);
    }
    match &trigger.spec {
        TriggerSpec::Schedule { cron } => {
            let times = fire_times_between(&parse_cron(cron.as_str())?, tz, last, now)?;
            let skip = times.len().saturating_sub(max_catch_up.unwrap_or(1).max(1));
            Ok(times
                .into_iter()
                .skip(skip)
                .map(|fire_at| DueFire {
                    fire_at,
                    idempotency_key: schedule_idempotency_key(&trigger.id, fire_at),
                })
                .collect())
        }
        TriggerSpec::Deadline { at, lead_ms } => {
            let fire = at.get() - lead_ms.get();
            if fire > last.get() && fire <= now.get() {
                Ok(vec![DueFire {
                    fire_at: EpochMs::new(fire).expect("bounded by interval"),
                    idempotency_key: deadline_idempotency_key(&trigger.id, *at),
                }])
            } else {
                Ok(vec![])
            }
        }
        _ => Ok(vec![]),
    }
}
pub fn next_wake(trigger: &Trigger, tz: &TimeZone, after: EpochMs) -> Result<Option<EpochMs>, ErrorEnvelope> {
    if !trigger.enabled {
        return Ok(None);
    }
    match &trigger.spec {
        TriggerSpec::Schedule { cron } => next_fire_time(&parse_cron(cron.as_str())?, tz, after),
        TriggerSpec::Deadline { at, lead_ms } => {
            let fire = at.get() - lead_ms.get();
            Ok(if fire > after.get() {
                Some(EpochMs::new(fire).expect("positive bounded deadline"))
            } else {
                None
            })
        }
        _ => Ok(None),
    }
}
#[cfg(test)]
#[path = "trigger_tests.rs"]
mod tests;
