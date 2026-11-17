use super::*;
use crate::domain_test_helpers::*;
use serde_json::json;
fn usage() -> UsageRecord {
    let n = normalize_provider_usage(&ProviderUsage {
        input_tokens: Some(1000),
        cached_input_tokens: Some(800),
        output_tokens: Some(300),
        reasoning_tokens: Some(200),
        ..Default::default()
    });
    decode(
        json!({"turnId":"turn_000001","sessionId":"ses_000001","chumId":"chum_000001","taskId":"task_000001","category":"execution","family":"luna","modelId":"gpt-luna-6","effort":"medium","inputTokens":n.input_tokens,"outputTokens":n.output_tokens,"cacheReadTokens":n.cache_read_tokens,"cacheWriteTokens":n.cache_write_tokens,"reasoningTokens":n.reasoning_tokens,"recordedAt":0}),
    )
}
#[test]
fn overlapping_provider_counters_not_double_counted() {
    let r = usage();
    assert_eq!(
        r.input_tokens,
        Metric::Provider {
            value: NonNegInt::new(200).unwrap()
        }
    );
    assert_eq!(
        r.cache_read_tokens,
        Metric::Provider {
            value: NonNegInt::new(800).unwrap()
        }
    );
    let t = sum_usage(&[r]);
    assert_eq!(t.tokens, 1300);
    assert_eq!(t.reasoning_tokens, 200);
    assert_eq!(t.unmeasured, vec!["cacheWriteTokens"]);
}
#[test]
fn missing_counters_stay_unavailable() {
    let n = normalize_provider_usage(&ProviderUsage {
        output_tokens: Some(10),
        ..Default::default()
    });
    assert_eq!(n.input_tokens, Metric::Unavailable {});
    let mut r = usage();
    r.input_tokens = n.input_tokens;
    r.cache_read_tokens = n.cache_read_tokens;
    r.cache_write_tokens = n.cache_write_tokens;
    r.output_tokens = n.output_tokens;
    r.reasoning_tokens = n.reasoning_tokens;
    assert_eq!(
        sum_usage(&[r]).unmeasured,
        vec!["cacheReadTokens", "cacheWriteTokens", "inputTokens"]
    );
}
#[test]
fn all_model_roles_and_categories_share_task_budget() {
    let mut records = vec![usage(); 5];
    records[1].family = ModelFamily::Terra;
    records[1].model_id = NonEmpty::new("gpt-6.1-terra").unwrap();
    records[1].effort = Effort::new("high").unwrap();
    records[2].family = ModelFamily::Sol;
    records[2].model_id = NonEmpty::new("gpt-6.1-sol").unwrap();
    records[3].category = UsageCategory::Routing;
    records[4].category = UsageCategory::Maintenance;
    records[4].task_id = None;
    let t = sum_usage(&filter_usage(
        &records,
        &UsageFilter {
            task_id: Some("task_000001".into()),
            ..Default::default()
        },
    ));
    assert_eq!(t.tokens, 5200);
    assert_eq!(
        sum_usage(&filter_usage(
            &records,
            &UsageFilter {
                category: Some(UsageCategory::Maintenance),
                ..Default::default()
            }
        ))
        .tokens,
        1300
    );
    let used = BudgetUse {
        tokens: t.tokens,
        turns: 4,
        specialist_calls: 2,
        retries: 0,
        elapsed_ms: 0,
    };
    assert_eq!(
        check_task_budget(&decode(json!({"tokens":5000,"specialistCalls":2})), &used)
            .unwrap()
            .reason,
        BlockedReason::BudgetExhausted
    );
    assert!(check_task_budget(&decode(json!({"tokens":10000})), &used).is_none());
}
#[test]
fn sc_31_inference_blockers_are_distinct_and_never_switch_billing() {
    let auth = InferenceFailure::AuthRequired { detail: None };
    assert_eq!(
        block_for_inference_failure(&auth).blocked.reason,
        BlockedReason::AuthRequired
    );
    assert_eq!(
        block_for_inference_failure(&InferenceFailure::ModelNotEntitled {
            model: "gpt-6.1-sol".into()
        })
        .blocked
        .reason,
        BlockedReason::ModelUnavailable
    );
    assert_eq!(
        block_for_inference_failure(&InferenceFailure::EffortUnsupported {
            model: "gpt-luna-6".into(),
            effort: "ultra".into()
        })
        .blocked
        .reason,
        BlockedReason::ModelUnavailable
    );
    let limited = block_for_inference_failure(&InferenceFailure::UsageLimit {
        resets_at: Some(at(3600000)),
    });
    assert_eq!(limited.blocked.reason, BlockedReason::SubscriptionLimited);
    assert_eq!(limited.retry_at, Some(at(3600000)));
    for f in [
        auth,
        InferenceFailure::UsageLimit { resets_at: None },
        InferenceFailure::RateLimited {
            retry_after_ms: Some(1000),
        },
    ] {
        let b = block_for_inference_failure(&f);
        let m = b.blocked.message.as_str().to_lowercase();
        for forbidden in ["api key", "billing", "another provider"] {
            assert!(!m.contains(forbidden));
        }
    }
}
#[test]
fn all_budget_limits_and_estimated_usage() {
    let u = BudgetUse {
        tokens: 100,
        turns: 3,
        specialist_calls: 2,
        retries: 1,
        elapsed_ms: 500,
    };
    for b in [
        json!({"tokens":100}),
        json!({"turns":3}),
        json!({"specialistCalls":2}),
        json!({"retries":1}),
        json!({"wallClockMs":500}),
    ] {
        assert_eq!(
            check_task_budget(&decode(b), &u).unwrap().reason,
            BlockedReason::BudgetExhausted
        );
    }
    let mut r = usage();
    r.input_tokens = Metric::Estimated {
        value: NonNegInt::new(50).unwrap(),
    };
    assert!(sum_usage(&[r]).estimated);
}
