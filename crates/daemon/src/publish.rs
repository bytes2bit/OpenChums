//! Every client-visible change reaches the per-Chum event stream (§12.2, ADR-0027). The composition root
//! wraps the repositories so each write also publishes its record, inside the writer's transaction when it
//! has one: a change that rolls back takes its event with it, and none is missed.
use openchums_client_api::ChangeFeed;
use openchums_core::*;
use openchums_protocol::*;
use openchums_store::Repositories;
use serde_json::Value;
use std::sync::Arc;

fn data(key: &str, v: &impl serde::Serialize) -> JsonObject {
    let mut m = JsonObject::new();
    m.insert(key.into(), serde_json::to_value(v).unwrap_or(Value::Null));
    m
}

/// Wrap the repositories whose records clients follow: Chums, tasks, sessions, messages, actions, alerts,
/// grants, memories and connector installs.
pub fn publishing(repos: Repositories, feed: Arc<ChangeFeed>) -> Repositories {
    Repositories {
        chums: Arc::new(Chums(repos.chums.clone(), feed.clone())),
        tasks: Arc::new(Tasks(repos.tasks.clone(), feed.clone())),
        sessions: Arc::new(Sessions(repos.sessions.clone(), feed.clone())),
        messages: Arc::new(Messages(repos.messages.clone(), feed.clone())),
        actions: Arc::new(Actions(repos.actions.clone(), feed.clone())),
        alerts: Arc::new(Alerts(repos.alerts.clone(), feed.clone())),
        grants: Arc::new(Grants(repos.grants.clone(), feed.clone())),
        memories: Arc::new(Memories(repos.memories.clone(), feed.clone())),
        connectors: Arc::new(Connectors(repos.connectors.clone(), repos.chums.clone(), feed)),
        ..repos
    }
}

struct Chums(Arc<dyn ChumRepository>, Arc<ChangeFeed>);
impl ChumRepository for Chums {
    fn insert(&self, v: &Chum) -> PortResult<()> {
        self.0.insert(v)?;
        self.1.publish(&v.id, "chum.created", data("chum", v)).map(|_| ())
    }
    fn update(&self, v: &Chum) -> PortResult<()> {
        self.0.update(v)?;
        self.1.publish(&v.id, "chum.updated", data("chum", v)).map(|_| ())
    }
    fn get(&self, id: &ChumId) -> PortResult<Option<Chum>> {
        self.0.get(id)
    }
    fn list(&self) -> PortResult<Vec<Chum>> {
        self.0.list()
    }
}

struct Tasks(Arc<dyn TaskRepository>, Arc<ChangeFeed>);
impl TaskRepository for Tasks {
    fn insert_if_new(&self, v: &Task) -> PortResult<TaskInsertResult> {
        let r = self.0.insert_if_new(v)?;
        if r.created {
            self.1
                .publish(&r.task.chum_id, "task.created", data("task", &r.task))?;
        }
        Ok(r)
    }
    fn update(&self, v: &Task) -> PortResult<()> {
        self.0.update(v)?;
        self.1
            .publish(&v.chum_id, "task.updated", data("task", v))
            .map(|_| ())
    }
    fn get(&self, id: &TaskId) -> PortResult<Option<Task>> {
        self.0.get(id)
    }
    fn get_by_idempotency_key(&self, key: &str) -> PortResult<Option<Task>> {
        self.0.get_by_idempotency_key(key)
    }
    fn list_by_state(&self, states: &[TaskState], chum_id: Option<&ChumId>) -> PortResult<Vec<Task>> {
        self.0.list_by_state(states, chum_id)
    }
}

