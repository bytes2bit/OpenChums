//! The coordinator: the task execution loop (SPEC §6, §15.2, ADR-0024). It moves queued tasks to `ready`,
//! starts ready tasks within the concurrency limits once their leases are held, runs each in its own task
//! session, records usage, and applies the outcome. Plain code (INV-15).
use crate::{NewSession, SessionManager, SessionTurn, turn_usage_records};
use openchums_core::*;
use openchums_protocol::*;
use openchums_util::{TimerHandle, Timers};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex, Weak},
};

/// Runs a future to completion in the background (the composition root passes its async runtime).
pub type Spawner = Arc<dyn Fn(BoxFuture<'static, ()>) + Send + Sync>;

/// What the coordinator did, for logs and activity.
#[derive(Clone, Debug, PartialEq)]
pub enum CoordinatorEvent {
    /// A task left `running` by a run that no longer exists (a restart or a crash) is continued (§15.1).
    Recovered {
        task: TaskId,
    },
    Started {
        task: TaskId,
        session: SessionId,
    },
    Waiting {
        task: TaskId,
        blocked: BlockedInfo,
    },
    Finished {
        task: TaskId,
        state: TaskState,
    },
    Error {
        task: TaskId,
        error: ErrorEnvelope,
    },
}
pub type CoordinatorObserver = Arc<dyn Fn(&CoordinatorEvent) + Send + Sync>;
pub type TaskPreflight = Arc<dyn Fn(&Task) -> PortResult<()> + Send + Sync>;

#[derive(Clone)]
pub struct CoordinatorDeps {
    pub tx: Arc<dyn Transactor>,
    pub tasks: Arc<dyn TaskRepository>,
    pub triggers: Arc<dyn TriggerRepository>,
    pub skills: Arc<dyn SkillStore>,
    pub alerts: Arc<dyn AlertRepository>,
    pub chums: Arc<dyn ChumRepository>,
    pub sessions: Arc<dyn SessionRepository>,
    pub leases: Arc<dyn LeaseRepository>,
    pub usage: Arc<dyn UsageRepository>,
    /// Actions a task proposed: pending approvals hold it in `waiting_approval`, decided ones are reported
    /// to it when it resumes (§10.6).
    pub actions: Arc<dyn ActionRepository>,
    /// The user's answers to a task's question arrive as messages in its session (§6.1 `waiting_input`).
    pub messages: Arc<dyn MessageRepository>,
    /// Where an executed action's connector result is kept; the resumed task reads it (S-102c).
    pub artifacts: Arc<dyn ArtifactStore>,
    /// Records the first taint of a session that reads an untrusted action result (ADR-0016).
    pub audit: Arc<dyn AuditLog>,
    pub ids: Arc<dyn IdGen>,
    /// None when no engine is configured: tasks then wait with `model_unavailable`.
    pub manager: Option<Arc<SessionManager>>,
    pub clock: Arc<dyn Clock>,
    pub timers: Arc<dyn Timers>,
    pub spawn: Spawner,
    pub limits: CoordinatorLimits,
    pub observer: Option<CoordinatorObserver>,
    /// Checks runtime capabilities before each task turn, after any trigger skill has been pinned.
    pub task_preflight: Option<TaskPreflight>,
    /// Whether the whole runtime is paused (§10.7): then no task is promoted or started. Running turns
    /// finish; their external actions are held by the gateway's policy.
    pub runtime_paused: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

#[derive(Default)]
struct State {
    in_flight: HashSet<TaskId>,
    timer: Option<TimerHandle>,
    generation: u64,
    stopped: bool,
}

pub struct Coordinator {
    d: CoordinatorDeps,
    state: Mutex<State>,
    /// Serializes passes so two wake-ups never start the same task twice.
    pass: Mutex<()>,
}

/// Action states that wait for the user's decision before their task may continue.
const AWAITING_USER: [ActionState; 2] = [ActionState::Proposed, ActionState::AwaitingApproval];

fn internal(message: &str) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::Internal, message).expect("non-empty message")
}

impl Coordinator {
    pub fn new(d: CoordinatorDeps) -> Arc<Self> {
        Arc::new(Self {
            d,
            state: Mutex::new(State::default()),
            pass: Mutex::new(()),
        })
    }

    fn emit(&self, e: CoordinatorEvent) {
        if let Some(o) = &self.d.observer {
            o(&e);
        }
    }

