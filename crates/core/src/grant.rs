//! Exact standing-grant matching (§10.3).
use openchums_protocol::*;
use serde_json::Value;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrantRefusal {
    Revoked,
    Expired,
    OtherChum,
    OtherTool,
    EffectAboveCeiling,
    DestinationRequired,
    DestinationNotGranted,
    AccountMismatch,
    FilenameMismatch,
    ParamMismatch,
    DailyLimitReached,
    TaintedSession,
}
#[derive(Clone, Debug)]
pub struct GrantRequest {
    pub chum_id: ChumId,
    pub tool: ToolName,
    pub effect: EffectClass,
    pub account: Option<AccountRef>,
    pub destination: Option<String>,
    pub filename: Option<String>,
    pub params: Option<JsonObject>,
    pub tainted: bool,
    pub now: EpochMs,
    pub used_today: u64,
}
pub type GrantMatch = Result<(), GrantRefusal>;
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| {
        matches!(
            c,
            '\t' | '\n' | '\u{000b}' | '\u{000c}' | '\r' | ' ' | '\u{00a0}' | '\u{1680}' | '\u{2000}'
                ..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
        )
    })
}
fn normalize_destination(d: &str) -> String {
    let t = js_trim(d);
    if t.contains('@') {
        t.to_lowercase()
    } else {
        t.into()
    }
}
pub fn split_destinations(d: Option<&str>) -> Vec<String> {
    d.unwrap_or("")
        .split(',')
        .map(normalize_destination)
        .filter(|d| !d.is_empty())
        .collect()
}
pub fn match_grant(g: &Grant, r: &GrantRequest) -> GrantMatch {
    use GrantRefusal::*;
    if g.revoked_at.is_some_and(|t| t <= r.now) {
        return Err(Revoked);
    }
    if r.now >= g.expires_at {
        return Err(Expired);
    }
    if g.chum_id != r.chum_id {
        return Err(OtherChum);
    }
    if g.tool != r.tool {
        return Err(OtherTool);
    }
    if crate::effect_rank(r.effect) > crate::effect_rank(g.effect_ceiling) {
        return Err(EffectAboveCeiling);
    }
    let c = &g.constraints;
    let wanted = split_destinations(r.destination.as_deref());
    let granted: Vec<_> = c
        .destinations
        .iter()
        .flatten()
        .map(|d| normalize_destination(d.as_str()))
        .collect();
    if matches!(r.effect, EffectClass::Egress | EffectClass::ExternalIrreversible)
        && (granted.is_empty() || wanted.is_empty())
    {
        return Err(DestinationRequired);
    }
    if !granted.is_empty() && (wanted.is_empty() || wanted.iter().any(|d| !granted.contains(d))) {
        return Err(DestinationNotGranted);
    }
    if c.account.as_ref().is_some_and(|a| Some(a) != r.account.as_ref()) {
        return Err(AccountMismatch);
    }
    if c.filename_pattern.as_ref().is_some_and(|p| {
        r.filename
            .as_ref()
            .is_none_or(|f| !crate::glob_matches(p.as_str(), f))
    }) {
        return Err(FilenameMismatch);
    }
    for (key, expected) in c.params.iter().flatten() {
        let expected = serde_json::to_value(expected).expect("scalar");
        let actual = r.params.as_ref().and_then(|p| p.get(key));
        if !js_scalar_equal(actual, &expected) {
            return Err(ParamMismatch);
        }
    }
    if r.used_today >= g.daily_limit.get() {
        return Err(DailyLimitReached);
    }
    if r.tainted && !g.allow_tainted {
        return Err(TaintedSession);
    }
    Ok(())
}
fn js_scalar_equal(actual: Option<&Value>, expected: &Value) -> bool {
    match (actual, expected) {
        (Some(Value::Number(a)), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Some(a), b) => a == b,
        _ => false,
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct GrantSearch {
    pub grant: Option<Grant>,
    pub refusals: Vec<(GrantId, GrantRefusal)>,
}
pub fn find_matching_grant(
    grants: &[Grant],
    req: &GrantRequest,
    used_today: impl Fn(&Grant) -> u64,
) -> GrantSearch {
    let mut ordered: Vec<_> = grants.iter().collect();
    ordered.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
    let mut refusals = vec![];
    for g in ordered {
        let mut r = req.clone();
        r.used_today = used_today(g);
        match match_grant(g, &r) {
            Ok(()) => {
                return GrantSearch {
                    grant: Some(g.clone()),
                    refusals,
                };
            }
            Err(why) => refusals.push((g.id.clone(), why)),
        }
    }
    GrantSearch {
        grant: None,
        refusals,
    }
}
/// Signed SQL lower bound; midnight can precede the epoch even when `now` cannot.
pub fn local_day_start(now: EpochMs, time_zone: &str) -> Result<i64, ErrorEnvelope> {
    let tz = TimeZone::new(time_zone)
        .map_err(|_| {
            ErrorEnvelope::new(ErrorCode::InvalidArgument, "invalid local calendar day").expect("error")
        })?
        .to_jiff();
    // Fold far-future dates by complete Gregorian cycles, preserving future zone rules.
    const CYCLE_MS: i64 = 146_097 * 86_400_000;
    const YEAR_8000_MS: i64 = 190_288_396_800_000;
    if now.get() > 8_640_000_000_000_000 {
        return Err(ErrorEnvelope::new(
            ErrorCode::InvalidArgument,
            "instant is outside the Temporal range",
        )
        .expect("error"));
    }
    let shift = if now.get() >= YEAR_8000_MS + CYCLE_MS {
        ((now.get() - YEAR_8000_MS) / CYCLE_MS) * CYCLE_MS
    } else {
        0
    };
    let result = (|| {
        jiff::Timestamp::from_millisecond(now.get() - shift)?
            .to_zoned(tz)
            .start_of_day()
            .map(|z| z.timestamp().as_millisecond() + shift)
    })();
    result.map_err(|_| {
        ErrorEnvelope::new(ErrorCode::InvalidArgument, "invalid local calendar day").expect("error")
    })
}
#[cfg(test)]
#[path = "grant_tests.rs"]
mod tests;
