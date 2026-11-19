//! Skill readiness, lifecycle and task pinning (§9.2, D-14, INV-10).
use crate::{PortResult, SessionRepository};
use openchums_protocol::*;
use std::collections::{BTreeMap, BTreeSet};
/// One fixture case run against a version (§9.1, D-14, ADR-0054): each declared check's status
/// (`pass`, `fail` or `not_run`) and whether every output equals the case's expected file.
#[derive(Clone, Debug)]
pub struct FixtureResult {
    pub case_id: String,
    /// The real run the case was taken from, as the case declares it.
    pub source_run_id: String,
    pub checks: BTreeMap<String, String>,
    pub expected_matched: bool,
}
#[derive(Clone, Debug, Default)]
pub struct ReadinessEvidence {
    pub fixture_results: Vec<FixtureResult>,
    pub run_outcomes: Vec<String>,
    pub user_confirmed: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Readiness {
    pub ready: bool,
    pub missing: Vec<String>,
}
pub const MIN_VERIFIED_FIXTURES: usize = 3;
pub fn readiness(skill: &SkillVersion, e: &ReadinessEvidence) -> Readiness {
    let mut missing = vec![];
    let declared: Vec<_> = skill.meta.checks.iter().map(|c| c.name.as_str()).collect();
    if declared.is_empty() {
        missing.push("the skill declares no checks".into());
    }
    let passing: Vec<_> = e
        .fixture_results
        .iter()
        .filter(|f| {
            !declared.is_empty()
                && f.expected_matched
                && declared
                    .iter()
                    .all(|c| f.checks.get(*c).is_some_and(|s| s == "pass"))
        })
        .collect();
    let runs: BTreeSet<_> = passing.iter().map(|f| &f.source_run_id).collect();
    let cases: BTreeSet<_> = passing.iter().map(|f| &f.case_id).collect();
    let have = runs.len().min(cases.len());
    if have < MIN_VERIFIED_FIXTURES {
        missing.push(format!("all checks must pass on {MIN_VERIFIED_FIXTURES} fixture cases from distinct real runs (have {have})"));
    }
    if e.run_outcomes.iter().any(|s| s == "failed") {
        missing.push("a run of this version has failed".into());
    }
    if !e.user_confirmed {
        missing.push("the user has not confirmed".into());
    }
    Readiness {
        ready: missing.is_empty(),
        missing,
    }
}
pub const SKILL_TRANSITIONS: &[(SkillStatus, &[SkillStatus])] = &[
    (
        SkillStatus::Draft,
        &[SkillStatus::Provisional, SkillStatus::Retired],
    ),
    (
        SkillStatus::Provisional,
        &[SkillStatus::Verified, SkillStatus::Retired],
    ),
    (SkillStatus::Verified, &[SkillStatus::Retired]),
    (SkillStatus::Retired, &[]),
];
pub fn transition_skill(
    skill: &SkillVersion,
    to: SkillStatus,
    at: EpochMs,
    evidence: Option<&ReadinessEvidence>,
) -> Result<SkillVersion, ErrorEnvelope> {
    if !SKILL_TRANSITIONS
        .iter()
        .any(|(f, t)| *f == skill.status && t.contains(&to))
    {
        return Err(ErrorEnvelope::new(
            ErrorCode::FailedPrecondition,
            format!(
                "skill {}@{} cannot move from {} to {}",
                skill.name,
                skill.version.get(),
                crate::enum_name(&skill.status),
                crate::enum_name(&to)
            ),
        )
        .expect("error"));
    }
    if to == SkillStatus::Verified {
        let r = evidence.map_or(
            Readiness {
                ready: false,
                missing: vec!["no readiness evidence".into()],
            },
            |e| readiness(skill, e),
        );
        if !r.ready {
            return Err(ErrorEnvelope::new(
                ErrorCode::FailedPrecondition,
                format!("not ready for verification: {}", r.missing.join("; ")),
            )
            .expect("error")
            .with_details(
                serde_json::json!({"missing":r.missing})
                    .as_object()
                    .expect("object")
                    .clone(),
            ));
        }
    }
    let mut next = skill.clone();
    next.status = to;
    next.meta.status_history.push(SkillStatusEntry {
        status: to,
        at,
        note: None,
    });
    Ok(next)
}
/// The model proposes content only. The runtime supplies version, state and ownership.
pub struct DraftSkillRequest {
    pub name: SkillName,
    pub instructions: Text<1, 64000>,
    pub meta: SkillMeta,
    pub files: BTreeMap<String, String>,
}

/// The root identifies a lesson across engine rebuilds and session rotations.
pub fn active_lesson(sessions: &dyn SessionRepository, id: &SessionId) -> PortResult<Session> {
    let error = || {
        ErrorEnvelope::new(
            ErrorCode::FailedPrecondition,
            "Drafts can be edited or tried only in their active learning session.",
        )
        .expect("plain message")
    };
    let mut session = sessions
        .get(id)?
        .filter(|s| s.kind == SessionKind::Learning && s.state == SessionState::Active)
        .ok_or_else(error)?;
    if sessions.get_foreground(&session.chum_id)?.as_ref() != Some(id) {
        return Err(error());
    }
    while let Some(previous) = &session.previous_session_id {
        let parent = sessions
            .get(previous)?
            .filter(|p| p.kind == SessionKind::Learning && p.chum_id == session.chum_id)
            .ok_or_else(error)?;
        session = parent;
    }
    Ok(session)
}

pub fn lesson_owns_draft(root: &Session, skill: &SkillVersion) -> bool {
    skill.chum_id == root.chum_id
        && skill.status == SkillStatus::Draft
        && skill
            .meta
            .provenance
            .first()
            .is_some_and(|p| p.kind == ProvenanceKind::Session && p.r#ref.as_str() == root.id.as_str())
}

#[derive(Clone, Debug, PartialEq)]
pub enum RunMode {
    Learning { learning_skill: String },
    Attended,
    Unattended,
}
pub fn may_run(s: &SkillVersion, m: &RunMode) -> Result<bool, ErrorEnvelope> {
    let refuse = |msg| Err(ErrorEnvelope::new(ErrorCode::FailedPrecondition, msg).expect("error"));
    match s.status {
        SkillStatus::Retired => refuse(format!("{}@{} is retired", s.name, s.version.get())),
        SkillStatus::Draft => {
            if matches!(m,RunMode::Learning{learning_skill} if learning_skill==s.name.as_str()) {
                Ok(true)
            } else {
                refuse(format!(
                    "{}@{} is a draft and runs only inside its learning session",
                    s.name,
                    s.version.get()
                ))
            }
        }
        SkillStatus::Provisional => {
            if *m == RunMode::Unattended {
                refuse(format!(
                    "{}@{} is provisional: it runs only while you watch. Verify it to let it run on its own.",
                    s.name,
                    s.version.get()
                ))
            } else {
                Ok(true)
            }
        }
        SkillStatus::Verified => Ok(true),
    }
}
pub fn select_version<'a>(
    versions: &'a [SkillVersion],
    name: &str,
    mode: &RunMode,
) -> Option<&'a SkillVersion> {
    versions
        .iter()
        .filter(|v| v.name.as_str() == name && may_run(v, mode).is_ok())
        .reduce(|best, next| if next.version > best.version { next } else { best })
}
#[derive(Clone, Debug)]
pub struct SkillHandoff {
    pub reason: String,
    pub at: EpochMs,
}
pub fn repin_task(
    task: &Task,
    pin: &SkillPin,
    handoff: Option<&SkillHandoff>,
) -> Result<Task, ErrorEnvelope> {
    if let Some(old) = &task.skill_pin
        && old != pin
        && handoff.is_none()
    {
        return Err(ErrorEnvelope::new(
            ErrorCode::FailedPrecondition,
            format!(
                "task {} is pinned to {}@{}; switching needs an explicit handoff",
                task.id,
                old.name,
                old.version.get()
            ),
        )
        .expect("error"));
    }
    let mut next = task.clone();
    next.skill_pin = Some(pin.clone());
    if let Some(h) = handoff {
        next.updated_at = h.at;
    }
    Ok(next)
}
#[cfg(test)]
#[path = "skill_tests.rs"]
mod tests;
