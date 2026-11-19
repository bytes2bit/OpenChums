//! When the runtime lets a sandboxed worker run (ADR-0052): an ordered table of rows over the run's facts.
//!
//! A worker runs a program in the task workspace (ADR-0040). Each row names the facts it matches and a
//! verdict; the first matching row decides, and the decision names that row and why. The rows are a
//! constant here, so nothing a skill, memory, connector or model says can add or widen one (INV-04).
//! A new mode (an owner-enabled auto-approve, say) is a new fact and a new row, not a new runner.
use crate::*;
use openchums_protocol::*;
use serde_json::json;

/// Who asked for the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerOrigin {
    /// A step of the task's pinned skill, planned and started by the runtime's skill runner.
    SkillStep,
    /// A command the model composed (`builtin.exec`).
    Command,
    /// A step of a skill version run on one of its own fixture cases, planned and started by the
    /// runtime's fixture runner (ADR-0054). Its outputs are compared with the case's expected files and
    /// never stored or published.
    FixtureStep,
}

/// The run's skill, when it is a skill step.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkerSkillFacts {
    pub status: SkillStatus,
    /// `None` when the version may run in this mode (§9.2), else the plain-language reason it may not.
    pub refused: Option<String>,
    /// Whether every staged file still has the pinned version's bytes (INV-10).
    pub intact: bool,
}

/// What the runtime knows about one requested run. Every fact comes from the store or from the
/// runtime's own plan, never from the model's words.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkerRunFacts {
    pub origin: WorkerOrigin,
    /// The widest effect the run can have (§10.1): `internal` when the engine confines workers to the
    /// workspace, wider when it cannot say so.
    pub effect: EffectClass,
    /// The runtime or the Chum is paused (§10.7).
    pub paused: bool,
    /// Worker runs this task may still start (§15.2); `None` when no limit applies.
    pub runs_left: Option<u64>,
    pub skill: Option<WorkerSkillFacts>,
    /// What the run is: its command and staged inputs. A later user approval binds to it (INV-03).
    pub run_hash: Sha256,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerVerdict {
    Allow,
    /// Needs the user's decision on this run's hash before it starts.
    Ask,
    Deny,
}

/// What one row asks of the facts; `None` matches anything.
#[derive(Clone, Copy, Debug, Default)]
pub struct WorkerMatch {
    pub origin: Option<WorkerOrigin>,
    /// The run's effect is one of these.
    pub effects: Option<&'static [EffectClass]>,
    pub paused: Option<bool>,
    /// Whether the task has worker runs left.
    pub runs_left: Option<bool>,
    /// Whether the skill may run in this mode.
    pub skill_may_run: Option<bool>,
    pub skill_intact: Option<bool>,
}

