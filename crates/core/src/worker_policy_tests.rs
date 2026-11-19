use super::*;

const EFFECTS: [EffectClass; 5] = [
    EffectClass::Read,
    EffectClass::Internal,
    EffectClass::Egress,
    EffectClass::ExternalReversible,
    EffectClass::ExternalIrreversible,
];

fn hash() -> Sha256 {
    worker_run_hash(&["python3".into(), "run.py".into()], None, &[])
}

fn skill(refused: Option<&str>, intact: bool) -> Option<WorkerSkillFacts> {
    Some(WorkerSkillFacts {
        status: SkillStatus::Verified,
        refused: refused.map(Into::into),
        intact,
    })
}

fn step() -> WorkerRunFacts {
    WorkerRunFacts {
        origin: WorkerOrigin::SkillStep,
        effect: EffectClass::Internal,
        paused: false,
        runs_left: Some(3),
        skill: skill(None, true),
        run_hash: hash(),
    }
}

/// Every combination of facts the table can see.
fn all_facts() -> Vec<WorkerRunFacts> {
    let mut out = vec![];
    for origin in [
        WorkerOrigin::SkillStep,
        WorkerOrigin::Command,
        WorkerOrigin::FixtureStep,
    ] {
        for effect in EFFECTS {
            for paused in [false, true] {
                for runs_left in [None, Some(0), Some(1)] {
                    for skill in [
                        None,
                        skill(None, true),
                        skill(None, false),
                        skill(Some("no"), true),
                        skill(Some("no"), false),
                    ] {
                        out.push(WorkerRunFacts {
                            origin,
                            effect,
                            paused,
                            runs_left,
                            skill,
                            run_hash: hash(),
                        });
                    }
                }
            }
        }
    }
    out
}

#[test]
fn an_intact_runnable_skill_step_inside_the_workspace_is_allowed_and_names_its_row() {
    let d = decide_worker_run(&step());
    assert_eq!(d.verdict, WorkerVerdict::Allow);
    assert_eq!(d.rule, "skill-step");
    assert_eq!(d.run_hash, hash());
    assert!(!d.reason.is_empty());
}

#[test]
fn each_row_decides_the_case_it_names() {
    let cases: Vec<(&str, WorkerRunFacts)> = vec![
        (
            "paused",
            WorkerRunFacts {
                paused: true,
                ..step()
            },
        ),
        (
            "outside-workspace",
            WorkerRunFacts {
                effect: EffectClass::Egress,
                ..step()
            },
        ),
        (
            "budget",
            WorkerRunFacts {
                runs_left: Some(0),
                ..step()
            },
        ),
        (
            "skill-changed",
            WorkerRunFacts {
                skill: skill(None, false),
                ..step()
            },
        ),
        (
            "skill-not-runnable",
            WorkerRunFacts {
                skill: skill(Some("it is provisional"), true),
                ..step()
            },
        ),
        ("skill-step", step()),
        (
            "fixture-changed",
            WorkerRunFacts {
                origin: WorkerOrigin::FixtureStep,
                skill: skill(None, false),
                ..step()
            },
        ),
        (
            "fixture-step",
            WorkerRunFacts {
                origin: WorkerOrigin::FixtureStep,
                ..step()
            },
        ),
        (
            "model-command",
            WorkerRunFacts {
                origin: WorkerOrigin::Command,
                skill: None,
                ..step()
            },
        ),
        (
            "default",
            WorkerRunFacts {
                skill: None,
                ..step()
            },
        ),
    ];
    // Every row of the table is exercised.
    let ids: Vec<_> = WORKER_POLICY.iter().map(|r| r.id).collect();
    assert_eq!(ids, cases.iter().map(|(id, _)| *id).collect::<Vec<_>>());
    for (id, facts) in cases {
        assert_eq!(decide_worker_run(&facts).rule, id, "{facts:?}");
    }
}

#[test]
fn rows_are_evaluated_in_order_and_the_first_match_wins() {
    // Paused, outside the workspace and out of runs at once: the first row decides.
    let d = decide_worker_run(&WorkerRunFacts {
        paused: true,
        effect: EffectClass::ExternalIrreversible,
        runs_left: Some(0),
        ..step()
    });
    assert_eq!((d.rule, d.verdict), ("paused", WorkerVerdict::Deny));
    let d = decide_worker_run(&WorkerRunFacts {
        runs_left: Some(0),
        skill: skill(Some("no"), false),
        ..step()
    });
    assert_eq!(d.rule, "budget");
}

#[test]
fn a_refused_skill_reports_why_in_plain_language() {
    let d = decide_worker_run(&WorkerRunFacts {
        skill: skill(
            Some("report@2 is provisional: it runs only while you watch."),
            true,
        ),
        ..step()
    });
    assert_eq!(d.verdict, WorkerVerdict::Deny);
    assert_eq!(d.reason, "report@2 is provisional: it runs only while you watch.");
}

