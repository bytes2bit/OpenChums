use super::*;
use serde_json::json;

fn skill(run: Value) -> SkillVersion {
    serde_json::from_value(json!({
        "chumId": "chum_000001", "name": "quantity-report", "version": 2,
        "contentHash": sha256_hex("x"), "status": "verified", "createdAt": 1,
        "meta": {
            "description": "Daily quantity report",
            "inputs": [{"name": "stock", "description": "Stock export"}],
            "outputs": [{"name": "report.csv", "description": "The report"}],
            "checks": [
                {"name": "columns", "description": "the expected columns are present"},
                {"name": "totals", "description": "totals reconcile with the inputs"}
            ],
            "neededTools": [], "statusHistory": [], "provenance": [],
            "run": run
        }
    }))
    .unwrap()
}

fn spec() -> Value {
    json!({
        "command": ["python3", "{skill}/scripts/report.py", "{input:stock}", "--out={output:report.csv}"],
        "checks": {
            "totals": {"phase": "after", "command": ["python3", "{skill}/scripts/totals.py", "{input:stock}", "{output:report.csv}"]},
            "columns": {"phase": "before", "command": ["python3", "{skill}/scripts/columns.py", "{input:stock}"]}
        }
    })
}

fn files() -> Vec<(String, Sha256)> {
    vec![
        ("SKILL.md".into(), sha256_hex("doc")),
        ("scripts/report.py".into(), sha256_hex("r")),
        ("scripts/totals.py".into(), sha256_hex("t")),
    ]
}

fn inputs(path: &str) -> BTreeMap<String, String> {
    [("stock".to_owned(), path.to_owned())].into_iter().collect()
}

fn result(code: Option<i32>, stderr: &str, stdout: &str, timed_out: bool) -> WorkerResult {
    WorkerResult {
        exit_code: code,
        stdout: stdout.into(),
        stderr: stderr.into(),
        timed_out,
    }
}

#[test]
fn checks_before_the_script_then_the_script_then_checks_after_it() {
    let plan = plan_skill_run(&skill(spec()), &files(), &inputs("in/stock.csv"), "run_000001").unwrap();
    assert_eq!(plan.run_dir, "skill-runs/run_000001");
    assert_eq!(plan.skill_dir, "skill-runs/run_000001/skill");
    let kinds: Vec<_> = plan.steps.iter().map(|s| s.kind.clone()).collect();
    assert_eq!(
        kinds,
        [
            SkillStepKind::Check {
                name: "columns".into(),
                phase: SkillCheckPhase::Before
            },
            SkillStepKind::Script,
            SkillStepKind::Check {
                name: "totals".into(),
                phase: SkillCheckPhase::After
            },
        ]
    );
    assert_eq!(
        plan.steps[1].command,
        [
            "python3",
            "skill-runs/run_000001/skill/scripts/report.py",
            "in/stock.csv",
            "--out=skill-runs/run_000001/out/report.csv"
        ]
    );
    assert_eq!(
        plan.outputs,
        [(
            "report.csv".to_owned(),
            "skill-runs/run_000001/out/report.csv".to_owned()
        )]
    );
    assert_eq!(plan.pin.version.get(), 2);
}

#[test]
fn the_script_hash_covers_only_the_scripts() {
    let a = skill_script_hash(&files());
    let mut changed_doc = files();
    changed_doc[0].1 = sha256_hex("other doc");
    assert_eq!(a, skill_script_hash(&changed_doc));
    let mut changed_script = files();
    changed_script[1].1 = sha256_hex("other script");
    assert_ne!(a, skill_script_hash(&changed_script));
}

