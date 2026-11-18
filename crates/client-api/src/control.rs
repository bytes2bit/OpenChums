//! `action.*`, `grant.*` and `alert.*` (SPEC §10.3, §10.4, §10.7, §12.2, ADR-0029). The user's authority
//! enters the runtime here and nowhere else (INV-04): approvals bind to the payload hash the user saw
//! (INV-03), and grants are created, listed and revoked only by these methods. A decision that settles a
//! task's last pending approval lets the task continue.
use crate::{ActionControl, Caller, MethodTable, RuntimeControl, audit, internal, not_found};
use openchums_core::*;
use openchums_protocol::*;
use std::sync::Arc;

/// A grant lasts 90 days unless the user says otherwise (§10.3).
pub const DEFAULT_GRANT_TTL_MS: i64 = 90 * 86_400_000;
/// Executions per local day a grant allows unless the user says otherwise (ADR-0029).
pub const DEFAULT_GRANT_DAILY_LIMIT: u64 = 10;
const PENDING: [ActionState; 2] = [ActionState::Proposed, ActionState::AwaitingApproval];

#[derive(Clone)]
pub struct ControlDeps {
    pub tx: Arc<dyn Transactor>,
    pub chums: Arc<dyn ChumRepository>,
    pub tasks: Arc<dyn TaskRepository>,
    pub actions: Arc<dyn ActionRepository>,
    pub grants: Arc<dyn GrantRepository>,
    pub alerts: Arc<dyn AlertRepository>,
    pub artifacts: Arc<dyn ArtifactStore>,
    pub audit: Arc<dyn AuditLog>,
    pub ids: Arc<dyn IdGen>,
    pub clock: Arc<dyn Clock>,
    pub control: Arc<dyn RuntimeControl>,
    pub action_control: Arc<dyn ActionControl>,
}

fn invalid(message: impl Into<String>) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::InvalidArgument, message.into()).expect("non-empty message")
}
fn precondition(message: impl Into<String>) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::FailedPrecondition, message.into()).expect("non-empty message")
}

impl ControlDeps {
    fn action(&self, id: &ActionId) -> PortResult<Action> {
        self.actions
            .get(id)?
            .ok_or_else(|| not_found(format!("Action {id}")))
    }

    fn card(&self, id: &ActionId) -> PortResult<ActionCard> {
        let action = self.action(id)?;
        let task = self
            .tasks
            .get(&action.task_id)?
            .ok_or_else(|| not_found(format!("Task {}", action.task_id)))?;
        let stored = self
            .artifacts
            .get(&action.chum_id, &action.payload_hash)?
            .ok_or_else(|| internal("The action's stored payload is missing."))?;
        let preview: serde_json::Value = serde_json::from_slice(&stored.bytes)
            .map_err(|_| internal("The action's stored payload is unreadable."))?;
        Ok(ActionCard {
            action,
            task_title: task.title,
            preview,
        })
    }

    /// After a decision: a task waiting for approval with nothing left to decide runs again (§6.1).
    fn continue_task(&self, task: &TaskId) -> PortResult<()> {
        let mut woke = false;
        self.tx.transaction(&mut || {
            woke = false;
            let Some(t) = self.tasks.get(task)? else {
                return Ok(());
            };
            if t.state != TaskState::WaitingApproval {
                return Ok(());
            }
            let pending = self
                .actions
                .list_by_state(&PENDING, Some(&t.chum_id))?
                .iter()
                .any(|a| &a.task_id == task);
            if pending {
                return Ok(());
            }
            let next = transition_task(
                &t,
                TaskState::Running,
                TransitionOptions {
                    at: self.clock.now(),
                    blocked: None,
                },
            )?
            .task;
            self.tasks.update(&next)?;
            woke = true;
            Ok(())
        })?;
        if woke {
            self.control.wake();
        }
        Ok(())
    }