    /// Whether a task's run is in progress in this process.
    pub fn is_running(&self, id: &TaskId) -> bool {
        self.state
            .lock()
            .expect("coordinator state")
            .in_flight
            .contains(id)
    }

    /// One pass: expire leases, promote queued tasks, and start what the limits allow. Returns the tasks
    /// started.
    pub fn tick(self: &Arc<Self>) -> PortResult<Vec<TaskId>> {
        let _pass = self.pass.lock().expect("coordinator pass");
        if self.state.lock().expect("coordinator state").stopped {
            return Ok(vec![]);
        }
        let now = self.d.clock.now();
        self.d.leases.expire(now)?;
        let paused: HashMap<ChumId, bool> = self
            .d
            .chums
            .list()?
            .into_iter()
            .map(|c| (c.id, c.paused))
            .collect();
        let runtime_paused = self.d.runtime_paused.as_ref().is_some_and(|p| p());
        let is_paused = |id: &ChumId| runtime_paused || paused.get(id).copied().unwrap_or(true);

        for task in self.d.tasks.list_by_state(&[TaskState::Queued], None)? {
            if !may_promote(&task, is_paused(&task.chum_id), now) {
                continue;
            }
            self.d.tx.transaction(&mut || {
                if let Some(current) = self.d.tasks.get(&task.id)?
                    && may_promote(&current, is_paused(&current.chum_id), now)
                {
                    let next = transition_task(
                        &current,
                        TaskState::Ready,
                        TransitionOptions {
                            at: now,
                            blocked: None,
                        },
                    )?
                    .task;
                    self.d.tasks.update(&next)?;
                }
                Ok(())
            })?;
        }

        // A correction may arrive before the turn that asked for input has finished. Only the
        // coordinator resumes it, after that turn is out of flight. The flag survives a restart.
        for task in self.d.tasks.list_by_state(&[TaskState::WaitingInput], None)? {
            if !waits_to_resume_after_correction(&task)
                || is_paused(&task.chum_id)
                || self.is_running(&task.id)
            {
                continue;
            }
            self.d.tx.transaction(&mut || {
                if let Some(current) = self.d.tasks.get(&task.id)?
                    && waits_to_resume_after_correction(&current)
                {
                    let mut next = transition_task(
                        &current,
                        TaskState::Running,
                        TransitionOptions {
                            at: now,
                            blocked: None,
                        },
                    )?
                    .task;
                    clear_correction_resume(&mut next);
                    self.d.tasks.update(&next)?;
                }
                Ok(())
            })?;
        }

        // A task that waited for the user continues once nothing is left to decide (§6.1).
        for task in self.d.tasks.list_by_state(&[TaskState::WaitingApproval], None)? {
            if !is_paused(&task.chum_id) && !self.waits_for_user(&task)? {
                let mut next = transition_task(
                    &task,
                    TaskState::Running,
                    TransitionOptions {
                        at: now,
                        blocked: None,
                    },
                )?
                .task;
                clear_correction_resume(&mut next);
                self.d.tasks.update(&next)?;
            }
        }

        let running = self.d.tasks.list_by_state(&[TaskState::Running], None)?;
        let mut started = vec![];
        for task in &running {
            if !self.is_running(&task.id) && self.recover(task, now)? {
                self.spawn_run(task.id.clone());
                started.push(task.id.clone());
            }
        }
        let running = self.d.tasks.list_by_state(&[TaskState::Running], None)?;
        let mut total = running.len();
        let mut per_chum: HashMap<ChumId, usize> = HashMap::new();
        for t in &running {
            *per_chum.entry(t.chum_id.clone()).or_default() += 1;
        }
        let mut candidates: Vec<Task> = self
            .d
            .tasks
            .list_by_state(&[TaskState::Ready, TaskState::Blocked], None)?
            .into_iter()
            .filter(|t| is_startable(t) || limit_has_reset(t, now))
            .collect();
        candidates.sort_by(|a, b| (a.created_at, a.id.as_str()).cmp(&(b.created_at, b.id.as_str())));
        for task in candidates {
            if total >= self.d.limits.max_running {
                break;
            }
            if is_paused(&task.chum_id)
                || per_chum.get(&task.chum_id).copied().unwrap_or(0) >= self.d.limits.max_running_per_chum
                || self.is_running(&task.id)
            {
                continue;
            }
            if self.try_start(&task, now)? {
                total += 1;
                *per_chum.entry(task.chum_id.clone()).or_default() += 1;
                self.spawn_run(task.id.clone());
                started.push(task.id.clone());
            }
        }
        Ok(started)
    }

