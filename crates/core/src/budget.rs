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
/// Splits the provider's counters into parts that do not overlap (§15.2, ADR-0049): cache reads and cache
/// writes are parts of the input the provider reports, and reasoning is part of the output, so the stored
/// input is the uncached remainder and reasoning is never added to a total.
pub fn normalize_provider_usage(u: &ProviderUsage) -> NormalizedUsage {
    NormalizedUsage {
        input_tokens: provider(u.input_tokens.map(|i| {
            i.saturating_sub(u.cached_input_tokens.unwrap_or(0))
                .saturating_sub(u.cache_write_tokens.unwrap_or(0))
        })),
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
        if matches!(r.reasoning_tokens, Metric::Estimated { .. }) {
            t.estimated = true;
        }
        t.cache_read_tokens += value(&r.cache_read_tokens).unwrap_or(0);
    }
    t.unmeasured = missing.into_iter().collect();
    t
}
/// One counter summed over turns, with how many turns reported it, estimated it or did not report it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetricTotal {
    pub value: u64,
    pub provider: u64,
    pub estimated: u64,
    pub unavailable: u64,
}
impl MetricTotal {
    fn add(&mut self, m: &Metric) {
        match m {
            Metric::Provider { value } => {
                self.value += value.get();
                self.provider += 1;
            }
            Metric::Estimated { value } => {
                self.value += value.get();
                self.estimated += 1;
            }
            Metric::Unavailable {} => self.unavailable += 1,
        }
    }
}
/// Usage of one category on one model at one effort (§15.2): the counters apart, the total without
/// double counting (uncached input + cache reads + cache writes + output; reasoning is inside output),
/// and the models the provider said it served.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageGroup {
    pub category: UsageCategory,
    pub family: ModelFamily,
    pub model_id: String,
    pub effort: String,
    pub served_models: BTreeSet<String>,
    pub turns: u64,
    /// Turns that started their continuation cold (a recorded cache boundary, ADR-0051); the others
    /// appended to a warm continuation, so cold and warm results can be told apart (§15.2).
    pub cold_turns: u64,
    pub tokens: u64,
    pub uncached_input: MetricTotal,
    pub cache_read: MetricTotal,
    pub cache_write: MetricTotal,
    pub output: MetricTotal,
    pub reasoning: MetricTotal,
}
/// Usage by category, model and effort, in a stable order.
pub fn usage_groups(records: &[UsageRecord]) -> Vec<UsageGroup> {
    let mut groups: std::collections::BTreeMap<(String, String, String, String), UsageGroup> =
        Default::default();
    for r in records {
        let key = (
            crate::enum_name(&r.category),
            crate::enum_name(&r.family),
            r.model_id.to_string(),
            r.effort.to_string(),
        );
        let g = groups.entry(key).or_insert_with(|| UsageGroup {
            category: r.category,
            family: r.family,
            model_id: r.model_id.to_string(),
            effort: r.effort.to_string(),
            served_models: BTreeSet::new(),
            turns: 0,
            cold_turns: 0,
            tokens: 0,
            uncached_input: MetricTotal::default(),
            cache_read: MetricTotal::default(),
            cache_write: MetricTotal::default(),
            output: MetricTotal::default(),
            reasoning: MetricTotal::default(),
        });
        g.turns += 1;
        if r.cache_boundary.is_some() {
            g.cold_turns += 1;
        }
        if let Some(m) = &r.served_model_id {
            g.served_models.insert(m.to_string());
        }
        g.uncached_input.add(&r.input_tokens);
        g.cache_read.add(&r.cache_read_tokens);
        g.cache_write.add(&r.cache_write_tokens);
        g.output.add(&r.output_tokens);
        g.reasoning.add(&r.reasoning_tokens);
        g.tokens = g.uncached_input.value + g.cache_read.value + g.cache_write.value + g.output.value;
    }
    groups.into_values().collect()
}
/// The newest quota snapshot among the records, with when it was reported.
pub fn latest_quota(records: &[UsageRecord]) -> Option<(EpochMs, JsonObject)> {
    records
        .iter()
        .filter_map(|r| Some((r.recorded_at, r.quota_snapshot.clone()?)))
        .max_by_key(|(at, _)| *at)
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
