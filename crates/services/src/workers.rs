//! The runtime's answer to a worker run (ADR-0052): facts from the store, the `core` table's decision,
//! and an audit entry naming the row that decided, for every run asked for.
use openchums_core::*;
use openchums_protocol::*;
use std::sync::Arc;

pub struct WorkerGateDeps {
    pub chums: Arc<dyn ChumRepository>,
    pub sessions: Arc<dyn SessionRepository>,
    pub audit: Arc<dyn AuditLog>,
    pub ids: Arc<dyn IdGen>,
    pub clock: Arc<dyn Clock>,
    /// Whether the whole runtime is paused (§10.7).
    pub runtime_paused: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    /// Worker runs one task may start; `None` for no limit.
    pub runs_per_task: Option<u64>,
}

/// One run the runtime is asked to decide.
#[derive(Clone, Debug)]
pub struct WorkerRequest {
    pub session_id: SessionId,
    pub origin: WorkerOrigin,
    /// Whether the engine confines workers to the workspace (`workersEnforced`, ADR-0040).
    pub confined: bool,
    pub command: Vec<String>,
    /// For a skill step: the pinned version, what the runtime knows of it, and the planned files.
    pub skill: Option<(SkillPin, WorkerSkillFacts)>,
    pub files: Vec<(String, Sha256)>,
}

pub struct WorkerGate {
    d: WorkerGateDeps,
}

fn internal(message: &str) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::Internal, message).expect("static error")
}

fn text(value: &str) -> Text<0, 512> {
    let mut end = value.len().min(512);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    Text::new(&value[..end]).expect("bounded text")
}

impl WorkerGate {
    pub fn new(d: WorkerGateDeps) -> Arc<Self> {
        Arc::new(Self { d })
    }

    /// Decides one run with the table and records the decision before anything runs.
    pub fn decide(&self, r: &WorkerRequest) -> PortResult<WorkerDecision> {
        let session = self
            .d
            .sessions
            .get(&r.session_id)?
            .ok_or_else(|| internal("The session asking for a worker run was not found."))?;
        let chum_paused = self.d.chums.get(&session.chum_id)?.is_none_or(|c| c.paused);
        let paused = chum_paused || self.d.runtime_paused.as_ref().is_some_and(|p| p());
        let runs_left = match (self.d.runs_per_task, &session.task_id) {
            (Some(limit), Some(task)) => Some(limit.saturating_sub(self.runs_used(task)?)),
            _ => None,
        };
        let facts = WorkerRunFacts {
            origin: r.origin,
            effect: worker_effect(r.confined),
            paused,
            runs_left,
            skill: r.skill.as_ref().map(|(_, s)| s.clone()),
            run_hash: worker_run_hash(&r.command, r.skill.as_ref().map(|(p, _)| p), &r.files),
        };
        let decision = decide_worker_run(&facts);
        self.record(&session, r, &decision)?;
        Ok(decision)
    }

    /// Runs this task's sessions were allowed to start.
    fn runs_used(&self, task: &TaskId) -> PortResult<u64> {
        let allowed = self.d.audit.list(Some(&AuditFilter {
            what: Some(worker_audit_verb(WorkerVerdict::Allow).into()),
            since: None,
        }))?;
        Ok(allowed
            .iter()
            .filter(|e| e.refs.get("task").is_some_and(|t| t.as_str() == task.as_str()))
            .count() as u64)
    }

    fn record(&self, session: &Session, r: &WorkerRequest, d: &WorkerDecision) -> PortResult<()> {
        let mut refs = std::collections::BTreeMap::new();
        refs.insert("session".to_owned(), text(session.id.as_str()));
        if let Some(task) = &session.task_id {
            refs.insert("task".to_owned(), text(task.as_str()));
        }
        refs.insert("rule".to_owned(), text(d.rule));
        refs.insert("reason".to_owned(), text(&d.reason));
        refs.insert(
            "origin".to_owned(),
            text(match r.origin {
                WorkerOrigin::SkillStep => "skill_step",
                WorkerOrigin::Command => "command",
                WorkerOrigin::FixtureStep => "fixture_step",
            }),
        );
        if let Some((pin, _)) = &r.skill {
            refs.insert(
                "skill".to_owned(),
                text(&format!("{}@{}", pin.name, pin.version.get())),
            );
        }
        self.d.audit.append(&AuditEntry {
            id: self
                .d
                .ids
                .next()
                .map_err(|_| internal("An audit id could not be generated."))?,
            at: self.d.clock.now(),
            actor: AuditActor {
                kind: AuditActorKind::Runtime,
                id: None,
            },
            what: AuditVerb::new(worker_audit_verb(d.verdict)).map_err(|_| internal("audit verb"))?,
            refs,
            hashes: vec![d.run_hash.clone()],
        })
    }

    /// Answers the engine's approval requests for one session's turn. Only an allowing row runs the
    /// worker; anything the runtime cannot decide or record is declined.
    pub fn approval_handler(self: &Arc<Self>, session_id: SessionId, confined: bool) -> ApprovalHandler {
        let gate = self.clone();
        Arc::new(move |event| {
            let gate = gate.clone();
            let session_id = session_id.clone();
            Box::pin(async move {
                let EngineEvent::ApprovalRequest { kind, summary, .. } = event else {
                    return ApprovalDecision::Deny;
                };
                if kind != EngineApprovalKind::Exec {
                    return ApprovalDecision::Deny;
                }
                // The bridge describes the command it would run; the request carries no other form.
                let request = WorkerRequest {
                    session_id,
                    origin: WorkerOrigin::Command,
                    confined,
                    command: vec![summary],
                    skill: None,
                    files: vec![],
                };
                match gate.decide(&request) {
                    Ok(d) if d.verdict == WorkerVerdict::Allow => ApprovalDecision::Approve,
                    _ => ApprovalDecision::Deny,
                }
            })
        })
    }
}