    fn create_grant(&self, caller: &Caller, p: GrantCreateParams) -> PortResult<Grant> {
        if self.chums.get(&p.chum_id)?.is_none() {
            return Err(not_found(format!("Chum {}", p.chum_id)));
        }
        if !is_external_effect(p.effect_ceiling) {
            return Err(invalid(
                "A grant covers external effects only (egress, external.reversible or external.irreversible).",
            ));
        }
        if is_runtime_tool(&p.tool) {
            return Err(invalid("The Chum's own runtime tools need no grant."));
        }
        if p.effect_ceiling == EffectClass::ExternalIrreversible
            && p.constraints.destinations.as_ref().is_none_or(Vec::is_empty)
        {
            return Err(invalid(
                "An irreversible grant needs the exact destinations it covers.",
            ));
        }
        let now = self.clock.now();
        let expires_at = match p.expires_at {
            Some(at) if at <= now => return Err(invalid("The grant would already have expired.")),
            Some(at) => at,
            None => EpochMs::new(now.get().saturating_add(DEFAULT_GRANT_TTL_MS))
                .map_err(|_| internal("grant expiry out of range"))?,
        };
        let grant = Grant {
            id: self.ids.next().map_err(|_| internal("invalid grant id"))?,
            chum_id: p.chum_id,
            tool: p.tool,
            constraints: p.constraints,
            effect_ceiling: p.effect_ceiling,
            expires_at,
            daily_limit: p
                .daily_limit
                .unwrap_or_else(|| PositiveInt::new(DEFAULT_GRANT_DAILY_LIMIT).expect("positive")),
            allow_tainted: p.allow_tainted.unwrap_or(false),
            created_by_client_id: caller.client_id.clone(),
            created_at: now,
            revoked_at: None,
        };
        self.tx.transaction(&mut || {
            self.grants.insert(&grant)?;
            audit(
                self.audit.as_ref(),
                self.ids.as_ref(),
                self.clock.as_ref(),
                caller,
                "grant.create",
                &[
                    ("grant", grant.id.as_str()),
                    ("chum", grant.chum_id.as_str()),
                    ("tool", grant.tool.as_str()),
                ],
            )
        })?;
        Ok(grant)
    }

    fn revoke_grant(&self, caller: &Caller, id: &GrantId) -> PortResult<Grant> {
        let mut out = None;
        self.tx.transaction(&mut || {
            let g = self
                .grants
                .get(id)?
                .ok_or_else(|| not_found(format!("Grant {id}")))?;
            if g.revoked_at.is_some() {
                return Err(precondition(format!("Grant {id} is already revoked.")));
            }
            let mut revoked = g.clone();
            revoked.revoked_at = Some(self.clock.now());
            self.grants.update(&revoked)?;
            audit(
                self.audit.as_ref(),
                self.ids.as_ref(),
                self.clock.as_ref(),
                caller,
                "grant.revoke",
                &[("grant", id.as_str())],
            )?;
            out = Some(revoked);
            Ok(())
        })?;
        Ok(out.expect("revoked in the transaction"))
    }

    fn set_alert(&self, id: &AlertId, resolve: bool) -> PortResult<Alert> {
        let mut out = None;
        self.tx.transaction(&mut || {
            let a = self
                .alerts
                .get(id)?
                .ok_or_else(|| not_found(format!("Alert {id}")))?;
            let target = if resolve {
                AlertState::Resolved
            } else {
                AlertState::Seen
            };
            if a.state == AlertState::Resolved || a.state == target {
                out = Some(a);
                return Ok(());
            }
            if resolve
                && a.kind == AlertKind::ApprovalRequest
                && let Some(action) = &a.action_id
                && PENDING.contains(&self.action(action)?.state)
            {
                return Err(precondition(
                    "Approve or deny the action; its request resolves itself.",
                ));
            }
            let mut next = a.clone();
            next.state = target;
            self.alerts.update(&next)?;
            out = Some(next);
            Ok(())
        })?;
        Ok(out.expect("set in the transaction"))
    }
}

