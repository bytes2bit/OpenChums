//! Paired clients (ADR-0027): token hashes only, unique, revocation is permanent.
use crate::{Database, StoreResult, json::*, store_error};
use openchums_core::*;
use openchums_protocol::*;
use rusqlite::params;
#[derive(Clone)]
pub struct SqliteClientRepository(Database);
pub fn client_repository(db: &Database) -> SqliteClientRepository {
    SqliteClientRepository(db.clone())
}
impl ClientRepository for SqliteClientRepository {
    fn insert(&self, v: &ClientRecord) -> StoreResult<()> {
        let data = encode(v)?;
        let n = self.0.with_conn(|c| {
            c.execute(
                "INSERT INTO clients(id,token_hash,created_at,revoked_at,data) VALUES(?,?,?,?,?) ON CONFLICT DO NOTHING",
                params![
                    v.id.as_str(),
                    v.token_hash.as_str(),
                    v.created_at.get(),
                    v.revoked_at.map(|r| r.get()),
                    data
                ],
            )
        })?;
        if n != 1 {
            return Err(ErrorEnvelope::new(
                ErrorCode::AlreadyExists,
                "A client with this id or token already exists.",
            )
            .expect("non-empty message"));
        }
        Ok(())
    }
    fn get(&self, id: &ClientId) -> StoreResult<Option<ClientRecord>> {
        one(&self.0, "SELECT data FROM clients WHERE id=?", [id.as_str()])
    }
    fn get_by_token_hash(&self, hash: &Sha256) -> StoreResult<Option<ClientRecord>> {
        one(
            &self.0,
            "SELECT data FROM clients WHERE token_hash=?",
            [hash.as_str()],
        )
    }
    fn list(&self) -> StoreResult<Vec<ClientRecord>> {
        many(&self.0, "SELECT data FROM clients ORDER BY created_at,id", [])
    }
    fn revoke(&self, id: &ClientId, at: EpochMs) -> StoreResult<Option<ClientRecord>> {
        self.0.transaction(|| {
            let Some(mut c) = self.get(id)? else {
                return Ok(None);
            };
            if c.revoked_at.is_some() {
                return Ok(Some(c));
            }
            c.revoked_at = Some(at.max(c.created_at));
            c.validate()
                .map_err(|_| store_error("Client record fails validation."))?;
            changed(
                &self.0,
                "UPDATE clients SET revoked_at=?,data=? WHERE id=?",
                params![c.revoked_at.map(|r| r.get()), encode(&c)?, id.as_str()],
            )?;
            Ok(Some(c))
        })
    }
}