#[test]
fn unknown_braces_stay_and_unknown_names_are_refused() {
    let mut s = spec();
    s["command"] = json!(["awk", "{print $1}", "{run}/x", "{input:stock}"]);
    let plan = plan_skill_run(&skill(s), &files(), &inputs("a.csv"), "run_000001").unwrap();
    assert_eq!(
        plan.steps[1].command,
        ["awk", "{print $1}", "skill-runs/run_000001/x", "a.csv"]
    );
    let mut s = spec();
    s["command"] = json!(["python3", "{input:stocks}"]);
    let e = plan_skill_run(&skill(s), &files(), &inputs("a.csv"), "run_000001").unwrap_err();
    assert!(e.message().contains("\"stocks\""), "{}", e.message());
}

#[test]
fn inputs_must_be_declared_bound_and_inside_the_workspace() {
    let sk = skill(spec());
    let e = plan_skill_run(&sk, &files(), &BTreeMap::new(), "run_000001").unwrap_err();
    assert_eq!(e.message(), "The input \"stock\" is missing.");
    let mut extra = inputs("a.csv");
    extra.insert("other".into(), "b.csv".into());
    assert!(plan_skill_run(&sk, &files(), &extra, "run_000001").is_err());
    for bad in [
        "/etc/passwd",
        "../x.csv",
        "a/../../x",
        "a//b",
        "./a",
        "C:/x",
        "a\\b",
        "",
    ] {
        assert!(
            plan_skill_run(&sk, &files(), &inputs(bad), "run_000001").is_err(),
            "{bad}"
        );
    }
    assert!(plan_skill_run(&sk, &files(), &inputs("in/2026-11-19/stock.csv"), "run_000001").is_ok());
}

#[test]
fn every_declared_check_needs_a_command_and_every_command_a_declared_check() {
    let mut s = spec();
    s["checks"].as_object_mut().unwrap().remove("totals");
    let e = plan_skill_run(&skill(s), &files(), &inputs("a"), "run_000001").unwrap_err();
    assert!(e.message().contains("\"totals\""));
    let mut s = spec();
    s["checks"]["extra"] = json!({"phase": "after", "command": ["true"]});
    assert!(plan_skill_run(&skill(s), &files(), &inputs("a"), "run_000001").is_err());
    let mut no_run = skill(spec());
    no_run.meta.run = None;
    let e = plan_skill_run(&no_run, &files(), &inputs("a"), "run_000001").unwrap_err();
    assert_eq!(e.message(), "quantity-report@2 declares no script to run.");
}

#[test]
fn output_names_must_be_plain_file_names() {
    for good in ["report.csv", "a", "A-1_b.xlsx"] {
        assert!(safe_output_name(good), "{good}");
    }
    for bad in ["", ".hidden", "a/b", "..", "a b", "é.csv"] {
        assert!(!safe_output_name(bad), "{bad}");
    }
}

#[test]
fn a_failing_check_is_reported_with_its_description_and_first_line() {
    let sk = skill(spec());
    let plan = plan_skill_run(&sk, &files(), &inputs("a.csv"), "run_000001").unwrap();
    let totals = &plan.steps[2];
    assert_eq!(
        skill_step_failure(&sk, totals, &result(Some(0), "", "ok", false)),
        None
    );
    assert_eq!(
        skill_step_failure(
            &sk,
            totals,
            &result(
                Some(1),
                "\n  report total 12 does not match input total 13\nmore",
                "",
                false
            )
        )
        .unwrap(),
        "The check \"totals\" (totals reconcile with the inputs) failed: report total 12 does not match input total 13"
    );
    assert_eq!(
        skill_step_failure(&sk, totals, &result(Some(3), "", "", false)).unwrap(),
        "The check \"totals\" (totals reconcile with the inputs) failed with exit code 3."
    );
    assert_eq!(
        skill_step_failure(&sk, totals, &result(None, "", "", true)).unwrap(),
        "The check \"totals\" (totals reconcile with the inputs) did not finish in time."
    );
    assert_eq!(
        skill_step_failure(&sk, &plan.steps[1], &result(None, "", "", false)).unwrap(),
        "The script of quantity-report@2 was stopped before it finished."
    );
    // stdout is used when stderr is empty, and long lines are cut.
    let long = "x".repeat(400);
    let msg = skill_step_failure(&sk, &plan.steps[1], &result(Some(1), "", &long, false)).unwrap();
    assert!(msg.ends_with(&"x".repeat(300)) && !msg.contains(&"x".repeat(301)));
}

