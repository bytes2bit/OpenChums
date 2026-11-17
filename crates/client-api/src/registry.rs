//! Paired clients (§12.1, ADR-0027): tokens are 32 random bytes shown once; only their SHA-256 is stored.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use openchums_core::*;
use openchums_protocol::*;
use rand::RngCore;
use sha2::{Digest, Sha256 as Hash};
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::broadcast;

#[derive(Clone)]
pub struct ClientRegistryDeps {
    pub tx: Arc<dyn Transactor>,
    pub clients: Arc<dyn ClientRepository>,
    pub audit: Arc<dyn AuditLog>,
    pub ids: Arc<dyn IdGen>,
    pub clock: Arc<dyn Clock>,
}

pub struct ClientRegistry {
    d: ClientRegistryDeps,
    revoked: broadcast::Sender<ClientId>,
}

fn internal(message: &str) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::Internal, message).expect("non-empty message")
}

/// The stored form of a token: its SHA-256 in lowercase hex.
pub fn token_hash(token: &str) -> Sha256 {
    Sha256::new(hex::encode(Hash::digest(token.as_bytes()))).expect("sha256 hex")
}

impl ClientRegistry {
    pub fn new(d: ClientRegistryDeps) -> Arc<Self> {
        let (revoked, _) = broadcast::channel(64);
        Arc::new(Self { d, revoked })
    }

    fn audit(&self, what: &str, client: &ClientId, actor: &AuditActor) -> PortResult<()> {
        self.d.audit.append(&AuditEntry {
            id: self.d.ids.next().map_err(|_| internal("invalid audit id"))?,
            at: self.d.clock.now(),
            actor: actor.clone(),
            what: AuditVerb::new(what).map_err(|_| internal("invalid audit verb"))?,
            refs: BTreeMap::from([(
                "client".to_owned(),
                Text::new(client.as_str()).map_err(|_| internal("invalid ref"))?,
            )]),
            hashes: vec![],
        })
    }

    /// Pair a new client. Returns its record and its token; the token is never stored or shown again.
    pub fn pair(&self, name: &str, actor: &AuditActor) -> PortResult<(ClientRecord, String)> {
        let name = Text::new(name).map_err(|_| {
            ErrorEnvelope::new(ErrorCode::InvalidArgument, "A client name is 1 to 80 characters.")
                .expect("non-empty message")
        })?;
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        let token = URL_SAFE_NO_PAD.encode(bytes);
        openchums_util::register_secret(&token);
        let record = ClientRecord {
            id: self.d.ids.next().map_err(|_| internal("invalid client id"))?,
            name,
            token_hash: token_hash(&token),
            created_at: self.d.clock.now(),
            revoked_at: None,
        };
        self.d.tx.transaction(&mut || {
            self.d.clients.insert(&record)?;
            self.audit("client.pair", &record.id, actor)
        })?;
        Ok((record, token))
    }

    /// The active client holding this token, if any. Revoked and unknown tokens are refused alike.
    pub fn authenticate(&self, token: &str) -> PortResult<Option<ClientRecord>> {
        if token.is_empty() || token.len() > 256 {
            return Ok(None);
        }
        let found = self
            .d
            .clients
            .get_by_token_hash(&token_hash(token))?
            .filter(|c| c.revoked_at.is_none());
        if found.is_some() {
            // Keep a working token out of every log line from here on (INV-05).
            openchums_util::register_secret(token);
        }
        Ok(found)
    }

    pub fn is_active(&self, id: &ClientId) -> PortResult<bool> {
        Ok(self.d.clients.get(id)?.is_some_and(|c| c.revoked_at.is_none()))
    }

    pub fn list(&self) -> PortResult<Vec<ClientRecord>> {
        self.d.clients.list()
    }

    /// Revoke a client. Its open connections are told to close.
    pub fn revoke(&self, id: &ClientId, actor: &AuditActor) -> PortResult<ClientRecord> {
        let mut out = None;
        self.d.tx.transaction(&mut || {
            let before = self.d.clients.get(id)?;
            let revoked = self.d.clients.revoke(id, self.d.clock.now())?.ok_or_else(|| {
                ErrorEnvelope::new(ErrorCode::NotFound, format!("Client {id} does not exist."))
                    .expect("non-empty message")
            })?;
            if before.is_some_and(|b| b.revoked_at.is_none()) {
                self.audit("client.revoke", id, actor)?;
            }
            out = Some(revoked);
            Ok(())
        })?;
        let _ = self.revoked.send(id.clone());
        Ok(out.expect("set in the transaction"))
    }

    /// Notified with each revoked client's id.
    pub fn revocations(&self) -> broadcast::Receiver<ClientId> {
        self.revoked.subscribe()
    }
}
