use crate::{Database, StoreResult, json::*};
use openchums_core::{ChumRepository, ResponsibilityRepository, TriggerRepository};
use openchums_protocol::*;
use rusqlite::{OptionalExtension, params};
#[derive(Clone)]
pub struct SqliteChumRepository(Database);
pub fn chum_repository(db: &Database) -> SqliteChumRepository {
    SqliteChumRepository(db.clone())
}
impl ChumRepository for SqliteChumRepository {
    fn insert(&self, v: &Chum) -> StoreResult<()> {
        self.0.execute(
            "INSERT INTO chums (id,created_at,data) VALUES(?,?,?)",
            params![v.id.as_str(), v.created_at.get(), encode(v)?],
        )
    }
    fn update(&self, v: &Chum) -> StoreResult<()> {
        changed(
            &self.0,
            "UPDATE chums SET data=? WHERE id=?",
            params![encode(v)?, v.id.as_str()],
        )
    }
    fn get(&self, id: &ChumId) -> StoreResult<Option<Chum>> {
        one(&self.0, "SELECT data FROM chums WHERE id=?", [id.as_str()])
    }
    fn list(&self) -> StoreResult<Vec<Chum>> {
        many(&self.0, "SELECT data FROM chums ORDER BY created_at,id", [])
    }
}
#[derive(Clone)]
pub struct SqliteResponsibilityRepository(Database);
pub fn responsibility_repository(db: &Database) -> SqliteResponsibilityRepository {
    SqliteResponsibilityRepository(db.clone())
}
impl ResponsibilityRepository for SqliteResponsibilityRepository {
    fn insert(&self, v: &Responsibility) -> StoreResult<()> {
        self.0.execute(
            "INSERT INTO responsibilities (id,chum_id,data) VALUES(?,?,?)",
            params![v.id.as_str(), v.chum_id.as_str(), encode(v)?],
        )
    }
    fn list_by_chum(&self, id: &ChumId) -> StoreResult<Vec<Responsibility>> {
        many(
            &self.0,
            "SELECT data FROM responsibilities WHERE chum_id=? ORDER BY id",
            [id.as_str()],
        )
    }
}
#[derive(Clone)]
pub struct SqliteTriggerRepository(Database);
pub fn trigger_repository(db: &Database) -> SqliteTriggerRepository {
    SqliteTriggerRepository(db.clone())
}
impl TriggerRepository for SqliteTriggerRepository {
    fn insert(&self, v: &Trigger) -> StoreResult<()> {
        self.0.execute(
            "INSERT INTO triggers(id,chum_id,enabled,data) VALUES(?,?,?,?)",
            params![v.id.as_str(), v.chum_id.as_str(), v.enabled, encode(v)?],
        )
    }
    fn update(&self, v: &Trigger) -> StoreResult<()> {
        changed(
            &self.0,
            "UPDATE triggers SET enabled=?,data=? WHERE id=?",
            params![v.enabled, encode(v)?, v.id.as_str()],
        )
    }
    fn get(&self, id: &TriggerId) -> StoreResult<Option<Trigger>> {
        one(&self.0, "SELECT data FROM triggers WHERE id=?", [id.as_str()])
    }
    fn list_by_chum(&self, id: &ChumId) -> StoreResult<Vec<Trigger>> {
        many(
            &self.0,
            "SELECT data FROM triggers WHERE chum_id=? ORDER BY id",
            [id.as_str()],
        )
    }
    fn list_enabled(&self) -> StoreResult<Vec<Trigger>> {
        many(
            &self.0,
            "SELECT data FROM triggers WHERE enabled=1 ORDER BY id",
            [],
        )
    }
    fn get_evaluated_until(&self, id: &TriggerId) -> StoreResult<Option<EpochMs>> {
        let at: Option<Option<i64>> = self.0.with_conn(|c| {
            c.query_row(
                "SELECT evaluated_until FROM triggers WHERE id=?",
                [id.as_str()],
                |r| r.get(0),
            )
            .optional()
        })?;
        at.flatten()
            .map(|v| {
                EpochMs::new(v).map_err(|_| crate::store_error("Stored trigger cursor fails validation."))
            })
            .transpose()
    }
    fn set_evaluated_until(&self, id: &TriggerId, at: EpochMs) -> StoreResult<()> {
        changed(
            &self.0,
            "UPDATE triggers SET evaluated_until=? WHERE id=?",
            params![at.get(), id.as_str()],
        )
    }
}