#[test]
fn provenance_names_inputs_script_skill_and_task() {
    let plan = plan_skill_run(&skill(spec()), &files(), &inputs("a.csv"), "run_000001").unwrap();
    let task = TaskId::new("task_000001").unwrap();
    let p = skill_run_provenance(&plan, &[sha256_hex("in")], Some(&task), true);
    assert_eq!(p.inputs, [sha256_hex("in")]);
    assert_eq!(p.skill, Some(plan.pin.clone()));
    assert_eq!(p.script_hash, Some(plan.script_hash.clone()));
    assert_eq!(p.task_id, Some(task));
    assert!(p.tainted);
}

#[test]
fn media_types_follow_the_extension() {
    assert_eq!(output_media_type("report.CSV"), "text/csv");
    assert_eq!(
        output_media_type("r.xlsx"),
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    );
    assert_eq!(output_media_type("blob"), "application/octet-stream");
}

#[test]
fn triggered_work_is_unattended_and_the_users_own_requests_are_attended() {
    let mut task: Task = serde_json::from_value(json!({"id": "task_000001", "chumId": "chum_000001",
        "idempotencyKey": "k", "title": "Report", "state": "running", "leases": [], "budget": {},
        "routePolicy": {}, "createdAt": 1, "updatedAt": 1}))
    .unwrap();
    assert_eq!(
        session_run_mode(SessionKind::Task, Some(&task)),
        RunMode::Attended
    );
    assert_eq!(
        session_run_mode(SessionKind::Conversation, None),
        RunMode::Attended
    );
    assert_eq!(session_run_mode(SessionKind::Learning, None), RunMode::Attended);
    assert_eq!(
        session_run_mode(SessionKind::Maintenance, None),
        RunMode::Unattended
    );
    task.trigger_id = Some(TriggerId::new("trg_000001").unwrap());
    assert_eq!(
        session_run_mode(SessionKind::Task, Some(&task)),
        RunMode::Unattended
    );
}

fn with_fixtures(cases: &[&str]) -> Vec<(String, Sha256)> {
    let mut f = files();
    for c in cases {
        for file in ["fixture.json", "inputs/stock", "expected/report.csv"] {
            f.push((format!("fixtures/{c}/{file}"), sha256_hex(format!("{c}/{file}"))));
        }
    }
    f.sort();
    f
}

#[test]
fn fixture_cases_name_each_declared_input_and_expected_output() {
    let cases = fixture_cases(&skill(spec()), &with_fixtures(&["b-day", "a-day"])).unwrap();
    assert_eq!(cases.len(), 2);
    assert_eq!(cases[0].name, "a-day");
    assert_eq!(
        cases[0].inputs,
        [("stock".to_owned(), "fixtures/a-day/inputs/stock".to_owned())]
    );
    assert_eq!(
        cases[0].expected,
        [(
            "report.csv".to_owned(),
            "fixtures/a-day/expected/report.csv".to_owned()
        )]
    );
}

#[test]
fn incomplete_or_unexpected_fixture_files_are_refused() {
    let s = skill(spec());
    let e = fixture_cases(&s, &files()).unwrap_err();
    assert_eq!(e.message(), "quantity-report@2 has no fixture cases.");
    let mut missing = with_fixtures(&["a"]);
    missing.retain(|(p, _)| p != "fixtures/a/expected/report.csv");
    let e = fixture_cases(&s, &missing).unwrap_err();
    assert!(
        e.message().contains("no file for \"report.csv\""),
        "{}",
        e.message()
    );
    let mut no_source = with_fixtures(&["a"]);
    no_source.retain(|(p, _)| p != "fixtures/a/fixture.json");
    assert!(
        fixture_cases(&s, &no_source)
            .unwrap_err()
            .message()
            .contains("fixture.json")
    );
    let mut extra = with_fixtures(&["a"]);
    extra.push(("fixtures/a/inputs/other".into(), sha256_hex("o")));
    assert!(
        fixture_cases(&s, &extra)
            .unwrap_err()
            .message()
            .contains("inputs/other")
    );
}

