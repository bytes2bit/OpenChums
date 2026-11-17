//! The repository bundle: every port implementation over one database and home, as the composition
//! root and test scenarios wire them.
use crate::*;
use openchums_core::*;
use openchums_protocol::IdGen;
use std::sync::Arc;

#[derive(Clone)]
pub struct Repositories {
    pub chums: Arc<dyn ChumRepository>,
    pub responsibilities: Arc<dyn ResponsibilityRepository>,
    pub triggers: Arc<dyn TriggerRepository>,
    pub events: Arc<dyn EventRepository>,
    pub tasks: Arc<dyn TaskRepository>,
    pub leases: Arc<dyn LeaseRepository>,
    pub sessions: Arc<dyn SessionRepository>,
    pub messages: Arc<dyn MessageRepository>,
    pub stream: Arc<dyn EventStream>,
    pub memories: Arc<dyn MemoryRepository>,
    pub skills: Arc<dyn SkillStore>,
    pub artifacts: Arc<dyn ArtifactStore>,
    pub actions: Arc<dyn ActionRepository>,
    pub grants: Arc<dyn GrantRepository>,
    pub alerts: Arc<dyn AlertRepository>,
    pub connectors: Arc<dyn ConnectorRepository>,
    pub audit: Arc<dyn AuditLog>,
    pub routing: Arc<dyn RoutingRepository>,
    pub usage: Arc<dyn UsageRepository>,
    pub clients: Arc<dyn ClientRepository>,
}
/// Build every repository over `db` and `home`; `ids` is used only for lease identifiers.
pub fn repositories(db: &Database, home: &HomeLayout, ids: Arc<dyn IdGen>) -> Repositories {
    Repositories {
        chums: Arc::new(chum_repository(db)),
        responsibilities: Arc::new(responsibility_repository(db)),
        triggers: Arc::new(trigger_repository(db)),
        events: Arc::new(event_repository(db)),
        tasks: Arc::new(task_repository(db)),
        leases: Arc::new(lease_repository(db, ids)),
        sessions: Arc::new(session_repository(db)),
        messages: Arc::new(message_repository(db)),
        stream: Arc::new(event_stream(db)),
        memories: Arc::new(memory_repository(db)),
        skills: Arc::new(skill_store(db, home)),
        artifacts: Arc::new(artifact_store(db, home)),
        actions: Arc::new(action_repository(db)),
        grants: Arc::new(grant_repository(db)),
        alerts: Arc::new(alert_repository(db)),
        connectors: Arc::new(connector_repository(db)),
        audit: Arc::new(audit_log(db)),
        routing: Arc::new(routing_repository(db)),
        usage: Arc::new(usage_repository(db)),
        clients: Arc::new(client_repository(db)),
    }
}
