//! The skill runner (§9.1, §14.1, INV-10, INV-12, ADR-0053): stages the task's pinned skill in its
//! workspace, runs its checks and script as sandboxed worker steps the policy table allowed
//! (ADR-0052), stores the outputs with their provenance, and stops the task when a step fails. It also
//! runs a stored version on its own fixture cases and records each case's result as readiness evidence
//! (D-14, ADR-0054).
use crate::{NewSession, SessionManager, WorkerGate, WorkerRequest};
use openchums_core::*;
use openchums_protocol::*;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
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
    running: Mutex<HashSet<SessionId>>,
}

/// A session's sandbox is shared by its runs, so only one run may stage or execute at a time.
struct RunSlot<'a> {
    running: &'a Mutex<HashSet<SessionId>>,
    session: &'a SessionId,
}

impl Drop for RunSlot<'_> {
    fn drop(&mut self) {
        self.running.lock().expect("running skills").remove(self.session);
    }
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

/// Whether every staged file still has the stored bytes (INV-10).
fn intact(workspace: &Path, plan: &SkillRunPlan) -> bool {
    let skill_dir = host_path(workspace, &plan.skill_dir);
    plan.files.iter().all(|(path, hash)| {
        std::fs::symlink_metadata(host_path(&skill_dir, path)).is_ok_and(|m| m.is_file())
            && read_inside(workspace, &format!("{}/{path}", plan.skill_dir), u64::MAX)
                .is_ok_and(|b| &sha256_hex(b) == hash)
    })
}

/// Every declared output, as written now; the reason when one is missing or too large.
fn read_outputs(
    workspace: &Path,
    plan: &SkillRunPlan,
    skill: &SkillVersion,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    plan.outputs
        .iter()
        .map(
            |(name, path)| match read_inside(workspace, path, MAX_SKILL_OUTPUT_BYTES) {
                Ok(bytes) => Ok((name.clone(), bytes)),
                Err("large") => Err(format!("The output \"{name}\" is larger than 8 MiB.")),
                Err(_) => Err(format!(
                    "The script of {}@{} did not write its output \"{name}\".",
                    skill.name,
                    skill.version.get()
                )),
            },
        )
        .collect()
}

/// One planned run's steps, for the step loop.
struct Exec<'a> {
    session: &'a SessionId,
    workspace: &'a Path,
    skill: &'a SkillVersion,
    plan: &'a SkillRunPlan,
    origin: WorkerOrigin,
    /// Why the version may not run in this mode (§9.2), for a task's run.
    refusal: Option<String>,
}

/// What a planned run's steps did.
enum Steps {
    /// Every step passed: the outputs as the script wrote them, unchanged since, and the checks passed.
    Passed {
        outputs: Vec<(String, Vec<u8>)>,
        checks: Vec<String>,
    },
    /// A step failed, or an output was missing, too large or changed.
    Failed {
        reason: String,
        passed: Vec<String>,
        /// The check that failed, when a check failed.
        failed_check: Option<String>,
    },
    /// The policy declined a step or no worker could run it; nothing more ran.
    Refused(String),
}

struct Run {
    session: Session,
    task: Task,
    skill: SkillVersion,
    plan: SkillRunPlan,
    workspace: PathBuf,
    record_id: AuditId,
    /// Artifact inputs, written into the run's folder before anything runs (ADR-0055).
    staged: Vec<(String, Vec<u8>)>,
    /// Whether an artifact input is tainted, which taints the outputs (§10.5).
    inputs_tainted: bool,
}

/// The fixture cases of one version, checked (ADR-0054).
#[derive(Clone, Debug, PartialEq)]
pub struct FixtureReport {
    pub skill: SkillPin,
    pub cases: Vec<FixtureCaseOutcome>,
}

impl FixtureReport {
    /// Whether every case passed: all declared checks and the expected outputs.
    pub fn passed(&self) -> bool {
        !self.cases.is_empty() && self.cases.iter().all(FixtureCaseOutcome::passed)
    }
}

impl SkillRunner {
    pub fn new(d: SkillRunnerDeps) -> Arc<Self> {
        Arc::new(Self {
            d,
            running: Mutex::default(),
        })
    }

