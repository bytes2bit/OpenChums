use crate::{Database, StoreResult, json::*};
use openchums_core::*;
use openchums_protocol::*;
use rusqlite::{params, params_from_iter, types::Value};
#[derive(Clone)]
pub struct SqliteRoutingRepository(Database);
pub fn routing_repository(db: &Database) -> SqliteRoutingRepository {
    SqliteRoutingRepository(db.clone())
}
impl RoutingRepository for SqliteRoutingRepository {
    fn insert_route(&self, v: &ModelRoute) -> StoreResult<()> {
        self.0.execute(
            "INSERT INTO model_routes(id,session_id,task_id,created_at,data) VALUES(?,?,?,?,?)",
            params![
                v.id.as_str(),
                v.session_id.as_str(),
                v.task_id.as_ref().map(|v| v.as_str()),
                v.created_at.get(),
                encode(v)?
            ],
        )
    }
    fn routes_by_session(&self, id: &SessionId) -> StoreResult<Vec<ModelRoute>> {
        many(
            &self.0,
            "SELECT data FROM model_routes WHERE session_id=? ORDER BY created_at,id",
            [id.as_str()],
        )
    }
    fn routes_by_task(&self, id: &TaskId) -> StoreResult<Vec<ModelRoute>> {
        many(
            &self.0,
            "SELECT data FROM model_routes WHERE task_id=? ORDER BY created_at,id",
            [id.as_str()],
        )
    }
    fn intern_prefix_version(&self, v: &PromptPrefixVersion) -> StoreResult<PromptPrefixVersion> {
        let fp = hash_canonical(
            &serde_json::json!({"profileHash":v.profile_hash,"instructionsHash":v.instructions_hash,"toolSchemaHash":v.tool_schema_hash,"skillPins":v.skill_pins,"serializationVersion":v.serialization_version}),
        );
        self.0.execute("INSERT INTO prefix_versions(id,chum_id,fingerprint,data) VALUES(?,?,?,?) ON CONFLICT(chum_id,fingerprint) DO NOTHING",params![v.id.as_str(),v.chum_id.as_str(),fp.as_str(),encode(v)?])?;
        one(
            &self.0,
            "SELECT data FROM prefix_versions WHERE chum_id=? AND fingerprint=?",
            [v.chum_id.as_str(), fp.as_str()],
        )?
        .ok_or_else(|| crate::store_error("Prefix version missing after insertion."))
    }
    fn get_prefix_version(&self, id: &PrefixVersionId) -> StoreResult<Option<PromptPrefixVersion>> {
        one(
            &self.0,
            "SELECT data FROM prefix_versions WHERE id=?",
            [id.as_str()],
        )
    }
    fn save_continuation(&self, v: &ContinuationState) -> StoreResult<()> {
        self.0.execute("INSERT INTO continuations(session_id,family,data) VALUES(?,?,?) ON CONFLICT(session_id,family) DO UPDATE SET data=excluded.data",params![v.session_id.as_str(),enum_str(&v.family),encode(v)?])
    }
    fn continuations(&self, id: &SessionId) -> StoreResult<Vec<ContinuationState>> {
        many(
            &self.0,
            "SELECT data FROM continuations WHERE session_id=? ORDER BY family",
            [id.as_str()],
        )
    }
}
#[derive(Clone)]
pub struct SqliteUsageRepository(Database);
pub fn usage_repository(db: &Database) -> SqliteUsageRepository {
    SqliteUsageRepository(db.clone())
}
impl UsageRepository for SqliteUsageRepository {
    fn insert(&self, v: &UsageRecord) -> StoreResult<()> {
        self.0.execute("INSERT INTO usage_records(turn_id,chum_id,session_id,task_id,category,recorded_at,data) VALUES(?,?,?,?,?,?,?)",params![v.turn_id.as_str(),v.chum_id.as_str(),v.session_id.as_str(),v.task_id.as_ref().map(|v|v.as_str()),enum_str(&v.category),v.recorded_at.get(),encode(v)?])
    }
    fn list(&self, f: &UsageRepositoryFilter) -> StoreResult<Vec<UsageRecord>> {
        let mut clauses = vec![];
        let mut args = vec![];
        if let Some(id) = &f.chum_id {
            clauses.push("chum_id=?");
            args.push(Value::Text(id.to_string()))
        }
        if let Some(id) = &f.task_id {
            clauses.push("task_id=?");
            args.push(Value::Text(id.to_string()))
        }
        if let Some(at) = f.since {
            clauses.push("recorded_at>=?");
            args.push(Value::Integer(at.get()))
        }
        let filter = if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        };
        many(
            &self.0,
            &format!("SELECT data FROM usage_records{filter} ORDER BY recorded_at,turn_id"),
            params_from_iter(args),
        )
    }
}