    fn spawn_run(self: &Arc<Self>, id: TaskId) {
        self.state
            .lock()
            .expect("coordinator state")
            .in_flight
            .insert(id.clone());
        let me = self.clone();
        (self.d.spawn)(Box::pin(async move { me.run(id).await }));
    }

    /// Continue a task whose run was lost: take the leases its input lists again (they may have expired,
    /// or still be held by it) and keep it `running` in its own session, which the session manager rebuilds from the store
    /// (INV-07). If another task took a lease meanwhile, it waits like any other task. Returns whether it
    /// can run now.
    fn recover(&self, task: &Task, now: EpochMs) -> PortResult<bool> {
        let mut resumed = false;
        self.d.tx.transaction(&mut || {
            let Some(mut current) = self
                .d
                .tasks
                .get(&task.id)?
                .filter(|t| t.state == TaskState::Running)
            else {
                return Ok(());
            };
            let old_pin = current.skill_pin.clone();
            self.d.leases.release(&current.id)?;
            if !self.admit_triggered_skill(&mut current, now)? {
                return Ok(());
            }
            let Some(names) = self.start_requirements(&current, now)? else {
                return Ok(());
            };
            if !self.acquire_for_start(&current, &names, now)? {
                return Ok(());
            }
            if current.leases != names || current.skill_pin != old_pin {
                current.leases = names;
                self.d.tasks.update(&current)?;
            }
            resumed = true;
            Ok(())
        })?;
        if resumed {
            self.emit(CoordinatorEvent::Recovered {
                task: task.id.clone(),
            });
        }
        Ok(resumed)
    }

    /// Put a task in `blocked` with this reason, unless it already waits for exactly that.
    fn block(&self, task: &Task, blocked: BlockedInfo, now: EpochMs) -> PortResult<()> {
        if task.blocked.as_ref() == Some(&blocked) {
            return Ok(());
        }
        let mut next = if task.state == TaskState::Blocked {
            let mut t = task.clone();
            t.blocked = Some(blocked.clone());
            t.updated_at = now;
            t
        } else {
            transition_task(
                task,
                TaskState::Blocked,
                TransitionOptions {
                    at: now,
                    blocked: Some(blocked.clone()),
                },
            )?
            .task
        };
        next.leases.clear();
        self.d.tasks.update(&next)?;
        self.emit(CoordinatorEvent::Waiting {
            task: task.id.clone(),
            blocked,
        });
        Ok(())
    }

    fn budget_use(&self, task: &Task, now: EpochMs) -> PortResult<BudgetUse> {
        let turns = self
            .d
            .sessions
            .list_by_task(&task.id)?
            .iter()
            .map(|s| s.turns.get())
            .sum();
        let records = self.d.usage.list(&UsageRepositoryFilter {
            chum_id: None,
            task_id: Some(task.id.clone()),
            since: None,
        })?;
        Ok(BudgetUse {
            tokens: sum_usage(&records).tokens,
            turns,
            specialist_calls: 0,
            retries: 0,
            elapsed_ms: now.get().saturating_sub(task.created_at.get()) as u64,
        })
    }

