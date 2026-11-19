use crate::{Database, StoreResult, json::*, repos_work::list_states, store_error};
use openchums_core::*;
use openchums_protocol::*;
use rusqlite::{params, params_from_iter, types::Value};
fn executed(s: ActionState) -> bool {
    matches!(
        s,
        ActionState::Executing | ActionState::Succeeded | ActionState::Failed | ActionState::InDoubt
    )
}
#[derive(Clone)]
pub struct SqliteActionRepository(Database);
pub fn action_repository(db: &Database) -> SqliteActionRepository {
    SqliteActionRepository(db.clone())
}
impl ActionRepository for SqliteActionRepository {
    fn insert(&self, v: &Action) -> StoreResult<()> {
        self.0.execute("INSERT INTO actions(id,chum_id,task_id,session_id,state,grant_id,idempotency_key,executed_at,updated_at,data) VALUES(?,?,?,?,?,?,?,?,?,?)",params![v.id.as_str(),v.chum_id.as_str(),v.task_id.as_str(),v.session_id.as_str(),enum_str(&v.state),v.grant_id.as_ref().map(|v|v.as_str()),v.idempotency_key.as_str(),executed(v.state).then(||v.updated_at.get()),v.updated_at.get(),encode(v)?])
    }
    fn update(&self, v: &Action, from: ActionState) -> StoreResult<()> {
        let data = encode(v)?;
        // One write transaction makes the read-check-write atomic across threads and processes.
        self.0.transaction(|| {
            let prev = self.get(&v.id)?.ok_or_else(|| store_error("Action not found."))?;
            if prev.payload_hash != v.payload_hash
                || prev.idempotency_key != v.idempotency_key
                || prev.tool != v.tool
            {
                return Err(store_error(
                    "Action tool, payload hash and idempotency key are immutable (INV-03, INV-08).",
                ));
            }
            if prev.state != from {
                return Err(ErrorEnvelope::new(
                    ErrorCode::Conflict,
                    format!(
                        "Action {} is {}, not {}; another change was applied first (INV-08).",
                        v.id,
                        enum_str(&prev.state),
                        enum_str(&from)
                    ),
                )
                .expect("nonempty conflict"));
            }
            self.0.execute("UPDATE actions SET state=?,grant_id=?,executed_at=coalesce(executed_at,?),updated_at=?,data=? WHERE id=?",params![enum_str(&v.state),v.grant_id.as_ref().map(|v|v.as_str()),executed(v.state).then(||v.updated_at.get()),v.updated_at.get(),data,v.id.as_str()])
        })
    }
    fn get(&self, id: &ActionId) -> StoreResult<Option<Action>> {
        one(&self.0, "SELECT data FROM actions WHERE id=?", [id.as_str()])
    }
    fn list_by_state(&self, s: &[ActionState], id: Option<&ChumId>) -> StoreResult<Vec<Action>> {
        list_states(&self.0, "actions", "updated_at", s, id)
    }
    fn count_executed_under_grant(&self, id: &GrantId, since: i64) -> StoreResult<u64> {
        self.0
            .with_conn(|c| {
                c.query_row(
                    "SELECT count(*) FROM actions WHERE grant_id=? AND executed_at>=?",
                    params![id.as_str(), since],
                    |r| r.get::<_, i64>(0),
                )
            })
            .map(|n| n as u64)
    }
}
#[derive(Clone)]
pub struct SqliteGrantRepository(Database);
pub fn grant_repository(db: &Database) -> SqliteGrantRepository {
    SqliteGrantRepository(db.clone())
}
impl GrantRepository for SqliteGrantRepository {
    fn insert(&self, v: &Grant) -> StoreResult<()> {
        self.0.execute(
            "INSERT INTO grants(id,chum_id,tool,expires_at,revoked_at,data) VALUES(?,?,?,?,?,?)",
            params![
                v.id.as_str(),
                v.chum_id.as_str(),
                v.tool.as_str(),
                v.expires_at.get(),
                v.revoked_at.map(|v| v.get()),
                encode(v)?
            ],
        )
    }
    fn update(&self, v: &Grant) -> StoreResult<()> {
        changed(
            &self.0,
            "UPDATE grants SET expires_at=?,revoked_at=?,data=? WHERE id=?",
            params![
                v.expires_at.get(),
                v.revoked_at.map(|v| v.get()),
                encode(v)?,
                v.id.as_str()
            ],
        )
    }
    fn get(&self, id: &GrantId) -> StoreResult<Option<Grant>> {
        one(&self.0, "SELECT data FROM grants WHERE id=?", [id.as_str()])
    }
    fn list_active(&self, id: &ChumId, now: EpochMs) -> StoreResult<Vec<Grant>> {
        many(
            &self.0,
            "SELECT data FROM grants WHERE chum_id=? AND revoked_at IS NULL AND expires_at>? ORDER BY id",
            params![id.as_str(), now.get()],
        )
    }
    fn revoke_namespace(&self, namespace: &str, at: EpochMs) -> StoreResult<Vec<Grant>> {
        // A prefix comparison, not LIKE: `_` in a connector id is a LIKE wildcard.
        let prefix = format!("{namespace}.");
        self.0.transaction(|| {
            let mut grants: Vec<Grant> = many(
                &self.0,
                "SELECT data FROM grants WHERE revoked_at IS NULL AND substr(tool,1,?)=? ORDER BY id",
                params![prefix.chars().count() as i64, prefix],
            )?;
            for g in &mut grants {
                g.revoked_at = Some(at);
                self.update(g)?;
            }
            Ok(grants)
        })
    }
}
#[derive(Clone)]
pub struct SqliteAlertRepository(Database);
pub fn alert_repository(db: &Database) -> SqliteAlertRepository {
    SqliteAlertRepository(db.clone())
}
impl AlertRepository for SqliteAlertRepository {
    fn insert(&self, v: &Alert) -> StoreResult<()> {
        self.0.execute(
            "INSERT INTO alerts(id,chum_id,state,action_id,created_at,data) VALUES(?,?,?,?,?,?)",
            params![
                v.id.as_str(),
                v.chum_id.as_str(),
                enum_str(&v.state),
                v.action_id.as_ref().map(|v| v.as_str()),
                v.created_at.get(),
                encode(v)?
            ],
        )
    }
    fn update(&self, v: &Alert) -> StoreResult<()> {
        changed(
            &self.0,
            "UPDATE alerts SET state=?,data=? WHERE id=?",
            params![enum_str(&v.state), encode(v)?, v.id.as_str()],
        )
    }
    fn get(&self, id: &AlertId) -> StoreResult<Option<Alert>> {
        one(&self.0, "SELECT data FROM alerts WHERE id=?", [id.as_str()])
    }
    fn list_by_chum(&self, id: &ChumId, states: Option<&[AlertState]>) -> StoreResult<Vec<Alert>> {
        let states = states.unwrap_or(&[]);
        let mut args = vec![Value::Text(id.to_string())];
        let extra = if states.is_empty() {
            String::new()
        } else {
            args.extend(states.iter().map(|v| Value::Text(enum_str(v))));
            format!(" AND state IN ({})", vec!["?"; states.len()].join(","))
        };
        many(
            &self.0,
            &format!("SELECT data FROM alerts WHERE chum_id=?{extra} ORDER BY created_at,id"),
            params_from_iter(args),
        )
    }
}
#[derive(Clone)]
pub struct SqliteConnectorRepository(Database);
pub fn connector_repository(db: &Database) -> SqliteConnectorRepository {
    SqliteConnectorRepository(db.clone())
}
impl ConnectorRepository for SqliteConnectorRepository {
    fn insert(&self, v: &ConnectorInstall) -> StoreResult<()> {
        self.0.execute(
            "INSERT INTO connector_installs(id,connector,state,data) VALUES(?,?,?,?)",
            params![
                v.id.as_str(),
                v.connector.as_str(),
                enum_str(&v.state),
                encode(v)?
            ],
        )
    }
    fn update(&self, v: &ConnectorInstall) -> StoreResult<()> {
        changed(
            &self.0,
            "UPDATE connector_installs SET state=?,data=? WHERE id=?",
            params![enum_str(&v.state), encode(v)?, v.id.as_str()],
        )
    }
    fn get(&self, id: &ConnectorInstallId) -> StoreResult<Option<ConnectorInstall>> {
        one(
            &self.0,
            "SELECT data FROM connector_installs WHERE id=?",
            [id.as_str()],
        )
    }
    fn list(&self) -> StoreResult<Vec<ConnectorInstall>> {
        many(
            &self.0,
            "SELECT data FROM connector_installs ORDER BY connector",
            [],
        )
    }
}
#[derive(Clone)]
pub struct SqliteAuditLog(Database);
pub fn audit_log(db: &Database) -> SqliteAuditLog {
    SqliteAuditLog(db.clone())
}
impl AuditLog for SqliteAuditLog {
    fn append(&self, v: &AuditEntry) -> StoreResult<()> {
        self.0.execute(
            "INSERT INTO audit_log(id,at,what,data) VALUES(?,?,?,?)",
            params![v.id.as_str(), v.at.get(), enum_str(&v.what), encode(v)?],
        )
    }
    fn list(&self, filter: Option<&AuditFilter>) -> StoreResult<Vec<AuditEntry>> {
        let mut clauses = vec![];
        let mut args = vec![];
        if let Some(f) = filter {
            if let Some(what) = &f.what {
                clauses.push("what=?");
                args.push(Value::Text(what.clone()))
            }
            if let Some(at) = f.since {
                clauses.push("at>=?");
                args.push(Value::Integer(at.get()))
            }
        }
        let filter = if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        };
        many(
            &self.0,
            // IDs are random. At equal clock times, keep the append order.
            &format!("SELECT data FROM audit_log{filter} ORDER BY at,rowid"),
            params_from_iter(args),
        )
    }
}
