//! The skill runner (§9.1, §14.1, INV-10, INV-12, ADR-0053): stages the task's pinned skill in its
//! workspace, runs its checks and script as sandboxed worker steps the policy table allowed
//! (ADR-0052), stores the outputs with their provenance, and stops the task when a step fails.
use crate::{SessionManager, WorkerGate, WorkerRequest};
use openchums_core::*;
use openchums_protocol::*;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

pub struct SkillRunnerDeps {
    pub tx: Arc<dyn Transactor>,
    pub sessions: Arc<dyn SessionRepository>,
    pub tasks: Arc<dyn TaskRepository>,
    pub leases: Arc<dyn LeaseRepository>,
    pub skills: Arc<dyn SkillStore>,
    pub artifacts: Arc<dyn ArtifactStore>,
    pub audit: Arc<dyn AuditLog>,
    pub ids: Arc<dyn IdGen>,
    pub clock: Arc<dyn Clock>,
    pub manager: Arc<SessionManager>,
    pub gate: Arc<WorkerGate>,
}

pub struct SkillRunner {
    d: SkillRunnerDeps,
}

/// The largest output a run stores as an artifact.
pub const MAX_SKILL_OUTPUT_BYTES: u64 = 8 * 1024 * 1024;

fn internal(message: &str) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::Internal, message).expect("static error")
}

fn refused(reason: impl Into<String>) -> SkillRunOutcome {
    SkillRunOutcome::Refused {
        reason: reason.into(),
    }
}

fn bounded(value: &str) -> Text<0, 512> {
    let mut end = value.len().min(512);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    Text::new(&value[..end]).expect("bounded text")
}

/// A workspace-relative path on this host.
fn host_path(workspace: &Path, relative: &str) -> PathBuf {
    relative
        .split('/')
        .fold(workspace.to_path_buf(), |p, c| p.join(c))
}

/// The bytes of a regular file that really lies inside the workspace (no link leads out of it).
fn read_inside(workspace: &Path, relative: &str, limit: u64) -> Result<Vec<u8>, &'static str> {
    let path = host_path(workspace, relative);
    let root = workspace.canonicalize().map_err(|_| "missing")?;
    let real = path.canonicalize().map_err(|_| "missing")?;
    if !real.starts_with(&root) {
        return Err("outside");
    }
    let meta = std::fs::metadata(&real).map_err(|_| "missing")?;
    if !meta.is_file() {
        return Err("missing");
    }
    if meta.len() > limit {
        return Err("large");
    }
    std::fs::read(&real).map_err(|_| "missing")
}

struct Run {
    session: Session,
    task: Task,
    skill: SkillVersion,
    plan: SkillRunPlan,
    workspace: PathBuf,
    record_id: AuditId,
}

impl SkillRunner {
    pub fn new(d: SkillRunnerDeps) -> Arc<Self> {
        Arc::new(Self { d })
    }

    pub async fn run(&self, session_id: &SessionId, request: SkillRunRequest) -> PortResult<SkillRunOutcome> {
        let run = match self.prepare(session_id, &request)? {
            Ok(run) => run,
            Err(outcome) => return Ok(outcome),
        };
        let input_hashes = match self.hash_inputs(&run) {
            Ok(h) => h,
            Err(outcome) => return Ok(outcome),
        };
        if let Err(e) = self.stage(&run) {
            return Ok(refused(e));
        }
        let confined = self.d.manager.workers_confined().await?;
        let refusal = may_run(&run.skill, &session_run_mode(run.session.kind, Some(&run.task)))
            .err()
            .map(|e| e.message().to_owned());
        let mut passed = vec![];
        // The outputs as the script wrote them; checks after it may read them but not change them.
        let mut written: Vec<(String, Vec<u8>)> = vec![];
        for step in &run.plan.steps {
            let request = WorkerRequest {
                session_id: run.session.id.clone(),
                origin: WorkerOrigin::SkillStep,
                confined,
                command: step.command.clone(),
                skill: Some((
                    run.plan.pin.clone(),
                    WorkerSkillFacts {
                        status: run.skill.status,
                        refused: refusal.clone(),
                        intact: self.intact(&run),
                    },
                )),
                files: run.plan.files.clone(),
            };
            let decision = self.d.gate.decide(&request)?;
            if decision.verdict != WorkerVerdict::Allow {
                self.record(&run, "skill.run_refused", Some(&decision.reason), vec![])?;
                return Ok(refused(decision.reason));
            }
            let out = match self
                .d
                .manager
                .run_worker(&run.session.id, step.command.clone())
                .await
            {
                Ok(out) => out,
                Err(e) => {
                    let reason = format!("The worker could not run: {}", e.message());
                    self.record(&run, "skill.run_refused", Some(&reason), vec![])?;
                    return Ok(refused(reason));
                }
            };
            if let Some(reason) = skill_step_failure(&run.skill, step, &out) {
                return self.fail(&run, reason, input_hashes);
            }
            match &step.kind {
                SkillStepKind::Check { name, .. } => passed.push(name.clone()),
                SkillStepKind::Script => match self.read_outputs(&run) {
                    Ok(o) => written = o,
                    Err(reason) => return self.fail(&run, reason, input_hashes),
                },
            }
        }
        match self.read_outputs(&run) {
            Ok(now) if now == written => {}
            Ok(_) => {
                let reason = "An output changed while it was being checked.".to_owned();
                return self.fail(&run, reason, input_hashes);
            }
            Err(reason) => return self.fail(&run, reason, input_hashes),
        }
        let mut outputs = vec![];
        let stored = written;
        // Outputs are stored only once every one of them exists.
        let tainted = self.d.sessions.get(&run.session.id)?.is_some_and(|s| s.tainted);
        let provenance = skill_run_provenance(&run.plan, &input_hashes, Some(&run.task.id), tainted);
        for (name, bytes) in stored {
            let artifact = self.d.artifacts.put(
                &run.session.chum_id,
                &bytes,
                &ArtifactMetadata {
                    media_type: MediaType::new(output_media_type(&name)).expect("known media type"),
                    provenance: provenance.clone(),
                    created_at: self.d.clock.now(),
                },
            )?;
            outputs.push((name, artifact.sha256));
        }
        let mut hashes = input_hashes;
        hashes.push(run.plan.script_hash.clone());
        hashes.extend(outputs.iter().map(|(_, h)| h.clone()));
        self.record(&run, "skill.ran", None, hashes)?;
        Ok(SkillRunOutcome::Succeeded {
            run_dir: run.plan.run_dir.clone(),
            outputs,
            checks: passed,
        })
    }

