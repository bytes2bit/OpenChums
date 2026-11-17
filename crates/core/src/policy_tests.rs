use super::*;
use crate::domain_test_helpers::*;
fn input() -> PolicyInput {
    PolicyInput {
        runtime_paused: false,
        chum_paused: false,
        tool: ToolName::new("mail.send").unwrap(),
        effect: EffectClass::ExternalIrreversible,
        deny_rules: vec![],
        scope: ScopeCheck::Allowed,
        skill_status: Some(SkillStatus::Verified),
        tainted: false,
        grant: None,
    }
}
#[test]
fn unmanifested_tools_are_irreversible() {
    assert_eq!(
        classify_effect(&ClassifyInput::default()),
        EffectClass::ExternalIrreversible
    );
}
#[test]
fn observations_only_raise_effects() {
    assert_eq!(
        classify_effect(&ClassifyInput {
            declared: Some(EffectClass::ExternalReversible),
            observed: Some(EffectClass::ExternalIrreversible)
        }),
        EffectClass::ExternalIrreversible
    );
    assert_eq!(
        classify_effect(&ClassifyInput {
            declared: Some(EffectClass::ExternalIrreversible),
            observed: Some(EffectClass::Read)
        }),
        EffectClass::ExternalIrreversible
    );
}
#[test]
fn policy_row_1_pause_wins() {
    let mut i = input();
    i.runtime_paused = true;
    i.effect = EffectClass::Read;
    i.deny_rules.push(DenyRule {
        tool: "mail.*".into(),
        min_effect: None,
    });
    let d = evaluate_policy(&i);
    assert_eq!(
        (d.mode, d.rule, d.reason.as_str()),
        (PolicyMode::Hold, 1, "runtime paused")
    );
    i.runtime_paused = false;
    i.chum_paused = true;
    i.grant = Some(grant());
    assert_eq!(evaluate_policy(&i).mode, PolicyMode::Hold);
}
#[test]
fn policy_row_2_deny_overrides_grant_with_effect_floor() {
    let mut i = input();
    i.grant = Some(grant());
    i.deny_rules.push(DenyRule {
        tool: "mail.*".into(),
        min_effect: None,
    });
    let d = evaluate_policy(&i);
    assert_eq!((d.mode, d.rule), (PolicyMode::Deny, 2));
    i.deny_rules[0].min_effect = Some(EffectClass::ExternalIrreversible);
    i.effect = EffectClass::Read;
    assert_eq!(evaluate_policy(&i).mode, PolicyMode::Allow);
}
#[test]
fn policy_row_3_scope_denies() {
    let scope = check_scope(
        &ScopeRequest {
            account: Some(AccountRef::new("acct:mail:personal").unwrap()),
            destination: None,
        },
        &AuthorizedScope {
            accounts: Some(vec![AccountRef::new("acct:mail:work").unwrap()]),
            destinations: None,
        },
    );
    let mut i = input();
    i.scope = scope;
    i.grant = Some(grant());
    let d = evaluate_policy(&i);
    assert_eq!((d.mode, d.rule), (PolicyMode::Deny, 3));
    let s = AuthorizedScope {
        accounts: None,
        destinations: Some(vec!["/home/u/Reports/**".into()]),
    };
    assert!(matches!(
        check_scope(
            &ScopeRequest {
                account: None,
                destination: Some("/home/u/Documents/x".into())
            },
            &s
        ),
        ScopeCheck::Denied(_)
    ));
    assert_eq!(
        check_scope(
            &ScopeRequest {
                account: None,
                destination: Some("/home/u/Reports/2026/x".into())
            },
            &s
        ),
        ScopeCheck::Allowed
    );
}
#[test]
fn policy_row_4_read_and_internal_need_no_alert() {
    let mut i = input();
    i.skill_status = None;
    for e in [EffectClass::Read, EffectClass::Internal] {
        i.effect = e;
        let d = evaluate_policy(&i);
        assert_eq!(
            (d.mode, d.rule, d.alert),
            (PolicyMode::Allow, 4, AlertTiming::None)
        );
    }
}
#[test]
fn policy_row_5_verified_grant_notifies() {
    let mut i = input();
    i.grant = Some(grant());
    let d = evaluate_policy(&i);
    assert_eq!(
        (d.mode, d.rule, d.alert, d.grant_id.unwrap().as_str()),
        (PolicyMode::Notify, 5, AlertTiming::AtExecution, "grant_000001")
    );
    i.tainted = true;
    i.grant.as_mut().unwrap().allow_tainted = true;
    assert_eq!(evaluate_policy(&i).mode, PolicyMode::Notify);
}
#[test]
fn policy_row_6_asks_without_usable_grant() {
    let mut i = input();
    let d = evaluate_policy(&i);
    assert_eq!(
        (d.mode, d.rule, d.alert),
        (PolicyMode::Ask, 6, AlertTiming::BeforeExecution)
    );
    i.grant = Some(grant());
    for s in [
        Some(SkillStatus::Draft),
        Some(SkillStatus::Provisional),
        Some(SkillStatus::Retired),
        None,
    ] {
        i.skill_status = s;
        assert_eq!(evaluate_policy(&i).mode, PolicyMode::Ask);
    }
    i.skill_status = Some(SkillStatus::Verified);
    i.tainted = true;
    let d = evaluate_policy(&i);
    assert_eq!((d.mode, d.taint_flag), (PolicyMode::Ask, true));
}
#[test]
fn inv_02_exhaustive_2400_combinations_never_execute_external_silently() {
    let mut combos = 0;
    let effects = [
        EffectClass::Read,
        EffectClass::Internal,
        EffectClass::Egress,
        EffectClass::ExternalReversible,
        EffectClass::ExternalIrreversible,
    ];
    for effect in effects {
        for runtime in [false, true] {
            for chum in [false, true] {
                for deny in [false, true] {
                    for scope in [false, true] {
                        for skill in [
                            Some(SkillStatus::Draft),
                            Some(SkillStatus::Provisional),
                            Some(SkillStatus::Verified),
                            Some(SkillStatus::Retired),
                            None,
                        ] {
                            for tainted in [false, true] {
                                for g in 0..3 {
                                    let mut i = input();
                                    i.effect = effect;
                                    i.runtime_paused = runtime;
                                    i.chum_paused = chum;
                                    if deny {
                                        i.deny_rules.push(DenyRule {
                                            tool: "mail.send".into(),
                                            min_effect: None,
                                        });
                                    }
                                    i.scope = if scope {
                                        ScopeCheck::Allowed
                                    } else {
                                        ScopeCheck::Denied("out of scope".into())
                                    };
                                    i.skill_status = skill;
                                    i.tainted = tainted;
                                    if g > 0 {
                                        let mut grant = grant();
                                        grant.allow_tainted = g == 2;
                                        i.grant = Some(grant);
                                    }
                                    let d = evaluate_policy(&i);
                                    if is_external_effect(effect) {
                                        assert_ne!(d.mode, PolicyMode::Allow);
                                        if d.mode == PolicyMode::Ask {
                                            assert_eq!(d.alert, AlertTiming::BeforeExecution);
                                        }
                                        if d.mode == PolicyMode::Notify {
                                            assert_eq!(d.alert, AlertTiming::AtExecution);
                                        }
                                    }
                                    if d.mode == PolicyMode::Allow {
                                        assert!(matches!(effect, EffectClass::Read | EffectClass::Internal));
                                    }
                                    combos += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(combos, 2400);
}
