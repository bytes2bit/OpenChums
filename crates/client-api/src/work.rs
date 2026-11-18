//! `runtime.*`, `chum.*`, `task.*` and `activity.*` (SPEC §12.2, §12.3, §10.7, §15.3). Every change is made
//! for the calling client, audited with it as the actor, and reaches the event stream through the
//! repositories the composition root publishes from.
use crate::{Caller, ChangeFeed, MethodTable};
use openchums_core::*;
use openchums_protocol::*;
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};

/// What only the composition root can do: process-wide state and the subsystems behind ports.
pub trait RuntimeControl: Send + Sync {
    fn version(&self) -> String;
    fn paused(&self) -> bool;
    fn set_paused(&self, paused: bool);
    /// Whether a model engine is configured.
    fn engine(&self) -> bool;
    /// The `doctor` checks (§15.3).
    fn health(&self) -> BoxFuture<'_, Vec<HealthCheck>>;
    /// Start subscription sign-in on the engine (ADR-0041).
    fn sign_in(&self) -> BoxFuture<'_, PortResult<EngineSignIn>>;
    /// Sign out of the subscription: delete and revoke the credentials.
    fn sign_out(&self) -> BoxFuture<'_, PortResult<()>>;
    /// Create a new Chum's private directories (§4.5).
    fn prepare_chum(&self, id: &ChumId) -> PortResult<()>;
    /// A change may let work start: run a coordinator pass soon.
    fn wake(&self);
}

/// The action pipeline's user decisions, reached through the composition root (INV-04).
pub trait ActionControl: Send + Sync {
    /// The user approves an action for exactly `payload_hash` (INV-03); it runs now. Returns the action as
    /// it stands afterwards.
    fn approve<'a>(
        &'a self,
        id: &'a ActionId,
        client: &'a ClientId,
        payload_hash: &'a Sha256,
    ) -> BoxFuture<'a, PortResult<Action>>;
    /// The user declines (or voids) an action that has not executed; a waiting call is told so.
    fn deny(&self, id: &ActionId, client: &ClientId) -> PortResult<Action>;
    /// Ask the connector again whether an `in_doubt` action happened (§10.6).
    fn reconcile<'a>(&'a self, id: &'a ActionId) -> BoxFuture<'a, PortResult<Action>>;
    /// The user's word on an `in_doubt` action: it happened, or it did not.
    fn resolve(&self, id: &ActionId, happened: bool, client: &ClientId) -> PortResult<Action>;
}

#[derive(Clone)]
pub struct WorkDeps {
    pub tx: Arc<dyn Transactor>,
    pub chums: Arc<dyn ChumRepository>,
    pub tasks: Arc<dyn TaskRepository>,
    pub sessions: Arc<dyn SessionRepository>,
    pub leases: Arc<dyn LeaseRepository>,
    pub actions: Arc<dyn ActionRepository>,
    pub alerts: Arc<dyn AlertRepository>,
    pub routing: Arc<dyn RoutingRepository>,
    pub usage: Arc<dyn UsageRepository>,
    pub audit: Arc<dyn AuditLog>,
    pub ids: Arc<dyn IdGen>,
    pub clock: Arc<dyn Clock>,
    pub feed: Arc<ChangeFeed>,
    pub control: Arc<dyn RuntimeControl>,
    pub action_control: Arc<dyn ActionControl>,
}

const MAX_USAGE_RECORDS: usize = 500;
const MAX_RECENT_TASKS: usize = 20;

pub(crate) fn not_found(what: impl std::fmt::Display) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::NotFound, format!("{what} does not exist.")).expect("non-empty message")
}
pub(crate) fn internal(message: &str) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::Internal, message).expect("non-empty message")
}
pub(crate) fn text<const MIN: usize, const MAX: usize>(s: impl Into<String>) -> Text<MIN, MAX> {
    let s: String = s.into();
    let mut n = 0;
    let cut: String = s
        .chars()
        .take_while(|c| {
            n += c.len_utf16();
            n <= MAX
        })
        .collect();
    Text::new(cut).expect("bounded text")
}