    /// Resolve a scheduled or event trigger's released skill before inference. A running task
    /// retains its pin. Drafts are never candidates for a new triggered run.
    fn admit_triggered_skill(&self, task: &mut Task, now: EpochMs) -> PortResult<bool> {
        let Some(trigger_id) = &task.trigger_id else {
            return Ok(true);
        };
        let (name, skill) = if let Some(pin) = &task.skill_pin {
            let skill = self
                .d
                .skills
                .get(&task.chum_id, pin.name.as_str(), pin.version.get())?;
            (pin.name.clone(), skill)
        } else {
            let Some(name) = self
                .d
                .triggers
                .get(trigger_id)?
                .filter(|t| t.chum_id == task.chum_id)
                .and_then(|t| t.skill)
            else {
                return Ok(true);
            };
            let skill = self
                .d
                .skills
                .list(&task.chum_id, Some(name.as_str()))?
                .into_iter()
                .filter(|s| matches!(s.status, SkillStatus::Provisional | SkillStatus::Verified))
                .max_by_key(|s| s.version);
            (name, skill)
        };
        if let Some(skill) = &skill {
            task.skill_pin = Some(SkillPin {
                name: skill.name.clone(),
                version: skill.version,
            });
            if skill.status == SkillStatus::Verified {
                return Ok(true);
            }
        }
        let reason = match &skill {
            Some(skill) if skill.status == SkillStatus::Provisional => {
                format!(
                    "{}@{} is provisional. Verify it to let it run on its own.",
                    skill.name,
                    skill.version.get()
                )
            }
            _ => format!(
                "The skill {name} has no runnable release for this trigger. Publish and verify it to let it run on its own."
            ),
        };
        let message = NonEmpty::new(&reason).expect("plain message");
        let blocked = BlockedInfo {
            reason: BlockedReason::SkillVerificationRequired,
            message,
            retry_at: None,
        };
        self.block(task, blocked, now)?;
        self.d.alerts.insert(&Alert {
            id: self
                .d
                .ids
                .next()
                .map_err(|_| internal("An alert id could not be generated."))?,
            chum_id: task.chum_id.clone(),
            kind: AlertKind::Blocker,
            action_id: None,
            task_id: Some(task.id.clone()),
            state: AlertState::Unread,
            title: Title::new("Skill verification required").expect("plain title"),
            body: Text::new(&reason).expect("plain message"),
            created_at: now,
        })?;
        Ok(false)
    }

    fn start_requirements(&self, task: &Task, now: EpochMs) -> PortResult<Option<Vec<LeaseName>>> {
        if self.d.manager.is_none() {
            self.block(task, no_engine_block(), now)?;
            return Ok(None);
        }
        let names = match task_lease_names(task) {
            Ok(n) => n,
            Err(e) => {
                let blocked = BlockedInfo {
                    reason: BlockedReason::MissingInput,
                    message: NonEmpty::new(e.message()).expect("non-empty message"),
                    retry_at: None,
                };
                self.block(task, blocked, now)?;
                return Ok(None);
            }
        };
        Ok(Some(names))
    }

    fn acquire_for_start(&self, task: &Task, names: &[LeaseName], now: EpochMs) -> PortResult<bool> {
        if !names.is_empty()
            && let AcquireResult::Conflicts(conflicts) =
                self.d
                    .leases
                    .acquire(names, &task.id, now, self.d.limits.lease_ttl_ms)?
        {
            let first = &conflicts[0];
            let holder = self.d.tasks.get(&first.holder_task_id)?;
            let title = holder.as_ref().map(|h| h.title.to_string());
            self.block(task, lease_held_block(first, title.as_deref()), now)?;
            return Ok(false);
        }
        Ok(true)
    }

    /// Start a task if its skill, model, budget and leases allow it.
    fn try_start(&self, task: &Task, now: EpochMs) -> PortResult<bool> {
        let mut started = false;
        self.d.tx.transaction(&mut || {
            let Some(mut current) = self
                .d
                .tasks
                .get(&task.id)?
                .filter(|t| is_startable(t) || limit_has_reset(t, now))
            else {
                return Ok(());
            };
            if !self.admit_triggered_skill(&mut current, now)? {
                return Ok(());
            }
            let Some(names) = self.start_requirements(&current, now)? else {
                return Ok(());
            };
            if let Some(blocked) = check_task_budget(&current.budget, &self.budget_use(&current, now)?) {
                return self.block(&current, blocked, now);
            }
            if !self.acquire_for_start(&current, &names, now)? {
                return Ok(());
            }
            let mut next = transition_task(
                &current,
                TaskState::Running,
                TransitionOptions {
                    at: now,
                    blocked: None,
                },
            )?
            .task;
            next.leases = names;
            self.d.tasks.update(&next)?;
            started = true;
            Ok(())
        })?;
        Ok(started)
    }

