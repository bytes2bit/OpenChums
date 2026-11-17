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

/// Runtime-side configuration of an MCP server without an OpenChums manifest (ADR-0018).
#[derive(Clone, Debug)]
pub struct ServerSpec {
    pub id: ConnectorName,
    pub name: Text<1, 80>,
    pub launch: ManifestLaunch,
    /// Configuration fields; a stdio server receives each value as an upper-cased environment variable.
    pub config: Vec<ManifestConfigField>,
}

/// Options for enabling a connector (§11.5, ADR-0020).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EnableOptions {
    /// The user's explicit decision to run an `untrusted` connector; only a client actor can make it.
    pub allow_untrusted: bool,
}

/// The user's decision to update a connector to exactly one package (§11.5, ADR-0020).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateDecision {
    pub package_hash: Sha256,
}

/// What an update would change, for the user's decision card.
#[derive(Clone, Debug, PartialEq)]
pub struct UpdatePlan {
    pub connector: ConnectorName,
    pub from_version: String,
    pub to_version: String,
    pub from_hash: Sha256,
    pub to_hash: Sha256,
    pub changes: Vec<ConnectorUpdateChange>,
}

impl UpdatePlan {
    /// Whether this decision, by this actor, approves exactly this update.
    pub fn decided_by(&self, decision: Option<&UpdateDecision>, actor: &AuditActor) -> bool {
        actor.kind == AuditActorKind::Client && decision.is_some_and(|d| d.package_hash == self.to_hash)
    }

    /// The refusal for an update without a matching decision: the plain-language changes, with the
    /// package hash and machine-readable changes in `details` for the decision card.
    pub fn decision_needed(&self) -> ErrorEnvelope {
        let mut message = format!(
            "Updating connector {} from {} to {} needs your decision for package {}.",
            self.connector, self.from_version, self.to_version, self.to_hash
        );
        if !self.changes.is_empty() {
            let clauses: Vec<String> = self.changes.iter().map(ConnectorUpdateChange::describe).collect();
            message.push_str(&format!(" It {}.", clauses.join("; ")));
        }
        let mut details = JsonObject::new();
        details.insert("packageHash".into(), self.to_hash.as_str().into());
        details.insert("fromVersion".into(), self.from_version.clone().into());
        details.insert("toVersion".into(), self.to_version.clone().into());
        details.insert(
            "changes".into(),
            serde_json::to_value(&self.changes).unwrap_or_default(),
        );
        envelope(ErrorCode::FailedPrecondition, message).with_details(details)
    }
}

pub(crate) struct LaunchSource {
    pub install: ConnectorInstall,
    pub manifest: ConnectorManifest,
    pub secrets: JsonObject,
    pub auth: Option<String>,
    pub package_dir: PathBuf,
    pub state_dir: PathBuf,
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

    /// The connector's writable state directory: its process's working directory, `HOME` and
    /// `TMPDIR` (ADR-0018). Deleted on removal.
    pub fn state_dir(&self, connector: &ConnectorName) -> PathBuf {
        self.d.packages.join(connector.as_str()).join("state")
    }

    pub fn list(&self) -> PortResult<Vec<ConnectorInstall>> {
        self.d.connectors.list()
    }

    pub(crate) fn package_dir(&self, install: &ConnectorInstall) -> PathBuf {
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
        self.transition_with(id, to, actor, verb, hashes, BTreeMap::new(), change)
    }

