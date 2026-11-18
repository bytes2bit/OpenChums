use super::*;
use crate::domain_test_helpers::*;
use serde_json::json;
fn proposal() -> MemoryProposal {
    MemoryProposal {
        kind: MemoryKind::Fact,
        subject_key: SubjectKey::new("report.daily.count").unwrap(),
        statement: Text::new("Twelve reports have arrived.").unwrap(),
        epistemic: EpistemicLabel::Observed,
        provenance: decode(json!([{"kind":"artifact","ref":"a".repeat(64)}])),
        scope: decode(json!("chum")),
    }
}
fn source(tainted: bool) -> ProposalSource {
    ProposalSource {
        tainted,
        user_message_ids: BTreeSet::from(["msg_000001".into()]),
    }
}
fn write(
    active: Option<&MemoryRecord>,
    p: &MemoryProposal,
    tainted: bool,
    n: u64,
) -> Result<MemoryWrite, ErrorEnvelope> {
    plan_memory_write(
        &ChumId::new("chum_000001").unwrap(),
        active,
        p,
        &source(tainted),
        MemoryId::new(format!("mem_{n:06}")).unwrap(),
        at(n as i64),
    )
}
#[test]
fn inv_11_taint_ceilings_preserve_forecast() {
    use EpistemicLabel::*;
    let mut p = proposal();
    assert_eq!(apply_label_ceiling(&p, &source(true)), ExternalClaim);
    p.epistemic = UserStated;
    p.provenance = decode(json!([{"kind":"message","ref":"msg_000001"}]));
    assert_eq!(apply_label_ceiling(&p, &source(true)), ExternalClaim);
    p.epistemic = Inferred;
    assert_eq!(apply_label_ceiling(&p, &source(true)), Inferred);
    p.epistemic = Forecast;
    assert_eq!(apply_label_ceiling(&p, &source(true)), Forecast);
}
#[test]
fn inv_11_labels_require_matching_provenance() {
    use EpistemicLabel::*;
    let mut p = proposal();
    p.epistemic = UserStated;
    p.provenance = decode(json!([{"kind":"message","ref":"msg_000001"}]));
    assert_eq!(apply_label_ceiling(&p, &source(false)), UserStated);
    p.provenance = decode(json!([{"kind":"message","ref":"msg_999999"}]));
    assert_eq!(apply_label_ceiling(&p, &source(false)), Inferred);
    p.epistemic = Observed;
    p.provenance = decode(json!([{"kind":"session","ref":"ses_000001"}]));
    assert_eq!(apply_label_ceiling(&p, &source(false)), Inferred);
    assert_eq!(apply_label_ceiling(&proposal(), &source(false)), Observed);
}
#[test]
fn sc_13_forecast_and_observation_spoken_distinctly() {
    use EpistemicLabel::*;
    assert!(phrase_with_label(Forecast, "12 reports today", None).starts_with("Expected"));
    assert_eq!(
        phrase_with_label(Observed, "Twelve reports have arrived.", None),
        "Twelve reports have arrived."
    );
    let all: BTreeSet<_> = [Observed, UserStated, ExternalClaim, Inferred, Forecast]
        .iter()
        .map(|l| phrase_with_label(*l, "x", None))
        .collect();
    assert_eq!(all.len(), 5);
    assert_eq!(
        phrase_with_label(ExternalClaim, "x", Some("the report")),
        "According to the report: x"
    );
}
#[test]
fn first_subject_record_is_inserted() {
    let w = write(None, &proposal(), false, 1).unwrap();
    assert!(matches!(w, MemoryWrite::Insert { supersedes: None, .. }));
}
#[test]
fn changed_statement_supersedes_active() {
    let first = write(None, &proposal(), false, 1).unwrap();
    let mut p = proposal();
    p.statement = Text::new("Thirteen reports have arrived.").unwrap();
    assert!(
        matches!(write(Some(first.record()),&p,false,2).unwrap(),MemoryWrite::Insert{supersedes:Some(id),..}if id.as_str()=="mem_000001")
    );
}
#[test]
fn identical_statement_label_kind_is_unchanged() {
    let first = write(None, &proposal(), false, 1).unwrap();
    let w = write(Some(first.record()), &proposal(), false, 3).unwrap();
    assert!(matches!(w, MemoryWrite::Unchanged { .. }));
    assert_eq!(w.record(), first.record());
}
#[test]
fn weaker_label_still_supersedes() {
    let first = write(None, &proposal(), false, 1).unwrap();
    assert!(
        matches!(write(Some(first.record()),&proposal(),true,4).unwrap(),MemoryWrite::Insert{record,..}if record.epistemic==EpistemicLabel::ExternalClaim)
    );
}
#[test]
fn rejects_wrong_chum_subject_or_inactive_record() {
    let first = write(None, &proposal(), false, 1).unwrap();
    let mut other = first.record().clone();
    other.chum_id = ChumId::new("chum_000002").unwrap();
    assert!(write(Some(&other), &proposal(), false, 5).is_err());
    other = first.record().clone();
    other.subject_key = SubjectKey::new("other.subject").unwrap();
    assert!(write(Some(&other), &proposal(), false, 5).is_err());
    other = first.record().clone();
    other.superseded_by = Some(MemoryId::new("mem_000099").unwrap());
    assert!(write(Some(&other), &proposal(), false, 5).is_err());
}