#[test]
fn no_runs_left_limit_means_no_budget_row() {
    let d = decide_worker_run(&WorkerRunFacts {
        runs_left: None,
        ..step()
    });
    assert_eq!(d.verdict, WorkerVerdict::Allow);
}

#[test]
fn the_table_is_total_and_ends_in_a_deny_that_matches_everything() {
    let last = WORKER_POLICY.last().unwrap();
    assert_eq!(last.verdict, WorkerVerdict::Deny);
    for f in all_facts() {
        assert!(worker_rule_matches(&last.when, &f));
    }
    // An empty table denies too.
    assert_eq!(decide_worker_run_with(&[], &step()).verdict, WorkerVerdict::Deny);
}

#[test]
fn inv_02_no_row_lets_a_worker_have_an_effect_outside_the_workspace() {
    for f in all_facts() {
        let d = decide_worker_run(&f);
        if OUTSIDE_WORKSPACE.contains(&f.effect) {
            assert_eq!(d.verdict, WorkerVerdict::Deny, "{f:?}");
        }
    }
    // Structurally: every allowing row is reached only past the outside-workspace row.
    let guard = WORKER_POLICY
        .iter()
        .position(|r| r.id == "outside-workspace")
        .unwrap();
    for (i, r) in WORKER_POLICY.iter().enumerate() {
        if r.verdict != WorkerVerdict::Deny {
            assert!(i > guard, "{} allows before the workspace guard", r.id);
        }
    }
    assert_eq!(worker_effect(true), EffectClass::Internal);
    assert!(OUTSIDE_WORKSPACE.contains(&worker_effect(false)));
}

#[test]
fn inv_03_the_run_hash_covers_the_command_the_skill_and_every_planned_file() {
    let pin = SkillPin {
        name: SkillName::new("report").unwrap(),
        version: SkillVersionNumber::new(1).unwrap(),
    };
    let files = vec![("scripts/run.py".to_owned(), sha256_hex("a"))];
    let base = worker_run_hash(&["python3".into(), "run.py".into()], Some(&pin), &files);
    assert_eq!(
        base,
        worker_run_hash(&["python3".into(), "run.py".into()], Some(&pin), &files)
    );
    let other_pin = SkillPin {
        version: SkillVersionNumber::new(2).unwrap(),
        ..pin.clone()
    };
    for changed in [
        worker_run_hash(&["python3".into(), "run2.py".into()], Some(&pin), &files),
        worker_run_hash(&["python3".into(), "run.py".into()], Some(&other_pin), &files),
        worker_run_hash(&["python3".into(), "run.py".into()], None, &files),
        worker_run_hash(
            &["python3".into(), "run.py".into()],
            Some(&pin),
            &[("scripts/run.py".to_owned(), sha256_hex("b"))],
        ),
    ] {
        assert_ne!(base, changed);
    }
    // The decision carries the hash it was made for.
    let f = WorkerRunFacts {
        run_hash: base.clone(),
        ..step()
    };
    assert_eq!(decide_worker_run(&f).run_hash, base);
}

#[test]
fn inv_04_only_user_held_facts_can_allow_a_run() {
    // A model-composed command is never allowed, whatever else holds.
    for f in all_facts()
        .into_iter()
        .filter(|f| f.origin == WorkerOrigin::Command)
    {
        assert_ne!(decide_worker_run(&f).verdict, WorkerVerdict::Allow, "{f:?}");
    }
    // A skill step is allowed only when the skill may run (its status, which only the user raises past
    // provisional, §9.2) and its files are the stored version's. A fixture step runs a stored version on
    // its own fixture inputs and only produces evidence, which the user still has to confirm (D-14);
    // it too needs the stored version's files.
    for f in all_facts() {
        if decide_worker_run(&f).verdict == WorkerVerdict::Allow {
            let s = f
                .skill
                .as_ref()
                .expect("an allowed run is a skill or fixture step");
            assert!(s.intact, "{f:?}");
            match f.origin {
                WorkerOrigin::SkillStep => assert!(s.refused.is_none(), "{f:?}"),
                WorkerOrigin::FixtureStep => {}
                WorkerOrigin::Command => panic!("a model command was allowed: {f:?}"),
            }
            assert!(!OUTSIDE_WORKSPACE.contains(&f.effect), "{f:?}");
        }
    }
}

#[test]
fn audit_verbs_name_the_verdict() {
    for (v, verb) in [
        (WorkerVerdict::Allow, "worker.allowed"),
        (WorkerVerdict::Ask, "worker.asked"),
        (WorkerVerdict::Deny, "worker.denied"),
    ] {
        assert_eq!(worker_audit_verb(v), verb);
        assert!(AuditVerb::new(verb).is_ok());
    }
}
