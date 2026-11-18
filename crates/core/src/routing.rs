//! Rules-based subscription model routing (§7.5, INV-15, INV-18).
use openchums_protocol::*;
/// Every effort the runtime requests (ADR-0037): routine work at `medium`, escalation at most `high`,
/// for every model role. A catalog that advertises more does not widen this.
pub const ROUTINE_EFFORT: &str = "medium";
pub const EFFORT_CEILING: &str = "high";
pub fn effort_within_policy(e: &Effort) -> bool {
    [ROUTINE_EFFORT, EFFORT_CEILING].contains(&e.as_str())
}
#[derive(Clone, Debug)]
pub struct RoleConfig {
    pub family: ModelFamily,
    pub model_id: String,
    pub default_effort: Effort,
    pub raised_effort: Effort,
}
#[derive(Clone, Debug)]
pub struct RoutingConfig {
    pub base: RoleConfig,
    pub specialist_code: RoleConfig,
    pub specialist_analysis: RoleConfig,
}
impl Default for RoutingConfig {
    fn default() -> Self {
        let role = |family, id: &str, default: &str, raised: &str| RoleConfig {
            family,
            model_id: id.into(),
            default_effort: Effort::new(default).expect("effort"),
            raised_effort: Effort::new(raised).expect("effort"),
        };
        Self {
            base: role(ModelFamily::Luna, "gpt-luna-6", ROUTINE_EFFORT, EFFORT_CEILING),
            specialist_code: role(
                ModelFamily::Terra,
                "gpt-6.1-terra",
                ROUTINE_EFFORT,
                EFFORT_CEILING,
            ),
            specialist_analysis: role(ModelFamily::Sol, "gpt-6.2-sol", ROUTINE_EFFORT, EFFORT_CEILING),
        }
    }
}
impl RoutingConfig {
    pub fn role(&self, r: ModelRole) -> &RoleConfig {
        match r {
            ModelRole::Base => &self.base,
            ModelRole::SpecialistCode => &self.specialist_code,
            ModelRole::SpecialistAnalysis => &self.specialist_analysis,
        }
    }
}
fn is_astra(s: &str) -> bool {
    s.to_ascii_lowercase().contains("astra")
}
pub fn validate_routing_config(c: &RoutingConfig, models: &[AvailableModel]) -> Vec<String> {
    let mut p = vec![];
    for r in [
        ModelRole::Base,
        ModelRole::SpecialistCode,
        ModelRole::SpecialistAnalysis,
    ] {
        let name = crate::enum_name(&r);
        let c = c.role(r);
        if c.default_effort.as_str() != ROUTINE_EFFORT || !effort_within_policy(&c.raised_effort) {
            p.push(format!(
                "{name}: efforts must be \"{ROUTINE_EFFORT}\" by default and at most \"{EFFORT_CEILING}\" (ADR-0037)"
            ));
        }
        if is_astra(&c.model_id) {
            p.push(format!("{name}: Astra is excluded (INV-18)"));
            continue;
        }
        match models.iter().find(|m| m.model_id.as_str() == c.model_id) {
            None => p.push(format!("{name}: {} is not available to this account", c.model_id)),
            Some(m) if m.family != c.family => p.push(format!(
                "{name}: {} belongs to {}, configured as {}",
                c.model_id,
                crate::enum_name(&m.family),
                crate::enum_name(&c.family)
            )),
            Some(m) => {
                // An unsupported raised effort is not a problem: escalation then stays at the default.
                if !m.efforts.contains(&c.default_effort) {
                    p.push(format!(
                        "{name}: {} does not support effort \"{}\"",
                        c.model_id, c.default_effort
                    ));
                }
            }
        }
    }
    p
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskNeed {
    Routine,
    HardCode,
    HardAnalysis,
    AmbiguousClassification,
}
#[derive(Clone, Debug, Default)]
pub struct RouteUserRequest {
    pub role: Option<ModelRole>,
    pub more_effort: bool,
}
#[derive(Clone, Debug, Default)]
pub struct RouteRemaining {
    pub tokens: Option<i64>,
    pub specialist_calls: Option<i64>,
}
#[derive(Clone, Debug)]
pub struct RouteRequest {
    pub need: TaskNeed,
    pub need_source: Option<String>,
    pub validation_failures: u64,
    pub user_request: Option<RouteUserRequest>,
    pub policy: RoutePolicy,
    pub escalations_so_far: u64,
    pub previous_role: Option<ModelRole>,
    pub remaining: RouteRemaining,
    pub models: Vec<AvailableModel>,
    /// An exact effort a skill, task or the user requires. It must be within policy and supported by
    /// the chosen model, or the work blocks before inference (ADR-0037).
    pub required_effort: Option<Effort>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct RouteChoice {
    pub role: ModelRole,
    pub family: ModelFamily,
    pub model_id: String,
    pub effort: Effort,
    pub reason: RouteReason,
    pub detail: String,
    pub escalation: bool,
    pub capped: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub enum RouteDecision {
    Route(RouteChoice),
    Blocked(BlockedInfo),
}
fn supports(models: &[AvailableModel], model_id: &str, effort: &Effort) -> bool {
    models
        .iter()
        .any(|m| m.model_id.as_str() == model_id && m.efforts.contains(effort))
}
pub fn choose_route(config: &RoutingConfig, req: &RouteRequest) -> RouteDecision {
    use ModelRole::*;
    use RouteReason::*;
    let blocked = |reason, message| {
        RouteDecision::Blocked(BlockedInfo {
            reason,
            message: NonEmpty::new(message).expect("message"),
            retry_at: None,
        })
    };
    if req.remaining.tokens.is_some_and(|n| n <= 0) {
        return blocked(
            BlockedReason::BudgetExhausted,
            "This task has no token budget left for another model call.".into(),
        );
    }
    let mut role = Base;
    let mut raise = false;
    let mut reason = if req.previous_role.is_some_and(|r| r != Base) {
        ReturnToBase
    } else {
        Routine
    };
    let mut detail = if reason == ReturnToBase {
        "routine work returns to the base model"
    } else {
        "routine work stays on the base model"
    }
    .to_owned();
    if req.need == TaskNeed::AmbiguousClassification {
        reason = AmbiguousClassification;
        detail = "rules could not classify the request; one bounded base-model call".into();
    } else if matches!(req.need, TaskNeed::HardCode | TaskNeed::HardAnalysis) {
        role = if req.need == TaskNeed::HardCode {
            SpecialistCode
        } else {
            SpecialistAnalysis
        };
        reason = if req.need_source.as_deref() == Some("skill") {
            SkillRequirement
        } else {
            TaskRequirement
        };
        detail = format!(
            "the {} declares {} work",
            req.need_source.as_deref().unwrap_or("task"),
            if req.need == TaskNeed::HardCode {
                "difficult code/tool"
            } else {
                "difficult analysis"
            }
        );
    }
    if req.validation_failures == 1 && role == Base {
        raise = true;
        reason = ValidationFailure;
        detail = "an output check failed once; raising base effort".into();
    } else if req.validation_failures >= 2 {
        if role == Base {
            role = if req.need == TaskNeed::HardCode {
                SpecialistCode
            } else {
                SpecialistAnalysis
            };
        } else {
            raise = true;
        }
        reason = ValidationFailure;
        detail = format!(
            "output checks failed {} times; escalating",
            req.validation_failures
        );
    }
    if let Some(u) = &req.user_request {
        if let Some(r) = u.role {
            role = r;
        }
        if u.more_effort {
            raise = true;
        }
        reason = UserRequest;
        detail = "the user asked for a stronger model or more effort".into();
    }
    let mut capped = false;
    if (role != Base || raise) && req.escalations_so_far >= req.policy.max_escalations.get() {
        role = Base;
        raise = false;
        capped = true;
        detail = format!(
            "{detail}; escalation cap ({}) reached, staying on base",
            req.policy.max_escalations.get()
        );
    }
    if role != Base && !req.policy.allowed_roles.contains(&role) {
        detail = format!(
            "{detail}; {} is not allowed for this task, raising base effort instead",
            crate::enum_name(&role)
        );
        role = Base;
        raise = true;
    }
    if role != Base && req.remaining.specialist_calls.is_some_and(|n| n <= 0) {
        detail = format!("{detail}; no specialist calls left in the budget, raising base effort instead");
        role = Base;
        raise = true;
    }
    let c = config.role(role);
    if is_astra(&c.model_id) {
        return blocked(
            BlockedReason::ModelUnavailable,
            "The configuration names Astra, which OpenChums never uses.".into(),
        );
    }
    if !req
        .models
        .iter()
        .any(|m| m.model_id.as_str() == c.model_id && m.family == c.family)
    {
        return blocked(
            BlockedReason::ModelUnavailable,
            format!(
                "The configured {} model {} is not available to this ChatGPT account.",
                crate::enum_name(&role),
                c.model_id
            ),
        );
    }
    let unavailable = |message: String| blocked(BlockedReason::ModelUnavailable, message);
    let effort = if let Some(required) = &req.required_effort {
        if !effort_within_policy(required) {
            return unavailable(format!(
                "This work requires effort \"{required}\", outside the \"{ROUTINE_EFFORT}\" to \"{EFFORT_CEILING}\" policy."
            ));
        }
        if !supports(&req.models, &c.model_id, required) {
            return unavailable(format!(
                "This work requires effort \"{required}\", which {} does not support for this account.",
                c.model_id
            ));
        }
        detail = format!("{detail}; effort \"{required}\" is required");
        required.clone()
    } else {
        let default = &c.default_effort;
        let wanted = if raise { &c.raised_effort } else { default };
        if !effort_within_policy(wanted) || default.as_str() != ROUTINE_EFFORT {
            return unavailable(format!(
                "The configured {} efforts are outside the \"{ROUTINE_EFFORT}\" to \"{EFFORT_CEILING}\" policy.",
                crate::enum_name(&role)
            ));
        }
        if supports(&req.models, &c.model_id, wanted) {
            wanted.clone()
        } else if raise && supports(&req.models, &c.model_id, default) {
            // An automatic escalation stays on the chosen model at the routine effort.
            detail = format!(
                "{detail}; \"{wanted}\" unsupported on {}, using \"{default}\"",
                c.model_id
            );
            default.clone()
        } else {
            return unavailable(format!(
                "{} does not support the \"{default}\" effort routine work requires.",
                c.model_id
            ));
        }
    };
    RouteDecision::Route(RouteChoice {
        role,
        family: c.family,
        model_id: c.model_id.clone(),
        effort,
        reason,
        detail,
        escalation: role != Base || raise,
        capped,
    })
}
#[cfg(test)]
#[path = "routing_tests.rs"]
mod tests;