struct Sessions(Arc<dyn SessionRepository>, Arc<ChangeFeed>);
impl Sessions {
    fn publish(&self, id: &SessionId) -> PortResult<()> {
        if let Some(s) = self.0.get(id)? {
            self.1
                .publish(&s.chum_id, "session.updated", data("session", &s))?;
        }
        Ok(())
    }
}
impl SessionRepository for Sessions {
    fn insert(&self, v: &Session) -> PortResult<()> {
        self.0.insert(v)?;
        self.1
            .publish(&v.chum_id, "session.updated", data("session", v))
            .map(|_| ())
    }
    fn update(&self, v: &Session) -> PortResult<()> {
        self.0.update(v)?;
        self.publish(&v.id)
    }
    fn mark_tainted(&self, id: &SessionId) -> PortResult<bool> {
        let changed = self.0.mark_tainted(id)?;
        if changed {
            self.publish(id)?;
        }
        Ok(changed)
    }
    fn get(&self, id: &SessionId) -> PortResult<Option<Session>> {
        self.0.get(id)
    }
    fn list_by_chum(&self, id: &ChumId) -> PortResult<Vec<Session>> {
        self.0.list_by_chum(id)
    }
    fn list_by_task(&self, id: &TaskId) -> PortResult<Vec<Session>> {
        self.0.list_by_task(id)
    }
    fn get_foreground(&self, id: &ChumId) -> PortResult<Option<SessionId>> {
        self.0.get_foreground(id)
    }
    fn set_foreground(&self, id: &ChumId, session: Option<&SessionId>) -> PortResult<()> {
        self.0.set_foreground(id, session)?;
        let mut m = JsonObject::new();
        m.insert(
            "sessionId".into(),
            session.map_or(Value::Null, |s| Value::String(s.as_str().into())),
        );
        self.1.publish(id, "conversation.foreground", m).map(|_| ())
    }
}

struct Messages(Arc<dyn MessageRepository>, Arc<ChangeFeed>);
impl MessageRepository for Messages {
    fn append(&self, v: &Message) -> PortResult<Message> {
        let m = self.0.append(v)?;
        self.1
            .publish(&m.chum_id, "message.created", data("message", &m))?;
        Ok(m)
    }
    fn list_by_chum(
        &self,
        id: &ChumId,
        after: Option<u64>,
        limit: Option<usize>,
    ) -> PortResult<Vec<Message>> {
        self.0.list_by_chum(id, after, limit)
    }
    fn list_by_session(&self, id: &SessionId) -> PortResult<Vec<Message>> {
        self.0.list_by_session(id)
    }
    fn delete_transcript(&self, id: &SessionId) -> PortResult<u64> {
        // The session's own update (archived) is published by the session repository.
        self.0.delete_transcript(id)
    }
}

struct Actions(Arc<dyn ActionRepository>, Arc<ChangeFeed>);
impl ActionRepository for Actions {
    fn insert(&self, v: &Action) -> PortResult<()> {
        self.0.insert(v)?;
        self.1
            .publish(&v.chum_id, "action.updated", data("action", v))
            .map(|_| ())
    }
    fn update(&self, v: &Action, from: ActionState) -> PortResult<()> {
        self.0.update(v, from)?;
        self.1
            .publish(&v.chum_id, "action.updated", data("action", v))
            .map(|_| ())
    }
    fn get(&self, id: &ActionId) -> PortResult<Option<Action>> {
        self.0.get(id)
    }
    fn list_by_state(&self, states: &[ActionState], chum_id: Option<&ChumId>) -> PortResult<Vec<Action>> {
        self.0.list_by_state(states, chum_id)
    }
    fn count_executed_under_grant(&self, id: &GrantId, since: i64) -> PortResult<u64> {
        self.0.count_executed_under_grant(id, since)
    }
}

struct Alerts(Arc<dyn AlertRepository>, Arc<ChangeFeed>);
impl AlertRepository for Alerts {
    fn insert(&self, v: &Alert) -> PortResult<()> {
        self.0.insert(v)?;
        self.1
            .publish(&v.chum_id, "alert.created", data("alert", v))
            .map(|_| ())
    }
    fn update(&self, v: &Alert) -> PortResult<()> {
        self.0.update(v)?;
        self.1
            .publish(&v.chum_id, "alert.updated", data("alert", v))
            .map(|_| ())
    }
    fn get(&self, id: &AlertId) -> PortResult<Option<Alert>> {
        self.0.get(id)
    }
    fn list_by_chum(&self, id: &ChumId, states: Option<&[AlertState]>) -> PortResult<Vec<Alert>> {
        self.0.list_by_chum(id, states)
    }
}