/// Append an audit entry with the client as actor and the given refs.
pub(crate) fn audit(
    log: &dyn AuditLog,
    ids: &dyn IdGen,
    clock: &dyn Clock,
    caller: &Caller,
    what: &str,
    refs: &[(&str, &str)],
) -> PortResult<()> {
    log.append(&AuditEntry {
        id: ids.next().map_err(|_| internal("invalid audit id"))?,
        at: clock.now(),
        actor: caller.actor(),
        what: AuditVerb::new(what).map_err(|_| internal("invalid audit verb"))?,
        refs: refs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), text::<0, 512>(*v)))
            .collect::<BTreeMap<_, _>>(),
        hashes: vec![],
    })
}

fn kind_wire(k: ActivityKind) -> ActivityKindWire {
    match k {
        ActivityKind::Working => ActivityKindWire::Working,
        ActivityKind::Learning => ActivityKindWire::Learning,
        ActivityKind::WaitingInput => ActivityKindWire::WaitingInput,
        ActivityKind::WaitingApproval => ActivityKindWire::WaitingApproval,
        ActivityKind::Blocked => ActivityKindWire::Blocked,
        ActivityKind::Available => ActivityKindWire::Available,
    }
}

impl WorkDeps {
    fn chum(&self, id: &ChumId) -> PortResult<Chum> {
        self.chums.get(id)?.ok_or_else(|| not_found(format!("Chum {id}")))
    }
    fn task(&self, id: &TaskId) -> PortResult<Task> {
        self.tasks.get(id)?.ok_or_else(|| not_found(format!("Task {id}")))
    }
    fn audit(&self, caller: &Caller, what: &str, refs: &[(&str, &str)]) -> PortResult<()> {
        audit(
            self.audit.as_ref(),
            self.ids.as_ref(),
            self.clock.as_ref(),
            caller,
            what,
            refs,
        )
    }

    fn usage(&self, p: &UsageParams) -> PortResult<UsageReport> {
        let mut records = self.usage.list(&UsageRepositoryFilter {
            chum_id: p.chum_id.clone(),
            task_id: p.task_id.clone(),
            since: p.since,
        })?;
        let totals = sum_usage(&records);
        let groups = usage_groups(&records);
        let quota = latest_quota(&records);
        records.sort_by_key(|r| std::cmp::Reverse(r.recorded_at));
        records.truncate(MAX_USAGE_RECORDS);
        let n = |v: u64| NonNegInt::new(v).map_err(|_| internal("usage total overflow"));
        Ok(UsageReport {
            totals: UsageTotalsReport {
                turns: n(totals.turns as u64)?,
                tokens: n(totals.tokens)?,
                reasoning_tokens: n(totals.reasoning_tokens)?,
                cache_read_tokens: n(totals.cache_read_tokens)?,
                unmeasured: totals.unmeasured,
                estimated: totals.estimated,
            },
            groups: groups
                .into_iter()
                .map(|g| {
                    let sum = |m: &MetricTotal| -> PortResult<MetricSum> {
                        Ok(MetricSum {
                            value: n(m.value)?,
                            provider_turns: n(m.provider)?,
                            estimated_turns: n(m.estimated)?,
                            unavailable_turns: n(m.unavailable)?,
                        })
                    };
                    Ok(UsageGroupReport {
                        category: g.category,
                        family: g.family,
                        model_id: NonEmpty::new(g.model_id.clone()).map_err(|_| internal("model id"))?,
                        effort: Effort::new(g.effort.clone()).map_err(|_| internal("effort"))?,
                        served_models: g
                            .served_models
                            .iter()
                            .filter_map(|m| NonEmpty::new(m.clone()).ok())
                            .collect(),
                        turns: n(g.turns)?,
                        cold_turns: n(g.cold_turns)?,
                        tokens: n(g.tokens)?,
                        uncached_input: sum(&g.uncached_input)?,
                        cache_read: sum(&g.cache_read)?,
                        cache_write: sum(&g.cache_write)?,
                        output: sum(&g.output)?,
                        reasoning: sum(&g.reasoning)?,
                    })
                })
                .collect::<PortResult<Vec<_>>>()?,
            // A stored snapshot that no longer validates is left out rather than shown wrong.
            quota_reported_at: quota.as_ref().map(|(at, _)| *at),
            quota: quota.and_then(|(_, q)| serde_json::from_value(serde_json::Value::Object(q)).ok()),
            records,
        })
    }

