use super::*;
fn scope() -> CacheScope {
    CacheScope {
        installation_id: "inst-1".into(),
        chum_id: "chum_000001".into(),
        continuation_scope: "task_000001".into(),
    }
}
fn luna() -> TurnRequest {
    TurnRequest {
        family: ModelFamily::Luna,
        model_id: "gpt-6-luna".into(),
        effort: Effort::new("medium").unwrap(),
        prefix_hash: Sha256::new("1".repeat(64)).unwrap(),
        appended_effort_update: Support::Unverified,
    }
}
#[test]
fn inv_17_same_family_appends_stable_key() {
    let (s, first) = plan_turn(&new_cache_plan(scope()), &luna());
    assert_eq!(
        first.boundaries.iter().map(|b| b.kind).collect::<Vec<_>>(),
        vec![BoundaryKind::NewContinuation]
    );
    let s = record_turn(&s, ModelFamily::Luna, 500, None).unwrap();
    let (_, second) = plan_turn(&s, &luna());
    assert!(second.appends);
    assert!(second.boundaries.is_empty());
    assert_eq!(second.continuation.cache_key, first.continuation.cache_key);
}
#[test]
fn inv_17_specialist_preserves_base() {
    let (s, _) = plan_turn(&new_cache_plan(scope()), &luna());
    let s = record_turn(&s, ModelFamily::Luna, 500, None).unwrap();
    let base = s.continuation(ModelFamily::Luna).unwrap().clone();
    let mut req = luna();
    req.family = ModelFamily::Sol;
    req.model_id = "gpt-6.1-sol".into();
    req.effort = Effort::new("high").unwrap();
    let (s, sol) = plan_turn(&s, &req);
    assert_eq!(sol.boundaries[0].kind, BoundaryKind::NewContinuation);
    assert_ne!(sol.continuation.cache_key, base.cache_key);
    let s = record_turn(&s, ModelFamily::Sol, 900, None).unwrap();
    let (_, back) = plan_turn(&s, &luna());
    assert!(back.appends);
    assert!(back.boundaries.is_empty());
    assert_eq!(back.continuation, base);
}
#[test]
fn inv_17_effort_append_requires_verified_support() {
    let (s, _) = plan_turn(&new_cache_plan(scope()), &luna());
    let s = record_turn(&s, ModelFamily::Luna, 100, None).unwrap();
    let mut r = luna();
    r.effort = Effort::new("high").unwrap();
    let (_, unsupported) = plan_turn(&s, &r);
    assert_eq!(unsupported.effort_update, EffortUpdate::Boundary);
    assert_eq!(unsupported.boundaries[0].kind, BoundaryKind::EffortChange);
    assert!(unsupported.boundaries[0].measure_as_cold);
    r.appended_effort_update = Support::Supported;
    let (_, supported) = plan_turn(&s, &r);
    assert_eq!(supported.effort_update, EffortUpdate::Appended);
    assert!(supported.boundaries.is_empty());
}
#[test]
fn inv_17_prefix_and_model_restart_only_family() {
    let (s, _) = plan_turn(&new_cache_plan(scope()), &luna());
    let s = record_turn(&s, ModelFamily::Luna, 100, None).unwrap();
    let mut r = luna();
    r.prefix_hash = Sha256::new("2".repeat(64)).unwrap();
    let (_, changed) = plan_turn(&s, &r);
    assert_eq!(changed.boundaries[0].kind, BoundaryKind::PrefixChange);
    assert_eq!(changed.continuation.turns, 0);
    assert_ne!(
        changed.continuation.cache_key,
        s.continuation(ModelFamily::Luna).unwrap().cache_key
    );
    assert_eq!(changed.continuation.generation, 1);
    r = luna();
    r.model_id = "gpt-6-luna-mini".into();
    assert_eq!(plan_turn(&s, &r).1.boundaries[0].kind, BoundaryKind::ModelChange);
}
#[test]
fn inv_17_cache_keys_opaque_and_scoped() {
    let r = luna();
    let k = cache_key_for(&scope(), r.family, &r.model_id, &r.prefix_hash, 0);
    assert!(k.starts_with("oc_"));
    assert_eq!(k.len(), 43);
    assert!(
        k[3..]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert!(!k.contains("chum_000001"));
    let mut other = scope();
    other.chum_id = "chum_000002".into();
    assert_ne!(cache_key_for(&other, r.family, &r.model_id, &r.prefix_hash, 0), k);
    assert_ne!(
        cache_key_for(&scope(), ModelFamily::Terra, &r.model_id, &r.prefix_hash, 0),
        k
    );
}
#[test]
fn inv_17_rotation_only_at_bounds() {
    let (mut s, _) = plan_turn(&new_cache_plan(scope()), &luna());
    for _ in 0..39 {
        s = record_turn(&s, ModelFamily::Luna, 100, None).unwrap();
    }
    assert!(
        rotation_due(
            s.continuation(ModelFamily::Luna).unwrap(),
            DEFAULT_CONTINUATION_LIMITS
        )
        .is_none()
    );
    s = record_turn(&s, ModelFamily::Luna, 100, None).unwrap();
    let b = rotation_due(
        s.continuation(ModelFamily::Luna).unwrap(),
        DEFAULT_CONTINUATION_LIMITS,
    )
    .unwrap();
    assert_eq!(b.kind, BoundaryKind::Rotation);
    assert!(b.measure_as_cold);
    let (mut s, _) = plan_turn(&new_cache_plan(scope()), &luna());
    s = record_turn(&s, ModelFamily::Luna, 60000, Some("provider-ref".into())).unwrap();
    assert!(
        rotation_due(
            s.continuation(ModelFamily::Luna).unwrap(),
            DEFAULT_CONTINUATION_LIMITS
        )
        .is_some()
    );
    assert_eq!(
        s.continuation(ModelFamily::Luna).unwrap().r#ref.as_deref(),
        Some("provider-ref")
    );
}
#[test]
fn inv_17_a_fresh_engine_session_never_appends_and_keeps_an_unchanged_key() {
    let (s, first) = plan_turn(&new_cache_plan(scope()), &luna());
    let s = record_turn(&s, ModelFamily::Luna, 500, Some("r1".into())).unwrap();
    for (fresh, kind) in [
        (Fresh::Rebuilt, BoundaryKind::Rebuild),
        (Fresh::Rotated, BoundaryKind::Rotation),
    ] {
        let (next, plan) = plan_session_turn(&s, &luna(), fresh);
        assert!(!plan.appends);
        assert_eq!(plan.boundaries.iter().map(|b| b.kind).collect::<Vec<_>>(), [kind]);
        assert_eq!(plan.continuation.cache_key, first.continuation.cache_key);
        let c = next.continuation(ModelFamily::Luna).unwrap();
        assert_eq!((c.turns, c.tokens, c.r#ref.clone()), (0, 0, None));
        assert!(plan.boundaries[0].measure_as_cold);
    }
    // A fresh session whose prefix also changed reports the prefix change, under a new key.
    let mut changed = luna();
    changed.prefix_hash = Sha256::new("2".repeat(64)).unwrap();
    let (_, plan) = plan_session_turn(&s, &changed, Fresh::Rebuilt);
    assert_eq!(
        plan.boundaries.iter().map(|b| b.kind).collect::<Vec<_>>(),
        [BoundaryKind::PrefixChange]
    );
    assert_ne!(plan.continuation.cache_key, first.continuation.cache_key);
    // An effort change the transport cannot append is a boundary too, never assumed cache-neutral.
    let mut higher = luna();
    higher.effort = Effort::new("high").unwrap();
    let (_, plan) = plan_session_turn(&s, &higher, Fresh::No);
    assert_eq!(
        plan.boundaries.iter().map(|b| b.kind).collect::<Vec<_>>(),
        [BoundaryKind::EffortChange]
    );
    // Nothing changes for a live session's next turn.
    let (_, plan) = plan_session_turn(&s, &luna(), Fresh::No);
    assert!(plan.appends && plan.boundaries.is_empty());
}
#[test]
fn stored_continuations_round_trip_and_every_boundary_has_a_recorded_name() {
    let (s, _) = plan_turn(&new_cache_plan(scope()), &luna());
    let s = record_turn(&s, ModelFamily::Luna, 700, None).unwrap();
    let id = SessionId::new("ses_000001").unwrap();
    let stored = continuation_state(&id, s.continuation(ModelFamily::Luna).unwrap()).unwrap();
    assert_eq!(cache_plan_from(scope(), &[stored]), s);
    for (k, r) in [
        (BoundaryKind::NewContinuation, CacheBoundary::NewContinuation),
        (BoundaryKind::PrefixChange, CacheBoundary::PrefixChange),
        (BoundaryKind::ModelChange, CacheBoundary::ModelChange),
        (BoundaryKind::EffortChange, CacheBoundary::EffortChange),
        (BoundaryKind::Rotation, CacheBoundary::Rotation),
        (BoundaryKind::Rebuild, CacheBoundary::Rebuild),
    ] {
        assert_eq!(k.recorded(), r);
    }
}
