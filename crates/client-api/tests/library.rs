//! `skill.confirm` through the readiness gate (SPEC §9.2, D-14) with the evidence port supplying what the
//! skill runner will record, over a real store.
use openchums_client_api::*;
use openchums_core::*;
use openchums_protocol::*;
use openchums_testkit::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

struct Evidence(Mutex<ReadinessEvidence>);
impl SkillEvidence for Evidence {
    fn evidence(&self, _: &SkillVersion) -> PortResult<ReadinessEvidence> {
        Ok(self.0.lock().unwrap().clone())
    }
}
struct NoCorrections;
impl MemoryCorrection for NoCorrections {
    fn correct(&self, _: &ClientId, _: &MemoryCorrectParams) -> PortResult<MemoryRecord> {
        unreachable!()
    }
}

fn fixture(case: &str, run: &str) -> FixtureResult {
    FixtureResult {
        case_id: case.into(),
        source_run_id: run.into(),
        checks: BTreeMap::from([("sum".to_owned(), "pass".to_owned())]),
        expected_matched: true,
    }
}

async fn call(t: &MethodTable, name: &str, params: Value) -> Result<Value, MethodError> {
    let caller = Caller {
        client_id: ClientId::new("client_000001").unwrap(),
    };
    t.get(name).unwrap()(caller, params).await
}

#[tokio::test]
async fn confirming_verifies_a_skill_only_when_its_readiness_gate_passes() {
    let s = start_scenario(ScenarioOptions::default()).unwrap();
    let chum = s.add_chum().unwrap();
    let files = BTreeMap::from([("SKILL.md".to_owned(), b"# Totals\n".to_vec())]);
    let meta: SkillMeta = serde_json::from_value(json!({"description": "Totals", "inputs": [],
        "outputs": [], "checks": [{"name": "sum", "description": "The sum matches"}], "neededTools": [],
        "statusHistory": [], "provenance": []}))
    .unwrap();
    let skill: SkillVersion = serde_json::from_value(json!({"chumId": chum.id, "name": "totals",
        "version": 2, "contentHash": skill_content_hash(&meta, &files).unwrap(), "status": "provisional",
        "meta": meta, "createdAt": 1}))
    .unwrap();
    s.repos.skills.put(&skill, &files).unwrap();
    let evidence = Arc::new(Evidence(Mutex::new(ReadinessEvidence {
        fixture_results: vec![fixture("a", "run-1"), fixture("b", "run-2")],
        run_outcomes: vec!["succeeded".into()],
        user_confirmed: false,
    })));
    let t = library_methods(LibraryDeps {
        lifecycle: None,
        tx: Arc::new(s.db.clone()),
        chums: s.repos.chums.clone(),
        skills: s.repos.skills.clone(),
        memories: s.repos.memories.clone(),
        audit: s.repos.audit.clone(),
        ids: s.ids.clone(),
        clock: s.clock.clone(),
        evidence: evidence.clone(),
        corrections: Arc::new(NoCorrections),
    });
    let r = json!({"chumId": chum.id, "name": "totals", "version": 2});

    // Two fixture cases: the gate names what is missing, and the user's confirmation is not enough.
    let detail = call(&t, "skill.inspect", r.clone()).await.unwrap();
    assert_eq!(detail["readiness"]["ready"], false);
    let Err(MethodError::Failed(e)) = call(&t, "skill.confirm", r.clone()).await else {
        panic!("confirmed without enough fixtures");
    };
    assert_eq!(e.code(), ErrorCode::FailedPrecondition);
    assert!(e.message().contains("3 fixture cases"), "{}", e.message());

    // A third case from another real run: inspection says it only needs the user, and confirming verifies it.
    evidence
        .0
        .lock()
        .unwrap()
        .fixture_results
        .push(fixture("c", "run-3"));
    let detail = call(&t, "skill.inspect", r.clone()).await.unwrap();
    assert_eq!(detail["readiness"]["ready"], true);
    assert_eq!(
        detail["readiness"]["missing"],
        json!(["the user has not confirmed"])
    );
    let verified = call(&t, "skill.confirm", r.clone()).await.unwrap();
    assert_eq!(verified["status"], "verified");
    let stored = s.repos.skills.get(&chum.id, "totals", 2).unwrap().unwrap();
    assert_eq!(stored.status, SkillStatus::Verified);
    let audit = s.repos.audit.list(None).unwrap();
    assert!(audit.iter().any(|a| a.what.as_str() == "skill.confirm"));

    // A failed run since the content changed blocks verification of another version.
    evidence.0.lock().unwrap().run_outcomes.push("failed".into());
    let mut other = stored.clone();
    other.version = SkillVersionNumber::new(3).unwrap();
    other.status = SkillStatus::Provisional;
    s.repos.skills.put(&other, &files).unwrap();
    let Err(MethodError::Failed(e)) = call(
        &t,
        "skill.confirm",
        json!({"chumId": chum.id, "name": "totals", "version": 3}),
    )
    .await
    else {
        panic!("confirmed despite a failed run");
    };
    assert!(e.message().contains("has failed"), "{}", e.message());
}