    fn task_actions(&self, task: &Task) -> PortResult<Vec<Action>> {
        let mut actions: Vec<Action> = self
            .actions
            .list_by_state(&ALL_ACTION_STATES, Some(&task.chum_id))?
            .into_iter()
            .filter(|a| a.task_id == task.id)
            .collect();
        actions.sort_by(|a, b| (a.created_at, a.id.as_str()).cmp(&(b.created_at, b.id.as_str())));
        Ok(actions)
    }

    fn detail(&self, id: &TaskId) -> PortResult<TaskDetail> {
        let task = self.task(id)?;
        let sessions = self.sessions.list_by_task(id)?;
        let actions = self.task_actions(&task)?;
        let alerts: Vec<Alert> = self
            .alerts
            .list_by_chum(&task.chum_id, None)?
            .into_iter()
            .filter(|a| {
                a.task_id.as_ref() == Some(id)
                    || a.action_id
                        .as_ref()
                        .is_some_and(|x| actions.iter().any(|a| &a.id == x))
            })
            .collect();
        let routes = self.routing.routes_by_task(id)?;
        let usage = self.usage.list(&UsageRepositoryFilter {
            chum_id: None,
            task_id: Some(id.clone()),
            since: None,
        })?;
        let entry = |at: EpochMs, kind: &str, summary: String, r: Option<&str>| TimelineEntry {
            at,
            kind: text(kind),
            summary: text(summary),
            r#ref: r.map(text),
        };
        let mut timeline = vec![entry(
            task.created_at,
            "task.created",
            task.title.to_string(),
            Some(task.id.as_str()),
        )];
        if let Some(t) = &task.trigger_id {
            timeline.push(entry(
                task.created_at,
                "trigger",
                format!("Created by trigger {t}"),
                Some(t.as_str()),
            ));
        }
        for s in &sessions {
            timeline.push(entry(
                s.created_at,
                "session.started",
                format!(
                    "{} session{}",
                    enum_name(&s.kind),
                    if s.tainted { " (tainted)" } else { "" }
                ),
                Some(s.id.as_str()),
            ));
            if let Some(c) = s.closed_at {
                timeline.push(entry(
                    c,
                    "session.closed",
                    format!("after {} turns", s.turns.get()),
                    Some(s.id.as_str()),
                ));
            }
        }
        for r in &routes {
            timeline.push(entry(
                r.created_at,
                "model.selected",
                format!(
                    "{} at {} effort ({})",
                    r.resolved_model_id.as_str(),
                    r.effort.as_str(),
                    enum_name(&r.reason)
                ),
                Some(r.session_id.as_str()),
            ));
        }
        for u in &usage {
            timeline.push(entry(
                u.recorded_at,
                "turn",
                format!("{} turn on {}", enum_name(&u.category), u.model_id.as_str()),
                Some(u.turn_id.as_str()),
            ));
        }
        for a in &actions {
            timeline.push(entry(
                a.created_at,
                "action",
                format!(
                    "{} ({}) is {}",
                    a.tool.as_str(),
                    enum_name(&a.effect_class),
                    enum_name(&a.state)
                ),
                Some(a.id.as_str()),
            ));
        }
        for a in &alerts {
            timeline.push(entry(
                a.created_at,
                "alert",
                a.title.to_string(),
                Some(a.id.as_str()),
            ));
        }
        if TERMINAL_TASK_STATES.contains(&task.state) {
            let summary = task
                .outcome
                .as_ref()
                .map(|o| format!("{}: {}", enum_name(&task.state), o.summary))
                .unwrap_or_else(|| enum_name(&task.state));
            timeline.push(entry(task.updated_at, "task.finished", summary, None));
        }
        timeline.sort_by_key(|e| e.at);
        Ok(TaskDetail {
            task,
            sessions,
            actions,
            alerts,
            routes,
            usage,
            timeline,
        })
    }

