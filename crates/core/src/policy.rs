//! Ordered policy evaluation (§10.1–10.2, INV-02).
use openchums_protocol::*;
#[derive(Clone, Debug, Default)]
pub struct ClassifyInput {
    pub declared: Option<EffectClass>,
    pub observed: Option<EffectClass>,
}
pub fn effect_rank(e: EffectClass) -> u8 {
    match e {
        EffectClass::Read => 0,
        EffectClass::Internal => 1,
        EffectClass::Egress => 2,
        EffectClass::ExternalReversible => 3,
        EffectClass::ExternalIrreversible => 4,
    }
}
pub fn max_effect(a: EffectClass, b: EffectClass) -> EffectClass {
    if effect_rank(a) >= effect_rank(b) { a } else { b }
}
pub fn is_external_effect(e: EffectClass) -> bool {
    effect_rank(e) >= 2
}
pub fn classify_effect(i: &ClassifyInput) -> EffectClass {
    let d = i.declared.unwrap_or(EffectClass::ExternalIrreversible);
    i.observed.map_or(d, |o| max_effect(d, o))
}
#[derive(Clone, Debug)]
pub struct DenyRule {
    pub tool: String,
    pub min_effect: Option<EffectClass>,
}
pub fn deny_rule_matches(r: &DenyRule, t: &ToolName, e: EffectClass) -> bool {
    (r.tool == t.as_str() || crate::glob_matches(&r.tool.replace('.', "/"), &t.as_str().replace('.', "/")))
        && r.min_effect.is_none_or(|m| effect_rank(e) >= effect_rank(m))
}
#[derive(Clone, Debug, PartialEq)]
pub enum ScopeCheck {
    Allowed,
    Denied(String),
}
#[derive(Clone, Debug, Default)]
pub struct ScopeRequest {
    pub account: Option<AccountRef>,
    pub destination: Option<String>,
}
#[derive(Clone, Debug, Default)]
pub struct AuthorizedScope {
    pub accounts: Option<Vec<AccountRef>>,
    pub destinations: Option<Vec<String>>,
}
pub fn check_scope(r: &ScopeRequest, s: &AuthorizedScope) -> ScopeCheck {
    if let Some(a) = &r.account
        && !s.accounts.as_ref().is_some_and(|v| v.contains(a))
    {
        return ScopeCheck::Denied(format!("account {a} is not authorised for this Chum"));
    }
    if let (Some(d), Some(globs)) = (&r.destination, &s.destinations)
        && !globs.iter().any(|g| crate::glob_matches(g, d))
    {
        return ScopeCheck::Denied("destination is outside the authorised scope".into());
    }
    ScopeCheck::Allowed
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyMode {
    Hold,
    Deny,
    Allow,
    Notify,
    Ask,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertTiming {
    None,
    BeforeExecution,
    AtExecution,
}
#[derive(Clone, Debug)]
pub struct PolicyInput {
    pub runtime_paused: bool,
    pub chum_paused: bool,
    pub tool: ToolName,
    pub effect: EffectClass,
    pub deny_rules: Vec<DenyRule>,
    pub scope: ScopeCheck,
    pub skill_status: Option<SkillStatus>,
    pub tainted: bool,
    pub grant: Option<Grant>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct PolicyDecision {
    pub mode: PolicyMode,
    pub rule: u8,
    pub alert: AlertTiming,
    pub reason: String,
    pub grant_id: Option<GrantId>,
    pub taint_flag: bool,
}
pub fn evaluate_policy(i: &PolicyInput) -> PolicyDecision {
    let make = |mode, rule, alert, reason: String, grant_id| PolicyDecision {
        mode,
        rule,
        alert,
        reason,
        grant_id,
        taint_flag: i.tainted,
    };
    if i.runtime_paused || i.chum_paused {
        return make(
            PolicyMode::Hold,
            1,
            AlertTiming::None,
            if i.runtime_paused {
                "runtime paused"
            } else {
                "Chum paused"
            }
            .into(),
            None,
        );
    }
    if i.deny_rules
        .iter()
        .any(|r| deny_rule_matches(r, &i.tool, i.effect))
    {
        return make(
            PolicyMode::Deny,
            2,
            AlertTiming::None,
            "a deny rule matches".into(),
            None,
        );
    }
    if let ScopeCheck::Denied(why) = &i.scope {
        return make(PolicyMode::Deny, 3, AlertTiming::None, why.clone(), None);
    }
    if !is_external_effect(i.effect) {
        return make(
            PolicyMode::Allow,
            4,
            AlertTiming::None,
            format!("{} is allowed in scope", crate::enum_name(&i.effect)),
            None,
        );
    }
    if let Some(g) = &i.grant
        && i.skill_status == Some(SkillStatus::Verified)
        && (!i.tainted || g.allow_tainted)
    {
        return make(
            PolicyMode::Notify,
            5,
            AlertTiming::AtExecution,
            "a standing grant matches".into(),
            Some(g.id.clone()),
        );
    }
    let why = if i.grant.is_none() {
        "no grant matches".into()
    } else if i.skill_status != Some(SkillStatus::Verified) {
        format!(
            "grants do not apply to {} work",
            i.skill_status
                .map_or("unskilled".into(), |s| crate::enum_name(&s))
        )
    } else {
        "grants do not apply in a tainted session".into()
    };
    make(PolicyMode::Ask, 6, AlertTiming::BeforeExecution, why, None)
}
#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