#[test]
fn a_case_names_its_source_run() {
    let info =
        parse_fixture_case_info("a", br#"{"source": "run of 2026-11-17", "description": "d"}"#).unwrap();
    assert_eq!(info.source.as_str(), "run of 2026-11-17");
    for bad in [
        &br#"{}"#[..],
        br#"{"source": ""}"#,
        br#"{"source": "x", "more": 1}"#,
        b"\xff",
    ] {
        assert!(parse_fixture_case_info("a", bad).is_err());
    }
    assert_eq!(
        run_input_path("skill-runs/run_1", "stock").as_deref(),
        Some("skill-runs/run_1/in/stock")
    );
    assert_eq!(run_input_path("skill-runs/run_1", "../x"), None);
}

fn checked(s: &SkillVersion, case: &str, source: &str, totals: &str, matched: Option<bool>) -> AuditEntry {
    let outcome = FixtureCaseOutcome {
        case: case.into(),
        source: source.into(),
        checks: vec![
            ("columns".into(), "pass".into()),
            ("totals".into(), totals.into()),
        ],
        expected_matched: matched,
        reason: None,
    };
    AuditEntry {
        id: AuditId::new(format!("audit_{case}{totals}000000")).unwrap(),
        at: EpochMs::new(1).unwrap(),
        actor: AuditActor {
            kind: AuditActorKind::Runtime,
            id: None,
        },
        what: AuditVerb::new(FIXTURE_AUDIT_VERB).unwrap(),
        refs: fixture_audit_refs(s, &outcome, "skill-runs/run_1"),
        hashes: vec![],
    }
}

#[test]
fn recorded_fixture_results_are_the_latest_per_case_for_exactly_this_version() {
    let s = skill(spec());
    let mut other = s.clone();
    other.content_hash = sha256_hex("other content");
    let entries = vec![
        checked(&s, "a", "r1", "fail", Some(false)),
        checked(&s, "a", "r1", "pass", Some(true)),
        checked(&s, "b", "r2", "pass", Some(false)),
        checked(&other, "c", "r3", "pass", Some(true)),
    ];
    let results = recorded_fixture_results(&entries, &s);
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].case_id, "a");
    assert_eq!(results[0].source_run_id, "r1");
    assert_eq!(results[0].checks["totals"], "pass");
    assert!(results[0].expected_matched);
    assert!(!results[1].expected_matched);
    assert_eq!(recorded_fixture_results(&entries, &other).len(), 1);
}

#[test]
fn s_102i_only_a_pinned_skill_with_a_script_holds_external_actions_until_it_has_run() {
    let with_script = skill(spec());
    let mut instructions_only = skill(spec());
    instructions_only.meta.run = None;
    let mut pinned: Task = serde_json::from_value(json!({"id": "task_000001", "chumId": "chum_000001",
        "idempotencyKey": "k", "title": "Report", "state": "running", "leases": [], "budget": {},
        "routePolicy": {}, "createdAt": 1, "updatedAt": 1,
        "skillPin": {"name": "quantity-report", "version": 2}}))
    .unwrap();
    assert!(awaits_skill_run(&pinned, Some(&with_script), false));
    assert!(!awaits_skill_run(&pinned, Some(&with_script), true));
    assert!(!awaits_skill_run(&pinned, Some(&instructions_only), false));
    // A version the Chum does not have cannot run; its actions ask the user under no grant (SC-24).
    assert!(!awaits_skill_run(&pinned, None, false));
    pinned.skill_pin = None;
    assert!(!awaits_skill_run(&pinned, None, false));
}