#[derive(Clone, Copy, Debug)]
pub struct WorkerRule {
    pub id: &'static str,
    pub when: WorkerMatch,
    pub verdict: WorkerVerdict,
    pub why: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkerDecision {
    pub verdict: WorkerVerdict,
    /// The row that matched.
    pub rule: &'static str,
    /// Plain language, for the model, the user and the audit log.
    pub reason: String,
    pub run_hash: Sha256,
}

/// Effects outside the workspace. A worker never has one: those go through the gateway (INV-01).
pub const OUTSIDE_WORKSPACE: &[EffectClass] = &[
    EffectClass::Egress,
    EffectClass::ExternalReversible,
    EffectClass::ExternalIrreversible,
];

const ANY: WorkerMatch = WorkerMatch {
    origin: None,
    effects: None,
    paused: None,
    runs_left: None,
    skill_may_run: None,
    skill_intact: None,
};

/// The table, in evaluation order. The last row matches everything.
pub const WORKER_POLICY: &[WorkerRule] = &[
    WorkerRule {
        id: "paused",
        when: WorkerMatch {
            paused: Some(true),
            ..ANY
        },
        verdict: WorkerVerdict::Deny,
        why: "The runtime or this Chum is paused.",
    },
    WorkerRule {
        id: "outside-workspace",
        when: WorkerMatch {
            effects: Some(OUTSIDE_WORKSPACE),
            ..ANY
        },
        verdict: WorkerVerdict::Deny,
        why: "Workers may change only the task workspace; anything outside goes through the gateway.",
    },
    WorkerRule {
        id: "budget",
        when: WorkerMatch {
            runs_left: Some(false),
            ..ANY
        },
        verdict: WorkerVerdict::Deny,
        why: "This task has used its worker runs.",
    },
    WorkerRule {
        id: "skill-changed",
        when: WorkerMatch {
            origin: Some(WorkerOrigin::SkillStep),
            skill_intact: Some(false),
            ..ANY
        },
        verdict: WorkerVerdict::Deny,
        why: "The staged skill files differ from the pinned version.",
    },
    WorkerRule {
        id: "skill-not-runnable",
        when: WorkerMatch {
            origin: Some(WorkerOrigin::SkillStep),
            skill_may_run: Some(false),
            ..ANY
        },
        verdict: WorkerVerdict::Deny,
        why: "The pinned skill may not run here.",
    },
    WorkerRule {
        id: "skill-step",
        when: WorkerMatch {
            origin: Some(WorkerOrigin::SkillStep),
            skill_may_run: Some(true),
            skill_intact: Some(true),
            ..ANY
        },
        verdict: WorkerVerdict::Allow,
        why: "A step of the task's pinned skill, unchanged since it was stored.",
    },
    WorkerRule {
        id: "fixture-changed",
        when: WorkerMatch {
            origin: Some(WorkerOrigin::FixtureStep),
            skill_intact: Some(false),
            ..ANY
        },
        verdict: WorkerVerdict::Deny,
        why: "The staged skill files differ from the version under test.",
    },
    WorkerRule {
        id: "fixture-step",
        when: WorkerMatch {
            origin: Some(WorkerOrigin::FixtureStep),
            skill_intact: Some(true),
            ..ANY
        },
        verdict: WorkerVerdict::Allow,
        why: "A step of a stored skill version on one of its own fixture cases; nothing it writes leaves the workspace.",
    },
    WorkerRule {
        id: "model-command",
        when: WorkerMatch {
            origin: Some(WorkerOrigin::Command),
            ..ANY
        },
        verdict: WorkerVerdict::Deny,
        why: "Commands the model composes run only as steps of a skill; approving a single run is not available yet.",
    },
    WorkerRule {
        id: "default",
        when: ANY,
        verdict: WorkerVerdict::Deny,
        why: "No rule allows this run.",
    },
];

/// Whether a row's conditions all hold.
pub fn worker_rule_matches(m: &WorkerMatch, f: &WorkerRunFacts) -> bool {
    let skill_may_run = f.skill.as_ref().map(|s| s.refused.is_none());
    let skill_intact = f.skill.as_ref().map(|s| s.intact);
    m.origin.is_none_or(|o| o == f.origin)
        && m.effects.is_none_or(|e| e.contains(&f.effect))
        && m.paused.is_none_or(|p| p == f.paused)
        && m.runs_left
            .is_none_or(|want| want == f.runs_left.is_none_or(|n| n > 0))
        && m.skill_may_run.is_none_or(|want| skill_may_run == Some(want))
        && m.skill_intact.is_none_or(|want| skill_intact == Some(want))
}

/// Evaluates `table` in order; the first matching row decides. A table with no matching row denies.
pub fn decide_worker_run_with(table: &[WorkerRule], f: &WorkerRunFacts) -> WorkerDecision {
    let Some(rule) = table.iter().find(|r| worker_rule_matches(&r.when, f)) else {
        return WorkerDecision {
            verdict: WorkerVerdict::Deny,
            rule: "default",
            reason: "No rule allows this run.".into(),
            run_hash: f.run_hash.clone(),
        };
    };
    let reason = match (rule.id, &f.skill) {
        (
            "skill-not-runnable",
            Some(WorkerSkillFacts {
                refused: Some(why), ..
            }),
        ) => why.clone(),
        _ => rule.why.to_owned(),
    };
    WorkerDecision {
        verdict: rule.verdict,
        rule: rule.id,
        reason,
        run_hash: f.run_hash.clone(),
    }
}

/// Decides one run with [`WORKER_POLICY`].
pub fn decide_worker_run(f: &WorkerRunFacts) -> WorkerDecision {
    decide_worker_run_with(WORKER_POLICY, f)
}

/// The effect a worker run can have: confined runs change only the workspace.
pub fn worker_effect(confined: bool) -> EffectClass {
    if confined {
        EffectClass::Internal
    } else {
        EffectClass::ExternalIrreversible
    }
}

/// Worker runs one task may start (§15.2, ADR-0052).
pub const DEFAULT_WORKER_RUNS_PER_TASK: u64 = 50;

/// The hash a decision and any later approval bind to: the command, and for a skill step the skill
/// version and the bytes of the files it was planned from.
pub fn worker_run_hash(command: &[String], skill: Option<&SkillPin>, files: &[(String, Sha256)]) -> Sha256 {
    hash_canonical(&json!({
        "command": command,
        "skill": skill,
        "files": files.iter().map(|(p, h)| json!([p, h])).collect::<Vec<_>>(),
    }))
}

/// The audit verb for a decision.
pub fn worker_audit_verb(v: WorkerVerdict) -> &'static str {
    match v {
        WorkerVerdict::Allow => "worker.allowed",
        WorkerVerdict::Ask => "worker.asked",
        WorkerVerdict::Deny => "worker.denied",
    }
}

#[cfg(test)]
#[path = "worker_policy_tests.rs"]
mod tests;