/// Register `action.*`, `grant.*` and `alert.*`.
pub fn control_methods(d: ControlDeps) -> MethodTable {
    let mut t = MethodTable::new();
    let d = Arc::new(d);

    let x = d.clone();
    t.add::<ActionListMethod, _, _>(move |_, p| {
        let x = x.clone();
        async move {
            let states = p.states.unwrap_or_else(|| PENDING.to_vec());
            let mut actions = x.actions.list_by_state(&states, p.chum_id.as_ref())?;
            actions.sort_by(|a, b| (a.created_at, a.id.as_str()).cmp(&(b.created_at, b.id.as_str())));
            Ok(ActionList { actions })
        }
    });
    let x = d.clone();
    t.add::<ActionGet, _, _>(move |_, p| {
        let x = x.clone();
        async move { x.card(&p.action_id) }
    });
    let x = d.clone();
    t.add::<ActionApprove, _, _>(move |caller, p| {
        let x = x.clone();
        async move {
            let action = x
                .action_control
                .approve(&p.action_id, &caller.client_id, &p.payload_hash)
                .await?;
            x.continue_task(&action.task_id)?;
            Ok(action)
        }
    });
    let x = d.clone();
    t.add::<ActionDeny, _, _>(move |caller, p| {
        let x = x.clone();
        async move {
            let action = x.action(&p.action_id)?;
            if !matches!(
                action.state,
                ActionState::Proposed | ActionState::AwaitingApproval | ActionState::Approved
            ) {
                return Err(precondition(format!(
                    "Action {} has already {}.",
                    action.id,
                    if action.state == ActionState::Executing {
                        "started"
                    } else {
                        "finished"
                    }
                )));
            }
            let denied = x.action_control.deny(&p.action_id, &caller.client_id)?;
            x.continue_task(&denied.task_id)?;
            Ok(denied)
        }
    });

    let x = d.clone();
    t.add::<ActionResolve, _, _>(move |caller, p| {
        let x = x.clone();
        async move {
            let action = x.action(&p.action_id)?;
            if action.state != ActionState::InDoubt {
                return Err(precondition(format!(
                    "Action {} is not in doubt; it is {}.",
                    action.id,
                    crate::enum_name(&action.state)
                )));
            }
            let settled = match p.outcome {
                None => x.action_control.reconcile(&p.action_id).await?,
                Some(o) => x.action_control.resolve(
                    &p.action_id,
                    o == ActionResolution::Succeeded,
                    &caller.client_id,
                )?,
            };
            x.continue_task(&settled.task_id)?;
            Ok(settled)
        }
    });
    let x = d.clone();
    t.add::<GrantListMethod, _, _>(move |_, p| {
        let x = x.clone();
        async move {
            let mut grants = x.grants.list_active(&p.chum_id, x.clock.now())?;
            grants.sort_by(|a, b| (a.created_at, a.id.as_str()).cmp(&(b.created_at, b.id.as_str())));
            Ok(GrantList { grants })
        }
    });
    let x = d.clone();
    t.add::<GrantCreate, _, _>(move |caller, p| {
        let x = x.clone();
        async move { x.create_grant(&caller, p) }
    });
    let x = d.clone();
    t.add::<GrantRevoke, _, _>(move |caller, p| {
        let x = x.clone();
        async move { x.revoke_grant(&caller, &p.grant_id) }
    });

    let x = d.clone();
    t.add::<AlertListMethod, _, _>(move |_, p| {
        let x = x.clone();
        async move {
            let states = p
                .states
                .unwrap_or_else(|| vec![AlertState::Unread, AlertState::Seen]);
            let mut alerts = x.alerts.list_by_chum(&p.chum_id, Some(&states))?;
            alerts.sort_by(|a, b| (b.created_at, b.id.as_str()).cmp(&(a.created_at, a.id.as_str())));
            Ok(AlertList { alerts })
        }
    });
    let x = d.clone();
    t.add::<AlertAck, _, _>(move |_, p| {
        let x = x.clone();
        async move { x.set_alert(&p.alert_id, false) }
    });
    let x = d;
    t.add::<AlertDismiss, _, _>(move |_, p| {
        let x = x.clone();
        async move { x.set_alert(&p.alert_id, true) }
    });
    t
}