fn record(n: u32, scope: &str) -> MemoryRecord {
    decode(
        json!({"id":format!("mem_{n:06}"),"chumId":"chum_000001","kind":"fact",
        "subjectKey":format!("k.{n}"),"statement":format!("fact {n}"),"epistemic":"observed",
        "provenance":[{"kind":"session","ref":"ses_000001"}],"scope":scope,"createdAt":0}),
    )
}
fn responsibility() -> Responsibility {
    decode(
        json!({"id":"resp_000001","chumId":"chum_000001","title":"Daily report","description":"",
        "triggerIds":["trg_000001"],"skillNames":[]}),
    )
}
#[test]
fn retrieval_respects_scope_for_task_sessions_and_keeps_rank_order() {
    let mut t = task();
    let hits = vec![
        record(1, "chum"),
        record(2, "responsibility:resp_000001"),
        record(3, "skill:bank-reconcile"),
        record(4, "responsibility:resp_000002"),
        record(5, "skill:other"),
    ];
    let ids = |v: Vec<MemoryRecord>| v.into_iter().map(|m| m.id.to_string()).collect::<Vec<_>>();
    assert_eq!(
        ids(select_memories(hits.clone(), Some(&t), &[responsibility()])),
        ["mem_000001"]
    );
    t.trigger_id = Some(TriggerId::new("trg_000001").unwrap());
    t.skill_pin = Some(decode(json!({"name":"bank-reconcile","version":1})));
    assert_eq!(
        ids(select_memories(hits.clone(), Some(&t), &[responsibility()])),
        ["mem_000001", "mem_000002", "mem_000003"]
    );
    // A session without a task sees every scope of its Chum.
    assert_eq!(select_memories(hits.clone(), None, &[]).len(), 5);
    let mut superseded = record(6, "chum");
    superseded.superseded_by = Some(MemoryId::new("mem_000007").unwrap());
    assert!(select_memories(vec![superseded], None, &[]).is_empty());
    let many: Vec<_> = (10..60).map(|n| record(n, "chum")).collect();
    let chosen = select_memories(many, None, &[]);
    assert_eq!(chosen.len(), MEMORY_RETRIEVAL_LIMIT);
    assert_eq!(chosen[0].id.as_str(), "mem_000010");
}
#[test]
fn the_retrieval_query_comes_from_the_task_the_note_and_the_users_new_messages() {
    let t = task();
    let note = HandoffNote {
        goal: "Reconcile March".into(),
        state: "half done".into(),
        decisions: vec!["ignored".into()],
        open_questions: vec!["Is the fee expected?".into()],
    };
    let pending: Message = decode(json!({"id":"msg_000001","chumId":"chum_000001","seq":3,
        "sessionId":"ses_000001","role":"user","content":{"text":"Where do inputs arrive?"},"createdAt":0}));
    let q = memory_query(Some(&t), Some(&note), &[pending]);
    for part in [
        "Daily report",
        "Reconcile March",
        "Is the fee expected?",
        "Where do inputs arrive?",
    ] {
        assert!(q.contains(part), "{part} missing from {q}");
    }
    assert!(!q.contains("half done") && !q.contains("ignored"));
    assert_eq!(memory_query(None, None, &[]), "");
}