    /// Everything a run needs from the store and the plan; a refusal when it cannot start.
    fn prepare(
        &self,
        session_id: &SessionId,
        request: &SkillRunRequest,
    ) -> PortResult<Result<Run, SkillRunOutcome>> {
        let Some(session) = self.d.sessions.get(session_id)? else {
            return Ok(Err(refused("Your session was not found.")));
        };
        let Some(workspace) = self.d.manager.workspace(session_id) else {
            return Ok(Err(refused("Your session is not running.")));
        };
        let Some(task_id) = &session.task_id else {
            return Ok(Err(refused(
                "Skills run inside a task, and this session has none.",
            )));
        };
        let Some(task) = self
            .d
            .tasks
            .get(task_id)?
            .filter(|t| t.chum_id == session.chum_id)
        else {
            return Ok(Err(refused("Your task was not found.")));
        };
        if task.owner_session_id.as_ref() != Some(session_id) || task.state != TaskState::Running {
            return Ok(Err(refused("This session does not run the task now.")));
        }
        let Some(pin) = task.skill_pin.clone() else {
            return Ok(Err(refused("Your task has no pinned skill.")));
        };
        let Some(skill) = self
            .d
            .skills
            .get(&session.chum_id, pin.name.as_str(), pin.version.get())?
        else {
            return Ok(Err(refused(format!(
                "The pinned skill {}@{} was not found.",
                pin.name,
                pin.version.get()
            ))));
        };
        let files = self
            .d
            .skills
            .files(&session.chum_id, pin.name.as_str(), pin.version.get())?;
        let record_id: AuditId = self
            .d
            .ids
            .next()
            .map_err(|_| internal("A run id could not be generated."))?;
        let run_id = format!("run_{}", &record_id.as_str()["audit_".len()..]);
        let plan = match plan_skill_run(&skill, &files, &request.inputs, &run_id) {
            Ok(p) => p,
            Err(e) => return Ok(Err(refused(e.message()))),
        };
        Ok(Ok(Run {
            session,
            task,
            skill,
            plan,
            workspace,
            record_id,
        }))
    }

    /// Every declared output, as written now; the reason when one is missing or too large.
    fn read_outputs(&self, run: &Run) -> Result<Vec<(String, Vec<u8>)>, String> {
        run.plan
            .outputs
            .iter()
            .map(
                |(name, path)| match read_inside(&run.workspace, path, MAX_SKILL_OUTPUT_BYTES) {
                    Ok(bytes) => Ok((name.clone(), bytes)),
                    Err("large") => Err(format!("The output \"{name}\" is larger than 8 MiB.")),
                    Err(_) => Err(format!(
                        "The script of {}@{} did not write its output \"{name}\".",
                        run.skill.name,
                        run.skill.version.get()
                    )),
                },
            )
            .collect()
    }