    /// Keep a running task's leases alive until the returned handle is cancelled.
    fn heartbeat(self: &Arc<Self>, task: TaskId) -> TimerHandle {
        let every = (self.d.limits.lease_ttl_ms / 3).max(1);
        let weak: Weak<Self> = Arc::downgrade(self);
        let handle = TimerHandle::new();
        fn arm(weak: Weak<Coordinator>, task: TaskId, every: i64, handle: TimerHandle) {
            let Some(me) = weak.upgrade() else { return };
            let at = EpochMs::new(me.d.clock.now().get().saturating_add(every)).expect("bounded time");
            let inner = handle.clone();
            let timer = me.d.timers.at(
                at,
                Box::new(move || {
                    if inner.is_cancelled() {
                        return;
                    }
                    if let Some(me) = weak.upgrade() {
                        let _ =
                            me.d.leases
                                .heartbeat(&task, me.d.clock.now(), me.d.limits.lease_ttl_ms);
                        arm(weak, task, every, inner);
                    }
                }),
            );
            // Cancelling the outer handle stops the chain at its next firing.
            drop(timer);
        }
        arm(weak, task, every, handle.clone());
        handle
    }

    /// Run a started task: one turn in its task session, then apply the outcome and release its leases.
    async fn run(self: Arc<Self>, id: TaskId) {
        let beat = self.heartbeat(id.clone());
        if let Err(e) = self.run_turn(&id).await {
            // A blocked start (no route, signed out) blocks the task with its reason before any
            // inference; whatever else happened, a task left in `running` goes back to `ready`.
            if !self.block_on_error(&id, &e).unwrap_or(false) {
                let _ = self.requeue(&id);
            }
            self.emit(CoordinatorEvent::Error {
                task: id.clone(),
                error: e,
            });
        }
        beat.cancel();
        self.state
            .lock()
            .expect("coordinator state")
            .in_flight
            .remove(&id);
        let _ = self.tick();
    }

    fn block_on_error(&self, id: &TaskId, e: &ErrorEnvelope) -> PortResult<bool> {
        let Some(reason) = e.blocked_reason() else {
            return Ok(false);
        };
        let now = self.d.clock.now();
        let blocked = BlockedInfo {
            reason,
            message: NonEmpty::new(e.message().to_owned()).map_err(|_| internal("empty block message"))?,
            retry_at: None,
        };
        let mut done = false;
        self.d.tx.transaction(&mut || {
            let Some(task) = self.d.tasks.get(id)? else {
                return Ok(());
            };
            if task.state == TaskState::Running
                && let Some(next) = apply_verdict(&task, &TurnVerdict::Block(blocked.clone()), now)?
            {
                self.d.tasks.update(&next)?;
                done = true;
            }
            self.d.leases.release(id)
        })?;
        Ok(done)
    }

    fn requeue(&self, id: &TaskId) -> PortResult<()> {
        let now = self.d.clock.now();
        self.d.tx.transaction(&mut || {
            let Some(task) = self.d.tasks.get(id)? else {
                return Ok(());
            };
            if task.state == TaskState::Running {
                let next = apply_verdict(&task, &TurnVerdict::Requeue, now)?.expect("requeued");
                self.d.tasks.update(&next)?;
            }
            self.d.leases.release(id)
        })
    }

