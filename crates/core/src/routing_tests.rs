use super::*;
use crate::domain_test_helpers::*;
use serde_json::json;
fn models() -> Vec<AvailableModel> {
    decode(
        json!([{"family":"luna","modelId":"gpt-luna-6","efforts":["low","medium","high"],"defaultEffort":"medium"},{"family":"terra","modelId":"gpt-6.1-terra","efforts":["medium","high","xhigh"],"defaultEffort":"high"},{"family":"sol","modelId":"gpt-6.2-sol","efforts":["medium","high","xhigh"],"defaultEffort":"high"}]),
    )
}
fn req() -> RouteRequest {
    RouteRequest {
        need: TaskNeed::Routine,
        need_source: None,
        validation_failures: 0,
        user_request: None,
        policy: decode(
            json!({"allowedRoles":["base","specialist_code","specialist_analysis"],"maxEscalations":2}),
        ),
        escalations_so_far: 0,
        previous_role: None,
        remaining: RouteRemaining::default(),
        models: models(),
    }
}
fn route(r: &RouteRequest) -> RouteChoice {
    let RouteDecision::Route(c) = choose_route(&RoutingConfig::default(), r) else {
        panic!("blocked")
    };
    c
}
#[test]
fn routine_stays_luna_medium() {
    let c = route(&req());
    assert_eq!(
        (
            c.role,
            c.family,
            c.model_id.as_str(),
            c.effort.as_str(),
            c.reason,
            c.escalation
        ),
        (
            ModelRole::Base,
            ModelFamily::Luna,
            "gpt-luna-6",
            "medium",
            RouteReason::Routine,
            false
        )
    );
}
#[test]
fn hard_code_terra_and_analysis_sol_record_source() {
    let mut r = req();
    r.need = TaskNeed::HardCode;
    r.need_source = Some("skill".into());
    let c = route(&r);
    assert_eq!(
        (c.role, c.family, c.reason),
        (
            ModelRole::SpecialistCode,
            ModelFamily::Terra,
            RouteReason::SkillRequirement
        )
    );
    r.need = TaskNeed::HardAnalysis;
    r.need_source = None;
    let c = route(&r);
    assert_eq!(
        (c.role, c.family, c.reason),
        (
            ModelRole::SpecialistAnalysis,
            ModelFamily::Sol,
            RouteReason::TaskRequirement
        )
    );
}
#[test]
fn first_validation_failure_raises_effort_second_escalates() {
    let mut r = req();
    r.validation_failures = 1;
    let c = route(&r);
    assert_eq!(
        (c.role, c.effort.as_str(), c.reason, c.escalation),
        (ModelRole::Base, "high", RouteReason::ValidationFailure, true)
    );
    r.validation_failures = 2;
    let c = route(&r);
    assert_eq!(
        (c.role, c.reason),
        (ModelRole::SpecialistAnalysis, RouteReason::ValidationFailure)
    );
}
#[test]
fn sc_28_base_specialist_back_to_base() {
    let a = route(&req());
    let mut r = req();
    r.need = TaskNeed::HardAnalysis;
    let b = route(&r);
    r = req();
    r.previous_role = Some(ModelRole::SpecialistAnalysis);
    let c = route(&r);
    assert_eq!(
        [a, b, c].map(|c| format!("{}:{}", crate::enum_name(&c.family), crate::enum_name(&c.reason))),
        ["luna:routine", "sol:task_requirement", "luna:return_to_base"]
    );
}
#[test]
fn escalation_cap_keeps_base() {
    let mut r = req();
    r.need = TaskNeed::HardCode;
    r.escalations_so_far = 2;
    let c = route(&r);
    assert_eq!(
        (c.role, c.effort.as_str(), c.capped),
        (ModelRole::Base, "medium", true)
    );
}
#[test]
fn policy_and_specialist_budget_raise_base() {
    let mut r = req();
    r.need = TaskNeed::HardCode;
    r.policy.allowed_roles = vec![ModelRole::Base];
    let c = route(&r);
    assert_eq!((c.role, c.effort.as_str()), (ModelRole::Base, "high"));
    r = req();
    r.need = TaskNeed::HardCode;
    r.remaining.specialist_calls = Some(0);
    let c = route(&r);
    assert_eq!((c.role, c.effort.as_str()), (ModelRole::Base, "high"));
}
#[test]
fn exhausted_token_budget_never_bypassed() {
    let mut r = req();
    r.need = TaskNeed::HardCode;
    r.remaining.tokens = Some(0);
    assert!(
        matches!(choose_route(&RoutingConfig::default(),&r),RouteDecision::Blocked(b)if b.reason==BlockedReason::BudgetExhausted)
    );
}
#[test]
fn unsupported_effort_steps_down_and_records_reason() {
    let mut r = req();
    r.need = TaskNeed::HardCode;
    r.validation_failures = 2;
    let c = route(&r);
    assert_eq!((c.role, c.effort.as_str()), (ModelRole::SpecialistCode, "xhigh"));
    r = req();
    r.validation_failures = 1;
    r.models[0].efforts = decode(json!(["low", "medium"]));
    let c = route(&r);
    assert_eq!((c.role, c.effort.as_str()), (ModelRole::Base, "medium"));
    assert!(c.detail.contains("unsupported"));
}
#[test]
fn sc_31_unavailable_model_blocks_without_substitution() {
    let mut r = req();
    r.need = TaskNeed::HardAnalysis;
    r.models.retain(|m| m.family != ModelFamily::Sol);
    assert!(
        matches!(choose_route(&RoutingConfig::default(),&r),RouteDecision::Blocked(b)if b.reason==BlockedReason::ModelUnavailable)
    );
}
#[test]
fn inv_18_astra_never_selected() {
    let mut c = RoutingConfig::default();
    c.specialist_analysis.model_id = "gpt-6.1-astra".into();
    let mut r = req();
    r.models.push(decode(
        json!({"family":"sol","modelId":"gpt-6.1-astra","efforts":["high","xhigh"],"defaultEffort":"high"}),
    ));
    assert!(
        validate_routing_config(&c, &r.models)
            .contains(&"specialist_analysis: Astra is excluded (INV-18)".into())
    );
    for need in [
        TaskNeed::Routine,
        TaskNeed::HardCode,
        TaskNeed::HardAnalysis,
        TaskNeed::AmbiguousClassification,
    ] {
        for failures in 0..4 {
            r.need = need;
            r.validation_failures = failures;
            if let RouteDecision::Route(c) = choose_route(&c, &r) {
                assert!(!c.model_id.to_lowercase().contains("astra"));
            }
        }
    }
}
#[test]
fn inv_18_default_roles_are_luna_terra_and_gpt_6_2_sol() {
    let c = RoutingConfig::default();
    let ids: Vec<&str> = [&c.base, &c.specialist_code, &c.specialist_analysis]
        .iter()
        .map(|r| r.model_id.as_str())
        .collect();
    assert_eq!(ids, ["gpt-luna-6", "gpt-6.1-terra", "gpt-6.2-sol"]);
    assert_eq!(c.specialist_analysis.family, ModelFamily::Sol);
}
#[test]
fn default_config_validated_against_account() {
    assert!(validate_routing_config(&RoutingConfig::default(), &models()).is_empty());
    assert_eq!(
        validate_routing_config(&RoutingConfig::default(), &models()[..1]).len(),
        2
    );
}
#[test]
fn explicit_user_request_and_unknown_effort() {
    let mut r = req();
    r.user_request = Some(RouteUserRequest {
        role: Some(ModelRole::SpecialistCode),
        more_effort: true,
    });
    let c = route(&r);
    assert_eq!(
        (c.role, c.reason, c.effort.as_str()),
        (ModelRole::SpecialistCode, RouteReason::UserRequest, "xhigh")
    );
    let mut c = RoutingConfig::default();
    c.base.default_effort = Effort::new("future_effort").unwrap();
    r = req();
    assert!(
        matches!(choose_route(&c,&r),RouteDecision::Blocked(b)if b.reason==BlockedReason::ModelUnavailable)
    );
}
