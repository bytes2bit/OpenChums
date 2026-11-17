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
