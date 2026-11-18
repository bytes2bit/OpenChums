//! Per-family continuations and explicit cache boundaries (§7.6, INV-17).
use openchums_protocol::*;
#[derive(Clone, Debug, PartialEq)]
pub struct Continuation {
    pub family: ModelFamily,
    pub model_id: String,
    pub prefix_hash: Sha256,
    pub effort: Effort,
    pub cache_key: String,
    pub turns: u64,
    pub tokens: u64,
    pub r#ref: Option<String>,
    pub generation: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BoundaryKind {
    NewContinuation,
    PrefixChange,
    ModelChange,
    EffortChange,
    Rotation,
    /// The engine continuation was lost (a restart, a dropped engine session) and rebuilt from the store.
    Rebuild,
}
impl BoundaryKind {
    pub fn recorded(self) -> CacheBoundary {
        match self {
            Self::NewContinuation => CacheBoundary::NewContinuation,
            Self::PrefixChange => CacheBoundary::PrefixChange,
            Self::ModelChange => CacheBoundary::ModelChange,
            Self::EffortChange => CacheBoundary::EffortChange,
            Self::Rotation => CacheBoundary::Rotation,
            Self::Rebuild => CacheBoundary::Rebuild,
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Boundary {
    pub kind: BoundaryKind,
    pub family: ModelFamily,
    pub detail: String,
    pub measure_as_cold: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct CacheScope {
    pub installation_id: String,
    pub chum_id: String,
    pub continuation_scope: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct CachePlanState {
    pub scope: CacheScope,
    pub continuations: Vec<Continuation>,
}
impl CachePlanState {
    pub fn continuation(&self, family: ModelFamily) -> Option<&Continuation> {
        self.continuations.iter().find(|c| c.family == family)
    }
}
#[derive(Clone, Copy, Debug)]
pub struct ContinuationLimits {
    pub max_turns: u64,
    pub max_tokens: u64,
}
pub const DEFAULT_CONTINUATION_LIMITS: ContinuationLimits = ContinuationLimits {
    max_turns: 40,
    max_tokens: 60000,
};
#[derive(Clone, Debug)]
pub struct TurnRequest {
    pub family: ModelFamily,
    pub model_id: String,
    pub effort: Effort,
    pub prefix_hash: Sha256,
    pub appended_effort_update: Support,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffortUpdate {
    None,
    Appended,
    Boundary,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TurnPlan {
    pub continuation: Continuation,
    pub appends: bool,
    pub effort_update: EffortUpdate,
    pub boundaries: Vec<Boundary>,
}
pub fn new_cache_plan(scope: CacheScope) -> CachePlanState {
    CachePlanState {
        scope,
        continuations: vec![],
    }
}
pub fn cache_key_for(
    scope: &CacheScope,
    family: ModelFamily,
    model_id: &str,
    prefix_hash: &Sha256,
    generation: u64,
) -> String {
    let h = crate::hash_canonical(
        &serde_json::json!({"v":1,"i":scope.installation_id,"c":scope.chum_id,"s":scope.continuation_scope,"f":family,"m":model_id,"p":prefix_hash,"g":generation}),
    );
    format!("oc_{}", &h.as_str()[..40])
}
fn fresh(state: &CachePlanState, r: &TurnRequest, generation: u64) -> Continuation {
    Continuation {
        family: r.family,
        model_id: r.model_id.clone(),
        prefix_hash: r.prefix_hash.clone(),
        effort: r.effort.clone(),
        cache_key: cache_key_for(&state.scope, r.family, &r.model_id, &r.prefix_hash, generation),
        turns: 0,
        tokens: 0,
        r#ref: None,
        generation,
    }
}
pub fn plan_turn(state: &CachePlanState, r: &TurnRequest) -> (CachePlanState, TurnPlan) {
    let existing = state.continuation(r.family);
    let mut boundaries = vec![];
    let mut appends = false;
    let mut effort_update = EffortUpdate::None;
    let boundary = |kind, detail| Boundary {
        kind,
        family: r.family,
        detail,
        measure_as_cold: true,
    };
    let continuation = match existing {
        None => {
            boundaries.push(boundary(
                BoundaryKind::NewContinuation,
                format!("first {} turn in this scope", crate::enum_name(&r.family)),
            ));
            fresh(state, r, 0)
        }
        Some(c) if c.prefix_hash != r.prefix_hash => {
            boundaries.push(boundary(
                BoundaryKind::PrefixChange,
                "the pinned prefix version changed".into(),
            ));
            fresh(state, r, c.generation + 1)
        }
        Some(c) if c.model_id != r.model_id => {
            boundaries.push(boundary(
                BoundaryKind::ModelChange,
                format!("{} → {}", c.model_id, r.model_id),
            ));
            fresh(state, r, c.generation + 1)
        }
        Some(c) => {
            appends = true;
            let mut c = c.clone();
            if c.effort != r.effort {
                if r.appended_effort_update == Support::Supported {
                    effort_update = EffortUpdate::Appended;
                } else {
                    effort_update = EffortUpdate::Boundary;
                    boundaries.push(boundary(
                        BoundaryKind::EffortChange,
                        format!(
                            "effort {} → {}; appending is {} on this transport",
                            c.effort,
                            r.effort,
                            crate::enum_name(&r.appended_effort_update)
                        ),
                    ));
                }
                c.effort = r.effort.clone();
            }
            c
        }
    };
    let mut next = state.clone();
    if let Some(c) = next.continuations.iter_mut().find(|c| c.family == r.family) {
        *c = continuation.clone();
    } else {
        next.continuations.push(continuation.clone());
    }
    (
        next,
        TurnPlan {
            continuation,
            appends,
            effort_update,
            boundaries,
        },
    )
}
pub fn record_turn(
    state: &CachePlanState,
    family: ModelFamily,
    tokens_added: u64,
    reference: Option<String>,
) -> Result<CachePlanState, ErrorEnvelope> {
    let mut next = state.clone();
    let Some(c) = next.continuations.iter_mut().find(|c| c.family == family) else {
        return Err(ErrorEnvelope::new(
            ErrorCode::InvalidArgument,
            format!("no {} continuation to record", crate::enum_name(&family)),
        )
        .expect("error"));
    };
    c.turns += 1;
    c.tokens += tokens_added;
    if reference.is_some() {
        c.r#ref = reference;
    }
    Ok(next)
}
pub fn rotation_due(c: &Continuation, limits: ContinuationLimits) -> Option<Boundary> {
    if c.turns >= limits.max_turns || c.tokens >= limits.max_tokens {
        Some(Boundary {
            kind: BoundaryKind::Rotation,
            family: c.family,
            detail: format!("{} turns, ~{} tokens", c.turns, c.tokens),
            measure_as_cold: true,
        })
    } else {
        None
    }
}
/// Why an engine session is fresh at its first turn (ADR-0051).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fresh {
    /// The engine session already ran turns of this continuation.
    No,
    /// The session's engine session was started again from the store.
    Rebuilt,
    /// The session replaced another one (§7.2) and inherited its continuation.
    Rotated,
}

/// Plan a session's turn (§7.6, ADR-0051): [`plan_turn`] on the session's state, except that the first turn
/// of a fresh engine session never appends. When the key would otherwise be kept (same model and prefix), it
/// stays, so the provider may still reuse the versioned prefix, but the turn is measured cold and the
/// continuation's turn and token counts start again.
pub fn plan_session_turn(
    state: &CachePlanState,
    r: &TurnRequest,
    fresh: Fresh,
) -> (CachePlanState, TurnPlan) {
    let (mut next, mut plan) = plan_turn(state, r);
    if fresh != Fresh::No && plan.appends {
        let kind = if fresh == Fresh::Rotated {
            BoundaryKind::Rotation
        } else {
            BoundaryKind::Rebuild
        };
        plan.appends = false;
        plan.boundaries.insert(
            0,
            Boundary {
                kind,
                family: r.family,
                detail: match kind {
                    BoundaryKind::Rotation => "a fresh session continues the work".into(),
                    _ => "the engine continuation was rebuilt from the store".into(),
                },
                measure_as_cold: true,
            },
        );
        plan.continuation.turns = 0;
        plan.continuation.tokens = 0;
        plan.continuation.r#ref = None;
        if let Some(c) = next.continuations.iter_mut().find(|c| c.family == r.family) {
            *c = plan.continuation.clone();
        }
    }
    (next, plan)
}

/// A session's stored continuation record (§5 `ContinuationState`).
pub fn continuation_state(session: &SessionId, c: &Continuation) -> Option<ContinuationState> {
    Some(ContinuationState {
        session_id: session.clone(),
        family: c.family,
        model_id: NonEmpty::new(c.model_id.clone()).ok()?,
        prefix_hash: c.prefix_hash.clone(),
        effort: c.effort.clone(),
        cache_key: CacheKey::new(c.cache_key.clone()).ok()?,
        turns: NonNegInt::new(c.turns).ok()?,
        tokens: NonNegInt::new(c.tokens).ok()?,
        r#ref: c.r#ref.clone().and_then(|r| Text::new(r).ok()),
        generation: NonNegInt::new(c.generation).ok()?,
    })
}

/// The plan state stored records describe.
pub fn cache_plan_from(scope: CacheScope, stored: &[ContinuationState]) -> CachePlanState {
    CachePlanState {
        scope,
        continuations: stored
            .iter()
            .map(|s| Continuation {
                family: s.family,
                model_id: s.model_id.to_string(),
                prefix_hash: s.prefix_hash.clone(),
                effort: s.effort.clone(),
                cache_key: s.cache_key.to_string(),
                turns: s.turns.get(),
                tokens: s.tokens.get(),
                r#ref: s.r#ref.as_ref().map(|r| r.to_string()),
                generation: s.generation.get(),
            })
            .collect(),
    }
}

#[cfg(test)]
#[path = "cache_plan_tests.rs"]
mod tests;