    fn cancel(&self, caller: &Caller, id: &TaskId) -> PortResult<Task> {
        let mut out = None;
        self.tx.transaction(&mut || {
            let task = self.task(id)?;
            if TERMINAL_TASK_STATES.contains(&task.state) {
                return Err(ErrorEnvelope::new(
                    ErrorCode::FailedPrecondition,
                    format!("Task {id} has already finished ({}).", enum_name(&task.state)),
                )
                .expect("non-empty message"));
            }
            let t = transition_task(
                &task,
                TaskState::Cancelled,
                TransitionOptions {
                    at: self.clock.now(),
                    blocked: None,
                },
            )?;
            self.tasks.update(&t.task)?;
            if t.effects.contains(&TaskTransitionEffect::ReleaseLeases) {
                self.leases.release(id)?;
            }
            self.audit(caller, "task.cancel", &[("task", id.as_str())])?;
            out = Some(t);
            Ok(())
        })?;
        let t = out.expect("set in the transaction");
        if t.effects.contains(&TaskTransitionEffect::VoidPendingApprovals) {
            for a in self.task_actions(&t.task)? {
                if matches!(
                    a.state,
                    ActionState::Proposed | ActionState::AwaitingApproval | ActionState::Approved
                ) {
                    // A racing approval may have settled it first; that is its own outcome.
                    let _ = self.action_control.deny(&a.id, &caller.client_id);
                }
            }
        }
        self.control.wake();
        Ok(t.task)
    }

    fn activity(&self, id: &ChumId) -> PortResult<ActivityStatus> {
        let chum = self.chum(id)?;
        let tasks = self.tasks.list_by_state(&ALL_TASK_STATES, Some(id))?;
        let sessions = self.sessions.list_by_chum(id)?;
        let status = derive_status_with_title(chum.paused, &tasks, &sessions, |s| {
            format!("{} session", enum_name(&s.kind))
        });
        let mut recent: Vec<Task> = tasks
            .into_iter()
            .filter(|t| TERMINAL_TASK_STATES.contains(&t.state))
            .collect();
        recent.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
        recent.truncate(MAX_RECENT_TASKS);
        Ok(ActivityStatus {
            chum_id: id.clone(),
            paused: chum.paused,
            headline: kind_wire(status.headline),
            activities: status
                .activities
                .into_iter()
                .map(|a| ActivityEntry {
                    kind: kind_wire(a.kind),
                    title: text(a.title),
                    task_id: a.task_id,
                    session_id: a.session_id,
                    blocked: a.blocked,
                    parked: a.parked,
                })
                .collect(),
            recent,
        })
    }
}

