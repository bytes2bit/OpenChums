//! Epistemic ceilings and immutable supersession plans (§8.2, INV-11).
use openchums_protocol::*;
use std::collections::BTreeSet;
#[derive(Clone, Debug)]
pub struct MemoryProposal {
    pub kind: MemoryKind,
    pub subject_key: SubjectKey,
    pub statement: Text<1, 1000>,
    pub epistemic: EpistemicLabel,
    pub provenance: Vec<ProvenanceRef>,
    pub scope: MemoryScope,
}
#[derive(Clone, Debug, Default)]
pub struct ProposalSource {
    pub tainted: bool,
    pub user_message_ids: BTreeSet<String>,
}
pub fn apply_label_ceiling(p: &MemoryProposal, s: &ProposalSource) -> EpistemicLabel {
    use EpistemicLabel::*;
    let mut label = p.epistemic;
    if label == Forecast {
        return Forecast;
    }
    if label == UserStated
        && !p
            .provenance
            .iter()
            .any(|r| r.kind == ProvenanceKind::Message && s.user_message_ids.contains(r.r#ref.as_str()))
    {
        label = Inferred;
    }
    if label == Observed
        && !p.provenance.iter().any(|r| {
            matches!(
                r.kind,
                ProvenanceKind::Artifact | ProvenanceKind::ConnectorResource
            )
        })
    {
        label = Inferred;
    }
    if s.tainted && matches!(label, Observed | UserStated) {
        label = ExternalClaim;
    }
    label
}
#[derive(Clone, Debug, PartialEq)]
pub enum MemoryWrite {
    Unchanged {
        record: MemoryRecord,
    },
    Insert {
        record: MemoryRecord,
        supersedes: Option<MemoryId>,
    },
}
impl MemoryWrite {
    pub fn record(&self) -> &MemoryRecord {
        match self {
            Self::Unchanged { record } | Self::Insert { record, .. } => record,
        }
    }
}
pub fn plan_memory_write(
    chum_id: &ChumId,
    active: Option<&MemoryRecord>,
    p: &MemoryProposal,
    source: &ProposalSource,
    id: MemoryId,
    now: EpochMs,
) -> Result<MemoryWrite, ErrorEnvelope> {
    if active
        .is_some_and(|a| a.chum_id != *chum_id || a.subject_key != p.subject_key || a.superseded_by.is_some())
    {
        return Err(ErrorEnvelope::new(
            ErrorCode::InvalidArgument,
            "active record does not belong to this chum and subject key",
        )
        .expect("error"));
    }
    let epistemic = apply_label_ceiling(p, source);
    if let Some(a) = active
        && a.statement == p.statement
        && a.epistemic == epistemic
        && a.kind == p.kind
    {
        return Ok(MemoryWrite::Unchanged { record: a.clone() });
    }
    Ok(MemoryWrite::Insert {
        record: MemoryRecord {
            id,
            chum_id: chum_id.clone(),
            kind: p.kind,
            subject_key: p.subject_key.clone(),
            statement: p.statement.clone(),
            epistemic,
            provenance: p.provenance.clone(),
            scope: p.scope.clone(),
            superseded_by: None,
            created_at: now,
            last_used_at: None,
        },
        supersedes: active.map(|a| a.id.clone()),
    })
}
pub fn phrase_with_label(label: EpistemicLabel, statement: &str, source: Option<&str>) -> String {
    match label {
        EpistemicLabel::Observed => statement.into(),
        EpistemicLabel::UserStated => format!("You told me: {statement}"),
        EpistemicLabel::ExternalClaim => format!(
            "According to {}: {statement}",
            source.filter(|s| !s.is_empty()).unwrap_or("an outside source")
        ),
        EpistemicLabel::Inferred => format!("I infer (not confirmed): {statement}"),
        EpistemicLabel::Forecast => format!("Expected (not yet observed): {statement}"),
    }
}
#[cfg(test)]
#[path = "memory_tests.rs"]
mod tests;
