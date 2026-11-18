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
        json!({"turnId":"turn_000001","sessionId":"ses_000001","chumId":"chum_000001","taskId":"task_000001","category":"execution","family":"luna","modelId":"gpt-6-luna","effort":"medium","inputTokens":n.input_tokens,"outputTokens":n.output_tokens,"cacheReadTokens":n.cache_read_tokens,"cacheWriteTokens":n.cache_write_tokens,"reasoningTokens":n.reasoning_tokens,"recordedAt":0}),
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
            model: "gpt-6-luna".into(),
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
fn record(model: (&str, ModelFamily), effort: &str, u: ProviderUsage, served: Option<&str>) -> UsageRecord {
    let n = normalize_provider_usage(&u);
    let mut r = usage();
    r.family = model.1;
    r.model_id = NonEmpty::new(model.0).unwrap();
    r.effort = Effort::new(effort).unwrap();
    r.served_model_id = served.map(|m| NonEmpty::new(m).unwrap());
    r.input_tokens = n.input_tokens;
    r.output_tokens = n.output_tokens;
    r.cache_read_tokens = n.cache_read_tokens;
    r.cache_write_tokens = n.cache_write_tokens;
    r.reasoning_tokens = n.reasoning_tokens;
    r
}
#[test]
fn cache_writes_and_reads_are_parts_of_input_and_reasoning_of_output() {
    // The provider's own example: 100 input of which 40 read from and 60 written to the cache, 10 output
    // of which 5 reasoning, 110 in all.
    let r = record(
        ("gpt-6-luna", ModelFamily::Luna),
        "medium",
        ProviderUsage {
            input_tokens: Some(100),
            cached_input_tokens: Some(40),
            cache_write_tokens: Some(60),
            output_tokens: Some(10),
            reasoning_tokens: Some(5),
        },
        None,
    );
    assert_eq!(
        r.input_tokens,
        Metric::Provider {
            value: NonNegInt::new(0).unwrap()
        }
    );
    let t = sum_usage(std::slice::from_ref(&r));
    assert_eq!(t.tokens, 110);
    assert_eq!(t.reasoning_tokens, 5);
    assert!(t.unmeasured.is_empty());
    assert_eq!(usage_groups(&[r])[0].tokens, 110);
}
#[test]
fn s_092_cold_warm_routine_and_specialist_usage_compare_without_double_counting() {
    let luna = ("gpt-6-luna", ModelFamily::Luna);
    let terra = ("gpt-6.1-terra", ModelFamily::Terra);
    let turn = |input, cached, reasoning| ProviderUsage {
        input_tokens: Some(input),
        cached_input_tokens: Some(cached),
        cache_write_tokens: None,
        output_tokens: Some(50),
        reasoning_tokens: reasoning,
    };
    let cold = record(
        luna,
        "medium",
        turn(2000, 0, Some(10)),
        Some("gpt-6-luna-2026-11"),
    );
    let warm = record(
        luna,
        "medium",
        turn(2000, 1536, Some(10)),
        Some("gpt-6-luna-2026-11"),
    );
    let specialist = record(terra, "high", turn(3000, 0, None), None);
    let mut specialist_warm = specialist.clone();
    specialist_warm.turn_id = TurnId::new("turn_000009").unwrap();
    let mut specialist = specialist;
    specialist.cache_boundary = Some(CacheBoundary::ModelChange);
    // Each run alone: the same work costs the same total; only the cached share differs.
    let (c, w) = (
        sum_usage(std::slice::from_ref(&cold)),
        sum_usage(std::slice::from_ref(&warm)),
    );
    assert_eq!((c.tokens, w.tokens), (2050, 2050));
    assert_eq!((c.cache_read_tokens, w.cache_read_tokens), (0, 1536));
    let mut specialist_warmer = specialist_warm.clone();
    specialist_warmer.turn_id = TurnId::new("turn_000010").unwrap();
    let groups = usage_groups(&[cold, warm, specialist, specialist_warm, specialist_warmer]);
    assert_eq!(groups.len(), 2);
    let (base, spec) = (&groups[0], &groups[1]);
    assert_eq!(
        (base.model_id.as_str(), base.effort.as_str(), base.turns),
        ("gpt-6-luna", "medium", 2)
    );
    assert_eq!(base.uncached_input.value, 2000 + 464);
    assert_eq!(base.cache_read.value, 1536);
    assert_eq!(base.tokens, 4100);
    assert_eq!(
        base.reasoning,
        MetricTotal {
            value: 20,
            provider: 2,
            estimated: 0,
            unavailable: 0
        }
    );
    assert_eq!(
        base.cache_write.unavailable, 2,
        "an unreported counter is counted as unreported"
    );
    assert_eq!(
        base.served_models.iter().collect::<Vec<_>>(),
        ["gpt-6-luna-2026-11"]
    );
    assert_eq!(
        (spec.family, spec.tokens, spec.turns),
        (ModelFamily::Terra, 9150, 3)
    );
    assert_eq!(spec.cold_turns, 1);
    assert_eq!(spec.reasoning.unavailable, 3);
    // The groups add up to the totals: nothing is counted twice or dropped.
    let all = sum_usage(&[
        record(luna, "medium", turn(2000, 0, Some(10)), None),
        record(luna, "medium", turn(2000, 1536, Some(10)), None),
        record(terra, "high", turn(3000, 0, None), None),
        record(terra, "high", turn(3000, 0, None), None),
        record(terra, "high", turn(3000, 0, None), None),
    ]);
    assert_eq!(all.tokens, base.tokens + spec.tokens);
}
#[test]
fn an_estimated_reasoning_count_marks_the_totals_estimated() {
    let mut r = usage();
    r.reasoning_tokens = Metric::Estimated {
        value: NonNegInt::new(9).unwrap(),
    };
    assert!(sum_usage(&[r]).estimated);
}
#[test]
fn the_newest_quota_snapshot_is_reported() {
    let mut old = usage();
    old.recorded_at = EpochMs::new(5).unwrap();
    old.quota_snapshot = Some(decode(json!({"limits": [{"primary": {"usedPercent": 10}}]})));
    let mut new = usage();
    new.recorded_at = EpochMs::new(9).unwrap();
    new.quota_snapshot = Some(decode(json!({"limits": [{"primary": {"usedPercent": 12}}]})));
    let none = usage();
    let (at, q) = latest_quota(&[new.clone(), none, old]).unwrap();
    assert_eq!(at.get(), 9);
    assert_eq!(q["limits"][0]["primary"]["usedPercent"], 12);
    assert_eq!(latest_quota(&[usage()]), None);
}
