//! The install lifecycle (SPEC §11.6, ADR-0017), applied durably: each transition is checked by
//! `openchums_core::transition_connector`, written in a transaction and audited with refs only.
use crate::config::{ConnectorConfiguration, plan_configuration};
use crate::errors::envelope;
use crate::manifest::validate_manifest;
use crate::package::{PackageIndex, copy_package, installed_package_dir, remove_package_dir, scan_package};
use ConnectorState::*;
use openchums_core::*;
use openchums_protocol::*;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

/// The secret store entry holding a connector's service credentials (S-055, M7).
pub fn auth_secret_ref(connector: &ConnectorName) -> String {
    format!("connector:{connector}:auth")
}
/// The secret store entry holding a connector's secret configuration values, as one JSON object.
pub fn config_secret_ref(connector: &ConnectorName) -> String {
    format!("connector:{connector}:config")
}

#[derive(Clone)]
pub struct ConnectorHostDeps {
    pub clock: Arc<dyn Clock>,
    pub ids: Arc<dyn IdGen>,
    pub tx: Arc<dyn Transactor>,
    pub connectors: Arc<dyn ConnectorRepository>,
    pub grants: Arc<dyn GrantRepository>,
    pub secrets: Arc<dyn SecretStore>,
    pub audit: Arc<dyn AuditLog>,
    /// Where installed packages live: `$OPENCHUMS_HOME/connectors` (§4.5).
    pub packages: PathBuf,
    /// This runtime's version, checked against each manifest's `runtime` range.
    pub runtime_version: SemVer,
}

/// Lifecycle operations are synchronous and serialized; async callers use `spawn_blocking`.
pub struct ConnectorHost {
    d: ConnectorHostDeps,
    lock: Mutex<()>,
}

fn not_found(id: &ConnectorInstallId) -> ErrorEnvelope {
    envelope(
        ErrorCode::NotFound,
        format!("Connector install {id} was not found."),
    )
}
fn internal(message: &str) -> ErrorEnvelope {
    envelope(ErrorCode::Internal, message)
}
fn text<const MIN: usize, const MAX: usize>(s: impl Into<String>) -> PortResult<Text<MIN, MAX>> {
    Text::new(s).map_err(|_| internal("An audit reference is out of bounds."))
}
fn state_name(s: ConnectorState) -> String {
    serde_json::to_value(s)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}
fn runtime_actor() -> AuditActor {
    AuditActor {
        kind: AuditActorKind::Runtime,
        id: None,
    }
}

impl ConnectorHost {
    pub fn new(d: ConnectorHostDeps) -> Self {
        Self {
            d,
            lock: Mutex::new(()),
        }
    }