struct Grants(Arc<dyn GrantRepository>, Arc<ChangeFeed>);
impl GrantRepository for Grants {
    fn insert(&self, v: &Grant) -> PortResult<()> {
        self.0.insert(v)?;
        self.1
            .publish(&v.chum_id, "grant.updated", data("grant", v))
            .map(|_| ())
    }
    fn update(&self, v: &Grant) -> PortResult<()> {
        self.0.update(v)?;
        self.1
            .publish(&v.chum_id, "grant.updated", data("grant", v))
            .map(|_| ())
    }
    fn get(&self, id: &GrantId) -> PortResult<Option<Grant>> {
        self.0.get(id)
    }
    fn list_active(&self, id: &ChumId, now: EpochMs) -> PortResult<Vec<Grant>> {
        self.0.list_active(id, now)
    }
    fn revoke_namespace(&self, namespace: &str, at: EpochMs) -> PortResult<Vec<Grant>> {
        let revoked = self.0.revoke_namespace(namespace, at)?;
        for g in &revoked {
            self.1.publish(&g.chum_id, "grant.updated", data("grant", g))?;
        }
        Ok(revoked)
    }
}

struct Memories(Arc<dyn MemoryRepository>, Arc<ChangeFeed>);
impl MemoryRepository for Memories {
    fn active_for(&self, id: &ChumId, key: &str) -> PortResult<Option<MemoryRecord>> {
        self.0.active_for(id, key)
    }
    fn apply(&self, write: &MemoryWrite) -> PortResult<()> {
        self.0.apply(write)?;
        if let MemoryWrite::Insert { record, .. } = write {
            self.1
                .publish(&record.chum_id, "memory.updated", data("memory", record))?;
        }
        Ok(())
    }
    fn search(&self, id: &ChumId, query: &str, limit: usize) -> PortResult<Vec<MemoryRecord>> {
        self.0.search(id, query, limit)
    }
    fn mark_used(&self, ids: &[MemoryId], at: EpochMs) -> PortResult<()> {
        self.0.mark_used(ids, at)
    }
    fn history(&self, id: &ChumId, key: &str) -> PortResult<Vec<MemoryRecord>> {
        self.0.history(id, key)
    }
    fn count_created_since(&self, id: &ChumId, at: EpochMs) -> PortResult<u64> {
        self.0.count_created_since(id, at)
    }
    fn get(&self, id: &MemoryId) -> PortResult<Option<MemoryRecord>> {
        self.0.get(id)
    }
    fn delete(&self, id: &MemoryId) -> PortResult<()> {
        let before = self.0.get(id)?;
        self.0.delete(id)?;
        if let Some(r) = before {
            let mut m = JsonObject::new();
            m.insert("memoryId".into(), Value::String(id.as_str().into()));
            self.1.publish(&r.chum_id, "memory.deleted", m)?;
        }
        Ok(())
    }
}

/// Connector installs belong to the runtime, not a Chum; every Chum's stream hears about them.
struct Connectors(
    Arc<dyn ConnectorRepository>,
    Arc<dyn ChumRepository>,
    Arc<ChangeFeed>,
);
impl Connectors {
    fn publish(&self, v: &ConnectorInstall) -> PortResult<()> {
        for chum in self.1.list()? {
            self.2
                .publish(&chum.id, "connector.updated", data("connector", v))?;
        }
        Ok(())
    }
}
impl ConnectorRepository for Connectors {
    fn insert(&self, v: &ConnectorInstall) -> PortResult<()> {
        self.0.insert(v)?;
        self.publish(v)
    }
    fn update(&self, v: &ConnectorInstall) -> PortResult<()> {
        self.0.update(v)?;
        self.publish(v)
    }
    fn get(&self, id: &ConnectorInstallId) -> PortResult<Option<ConnectorInstall>> {
        self.0.get(id)
    }
    fn list(&self) -> PortResult<Vec<ConnectorInstall>> {
        self.0.list()
    }
}