/// Register `runtime.*`, `chum.*`, `task.*` and `activity.*`.
pub fn work_methods(d: WorkDeps) -> MethodTable {
    let mut t = MethodTable::new();
    let d = Arc::new(d);

    let x = d.clone();
    t.add::<RuntimeInfoMethod, _, _>(move |caller, _| {
        let x = x.clone();
        async move {
            Ok(RuntimeInfo {
                version: text(x.control.version()),
                paused: x.control.paused(),
                client_id: caller.client_id,
                now: x.clock.now(),
                engine: x.control.engine(),
            })
        }
    });
    let x = d.clone();
    t.add::<RuntimeHealth, _, _>(move |_, _| {
        let x = x.clone();
        async move {
            Ok(Health {
                checks: x.control.health().await,
            })
        }
    });
    let x = d.clone();
    t.add::<EngineSignInMethod, _, _>(move |caller, _| {
        let x = x.clone();
        async move {
            let started = x.control.sign_in().await?;
            x.audit(&caller, "engine.sign_in", &[])?;
            Ok(started)
        }
    });
    let x = d.clone();
    t.add::<EngineSignOutMethod, _, _>(move |caller, _| {
        let x = x.clone();
        async move {
            x.control.sign_out().await?;
            x.audit(&caller, "engine.sign_out", &[])?;
            Ok(Done { ok: true })
        }
    });
    let x = d.clone();
    t.add::<RuntimePause, _, _>(move |caller, p| {
        let x = x.clone();
        async move {
            x.control.set_paused(p.paused);
            x.audit(
                &caller,
                if p.paused {
                    "runtime.pause"
                } else {
                    "runtime.resume"
                },
                &[],
            )?;
            for chum in x.chums.list()? {
                x.feed.publish_quietly(
                    &chum.id,
                    "runtime.updated",
                    json!({"paused": p.paused})
                        .as_object()
                        .cloned()
                        .unwrap_or_default(),
                );
            }
            if !p.paused {
                x.control.wake();
            }
            Ok(RuntimePaused { paused: p.paused })
        }
    });
    let x = d.clone();
    t.add::<RuntimeUsage, _, _>(move |_, p| {
        let x = x.clone();
        async move { x.usage(&p) }
    });

    let x = d.clone();
    t.add::<ChumListMethod, _, _>(move |_, _| {
        let x = x.clone();
        async move {
            Ok(ChumList {
                chums: x.chums.list()?,
            })
        }
    });
    let x = d.clone();
    t.add::<ChumCreate, _, _>(move |caller, p| {
        let x = x.clone();
        async move {
            let chum = Chum {
                id: x.ids.next().map_err(|_| internal("invalid chum id"))?,
                name: p.name,
                timezone: p.timezone,
                locale: p.locale,
                paused: false,
                appearance: p.appearance,
                created_at: x.clock.now(),
            };
            x.control.prepare_chum(&chum.id)?;
            x.tx.transaction(&mut || {
                x.chums.insert(&chum)?;
                x.audit(&caller, "chum.create", &[("chum", chum.id.as_str())])
            })?;
            Ok(chum)
        }
    });
    let x = d.clone();
    t.add::<ChumConfigure, _, _>(move |caller, p| {
        let x = x.clone();
        async move {
            let mut out = None;
            x.tx.transaction(&mut || {
                let mut chum = x.chum(&p.chum_id)?;
                if let Some(v) = &p.name {
                    chum.name = v.clone();
                }
                if let Some(v) = &p.timezone {
                    chum.timezone = v.clone();
                }
                if let Some(v) = &p.locale {
                    chum.locale = v.clone();
                }
                if let Some(v) = &p.appearance {
                    chum.appearance = Some(v.clone());
                }
                x.chums.update(&chum)?;
                x.audit(&caller, "chum.configure", &[("chum", chum.id.as_str())])?;
                out = Some(chum);
                Ok(())
            })?;
            Ok(out.expect("set in the transaction"))
        }
    });
    let x = d.clone();
    t.add::<ChumPause, _, _>(move |caller, p| {
        let x = x.clone();
        async move {
            let mut out = None;
            x.tx.transaction(&mut || {
                let mut chum = x.chum(&p.chum_id)?;
                chum.paused = p.paused;
                x.chums.update(&chum)?;
                let verb = if p.paused { "chum.pause" } else { "chum.resume" };
                x.audit(&caller, verb, &[("chum", chum.id.as_str())])?;
                out = Some(chum);
                Ok(())
            })?;
            if !p.paused {
                x.control.wake();
            }
            Ok(out.expect("set in the transaction"))
        }
    });

    let x = d.clone();
    t.add::<TaskListMethod, _, _>(move |_, p| {
        let x = x.clone();
        async move {
            let states = p.states.unwrap_or_else(|| ALL_TASK_STATES.to_vec());
            let mut tasks = x.tasks.list_by_state(&states, p.chum_id.as_ref())?;
            tasks.sort_by(|a, b| (b.created_at, b.id.as_str()).cmp(&(a.created_at, a.id.as_str())));
            Ok(TaskList { tasks })
        }
    });
    let x = d.clone();
    t.add::<TaskGet, _, _>(move |_, p| {
        let x = x.clone();
        async move { x.detail(&p.task_id) }
    });
    let x = d.clone();
    t.add::<TaskCancel, _, _>(move |caller, p| {
        let x = x.clone();
        async move { x.cancel(&caller, &p.task_id) }
    });

    let x = d;
    t.add::<ActivityList, _, _>(move |_, p| {
        let x = x.clone();
        async move { x.activity(&p.chum_id) }
    });
    t
}

/// The wire name of an enum value (`waiting_approval`, `external.reversible`).
pub(crate) fn enum_name<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}