    async fn run_turn(&self, id: &TaskId) -> PortResult<()> {
        let manager = self
            .d
            .manager
            .clone()
            .ok_or_else(|| internal("No engine is configured."))?;
        let task = self
            .d
            .tasks
            .get(id)?
            .ok_or_else(|| internal("A started task disappeared."))?;
        if let Some(preflight) = &self.d.task_preflight {
            preflight(&task)?;
        }
        // Continue in the owning session when it is still active, otherwise start a fresh one.
        let owner = match &task.owner_session_id {
            Some(s) => self
                .d
                .sessions
                .get(s)?
                .filter(|s| s.state == SessionState::Active),
            None => None,
        };
        // A task that already had a session or proposed an action continues rather than starts over.
        let resumed = owner.is_some()
            || !self.d.sessions.list_by_task(id)?.is_empty()
            || !self.task_actions(&task)?.is_empty();
        let session = match owner {
            Some(s) => s.id,
            None => {
                manager
                    .create(NewSession {
                        chum_id: task.chum_id.clone(),
                        kind: session_kind_for_task(&task),
                        task_id: Some(id.clone()),
                    })
                    .await?
                    .id
            }
        };
        self.emit(CoordinatorEvent::Started {
            task: id.clone(),
            session: session.clone(),
        });
        // The user's answers the session has not seen yet go to it with the continue prompt.
        let pending = if resumed {
            pending_user_messages(&self.d.messages.list_by_session(&session)?)
        } else {
            vec![]
        };
        let prompt = if resumed {
            let actions = self.task_actions(&task)?;
            let results = self.action_results(&task, &session, &actions)?;
            let mut prompt = task_resume_prompt(&pending, &actions, &results);
            if let Some(note) = task_correction_note(&task) {
                prompt.push_str("\n\n");
                prompt.push_str(&note);
            }
            prompt
        } else {
            TASK_START_PROMPT.to_owned()
        };
        // What the task's actions were when the turn started, to find decisions it never saw (S-102h).
        let before: Vec<(ActionId, ActionState)> = self
            .task_actions(&task)?
            .into_iter()
            .map(|a| (a.id, a.state))
            .collect();
        let turn = manager.send(&session, &prompt, TurnHandlers::default()).await?;
        let session = turn.rotated_to.clone().unwrap_or(session);
        self.record_usage(&task, &session, &turn)?;
        let now = self.d.clock.now();
        let mut finished = None;
        self.d.tx.transaction(&mut || {
            let current = self
                .d
                .tasks
                .get(id)?
                .ok_or_else(|| internal("A running task disappeared."))?;
            let actions = self.task_actions(&current)?;
            // An action the user decided while the turn ran also holds the task in `waiting_approval`:
            // with nothing left to decide, the next pass resumes it and tells it the outcome (S-102h).
            let awaiting = actions.iter().any(|a| AWAITING_USER.contains(&a.state))
                || decided_unseen_during_turn(&before, &actions);
            let mut verdict = with_retry_delay(
                task_turn_verdict(&current, &turn.result, awaiting),
                &turn.result,
                self.d.clock.now(),
            );
            let mut briefing = None;
            if is_briefing(&current)
                && let TurnVerdict::Succeed(outcome) = &mut verdict
            {
                if let Some(message) = render_briefing(&turn.result.text) {
                    outcome.summary = "Morning briefing posted.".into();
                    briefing = Some(message);
                } else {
                    verdict = TurnVerdict::Fail(
                        "The morning briefing could not be formatted with sources and labels.".into(),
                    );
                }
            }
            let next = match apply_verdict(&current, &verdict, now)? {
                Some(next) => next,
                None if current.leases.is_empty() => current,
                None => {
                    let mut next = current;
                    next.leases.clear();
                    next
                }
            };
            // A question to the user, or a reply to delivered answers, is kept with the session's messages,
            // so the user sees it and the answers are never delivered twice. So is what the session said
            // before its actions wait for the user: the result those approvals are about (ADR-0055).
            let presents = next.state == TaskState::WaitingApproval && !turn.result.text.trim().is_empty();
            if let Some(message) = briefing {
                self.reply(&task.chum_id, &session, &message, now)?;
            } else if !pending.is_empty() || next.state == TaskState::WaitingInput || presents {
                self.reply(&task.chum_id, &session, &turn.result.text, now)?;
            }
            // A task a conversation started tells the user how it ended, in shared history (S-102k).
            if let Some(note) = task_outcome_note(&task, &next) {
                self.post(&task.chum_id, &session, MessageRole::System, &note, now)?;
            }
            self.d.tasks.update(&next)?;
            self.d.leases.release(id)?;
            finished = Some(next);
            Ok(())
        })?;
        let finished = finished.expect("set in the transaction");
        if finished.owner_session_id.is_none() {
            // The task is done with this session (terminal, or back to ready).
            let _ = manager.close(&session).await;
        }
        self.emit(CoordinatorEvent::Finished {
            task: id.clone(),
            state: finished.state,
        });
        Ok(())
    }

    /// The connector results of the task's executed actions, as the resumed `session` reads them
    /// (S-102c). A tainted result is recorded as the session's taint before it is read; a result whose
    /// taint cannot be recorded is left out (ADR-0016). Only this task's own actions of its own Chum count.
    fn action_results(
        &self,
        task: &Task,
        session: &SessionId,
        actions: &[Action],
    ) -> PortResult<BTreeMap<Sha256, String>> {
        let mut results = BTreeMap::new();
        for a in actions
            .iter()
            .filter(|a| a.task_id == task.id && a.chum_id == task.chum_id)
        {
            let Some(hash) = &a.result_hash else { continue };
            let Some(stored) = self.d.artifacts.get(&task.chum_id, hash)? else {
                continue;
            };
            let Ok(result) = serde_json::from_slice::<ToolCallResult>(&stored.bytes) else {
                continue;
            };
            if stored.artifact.provenance.tainted && self.mark_tainted(session, hash).is_err() {
                continue;
            }
            results.insert(hash.clone(), action_result_text(&result));
        }
        Ok(results)
    }

