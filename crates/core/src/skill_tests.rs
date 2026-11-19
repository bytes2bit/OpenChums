use super::*;
use crate::domain_test_helpers::*;
use serde_json::json;
fn fixture(case: &str, run: &str, pass: bool) -> FixtureResult {
    FixtureResult {
        case_id: case.into(),
        source_run_id: run.into(),
        checks: BTreeMap::from([
            ("totals".into(), if pass { "pass" } else { "fail" }.into()),
            ("period".into(), "pass".into()),
        ]),
        expected_matched: true,
    }
}
fn good() -> ReadinessEvidence {
    ReadinessEvidence {
        fixture_results: vec![
            fixture("a", "r1", true),
            fixture("b", "r2", true),
            fixture("c", "r3", true),
        ],
        run_outcomes: vec!["succeeded".into()],
        user_confirmed: true,
    }
}
#[test]
fn d_14_three_distinct_passing_runs_verify() {
    assert_eq!(
        readiness(&skill(), &good()),
        Readiness {
            ready: true,
            missing: vec![]
        }
    );
    let r = transition_skill(&skill(), SkillStatus::Verified, at(1), Some(&good())).unwrap();
    assert_eq!(r.status, SkillStatus::Verified);
    assert_eq!(
        r.meta.status_history.last().unwrap().status,
        SkillStatus::Verified
    );
    assert_eq!(r.meta.status_history.last().unwrap().at, at(1));
}
#[test]
fn d_14_one_success_never_suffices() {
    let mut e = good();
    e.fixture_results.truncate(1);
    assert!(!readiness(&skill(), &e).ready);
}
#[test]
fn d_14_three_cases_same_run_do_not_count() {
    let mut e = good();
    for f in &mut e.fixture_results {
        f.source_run_id = "r1".into();
    }
    assert!(!readiness(&skill(), &e).ready);
}
#[test]
fn d_14_failing_check_does_not_count() {
    let mut e = good();
    e.fixture_results[2] = fixture("c", "r3", false);
    assert!(!readiness(&skill(), &e).ready);
}
#[test]
fn d_14_a_case_whose_outputs_differ_from_its_expected_files_does_not_count() {
    let mut e = good();
    e.fixture_results[1].expected_matched = false;
    let r = readiness(&skill(), &e);
    assert!(!r.ready);
    assert!(r.missing[0].contains("(have 2)"), "{r:?}");
}
#[test]
fn d_14_requires_confirmation_and_no_failed_run() {
    let mut e = good();
    e.user_confirmed = false;
    assert_eq!(
        readiness(&skill(), &e),
        Readiness {
            ready: false,
            missing: vec!["the user has not confirmed".into()]
        }
    );
    e = good();
    e.run_outcomes.push("failed".into());
    assert!(!readiness(&skill(), &e).ready);
}
#[test]
fn verification_without_evidence_and_illegal_transitions_refused() {
    assert!(transition_skill(&skill(), SkillStatus::Verified, at(0), None).is_err());
    let mut s = skill();
    s.status = SkillStatus::Draft;
    assert!(transition_skill(&s, SkillStatus::Verified, at(0), Some(&good())).is_err());
    s.status = SkillStatus::Retired;
    assert!(transition_skill(&s, SkillStatus::Draft, at(0), None).is_err());
}
#[test]
fn sc_20_provisional_unattended_requires_verification() {
    let e = may_run(&skill(), &RunMode::Unattended).unwrap_err();
    assert!(e.message().contains("Verify it"));
    assert_eq!(may_run(&skill(), &RunMode::Attended), Ok(true));
}
#[test]
fn draft_only_own_learning_and_retired_never_run() {
    let mut s = skill();
    s.status = SkillStatus::Draft;
    assert!(
        may_run(
            &s,
            &RunMode::Learning {
                learning_skill: "quantity-report".into()
            }
        )
        .is_ok()
    );
    assert!(
        may_run(
            &s,
            &RunMode::Learning {
                learning_skill: "other".into()
            }
        )
        .is_err()
    );
    assert!(may_run(&s, &RunMode::Attended).is_err());
    s.status = SkillStatus::Retired;
    assert!(may_run(&s, &RunMode::Attended).is_err());
}
#[test]
fn new_task_pins_highest_runnable_version() {
    let mut versions = vec![skill(); 3];
    for (i, s) in versions.iter_mut().enumerate() {
        s.version = PositiveInt::new(i as u64 + 1).unwrap();
        s.status = [
            SkillStatus::Verified,
            SkillStatus::Provisional,
            SkillStatus::Draft,
        ][i];
    }
    assert_eq!(
        select_version(&versions, "quantity-report", &RunMode::Unattended)
            .unwrap()
            .version
            .get(),
        1
    );
    assert_eq!(
        select_version(&versions, "quantity-report", &RunMode::Attended)
            .unwrap()
            .version
            .get(),
        2
    );
}
#[test]
fn inv_10_switch_requires_explicit_handoff() {
    let mut t = task();
    t.state = TaskState::Running;
    t.skill_pin = Some(decode(json!({"name":"quantity-report","version":1})));
    let pin = decode(json!({"name":"quantity-report","version":2}));
    assert!(repin_task(&t, &pin, None).is_err());
    let r = repin_task(
        &t,
        &pin,
        Some(&SkillHandoff {
            reason: "user asked to use v2".into(),
            at: at(5),
        }),
    )
    .unwrap();
    assert_eq!(r.skill_pin, Some(pin.clone()));
    assert_eq!(r.updated_at, at(5));
    assert!(repin_task(&task(), &pin, None).is_ok());
}
