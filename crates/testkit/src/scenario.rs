//! A fresh migrated store and deterministic offline engine, usable without a running daemon.
use crate::*;
use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_store::*;
use std::{path::PathBuf, sync::Arc};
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