    /// The bound inputs' hashes, taken before anything runs (§14.1 step 7).
    fn hash_inputs(&self, run: &Run) -> Result<Vec<Sha256>, SkillRunOutcome> {
        run.plan
            .inputs
            .iter()
            .map(|(name, path)| {
                read_inside(&run.workspace, path, u64::MAX)
                    .map(sha256_hex)
                    .map_err(|why| {
                        refused(match why {
                            "outside" => {
                                format!("The input \"{name}\" ({path}) leads outside the task workspace.")
                            }
                            _ => {
                                format!("The input \"{name}\" ({path}) is not a file in the task workspace.")
                            }
                        })
                    })
            })
            .collect()
    }

    /// Writes the pinned version's files, as the store verified them, into the run's folder.
    fn stage(&self, run: &Run) -> Result<(), String> {
        let cannot = |_| "The skill could not be staged in the task workspace.".to_owned();
        let skill_dir = host_path(&run.workspace, &run.plan.skill_dir);
        std::fs::create_dir_all(&skill_dir).map_err(cannot)?;
        std::fs::create_dir_all(host_path(&run.workspace, &format!("{}/out", run.plan.run_dir)))
            .map_err(cannot)?;
        for (path, _) in &run.plan.files {
            let bytes = self
                .d
                .skills
                .read_file(
                    &run.session.chum_id,
                    run.plan.pin.name.as_str(),
                    run.plan.pin.version.get(),
                    path,
                )
                .map_err(|e| e.message().to_owned())?;
            let target = host_path(&skill_dir, path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(cannot)?;
            }
            std::fs::write(&target, bytes).map_err(cannot)?;
            #[cfg(unix)]
            if path.starts_with("scripts/") {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).map_err(cannot)?;
            }
        }
        Ok(())
    }

    /// Whether every staged file still has the stored bytes (INV-10).
    fn intact(&self, run: &Run) -> bool {
        let skill_dir = host_path(&run.workspace, &run.plan.skill_dir);
        run.plan.files.iter().all(|(path, hash)| {
            std::fs::symlink_metadata(host_path(&skill_dir, path)).is_ok_and(|m| m.is_file())
                && std::fs::read(host_path(&skill_dir, path)).is_ok_and(|b| &sha256_hex(b) == hash)
        })
    }

    /// Stops the task with `reason` (§14.1 step 5): it fails, its leases are released, and the run is
    /// recorded as failed.
    fn fail(&self, run: &Run, reason: String, inputs: Vec<Sha256>) -> PortResult<SkillRunOutcome> {
        let now = self.d.clock.now();
        let summary = format!(
            "Stopped while running {}@{}: {reason}",
            run.skill.name,
            run.skill.version.get()
        );
        self.d.tx.transaction(&mut || {
            let task = self
                .d
                .tasks
                .get(&run.task.id)?
                .ok_or_else(|| internal("A running task disappeared."))?;
            let transition = transition_task(
                &task,
                TaskState::Failed,
                TransitionOptions {
                    at: now,
                    blocked: None,
                },
            )?;
            let mut next = transition.task;
            next.outcome = Some(TaskOutcome {
                summary: summary.clone(),
                artifacts: vec![],
            });
            self.d.tasks.update(&next)?;
            if transition.effects.contains(&TaskTransitionEffect::ReleaseLeases) {
                self.d.leases.release(&task.id)?;
            }
            Ok(())
        })?;
        let mut hashes = inputs;
        hashes.push(run.plan.script_hash.clone());
        self.record(run, "skill.run_failed", Some(&reason), hashes)?;
        Ok(SkillRunOutcome::Failed { reason: summary })
    }

    fn record(&self, run: &Run, what: &str, reason: Option<&str>, hashes: Vec<Sha256>) -> PortResult<()> {
        let mut refs = BTreeMap::new();
        refs.insert("session".to_owned(), bounded(run.session.id.as_str()));
        refs.insert("task".to_owned(), bounded(run.task.id.as_str()));
        refs.insert(
            "skill".to_owned(),
            bounded(&format!("{}@{}", run.plan.pin.name, run.plan.pin.version.get())),
        );
        refs.insert("run".to_owned(), bounded(&run.plan.run_dir));
        if let Some(r) = reason {
            refs.insert("reason".to_owned(), bounded(r));
        }
        let id = if what == "skill.ran" || what == "skill.run_failed" {
            run.record_id.clone()
        } else {
            self.d
                .ids
                .next()
                .map_err(|_| internal("An audit id could not be generated."))?
        };
        self.d.audit.append(&AuditEntry {
            id,
            at: self.d.clock.now(),
            actor: AuditActor {
                kind: AuditActorKind::Runtime,
                id: None,
            },
            what: AuditVerb::new(what).map_err(|_| internal("audit verb"))?,
            refs,
            hashes,
        })
    }
}

impl SkillRuns for SkillRunner {
    fn run(
        &self,
        session: &SessionId,
        request: SkillRunRequest,
    ) -> BoxFuture<'_, PortResult<SkillRunOutcome>> {
        let session = session.clone();
        Box::pin(async move { SkillRunner::run(self, &session, request).await })
    }
}
