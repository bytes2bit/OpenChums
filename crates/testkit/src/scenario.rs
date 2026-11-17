//! A fresh migrated store and deterministic offline engine, usable without a running daemon.
use crate::*;
use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_store::*;
use std::{path::PathBuf, sync::Arc};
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
}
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
    }
}
#[derive(Default)]
pub struct ScenarioOptions {
    pub engine: FakeEngineOptions,
    pub start: Option<EpochMs>,
}
pub struct Scenario {
    pub root: PathBuf,
    pub home: HomeLayout,
    pub db: Database,
    pub clock: Arc<FakeClock>,
    pub ids: Arc<SequentialIds>,
    pub engine: FakeEngine,
    pub repos: Repositories,
    _temp: TempHome,
}
impl Scenario {
    pub fn add_chum(&self) -> PortResult<Chum> {
        self.add_chum_with(serde_json::Map::new())
    }
    pub fn add_chum_with(&self, overrides: JsonObject) -> PortResult<Chum> {
        let mut value = serde_json::json!({"id":self.ids.next::<ChumId>().map_err(|_|openchums_store::store_error("invalid chum ID"))?,"name":"Ledger","timezone":"Europe/Paris","locale":"fr-FR","paused":false,"createdAt":self.clock.now()});
        value.as_object_mut().unwrap().extend(overrides);
        let chum: Chum =
            serde_json::from_value(value).map_err(|_| openchums_store::store_error("invalid chum"))?;
        self.repos.chums.insert(&chum)?;
        init_chum_dirs(&self.home, &chum.id)?;
        Ok(chum)
    }
    pub fn close(self) {
        drop(self)
    }
}
pub fn start_scenario(options: ScenarioOptions) -> PortResult<Scenario> {
    let temp = TempHome::new().map_err(|_| store_error("temporary home unavailable"))?;
    let root = temp.path().to_path_buf();
    let home = init_home(root.join("home"))?;
    let clock = Arc::new(options.start.map(FakeClock::new).unwrap_or_default());
    let ids = Arc::new(SequentialIds::default());
    let db = Database::open(&home.database)?;
    migrate(&db, &migrations(), clock.as_ref())?;
    let repos = repositories(&db, &home, ids.clone());
    let engine = FakeEngine::new(options.engine);
    Ok(Scenario {
        root,
        home,
        db,
        clock,
        ids,
        engine,
        repos,
        _temp: temp,
    })
}
