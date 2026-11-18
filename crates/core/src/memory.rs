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
/// How many records a session's start-up packet retrieves; the memories budget trims further (§7.4).
pub const MEMORY_RETRIEVAL_LIMIT: usize = 12;
/// How many search hits are read before scope filtering, so records out of scope do not crowd out the rest.
pub const MEMORY_SEARCH_LIMIT: usize = 48;

/// What a session's memories are retrieved by (§8.2): its task's title, the note it continues and the
/// user's messages its first turn delivers. Empty when there is nothing to search by.
pub fn memory_query(task: Option<&Task>, handoff: Option<&HandoffNote>, pending: &[Message]) -> String {
    let mut parts: Vec<String> = vec![];
    if let Some(t) = task {
        parts.push(t.title.to_string());
    }
    if let Some(h) = handoff {
        parts.push(h.goal.clone());
        parts.extend(h.open_questions.iter().cloned());
    }
    parts.extend(pending.iter().map(crate::message_text));
    parts.join("\n")
}

/// Whether a record's scope lets this session see it (§8.1): `chum` always; `responsibility:<id>` for a task
/// fired by one of that responsibility's triggers; `skill:<name>` for a task pinned to that skill. Sessions
/// without a task (conversation, learning, maintenance) see every scope of their own Chum.
pub fn memory_in_scope(m: &MemoryRecord, task: Option<&Task>, responsibilities: &[Responsibility]) -> bool {
    let scope = m.scope.as_str();
    let Some(task) = task else { return true };
    if scope == "chum" {
        return true;
    }
    if let Some(id) = scope.strip_prefix("responsibility:") {
        return task.trigger_id.as_ref().is_some_and(|trigger| {
            responsibilities
                .iter()
                .any(|r| r.id.as_str() == id && r.trigger_ids.contains(trigger))
        });
    }
    if let Some(name) = scope.strip_prefix("skill:") {
        return task.skill_pin.as_ref().is_some_and(|p| p.name.as_str() == name);
    }
    false
}

/// The records a session starts with: active search hits for [`memory_query`], in scope, in rank order,
/// at most [`MEMORY_RETRIEVAL_LIMIT`]. Superseded records never appear (the store searches active ones).
pub fn select_memories(
    hits: Vec<MemoryRecord>,
    task: Option<&Task>,
    responsibilities: &[Responsibility],
) -> Vec<MemoryRecord> {
    hits.into_iter()
        .filter(|m| m.superseded_by.is_none() && memory_in_scope(m, task, responsibilities))
        .take(MEMORY_RETRIEVAL_LIMIT)
        .collect()
}

#[cfg(test)]
#[path = "memory_tests.rs"]
mod tests;
