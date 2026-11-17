//! Rules-based subscription model routing (§7.5, INV-15, INV-18).
use openchums_protocol::*;
pub const EFFORT_LADDER: &[&str] = &[
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];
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
            base: role(ModelFamily::Luna, "gpt-luna-6", "medium", "high"),
            specialist_code: role(ModelFamily::Terra, "gpt-6.1-terra", "high", "xhigh"),
            specialist_analysis: role(ModelFamily::Sol, "gpt-6.1-sol", "high", "xhigh"),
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
                for e in [&c.default_effort, &c.raised_effort] {
                    if !m.efforts.contains(e) {
                        p.push(format!("{name}: {} does not support effort \"{e}\"", c.model_id));
                    }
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
fn supported_effort(models: &[AvailableModel], model_id: &str, wanted: &Effort) -> Option<Effort> {
    let m = models.iter().find(|m| m.model_id.as_str() == model_id)?;
    if m.efforts.contains(wanted) {
        return Some(wanted.clone());
    }
    let rank = EFFORT_LADDER.iter().position(|s| *s == wanted.as_str())?;
    EFFORT_LADDER[..rank]
        .iter()
        .rev()
        .find_map(|e| m.efforts.iter().find(|x| x.as_str() == *e).cloned())
}
pub fn choose_route(config: &RoutingConfig, req: &RouteRequest) -> RouteDecision {
    use ModelRole::*;
    use RouteReason::*;
    let blocked = |reason, message| {
        RouteDecision::Blocked(BlockedInfo {
            reason,
            message: NonEmpty::new(message).expect("message"),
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
    let wanted = if raise {
        &c.raised_effort
    } else {
        &c.default_effort
    };
    let Some(effort) = supported_effort(&req.models, &c.model_id, wanted) else {
        return blocked(
            BlockedReason::ModelUnavailable,
            format!("{} supports no effort at or below \"{wanted}\".", c.model_id),
        );
    };
    if effort != *wanted {
        detail = format!("{detail}; \"{wanted}\" unsupported, using \"{effort}\"");
    }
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