    fn reserve<'a>(&'a self, session: &'a SessionId) -> Option<RunSlot<'a>> {
        self.running
            .lock()
            .expect("running skills")
            .insert(session.clone())
            .then(|| RunSlot {
                running: &self.running,
                session,
            })
    }

    pub async fn run(&self, session_id: &SessionId, request: SkillRunRequest) -> PortResult<SkillRunOutcome> {
        let Some(_slot) = self.reserve(session_id) else {
            return Ok(refused("A skill is already running in this session."));
        };
        let run = match self.prepare(session_id, &request)? {
            Ok(run) => run,
            Err(outcome) => return Ok(outcome),
        };
        if let Err(e) = self.stage(&run.session.chum_id, &run.workspace, &run.plan, &run.staged) {
            return Ok(refused(e));
        }
        let input_hashes = match self.hash_inputs(&run) {
            Ok(h) => h,
            Err(outcome) => return Ok(outcome),
        };
        let refusal = may_run(&run.skill, &session_run_mode(run.session.kind, Some(&run.task)))
            .err()
            .map(|e| e.message().to_owned());
        let steps = self
            .steps(&Exec {
                session: &run.session.id,
                workspace: &run.workspace,
                skill: &run.skill,
                plan: &run.plan,
                origin: WorkerOrigin::SkillStep,
                refusal,
            })
            .await?;
        let (written, passed) = match steps {
            Steps::Passed { outputs, checks } => (outputs, checks),
            Steps::Failed { reason, .. } => return self.fail(&run, reason, input_hashes),
            Steps::Refused(reason) => {
                self.record(&run, "skill.run_refused", Some(&reason), vec![])?;
                return Ok(refused(reason));
            }
        };
        let mut outputs = vec![];
        // Outputs are stored only once every one of them exists.
        let tainted = run.inputs_tainted || self.d.sessions.get(&run.session.id)?.is_some_and(|s| s.tainted);
        let provenance = skill_run_provenance(&run.plan, &input_hashes, Some(&run.task.id), tainted);
        for (name, bytes) in written {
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

    /// Runs `name@version` on each of its fixture cases in a session of its own and records each case's
    /// result (`skill.fixture_checked`) as readiness evidence (D-14, ADR-0054). Nothing a case writes is
    /// stored as an artifact. A refusal (no such version, incomplete fixtures, a declined step or no
    /// worker) stops the check and records nothing for the case it stopped in.
    pub async fn check_fixtures(
        &self,
        chum: &ChumId,
        name: &str,
        version: u64,
    ) -> PortResult<Result<FixtureReport, String>> {
        let Some(skill) = self.d.skills.get(chum, name, version)? else {
            return Ok(Err(format!("The skill {name}@{version} was not found.")));
        };
        if matches!(skill.status, SkillStatus::Draft | SkillStatus::Retired) {
            return Ok(Err(
                "A draft can run only inside its learning session; retired skills cannot run.".into(),
            ));
        }
        let files = self.d.skills.files(chum, name, version)?;
        let cases = match fixture_cases(&skill, &files) {
            Ok(c) => c,
            Err(e) => return Ok(Err(e.message().to_owned())),
        };
        let session = self
            .d
            .manager
            .create(NewSession {
                chum_id: chum.clone(),
                kind: SessionKind::Maintenance,
                task_id: None,
            })
            .await?;
        let checked = self.check_cases(&session.id, &skill, &files, &cases).await;
        let _ = self.d.manager.close(&session.id).await;
        Ok(checked?.map(|cases| FixtureReport {
            skill: SkillPin {
                name: skill.name.clone(),
                version: skill.version,
            },
            cases,
        }))
    }

    pub async fn try_draft(
        &self,
        session: &SessionId,
        pin: SkillPin,
    ) -> PortResult<Result<Vec<FixtureCaseOutcome>, String>> {
        let Some(_slot) = self.reserve(session) else {
            return Ok(Err("A skill is already running in this session.".into()));
        };
        let root = active_lesson(self.d.sessions.as_ref(), session)?;
        let Some(skill) = self
            .d
            .skills
            .get(&root.chum_id, pin.name.as_str(), pin.version.get())?
            .filter(|s| lesson_owns_draft(&root, s))
        else {
            return Ok(Err("This draft does not belong to this lesson.".into()));
        };
        let files = self
            .d
            .skills
            .files(&root.chum_id, pin.name.as_str(), pin.version.get())?;
        let cases = match fixture_cases(&skill, &files) {
            Ok(c) => c,
            Err(e) => return Ok(Err(e.message().to_owned())),
        };
        self.d.manager.ensure_live(session).await?;
        self.check_cases(session, &skill, &files, &cases).await
    }

    async fn check_cases(
        &self,
        session: &SessionId,
        skill: &SkillVersion,
        files: &[(String, Sha256)],
        cases: &[FixtureCase],
    ) -> PortResult<Result<Vec<FixtureCaseOutcome>, String>> {
        let Some(workspace) = self.d.manager.workspace(session) else {
            return Ok(Err("The fixture session is not running.".into()));
        };
        let read = |path: &str| {
            self.d
                .skills
                .read_file(&skill.chum_id, skill.name.as_str(), skill.version.get(), path)
        };
        let mut outcomes = vec![];
        for case in cases {
            let info = match parse_fixture_case_info(
                &case.name,
                &read(&format!("{FIXTURES_DIR}/{}/{FIXTURE_CASE_FILE}", case.name))?,
            ) {
                Ok(i) => i,
                Err(e) => return Ok(Err(e.message().to_owned())),
            };
            let record_id: AuditId = self
                .d
                .ids
                .next()
                .map_err(|_| internal("A run id could not be generated."))?;
            let run_id = format!("run_{}", &record_id.as_str()["audit_".len()..]);
            let run_dir = format!("{SKILL_RUNS_DIR}/{run_id}");
            let mut bound = BTreeMap::new();
            let mut staged = vec![];
            let mut input_hashes = vec![];
            for (input, file) in &case.inputs {
                let Some(path) = run_input_path(&run_dir, input) else {
                    return Ok(Err(format!(
                        "The input \"{input}\" cannot be placed as a file for a fixture run."
                    )));
                };
                let bytes = read(file)?;
                input_hashes.push(sha256_hex(&bytes));
                bound.insert(input.clone(), path.clone());
                staged.push((path, bytes));
            }
            let plan = match plan_skill_run(skill, files, &bound, &run_id) {
                Ok(p) => p,
                Err(e) => return Ok(Err(e.message().to_owned())),
            };
            if let Err(e) = self.stage(&skill.chum_id, &workspace, &plan, &staged) {
                return Ok(Err(e));
            }
            let steps = self
                .steps(&Exec {
                    session,
                    workspace: &workspace,
                    skill,
                    plan: &plan,
                    origin: WorkerOrigin::FixtureStep,
                    refusal: None,
                })
                .await?;
            let status = |passed: &[String], failed: Option<&String>| -> Vec<(String, String)> {
                skill
                    .meta
                    .checks
                    .iter()
                    .map(|c| {
                        let n = c.name.to_string();
                        let s = if passed.contains(&n) {
                            "pass"
                        } else if failed == Some(&n) {
                            "fail"
                        } else {
                            "not_run"
                        };
                        (n, s.to_owned())
                    })
                    .collect()
            };
            let mut output_hashes = vec![];
            let outcome = match steps {
                Steps::Refused(reason) => return Ok(Err(reason)),
                Steps::Failed {
                    reason,
                    passed,
                    failed_check,
                } => FixtureCaseOutcome {
                    case: case.name.clone(),
                    source: info.source.to_string(),
                    checks: status(&passed, failed_check.as_ref()),
                    expected_matched: None,
                    reason: Some(reason),
                },
                Steps::Passed { outputs, checks } => {
                    let mut differs = vec![];
                    for ((name, bytes), (_, expected)) in outputs.iter().zip(&case.expected) {
                        output_hashes.push(sha256_hex(bytes));
                        if read(expected)? != *bytes {
                            differs.push(name.clone());
                        }
                    }
                    FixtureCaseOutcome {
                        case: case.name.clone(),
                        source: info.source.to_string(),
                        checks: status(&checks, None),
                        expected_matched: Some(differs.is_empty()),
                        reason: (!differs.is_empty()).then(|| {
                            format!(
                                "The output{} {} differ{} from the expected file{}.",
                                if differs.len() == 1 { "" } else { "s" },
                                differs
                                    .iter()
                                    .map(|d| format!("\"{d}\""))
                                    .collect::<Vec<_>>()
                                    .join(", "),
                                if differs.len() == 1 { "s" } else { "" },
                                if differs.len() == 1 { "" } else { "s" },
                            )
                        }),
                    }
                }
            };
            let mut hashes = input_hashes;
            hashes.push(plan.script_hash.clone());
            hashes.extend(output_hashes);
            self.d.audit.append(&AuditEntry {
                id: record_id,
                at: self.d.clock.now(),
                actor: AuditActor {
                    kind: AuditActorKind::Runtime,
                    id: None,
                },
                what: AuditVerb::new(FIXTURE_AUDIT_VERB).map_err(|_| internal("audit verb"))?,
                refs: fixture_audit_refs(skill, &outcome, &plan.run_dir),
                hashes,
            })?;
            outcomes.push(outcome);
        }
        Ok(Ok(outcomes))
    }

    /// The fixture results recorded for `skill`, latest per case (readiness evidence, D-14).
    pub fn fixture_results(&self, skill: &SkillVersion) -> PortResult<Vec<FixtureResult>> {
        recorded_fixture_results_in(&*self.d.audit, skill)
    }

    /// Runs the plan's steps in order, each once the worker gate allowed it (ADR-0052): checks before the
    /// script, the script, checks after it. The outputs must exist after the script and be unchanged
    /// after the last check.
    fn fixture_still_allowed(&self, session: &SessionId, skill: &SkillVersion) -> PortResult<bool> {
        let Some(current) = self
            .d
            .skills
            .get(&skill.chum_id, skill.name.as_str(), skill.version.get())?
        else {
            return Ok(false);
        };
        if current.content_hash != skill.content_hash || current.status == SkillStatus::Retired {
            return Ok(false);
        }
        if skill.status == SkillStatus::Draft {
            return Ok(active_lesson(self.d.sessions.as_ref(), session)
                .is_ok_and(|root| lesson_owns_draft(&root, &current)));
        }
        Ok(matches!(
            current.status,
            SkillStatus::Provisional | SkillStatus::Verified
        ))
    }

    async fn steps(&self, x: &Exec<'_>) -> PortResult<Steps> {
        let confined = self.d.manager.workers_confined().await?;
        let mut passed = vec![];
        // The outputs as the script wrote them; checks after it may read them but not change them.
        let mut written: Vec<(String, Vec<u8>)> = vec![];
        let failed = |reason: String, passed: Vec<String>, check: Option<String>| {
            Ok(Steps::Failed {
                reason,
                passed,
                failed_check: check,
            })
        };
        for step in &x.plan.steps {
            if x.origin == WorkerOrigin::FixtureStep && !self.fixture_still_allowed(x.session, x.skill)? {
                return Ok(Steps::Refused(
                    "This fixture run no longer has an active session for its version.".into(),
                ));
            }
            let request = WorkerRequest {
                session_id: x.session.clone(),
                origin: x.origin,
                confined,
                command: step.command.clone(),
                skill: Some((
                    x.plan.pin.clone(),
                    WorkerSkillFacts {
                        status: x.skill.status,
                        refused: x.refusal.clone(),
                        intact: intact(x.workspace, x.plan),
                    },
                )),
                files: x.plan.files.clone(),
            };
            let decision = self.d.gate.decide(&request)?;
            if decision.verdict != WorkerVerdict::Allow {
                return Ok(Steps::Refused(decision.reason));
            }
            let out = match self.d.manager.run_worker(x.session, step.command.clone()).await {
                Ok(out) => out,
                Err(e) => {
                    return Ok(Steps::Refused(format!(
                        "The worker could not run: {}",
                        e.message()
                    )));
                }
            };
            if let Some(reason) = skill_step_failure(x.skill, step, &out) {
                let check = match &step.kind {
                    SkillStepKind::Check { name, .. } => Some(name.clone()),
                    SkillStepKind::Script => None,
                };
                return failed(reason, passed, check);
            }
            match &step.kind {
                SkillStepKind::Check { name, .. } => passed.push(name.clone()),
                SkillStepKind::Script => match read_outputs(x.workspace, x.plan, x.skill) {
                    Ok(o) => written = o,
                    Err(reason) => return failed(reason, passed, None),
                },
            }
        }
        match read_outputs(x.workspace, x.plan, x.skill) {
            Ok(now) if now == written => Ok(Steps::Passed {
                outputs: written,
                checks: passed,
            }),
            Ok(_) => failed(
                "An output changed while it was being checked.".to_owned(),
                passed,
                None,
            ),
            Err(reason) => failed(reason, passed, None),
        }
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
        // Artifact inputs become files in the run's folder (ADR-0055).
        let run_dir = format!("{SKILL_RUNS_DIR}/{run_id}");
        let mut paths = request.inputs.clone();
        let mut staged = vec![];
        let mut inputs_tainted = false;
        for (name, sha) in &request.artifacts {
            if paths.contains_key(name) {
                return Ok(Err(refused(format!(
                    "The input \"{name}\" is bound to both a file and an artifact."
                ))));
            }
            let Some(path) = run_input_path(&run_dir, name) else {
                return Ok(Err(refused(format!(
                    "The input \"{name}\" cannot be placed as a file."
                ))));
            };
            let Some(found) = self.d.artifacts.get(&session.chum_id, sha)? else {
                return Ok(Err(refused(format!(
                    "No artifact {sha} in your store for the input \"{name}\"."
                ))));
            };
            inputs_tainted |= found.artifact.provenance.tainted;
            staged.push((path.clone(), found.bytes));
            paths.insert(name.clone(), path);
        }
        let plan = match plan_skill_run(&skill, &files, &paths, &run_id) {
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
            staged,
            inputs_tainted,
        }))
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

    /// Writes the version's files, as the store verified them, into the run's folder, then `extra`
    /// (workspace-relative path and bytes), such as a fixture case's inputs.
    fn stage(
        &self,
        chum: &ChumId,
        workspace: &Path,
        plan: &SkillRunPlan,
        extra: &[(String, Vec<u8>)],
    ) -> Result<(), String> {
        let cannot = |_| "The skill could not be staged in the task workspace.".to_owned();
        let workspace_root = workspace.canonicalize().map_err(cannot)?;
        let runs = workspace.join(SKILL_RUNS_DIR);
        match std::fs::create_dir(&runs) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(cannot(e)),
        }
        // A preceding worker can change the workspace. Never stage through a redirected directory.
        if runs.canonicalize().map_err(cannot)? != workspace_root.join(SKILL_RUNS_DIR) {
            return Err("The skill runs directory is redirected.".into());
        }
        std::fs::create_dir(host_path(workspace, &plan.run_dir)).map_err(cannot)?;
        let skill_dir = host_path(workspace, &plan.skill_dir);
        std::fs::create_dir(&skill_dir).map_err(cannot)?;
        std::fs::create_dir_all(host_path(workspace, &format!("{}/out", plan.run_dir))).map_err(cannot)?;
        for (path, _) in &plan.files {
            let bytes = self
                .d
                .skills
                .read_file(chum, plan.pin.name.as_str(), plan.pin.version.get(), path)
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
        for (path, bytes) in extra {
            let target = host_path(workspace, path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(cannot)?;
            }
            std::fs::write(&target, bytes).map_err(cannot)?;
        }
        Ok(())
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
        let mut hashes = inputs;
        hashes.push(run.plan.script_hash.clone());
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
            self.record(run, "skill.run_failed", Some(&reason), hashes.clone())
        })?;
        Ok(SkillRunOutcome::Failed { reason: summary })
    }

    fn record(&self, run: &Run, what: &str, reason: Option<&str>, hashes: Vec<Sha256>) -> PortResult<()> {
        let mut refs = BTreeMap::new();
        refs.insert("session".to_owned(), bounded(run.session.id.as_str()));
        refs.insert("task".to_owned(), bounded(run.task.id.as_str()));
        refs.insert("chum".to_owned(), bounded(run.task.chum_id.as_str()));
        refs.insert("contentHash".to_owned(), bounded(run.skill.content_hash.as_str()));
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

/// The fixture results the audit log holds for `skill`, latest per case (readiness evidence, D-14).
pub fn recorded_fixture_results_in(
    audit: &dyn AuditLog,
    skill: &SkillVersion,
) -> PortResult<Vec<FixtureResult>> {
    let entries = audit.list(Some(&AuditFilter {
        what: Some(FIXTURE_AUDIT_VERB.into()),
        since: None,
    }))?;
    Ok(recorded_fixture_results(&entries, skill))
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