    fn serialized(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn get(&self, id: &ConnectorInstallId) -> PortResult<ConnectorInstall> {
        self.d.connectors.get(id)?.ok_or_else(|| not_found(id))
    }

    fn find(&self, connector: &ConnectorName) -> PortResult<Option<ConnectorInstall>> {
        Ok(self
            .d
            .connectors
            .list()?
            .into_iter()
            .find(|c| &c.connector == connector))
    }

    fn package_dir(&self, install: &ConnectorInstall) -> PathBuf {
        installed_package_dir(
            &self.d.packages,
            install.connector.as_str(),
            install.version.as_str(),
        )
    }

    /// The installed copy's manifest, after checking the copy still matches its recorded hash.
    pub fn manifest(&self, id: &ConnectorInstallId) -> PortResult<ConnectorManifest> {
        let install = self.get(id)?;
        Ok(self.installed(&install)?.0)
    }

    fn installed(&self, install: &ConnectorInstall) -> PortResult<(ConnectorManifest, PackageIndex)> {
        let c = &install.connector;
        let precondition = |what: &str| {
            envelope(
                ErrorCode::FailedPrecondition,
                format!("The installed package of connector {c} {what}."),
            )
        };
        let scanned =
            scan_package(&self.package_dir(install)).map_err(|_| precondition("is missing or unreadable"))?;
        if scanned.index.hash() != install.package_hash {
            return Err(precondition("no longer matches its recorded hash"));
        }
        let manifest = validate_manifest(&scanned.manifest, &scanned.index, &self.d.runtime_version)
            .map_err(|e| e.into_envelope("installed connector manifest"))?;
        if &manifest.id != c || manifest.version.as_str() != install.version.as_str() {
            return Err(precondition("declares a different connector or version"));
        }
        Ok((manifest, scanned.index))
    }

    fn audit(
        &self,
        actor: &AuditActor,
        what: &str,
        refs: BTreeMap<String, Text<0, 512>>,
        hashes: Vec<Sha256>,
    ) -> PortResult<()> {
        self.d.audit.append(&AuditEntry {
            id: self
                .d
                .ids
                .next::<AuditId>()
                .map_err(|_| internal("An audit ID could not be generated."))?,
            at: self.d.clock.now(),
            actor: actor.clone(),
            what: AuditVerb::new(what).map_err(|_| internal("An audit verb is malformed."))?,
            refs,
            hashes,
        })
    }

    fn install_refs(
        &self,
        install: &ConnectorInstall,
        from: Option<ConnectorState>,
    ) -> PortResult<BTreeMap<String, Text<0, 512>>> {
        let mut refs = BTreeMap::from([
            ("connectorInstallId".into(), text(install.id.as_str())?),
            ("connector".into(), text(install.connector.as_str())?),
            ("version".into(), text(install.version.as_str())?),
            ("to".into(), text(state_name(install.state))?),
        ]);
        if let Some(from) = from {
            refs.insert("from".into(), text(state_name(from))?);
        }
        Ok(refs)
    }

    /// Check, apply, write and audit one transition in a single transaction.
    fn transition(
        &self,
        id: &ConnectorInstallId,
        to: ConnectorState,
        actor: &AuditActor,
        verb: &str,
        hashes: Vec<Sha256>,
        change: impl FnOnce(&mut ConnectorInstall),
    ) -> PortResult<ConnectorInstall> {
        let mut change = Some(change);
        let mut out = None;
        self.d.tx.transaction(&mut || {
            let current = self.get(id)?;
            let mut next = transition_connector(&current, to)?.install;
            if let Some(f) = change.take() {
                f(&mut next);
            }
            next.validate()
                .map_err(|_| internal("A connector install record is inconsistent."))?;
            self.d.connectors.update(&next)?;
            self.audit(
                actor,
                verb,
                self.install_refs(&next, Some(current.state))?,
                hashes.clone(),
            )?;
            out = Some(next);
            Ok(())
        })?;
        out.ok_or_else(|| internal("A connector transition did not complete."))
    }

    /// Validate a package directory, copy it into the home and record it, then validate the installed
    /// copy. Nothing is recorded or copied when the manifest is invalid. Returns the `validated` install,
    /// or an error that leaves it `installed` if the copy cannot be validated.
    pub fn install(
        &self,
        source: &Path,
        trust_tier: TrustTier,
        actor: &AuditActor,
    ) -> PortResult<ConnectorInstall> {
        let _serial = self.serialized();
        let scanned = scan_package(source)?;
        let manifest = validate_manifest(&scanned.manifest, &scanned.index, &self.d.runtime_version)
            .map_err(|e| e.into_envelope("connector manifest"))?;
        let already = |c: &ConnectorName| {
            envelope(
                ErrorCode::AlreadyExists,
                format!("Connector {c} is already installed."),
            )
        };
        let existing = self.find(&manifest.id)?;
        if let Some(e) = &existing {
            if e.state != Removed {
                return Err(already(&e.connector));
            }
            // Leftovers of a removal whose file deletion failed.
            remove_package_dir(&self.package_dir(e))?;
        }
        let record = ConnectorInstall {
            id: match &existing {
                Some(e) => e.id.clone(),
                None => self
                    .d
                    .ids
                    .next::<ConnectorInstallId>()
                    .map_err(|_| internal("A connector install ID could not be generated."))?,
            },
            connector: manifest.id.clone(),
            version: text(manifest.version.as_str())?,
            package_hash: scanned.index.hash(),
            trust_tier,
            state: Installed,
            enabled_tools: vec![],
            account_refs: vec![],
            config: JsonObject::new(),
            tool_effects: Default::default(),
            installed_at: self.d.clock.now(),
        };
        let dir = self.package_dir(&record);
        remove_package_dir(&dir)?;
        copy_package(source, &scanned.index, &dir)?;
        let recorded = self.d.tx.transaction(&mut || {
            match self.find(&record.connector)? {
                Some(e) if e.state != Removed => return Err(already(&e.connector)),
                Some(_) => self.d.connectors.update(&record)?,
                None => self.d.connectors.insert(&record)?,
            }
            self.audit(
                actor,
                "connector.install",
                self.install_refs(&record, None)?,
                vec![record.package_hash.clone()],
            )
        });
        if let Err(e) = recorded {
            let _ = remove_package_dir(&dir);
            return Err(e);
        }
        self.validate_serialized(&record.id, actor)
    }

    /// `installed → validated`: the installed copy matches its recorded hash and its manifest is valid.
    pub fn validate(&self, id: &ConnectorInstallId, actor: &AuditActor) -> PortResult<ConnectorInstall> {
        let _serial = self.serialized();
        self.validate_serialized(id, actor)
    }

    fn validate_serialized(
        &self,
        id: &ConnectorInstallId,
        actor: &AuditActor,
    ) -> PortResult<ConnectorInstall> {
        let install = self.get(id)?;
        transition_connector(&install, Validated)?;
        self.installed(&install)?;
        self.transition(
            id,
            Validated,
            actor,
            "connector.validate",
            vec![install.package_hash.clone()],
            |_| {},
        )
    }

    /// Check a configuration change against the installed manifest, store secret values in the secret
    /// store and the rest in the install record, and move to `configured`. Secrets are written first;
    /// if the record then fails to commit, configuring again repairs the mismatch.
    pub fn configure(
        &self,
        id: &ConnectorInstallId,
        change: &ConnectorConfiguration,
        actor: &AuditActor,
    ) -> PortResult<ConnectorInstall> {
        let _serial = self.serialized();
        let install = self.get(id)?;
        transition_connector(&install, Configured)?;
        let (manifest, _) = self.installed(&install)?;
        let stored = self.read_secrets(&install.connector)?;
        let plan = plan_configuration(&manifest, &install, &stored, change)
            .map_err(|e| e.into_envelope("connector configuration"))?;
        for v in plan.secrets.values() {
            if let Some(s) = v.as_str() {
                openchums_util::register_secret(s);
            }
        }
        if plan.secrets != stored {
            let key = config_secret_ref(&install.connector);
            if plan.secrets.is_empty() {
                self.d.secrets.delete(&key)?;
            } else {
                let bytes = serde_json::to_vec(&plan.secrets)
                    .map_err(|_| internal("Connector secrets could not be encoded."))?;
                self.d.secrets.set(&key, &bytes)?;
            }
        }
        self.transition(id, Configured, actor, "connector.configure", vec![], |r| {
            r.config = plan.config;
            r.enabled_tools = plan.enabled_tools;
        })
    }

    fn read_secrets(&self, connector: &ConnectorName) -> PortResult<JsonObject> {
        let Some(bytes) = self.d.secrets.get(&config_secret_ref(connector))? else {
            return Ok(JsonObject::new());
        };
        let secrets: JsonObject = serde_json::from_slice(&bytes)
            .map_err(|_| internal("The stored secret configuration of a connector could not be read."))?;
        for v in secrets.values() {
            if let Some(s) = v.as_str() {
                openchums_util::register_secret(s);
            }
        }
        Ok(secrets)
    }

    /// `configured | disabled → enabled`. Starting the connector's process arrives with S-055.
    pub fn enable(&self, id: &ConnectorInstallId, actor: &AuditActor) -> PortResult<ConnectorInstall> {
        let _serial = self.serialized();
        self.transition(id, Enabled, actor, "connector.enable", vec![], |_| {})
    }

    /// `enabled | degraded → disabled`.
    pub fn disable(&self, id: &ConnectorInstallId, actor: &AuditActor) -> PortResult<ConnectorInstall> {
        let _serial = self.serialized();
        self.transition(id, Disabled, actor, "connector.disable", vec![], |_| {})
    }

    /// `enabled → degraded`, reported by the runtime when the connector stops working.
    pub fn degrade(&self, id: &ConnectorInstallId) -> PortResult<ConnectorInstall> {
        let _serial = self.serialized();
        self.transition(
            id,
            Degraded,
            &runtime_actor(),
            "connector.degrade",
            vec![],
            |_| {},
        )
    }

    /// `degraded → enabled`, reported by the runtime when the connector works again.
    pub fn recover(&self, id: &ConnectorInstallId) -> PortResult<ConnectorInstall> {
        let _serial = self.serialized();
        self.transition(id, Enabled, &runtime_actor(), "connector.recover", vec![], |_| {})
    }

    /// Disable a running connector, then remove it: delete its credentials, record `removed` and revoke
    /// every grant in its namespace in one transaction, then delete its package files (§11.6).
    pub fn remove(&self, id: &ConnectorInstallId, actor: &AuditActor) -> PortResult<ConnectorInstall> {
        let _serial = self.serialized();
        let install = self.get(id)?;
        if matches!(install.state, Enabled | Degraded) {
            self.transition(id, Disabled, actor, "connector.disable", vec![], |_| {})?;
        }
        let install = self.get(id)?;
        let effects = transition_connector(&install, Removed)?.effects;
        let mut out = None;
        for effect in effects {
            match effect {
                ConnectorTransitionEffect::RevokeCredentials => {
                    self.d.secrets.delete(&auth_secret_ref(&install.connector))?;
                    self.d.secrets.delete(&config_secret_ref(&install.connector))?;
                }
                ConnectorTransitionEffect::RevokeGrants => {
                    self.d.tx.transaction(&mut || {
                        let removed =
                            self.transition(id, Removed, actor, "connector.remove", vec![], |_| {})?;
                        let at = self.d.clock.now();
                        for g in self.d.grants.revoke_namespace(install.connector.as_str(), at)? {
                            let refs = BTreeMap::from([
                                ("grantId".into(), text(g.id.as_str())?),
                                ("chumId".into(), text(g.chum_id.as_str())?),
                                ("tool".into(), text(g.tool.as_str())?),
                                ("connectorInstallId".into(), text(install.id.as_str())?),
                            ]);
                            self.audit(actor, "grant.revoke", refs, vec![])?;
                        }
                        out = Some(removed);
                        Ok(())
                    })?;
                }
                ConnectorTransitionEffect::DeletePackage => {
                    let dir = self.package_dir(&install);
                    remove_package_dir(&dir)?;
                    if let Some(parent) = dir.parent() {
                        // Only succeeds when no other version directory remains.
                        let _ = std::fs::remove_dir(parent);
                    }
                }
            }
        }
        out.ok_or_else(|| internal("A connector removal did not complete."))
    }
}