    /// Record that the session reads untrusted content; the first mark is audited (refs only).
    fn mark_tainted(&self, session: &SessionId, artifact: &Sha256) -> PortResult<()> {
        self.d.tx.transaction(&mut || {
            if self.d.sessions.mark_tainted(session)? {
                let refs = BTreeMap::from([
                    (
                        "sessionId".to_owned(),
                        Text::new(session.as_str()).map_err(|_| internal("session ref"))?,
                    ),
                    (
                        "artifact".to_owned(),
                        Text::new(artifact.as_str()).map_err(|_| internal("artifact ref"))?,
                    ),
                ]);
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
                    what: AuditVerb::new("session.taint").map_err(|_| internal("audit verb"))?,
                    refs,
                    hashes: vec![],
                })?;
            }
            Ok(())
        })
    }

    fn task_actions(&self, task: &Task) -> PortResult<Vec<Action>> {
        Ok(self
            .d
            .actions
            .list_by_state(&ALL_ACTION_STATES, Some(&task.chum_id))?
            .into_iter()
            .filter(|a| a.task_id == task.id)
            .collect())
    }

    /// Whether one of the task's actions waits for the user's decision (§10.4).
    fn waits_for_user(&self, task: &Task) -> PortResult<bool> {
        Ok(self
            .task_actions(task)?
            .iter()
            .any(|a| AWAITING_USER.contains(&a.state)))
    }

    /// Store the session's reply as a Chum message, or a marker when the turn said nothing.
    fn reply(&self, chum: &ChumId, session: &SessionId, text: &str, now: EpochMs) -> PortResult<()> {
        let text = text.trim();
        if text.is_empty() {
            self.post(chum, session, MessageRole::System, ANSWER_DELIVERED_NOTE, now)
        } else {
            self.post(chum, session, MessageRole::Chum, text, now)
        }
    }

    fn post(
        &self,
        chum: &ChumId,
        session: &SessionId,
        role: MessageRole,
        body: &str,
        now: EpochMs,
    ) -> PortResult<()> {
        self.d.messages.append(&Message {
            id: self
                .d
                .ids
                .next()
                .map_err(|_| internal("A message id could not be generated."))?,
            chum_id: chum.clone(),
            seq: PositiveInt::new(1).expect("placeholder; the store assigns it"),
            session_id: session.clone(),
            role,
            content: MessageContent::Text {
                text: message_body(body),
            },
            client_id: None,
            created_at: now,
        })?;
        Ok(())
    }

    fn record_usage(&self, task: &Task, session: &SessionId, turn: &SessionTurn) -> PortResult<()> {
        let now = self.d.clock.now();
        for r in turn_usage_records(
            turn,
            session,
            &task.chum_id,
            Some(task),
            usage_category_for_task(task),
            now,
        ) {
            self.d.usage.insert(&r)?;
        }
        Ok(())
    }

    /// Run a pass now and then every [`COORDINATOR_RESCAN_MS`].
    pub fn start(self: &Arc<Self>) -> PortResult<Vec<TaskId>> {
        self.state.lock().expect("coordinator state").stopped = false;
        let started = self.tick()?;
        self.arm();
        Ok(started)
    }

    fn arm(self: &Arc<Self>) {
        let at = EpochMs::new(self.d.clock.now().get().saturating_add(COORDINATOR_RESCAN_MS))
            .expect("bounded wake time");
        let generation = {
            let mut s = self.state.lock().expect("coordinator state");
            if s.stopped {
                return;
            }
            if let Some(old) = s.timer.take() {
                old.cancel();
            }
            s.generation += 1;
            s.generation
        };
        let weak = Arc::downgrade(self);
        let handle = self.d.timers.at(
            at,
            Box::new(move || {
                if let Some(me) = weak.upgrade() {
                    let _ = me.tick();
                    me.arm();
                }
            }),
        );
        let mut s = self.state.lock().expect("coordinator state");
        if s.stopped || s.generation != generation {
            handle.cancel();
        } else {
            s.timer = Some(handle);
        }
    }

    /// Stop starting tasks. Runs in progress finish their current turn.
    pub fn stop(&self) {
        let mut s = self.state.lock().expect("coordinator state");
        s.stopped = true;
        if let Some(t) = s.timer.take() {
            t.cancel();
        }
    }
}
