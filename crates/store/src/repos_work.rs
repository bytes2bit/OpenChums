use crate::{Database, StoreResult, json::*, store_error};
use openchums_core::*;
use openchums_protocol::*;
use rusqlite::{params, params_from_iter, types::Value};
use std::sync::Arc;
#[derive(Clone)]
pub struct SqliteEventRepository(Database);
pub fn event_repository(db: &Database) -> SqliteEventRepository {
    SqliteEventRepository(db.clone())
}
impl EventRepository for SqliteEventRepository {
    fn insert_if_new(&self, v: &Event) -> StoreResult<bool> {
        let data = encode(v)?;
        self.0.with_conn(|c|c.execute("INSERT INTO events(id,source,external_id,type,received_at,data) VALUES(?,?,?,?,?,?) ON CONFLICT(source,external_id) DO NOTHING",params![v.id.as_str(),v.source.as_str(),v.external_id.as_str(),v.r#type.as_str(),v.received_at.get(),data])).map(|n|n==1)
    }
    fn get_by_source_external_id(&self, s: &str, id: &str) -> StoreResult<Option<Event>> {
        one(
            &self.0,
            "SELECT data FROM events WHERE source=? AND external_id=?",
            [s, id],
        )
    }
}
#[derive(Clone)]
pub struct SqliteTaskRepository(Database);
pub fn task_repository(db: &Database) -> SqliteTaskRepository {
    SqliteTaskRepository(db.clone())
}
impl TaskRepository for SqliteTaskRepository {
    fn insert_if_new(&self, v: &Task) -> StoreResult<TaskInsertResult> {
        let data = encode(v)?;
        let n=self.0.with_conn(|c|c.execute("INSERT INTO tasks(id,chum_id,idempotency_key,state,owner_session_id,created_at,updated_at,data) VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(idempotency_key) DO NOTHING",params![v.id.as_str(),v.chum_id.as_str(),v.idempotency_key.as_str(),enum_str(&v.state),v.owner_session_id.as_ref().map(|v|v.as_str()),v.created_at.get(),v.updated_at.get(),data]))?;
        Ok(TaskInsertResult {
            created: n == 1,
            task: if n == 1 {
                v.clone()
            } else {
                self.get_by_idempotency_key(v.idempotency_key.as_str())?
                    .expect("existing idempotency key")
            },
        })
    }
    fn update(&self, v: &Task) -> StoreResult<()> {
        let data = encode(v)?;
        let prev = self.get(&v.id)?.ok_or_else(|| store_error("Task not found."))?;
        if prev.idempotency_key != v.idempotency_key || prev.chum_id != v.chum_id {
            return Err(store_error("Task identity fields are immutable."));
        }
        self.0.execute(
            "UPDATE tasks SET state=?,owner_session_id=?,updated_at=?,data=? WHERE id=?",
            params![
                enum_str(&v.state),
                v.owner_session_id.as_ref().map(|v| v.as_str()),
                v.updated_at.get(),
                data,
                v.id.as_str()
            ],
        )
    }
    fn get(&self, id: &TaskId) -> StoreResult<Option<Task>> {
        one(&self.0, "SELECT data FROM tasks WHERE id=?", [id.as_str()])
    }
    fn get_by_idempotency_key(&self, key: &str) -> StoreResult<Option<Task>> {
        one(&self.0, "SELECT data FROM tasks WHERE idempotency_key=?", [key])
    }
    fn list_by_state(&self, states: &[TaskState], id: Option<&ChumId>) -> StoreResult<Vec<Task>> {
        list_states(&self.0, "tasks", "created_at", states, id)
    }
}
pub(crate) fn list_states<T: serde::de::DeserializeOwned, S: serde::Serialize>(
    db: &Database,
    table: &str,
    order: &str,
    states: &[S],
    id: Option<&ChumId>,
) -> StoreResult<Vec<T>> {
    if states.is_empty() {
        return Ok(vec![]);
    }
    let marks = vec!["?"; states.len()].join(",");
    let mut args: Vec<Value> = states.iter().map(|s| Value::Text(enum_str(s))).collect();
    let extra = if let Some(id) = id {
        args.push(Value::Text(id.to_string()));
        " AND chum_id=?"
    } else {
        ""
    };
    many(
        db,
        &format!("SELECT data FROM {table} WHERE state IN ({marks}){extra} ORDER BY {order},id"),
        params_from_iter(args),
    )
}
#[derive(Clone)]
pub struct SqliteLeaseRepository {
    db: Database,
    ids: Arc<dyn IdGen>,
}
pub fn lease_repository(db: &Database, ids: Arc<dyn IdGen>) -> SqliteLeaseRepository {
    SqliteLeaseRepository { db: db.clone(), ids }
}
impl LeaseRepository for SqliteLeaseRepository {
    fn acquire(
        &self,
        names: &[LeaseName],
        holder: &TaskId,
        now: EpochMs,
        ttl_ms: i64,
    ) -> StoreResult<AcquireResult> {
        self.db.transaction(||{let table=self.list()?.into_iter().map(|l|(l.name.clone(),l)).collect::<LeaseTable>();let lease_ids=names.iter().map(|_|self.ids.next::<LeaseId>().map_err(|_|store_error("Lease ID source failed validation."))).collect::<StoreResult<Vec<_>>>()?;let result=acquire_leases(&table,&AcquireRequest{names:names.to_vec(),holder:holder.clone(),now,ttl_ms:Some(DurationMs::new(ttl_ms).map_err(|_|store_error("Invalid lease duration."))?),lease_ids})?;if let AcquireResult::Acquired{leases,..}=&result{for l in leases{self.db.execute("INSERT INTO leases(name,lease_id,holder_task_id,acquired_at,heartbeat_at,expires_at) VALUES(?,?,?,?,?,?) ON CONFLICT(name) DO UPDATE SET lease_id=excluded.lease_id,holder_task_id=excluded.holder_task_id,acquired_at=excluded.acquired_at,heartbeat_at=excluded.heartbeat_at,expires_at=excluded.expires_at",params![l.name.as_str(),l.lease_id.as_str(),l.holder_task_id.as_str(),l.acquired_at.get(),l.heartbeat_at.get(),l.expires_at.get()])?}}Ok(result)})
    }
    fn heartbeat(&self, holder: &TaskId, now: EpochMs, ttl_ms: i64) -> StoreResult<bool> {
        self.db.transaction(|| {
            let lost: i64 = self.db.with_conn(|c| {
                c.query_row(
                    "SELECT count(*) FROM leases WHERE holder_task_id=? AND expires_at<=?",
                    params![holder.as_str(), now.get()],
                    |r| r.get(0),
                )
            })?;
            if lost > 0 {
                return Ok(false);
            }
            let expiry = now
                .get()
                .checked_add(ttl_ms)
                .ok_or_else(|| store_error("Invalid lease expiry."))?;
            self.db.execute(
                "UPDATE leases SET heartbeat_at=?,expires_at=? WHERE holder_task_id=? AND expires_at>?",
                params![now.get(), expiry, holder.as_str(), now.get()],
            )?;
            Ok(true)
        })
    }
    fn release(&self, holder: &TaskId) -> StoreResult<()> {
        self.db
            .execute("DELETE FROM leases WHERE holder_task_id=?", [holder.as_str()])
    }
    fn expire(&self, now: EpochMs) -> StoreResult<Vec<Lease>> {
        self.db.transaction(|| {
            let leases = self.list()?.into_iter().filter(|l| l.expires_at <= now).collect();
            self.db
                .execute("DELETE FROM leases WHERE expires_at<=?", [now.get()])?;
            Ok(leases)
        })
    }
    fn list(&self) -> StoreResult<Vec<Lease>> {
        let rows:Vec<(String,String,String,i64,i64,i64)>=self.db.with_conn(|c|c.prepare("SELECT name,lease_id,holder_task_id,acquired_at,heartbeat_at,expires_at FROM leases ORDER BY name")?.query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?.collect())?;
        rows.into_iter().map(|(name,id,holder,a,h,e)|serde_json::from_value(serde_json::json!({"name":name,"leaseId":id,"holderTaskId":holder,"acquiredAt":a,"heartbeatAt":h,"expiresAt":e})).map_err(|_|store_error("Stored lease fails validation."))).collect()
    }
}
