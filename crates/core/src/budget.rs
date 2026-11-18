//! Non-overlapping provider counters and local budget limits (§15.2, E4).
use openchums_protocol::*;
use std::collections::BTreeSet;
#[derive(Clone, Debug, Default)]
pub struct ProviderUsage {
    pub input_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct NormalizedUsage {
    pub input_tokens: Metric,
    pub output_tokens: Metric,
    pub cache_read_tokens: Metric,
    pub cache_write_tokens: Metric,
    pub reasoning_tokens: Metric,
}
fn provider(v: Option<u64>) -> Metric {
    v.map_or(Metric::Unavailable {}, |v| Metric::Provider {
        value: NonNegInt::new(v).expect("validated provider counter"),
    })
}
pub fn normalize_provider_usage(u: &ProviderUsage) -> NormalizedUsage {
    NormalizedUsage {
        input_tokens: provider(
            u.input_tokens
                .map(|i| i.saturating_sub(u.cached_input_tokens.unwrap_or(0))),
        ),
        output_tokens: provider(u.output_tokens),
        cache_read_tokens: provider(u.cached_input_tokens),
        cache_write_tokens: provider(u.cache_write_tokens),
        reasoning_tokens: provider(u.reasoning_tokens),
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsageTotals {
    pub tokens: u64,
    pub reasoning_tokens: u64,
    pub cache_read_tokens: u64,
    pub turns: usize,
    pub unmeasured: Vec<String>,
    pub estimated: bool,
}
fn value(m: &Metric) -> Option<u64> {
    match m {
        Metric::Provider { value } | Metric::Estimated { value } => Some(value.get()),
        Metric::Unavailable {} => None,
    }
}
pub fn sum_usage(records: &[UsageRecord]) -> UsageTotals {
    let mut t = UsageTotals {
        turns: records.len(),
        ..Default::default()
    };
    let mut missing = BTreeSet::new();
    for r in records {
        for (name, m) in [
            ("inputTokens", &r.input_tokens),
            ("cacheReadTokens", &r.cache_read_tokens),
            ("cacheWriteTokens", &r.cache_write_tokens),
            ("outputTokens", &r.output_tokens),
        ] {
            if let Some(v) = value(m) {
                t.tokens += v;
            } else {
                missing.insert(name.into());
            }
            if matches!(m, Metric::Estimated { .. }) {
                t.estimated = true;
            }
        }
        t.reasoning_tokens += value(&r.reasoning_tokens).unwrap_or(0);
        t.cache_read_tokens += value(&r.cache_read_tokens).unwrap_or(0);
    }
    t.unmeasured = missing.into_iter().collect();
    t
}
#[derive(Clone, Debug, Default)]
pub struct UsageFilter {
    pub task_id: Option<String>,
    pub chum_id: Option<String>,
    pub category: Option<UsageCategory>,
    pub since: Option<EpochMs>,
}
pub fn filter_usage(records: &[UsageRecord], f: &UsageFilter) -> Vec<UsageRecord> {
    records
        .iter()
        .filter(|r| {
            f.task_id
                .as_ref()
                .is_none_or(|id| r.task_id.as_ref().is_some_and(|t| t.as_str() == id))
                && f.chum_id.as_ref().is_none_or(|id| r.chum_id.as_str() == id)
                && f.category.is_none_or(|c| c == r.category)
                && f.since.is_none_or(|t| r.recorded_at >= t)
        })
        .cloned()
        .collect()
}
#[derive(Clone, Debug, Default)]
pub struct BudgetUse {
    pub tokens: u64,
    pub turns: u64,
    pub specialist_calls: u64,
    pub retries: u64,
    pub elapsed_ms: u64,
}
pub fn check_task_budget(b: &TaskBudget, u: &BudgetUse) -> Option<BlockedInfo> {
    for (what, used, limit) in [
        ("token", u.tokens, b.tokens.map(|v| v.get())),
        ("turn", u.turns, b.turns.map(|v| v.get())),
        (
            "specialist-call",
            u.specialist_calls,
            b.specialist_calls.map(|v| v.get()),
        ),
        ("retry", u.retries, b.retries.map(|v| v.get())),
        ("time", u.elapsed_ms, b.wall_clock_ms.map(|v| v.get() as u64)),
    ] {
        if let Some(limit) = limit
            && used >= limit
        {
            return Some(BlockedInfo{reason:BlockedReason::BudgetExhausted,message:NonEmpty::new(format!("This task used its {what} budget ({used} of {limit}). Raise the budget or narrow the task to continue.")).expect("message"),retry_at:None});
        }
    }
    None
}
#[derive(Clone, Debug)]
pub enum InferenceFailure {
    AuthRequired { detail: Option<String> },
    ModelNotEntitled { model: String },
    EffortUnsupported { model: String, effort: String },
    UsageLimit { resets_at: Option<EpochMs> },
    RateLimited { retry_after_ms: Option<u64> },
}
#[derive(Clone, Debug, PartialEq)]
pub struct InferenceBlock {
    pub blocked: BlockedInfo,
    pub retry_at: Option<EpochMs>,
    pub retry_after_ms: Option<u64>,
}
pub fn block_for_inference_failure(f: &InferenceFailure) -> InferenceBlock {
    let(reason,message,retry_at,retry_after_ms)=match f{
InferenceFailure::AuthRequired{..}=>(BlockedReason::AuthRequired,"The ChatGPT sign-in for OpenChums has expired or was revoked. Sign in again from a client to continue.".into(),None,None),
InferenceFailure::ModelNotEntitled{model}=>(BlockedReason::ModelUnavailable,format!("The configured model {model} is not available to this ChatGPT account. Choose a supported model in the configuration."),None,None),
InferenceFailure::EffortUnsupported{model,effort}=>(BlockedReason::ModelUnavailable,format!("{model} does not support reasoning effort \"{effort}\" on this account."),None,None),
InferenceFailure::UsageLimit{resets_at}=>(BlockedReason::SubscriptionLimited,if resets_at.is_some(){"The ChatGPT subscription usage limit was reached. Work resumes when the limit resets."}else{"The ChatGPT subscription usage limit was reached. Work resumes when the provider allows it."}.into(),*resets_at,None),
InferenceFailure::RateLimited{retry_after_ms}=>(BlockedReason::SubscriptionLimited,"The provider asked OpenChums to slow down; it will retry when allowed.".into(),None,*retry_after_ms)};
    InferenceBlock {
        blocked: BlockedInfo {
            reason,
            message: NonEmpty::new(message).expect("message"),
            retry_at,
        },
        retry_at,
        retry_after_ms,
    }
}
#[cfg(test)]
#[path = "budget_tests.rs"]
mod tests;