    /// [`Self::transition`] with extra audit refs.
    #[allow(clippy::too_many_arguments)]
    fn transition_with(
        &self,
        id: &ConnectorInstallId,
        to: ConnectorState,
        actor: &AuditActor,
        verb: &str,
        hashes: Vec<Sha256>,
        extra: BTreeMap<String, Text<0, 512>>,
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
            let mut refs = self.install_refs(&next, Some(current.state))?;
            refs.extend(extra.clone());
            self.audit(actor, verb, refs, hashes.clone())?;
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

    /// `configured | disabled → enabled`. The runtime starts the process (`ConnectorRuntime`).
    pub fn enable(&self, id: &ConnectorInstallId, actor: &AuditActor) -> PortResult<ConnectorInstall> {
        self.enable_with(id, EnableOptions::default(), actor)
    }

    /// `enable`, with the user's explicit decision for an `untrusted` connector (§11.5, ADR-0020). An
    /// untrusted connector is refused unless a client actor allows it; the decision is audited.
    pub fn enable_with(
        &self,
        id: &ConnectorInstallId,
        options: EnableOptions,
        actor: &AuditActor,
    ) -> PortResult<ConnectorInstall> {
        let _serial = self.serialized();
        let install = self.get(id)?;
        let mut extra = BTreeMap::new();
        if install.trust_tier == TrustTier::Untrusted {
            if !(options.allow_untrusted && actor.kind == AuditActorKind::Client) {
                return Err(envelope(
                    ErrorCode::FailedPrecondition,
                    format!(
                        "Connector {} is untrusted: it runs only if you explicitly allow it.",
                        install.connector
                    ),
                ));
            }
            extra.insert("allowUntrusted".into(), text("true")?);
        }
        self.transition_with(id, Enabled, actor, "connector.enable", vec![], extra, |_| {})
    }

    /// What updating to the package at `source` would change. Nothing is copied or recorded.
    pub fn plan_update(&self, id: &ConnectorInstallId, source: &Path) -> PortResult<UpdatePlan> {
        Ok(self.prepare_update(id, source)?.0)
    }

    fn prepare_update(
        &self,
        id: &ConnectorInstallId,
        source: &Path,
    ) -> PortResult<(UpdatePlan, crate::package::ScannedPackage, ConnectorManifest)> {
        let install = self.live(id)?;
        let scanned = scan_package(source)?;
        let new = validate_manifest(&scanned.manifest, &scanned.index, &self.d.runtime_version)
            .map_err(|e| e.into_envelope("connector manifest"))?;
        if new.id != install.connector {
            return Err(envelope(
                ErrorCode::InvalidArgument,
                format!("The package is connector {}, not {}.", new.id, install.connector),
            ));
        }
        if new.version.as_str() == install.version.as_str() {
            return Err(envelope(
                ErrorCode::FailedPrecondition,
                format!(
                    "Connector {} is already at version {}; an update needs a new version.",
                    install.connector, install.version
                ),
            ));
        }
        let (old, _) = self.installed(&install)?;
        let plan = UpdatePlan {
            connector: install.connector.clone(),
            from_version: install.version.as_str().to_owned(),
            to_version: new.version.as_str().to_owned(),
            from_hash: install.package_hash.clone(),
            to_hash: scanned.index.hash(),
            changes: connector_update_changes(&old, &new, &install.tool_effects),
        };
        Ok((plan, scanned, new))
    }

    /// Update a stopped connector (`validated`, `configured` or `disabled`) to the package at `source`.
    /// It needs the user's decision for exactly that package (§11.5, ADR-0020). Configuration is planned
    /// again against the new manifest, with `change` supplying any new values; enabled tools keep only
    /// tools still declared, and classifications of newly declared tools are dropped. The record and
    /// audit entry are written in one transaction, then the old package files are deleted.
    pub fn update(
        &self,
        id: &ConnectorInstallId,
        source: &Path,
        decision: Option<&UpdateDecision>,
        change: &ConnectorConfiguration,
        actor: &AuditActor,
    ) -> PortResult<ConnectorInstall> {
        let _serial = self.serialized();
        let (plan, scanned, new) = self.prepare_update(id, source)?;
        if !plan.decided_by(decision, actor) {
            return Err(plan.decision_needed());
        }
        let install = self.get(id)?;
        if !matches!(install.state, Validated | Configured | Disabled) {
            return Err(envelope(
                ErrorCode::FailedPrecondition,
                format!(
                    "Connector {} is {}; it can be updated only while stopped.",
                    install.connector,
                    state_name(install.state)
                ),
            ));
        }
        let mut next = install.clone();
        let declared = new.tool_names();
        let namespace = format!("{}.", new.id);
        next.enabled_tools.retain(|t| {
            if new.tools.is_empty() {
                t.as_str().starts_with(&namespace)
            } else {
                declared.contains(t)
            }
        });
        next.tool_effects.retain(|t, _| !declared.contains(t));
        let stored = self.read_secrets(&install.connector)?;
        let configured = if install.state == Validated {
            if !change.values.is_empty() || change.enabled_tools.is_some() {
                return Err(envelope(
                    ErrorCode::InvalidArgument,
                    format!(
                        "Connector {} is not configured yet; configure it after the update.",
                        install.connector
                    ),
                ));
            }
            None
        } else {
            Some(
                plan_configuration(&new, &next, &stored, change)
                    .map_err(|e| e.into_envelope("connector configuration"))?,
            )
        };
        next.version = text(new.version.as_str())?;
        next.package_hash = plan.to_hash.clone();
        let (old_dir, new_dir) = (self.package_dir(&install), self.package_dir(&next));
        remove_package_dir(&new_dir)?;
        copy_package(source, &scanned.index, &new_dir)?;
        if let Some(c) = &configured {
            for v in c.secrets.values() {
                if let Some(s) = v.as_str() {
                    openchums_util::register_secret(s);
                }
            }
            if c.secrets != stored {
                let key = config_secret_ref(&install.connector);
                let written = if c.secrets.is_empty() {
                    self.d.secrets.delete(&key)
                } else {
                    serde_json::to_vec(&c.secrets)
                        .map_err(|_| internal("Connector secrets could not be encoded."))
                        .and_then(|bytes| self.d.secrets.set(&key, &bytes))
                };
                if let Err(e) = written {
                    let _ = remove_package_dir(&new_dir);
                    return Err(e);
                }
            }
        }
        if let Some(c) = configured {
            next.config = c.config;
            next.enabled_tools = c.enabled_tools;
        }
        let mut refs = self.install_refs(&next, None)?;
        refs.remove("to");
        refs.insert("fromVersion".into(), text(install.version.as_str())?);
        let hashes = vec![install.package_hash.clone(), next.package_hash.clone()];
        let recorded = self.d.tx.transaction(&mut || {
            let current = self.get(id)?;
            if current.state != install.state || current.package_hash != install.package_hash {
                return Err(envelope(
                    ErrorCode::Conflict,
                    format!("Connector {} changed during the update.", install.connector),
                ));
            }
            next.validate()
                .map_err(|_| internal("A connector install record is inconsistent."))?;
            self.d.connectors.update(&next)?;
            self.audit(actor, "connector.update", refs.clone(), hashes.clone())
        });
        if let Err(e) = recorded {
            let _ = remove_package_dir(&new_dir);
            return Err(e);
        }
        let _ = remove_package_dir(&old_dir);
        Ok(next)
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
                    remove_package_dir(&self.state_dir(&install.connector))?;
                    if let Some(parent) = dir.parent() {
                        // Only succeeds when no other version directory remains.
                        let _ = std::fs::remove_dir(parent);
                    }
                }
            }
        }
        out.ok_or_else(|| internal("A connector removal did not complete."))
    }

    /// What the runtime needs to launch a connector: its record, verified manifest, secret
    /// configuration and stored credential.
    pub(crate) fn launch_inputs(&self, id: &ConnectorInstallId) -> PortResult<LaunchSource> {
        let install = self.get(id)?;
        let (manifest, _) = self.installed(&install)?;
        let secrets = self.read_secrets(&install.connector)?;
        let auth = match self.d.secrets.get(&auth_secret_ref(&install.connector))? {
            Some(bytes) => {
                let token = String::from_utf8(bytes)
                    .map_err(|_| internal("A stored connector credential could not be read."))?;
                openchums_util::register_secret(&token);
                Some(token)
            }
            None => None,
        };
        Ok(LaunchSource {
            package_dir: self.package_dir(&install),
            state_dir: self.state_dir(&install.connector),
            install,
            manifest,
            secrets,
            auth,
        })
    }

    fn live(&self, id: &ConnectorInstallId) -> PortResult<ConnectorInstall> {
        let install = self.get(id)?;
        if install.state == Removed {
            return Err(envelope(
                ErrorCode::FailedPrecondition,
                format!("Connector {} is removed.", install.connector),
            ));
        }
        Ok(install)
    }

    /// Change the record without a state transition, in one transaction, audited with refs only.
    fn amend(
        &self,
        id: &ConnectorInstallId,
        actor: &AuditActor,
        verb: &str,
        extra: BTreeMap<String, Text<0, 512>>,
        change: impl Fn(&mut ConnectorInstall),
    ) -> PortResult<ConnectorInstall> {
        let mut out = None;
        self.d.tx.transaction(&mut || {
            let mut next = self.live(id)?;
            change(&mut next);
            next.validate()
                .map_err(|_| internal("A connector install record is inconsistent."))?;
            self.d.connectors.update(&next)?;
            let mut refs = self.install_refs(&next, None)?;
            refs.remove("to");
            refs.extend(extra.clone());
            self.audit(actor, verb, refs, vec![])?;
            out = Some(next);
            Ok(())
        })?;
        out.ok_or_else(|| internal("A connector change did not complete."))
    }

    /// Set (or, with `None`, clear) the user's effect class for a tool its manifest does not declare
    /// (§10.1, ADR-0018). Tools without one are `external.irreversible`.
    pub fn classify_tool(
        &self,
        id: &ConnectorInstallId,
        tool: &ToolName,
        effect: Option<EffectClass>,
        actor: &AuditActor,
    ) -> PortResult<ConnectorInstall> {
        let _serial = self.serialized();
        let install = self.live(id)?;
        let local = tool
            .as_str()
            .strip_prefix(install.connector.as_str())
            .and_then(|r| r.strip_prefix('.'))
            .ok_or_else(|| {
                envelope(
                    ErrorCode::InvalidArgument,
                    format!("{tool} is not a tool of connector {}.", install.connector),
                )
            })?;
        let (manifest, _) = self.installed(&install)?;
        if manifest.tools.iter().any(|t| t.name.as_str() == local) {
            return Err(envelope(
                ErrorCode::FailedPrecondition,
                format!("{tool} is declared by its connector's manifest, which sets its effect class."),
            ));
        }
        let effect_name = effect
            .map(|e| {
                serde_json::to_value(e)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
            })
            .unwrap_or(Some("unclassified".into()))
            .unwrap_or_default();
        let extra = BTreeMap::from([
            ("tool".into(), text(tool.as_str())?),
            ("effect".into(), text(effect_name)?),
        ]);
        self.amend(id, actor, "connector.classify", extra, |r| match effect {
            Some(e) => {
                r.tool_effects.insert(tool.clone(), e);
            }
            None => {
                r.tool_effects.remove(tool);
            }
        })
    }

    /// Store (or, with `None`, clear) the credential sent to a Streamable HTTP connector as a bearer
    /// token. It is kept only in the secret store and registered for redaction (INV-05).
    pub fn set_auth_token(
        &self,
        id: &ConnectorInstallId,
        token: Option<&str>,
        actor: &AuditActor,
    ) -> PortResult<ConnectorInstall> {
        let _serial = self.serialized();
        let install = self.live(id)?;
        let key = auth_secret_ref(&install.connector);
        match token {
            Some("") => {
                return Err(envelope(
                    ErrorCode::InvalidArgument,
                    "A credential cannot be empty.",
                ));
            }
            Some(t) => {
                openchums_util::register_secret(t);
                self.d.secrets.set(&key, t.as_bytes())?;
            }
            None => self.d.secrets.delete(&key)?,
        }
        let change = if token.is_some() { "set" } else { "cleared" };
        self.amend(
            id,
            actor,
            "connector.credential",
            BTreeMap::from([("change".into(), text(change)?)]),
            |_| {},
        )
    }

    /// Install an MCP server that has no OpenChums manifest, from runtime-side configuration
    /// (§11.4, ADR-0018). The runtime writes a manifest declaring no tools, so every tool is
    /// `external.irreversible` until the user classifies it, and installs it like any package.
    pub fn install_server(
        &self,
        spec: &ServerSpec,
        trust_tier: TrustTier,
        actor: &AuditActor,
    ) -> PortResult<ConnectorInstall> {
        let fixed = |e: PrimitiveError| internal(&format!("A generated manifest value is invalid: {e}"));
        let manifest = ConnectorManifest {
            manifest_version: PositiveInt::new(MANIFEST_FORMAT_VERSION).map_err(fixed)?,
            id: spec.id.clone(),
            name: spec.name.clone(),
            publisher: Text::new("Added by the user").map_err(fixed)?,
            version: SemVer::new("0.0.0").map_err(fixed)?,
            runtime: VersionRange::new(">=0.0.0").map_err(fixed)?,
            description: None,
            roles: vec![ConnectorRole::Capability],
            launch: Some(spec.launch.clone()),
            tools: vec![],
            events: vec![],
            poll_tool: None,
            auth: None,
            config: spec.config.clone(),
            skills: vec![],
            templates: vec![],
            setup: None,
            failure_behavior: None,
            limitations: vec![],
        };
        let source = self.d.packages.join(format!(".incoming-{}", spec.id));
        remove_package_dir(&source)?;
        let written = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(&source)?;
            let bytes = serde_json::to_vec_pretty(&manifest).map_err(std::io::Error::other)?;
            std::fs::write(source.join(MANIFEST_FILE_NAME), bytes)
        })();
        let result = match written {
            Ok(()) => self.install(&source, trust_tier, actor),
            Err(_) => Err(internal("A generated connector manifest could not be written.")),
        };
        let _ = remove_package_dir(&source);
        result
    }
}
