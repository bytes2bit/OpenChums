//! Connector install lifecycle against the real store, secret store and filesystem (§11.3, §11.6,
//! ADR-0017).
use openchums_connector_host::*;
use openchums_core::*;
use openchums_protocol::*;
use openchums_store::EncryptedFileSecretStore;
use openchums_testkit::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Default)]
struct MemorySecrets(Mutex<BTreeMap<String, Vec<u8>>>);
impl SecretStore for MemorySecrets {
    fn set(&self, key: &str, value: &[u8]) -> PortResult<()> {
        self.0.lock().unwrap().insert(key.into(), value.into());
        Ok(())
    }
    fn get(&self, key: &str) -> PortResult<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn delete(&self, key: &str) -> PortResult<()> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
    fn has(&self, key: &str) -> PortResult<bool> {
        Ok(self.0.lock().unwrap().contains_key(key))
    }
}

fn manifest() -> Value {
    json!({
        "manifestVersion": 1,
        "id": "files",
        "name": "Files",
        "publisher": "OpenChums",
        "version": "0.1.0",
        "runtime": ">=0.1.0, <0.2.0",
        "roles": ["capability"],
        "launch": {"transport": "stdio", "command": "./bin/server.exe"},
        "tools": [
            {"name": "read", "effect": "read"},
            {"name": "write", "effect": "external.reversible", "outputTrust": "trusted", "destinationParams": ["path"]}
        ],
        "config": [
            {"key": "folders", "label": "Folders", "type": "string_list", "required": true},
            {"key": "api_token", "label": "API token", "type": "secret", "required": true},
            {"key": "max_files", "label": "Most files per read", "type": "integer", "default": 100},
            {"key": "note", "label": "Note", "type": "string"}
        ],
        "skills": [{"name": "tidy-folder", "path": "skills/tidy-folder"}]
    })
}

fn write(root: &Path, rel: &str, bytes: &[u8], executable: bool) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, bytes).unwrap();
    let mode = if executable { 0o755 } else { 0o644 };
    openchums_util::private_fs::set_mode(&path, mode).unwrap();
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

fn client() -> AuditActor {
    AuditActor {
        kind: AuditActorKind::Client,
        id: Some(Text::new("client_000001").unwrap()),
    }
}

struct Fixture {
    sc: Scenario,
    host: ConnectorHost,
    secrets: Arc<dyn SecretStore>,
}

impl Fixture {
    fn new() -> Self {
        Self::with_secrets(Arc::new(MemorySecrets::default()))
    }
    fn with_secrets(secrets: Arc<dyn SecretStore>) -> Self {
        let sc = start_scenario(ScenarioOptions::default()).unwrap();
        let host = ConnectorHost::new(ConnectorHostDeps {
            clock: sc.clock.clone(),
            ids: sc.ids.clone(),
            tx: Arc::new(sc.db.clone()),
            connectors: sc.repos.connectors.clone(),
            grants: sc.repos.grants.clone(),
            secrets: secrets.clone(),
            audit: sc.repos.audit.clone(),
            packages: sc.home.connectors.clone(),
            runtime_version: SemVer::new("0.1.0").unwrap(),
        });
        Self { sc, host, secrets }
    }
    /// A package source directory outside the home.
    fn source(&self, name: &str, manifest: &Value) -> PathBuf {
        let root = self.sc.root.join("sources").join(name);
        write(
            &root,
            "connector.json",
            &serde_json::to_vec(manifest).unwrap(),
            false,
        );
        write(&root, "bin/server.exe", b"#!/bin/sh\nexit 0\n", true);
        write(&root, "skills/tidy-folder/SKILL.md", b"# Tidy a folder\n", false);
        root
    }
    fn install(&self) -> ConnectorInstall {
        let src = self.source("files", &manifest());
        self.host.install(&src, TrustTier::Builtin, &client()).unwrap()
    }
    fn installed_dir(&self) -> PathBuf {
        self.sc.home.connectors.join("files").join("0.1.0")
    }
    fn audit(&self) -> Vec<(String, Option<String>, Option<String>)> {
        self.sc
            .repos
            .audit
            .list(None)
            .unwrap()
            .into_iter()
            .map(|a| {
                (
                    a.what.as_str().to_owned(),
                    a.refs.get("from").map(|t| t.as_str().to_owned()),
                    a.refs.get("to").map(|t| t.as_str().to_owned()),
                )
            })
            .collect()
    }
    fn configure(&self, id: &ConnectorInstallId, values: Value) -> PortResult<ConnectorInstall> {
        let change = ConnectorConfiguration {
            values: values.as_object().unwrap().clone(),
            enabled_tools: None,
        };
        self.host.configure(id, &change, &client())
    }
}

fn audit_row(what: &str, from: Option<&str>, to: Option<&str>) -> (String, Option<String>, Option<String>) {
    (what.into(), from.map(Into::into), to.map(Into::into))
}

fn pointers(e: &ErrorEnvelope) -> Vec<(String, String)> {
    e.details().unwrap()["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| {
            (
                x["pointer"].as_str().unwrap().to_owned(),
                x["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[test]
fn install_copies_a_read_only_package_and_records_it_validated() {
    let f = Fixture::new();
    let src = f.source("files", &manifest());
    let source_hash = scan_package(&src).unwrap().index.hash();
    let c = f.host.install(&src, TrustTier::Builtin, &client()).unwrap();
    assert_eq!(c.state, ConnectorState::Validated);
    assert_eq!((c.connector.as_str(), c.version.as_str()), ("files", "0.1.0"));
    assert_eq!(c.package_hash, source_hash);
    assert_eq!(c.trust_tier, TrustTier::Builtin);
    assert!(c.enabled_tools.is_empty() && c.account_refs.is_empty() && c.config.is_empty());
    assert_eq!(f.sc.repos.connectors.get(&c.id).unwrap().unwrap(), c);

    let dir = f.installed_dir();
    assert_eq!(scan_package(&dir).unwrap().index.hash(), source_hash);
    #[cfg(unix)]
    assert_eq!(mode(&dir.join("bin/server.exe")), 0o500);
    #[cfg(unix)]
    assert_eq!(mode(&dir.join("connector.json")), 0o400);
    for d in ["", "bin", "skills", "skills/tidy-folder"] {
        #[cfg(windows)]
        assert_eq!(
            fs::write(dir.join(d).join("new"), "x").unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        #[cfg(unix)]
        assert_eq!(mode(&dir.join(d)), 0o500, "{d}");
    }
    #[cfg(windows)]
    for name in ["bin/server.exe", "connector.json"] {
        assert_eq!(
            fs::write(dir.join(name), "x").unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
    }
    assert!(!f.sc.home.connectors.join("files/.staging-0.1.0").exists());

    let audit = f.sc.repos.audit.list(None).unwrap();
    assert_eq!(
        f.audit(),
        [
            audit_row("connector.install", None, Some("installed")),
            audit_row("connector.validate", Some("installed"), Some("validated")),
        ]
    );
    assert_eq!(audit[0].hashes, std::slice::from_ref(&source_hash));
    assert_eq!(audit[0].actor, client());
    assert_eq!(audit[0].refs["connectorInstallId"].as_str(), c.id.as_str());

    // The installed copy is independent of its source.
    write(&src, "bin/server.exe", b"changed", true);
    assert_eq!(f.host.manifest(&c.id).unwrap().id.as_str(), "files");
    // Validation happens once, from `installed`.
    let e = f.host.validate(&c.id, &client()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::FailedPrecondition);
    assert_eq!(
        e.message(),
        "Connector files cannot move from validated to validated."
    );
}

#[test]
fn invalid_packages_install_nothing() {
    let f = Fixture::new();
    let mut m = manifest();
    m["id"] = json!("chum");
    m["tools"][1]["reconcile"] = json!(true);
    m["tools"][0]["reconcile"] = json!(true);
    let src = f.source("chum", &m);
    let e = f.host.install(&src, TrustTier::Builtin, &client()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_eq!(
        pointers(&e),
        [
            (
                "/id".into(),
                "`chum` is reserved for the runtime's own tools".into()
            ),
            (
                "/tools/0/reconcile".into(),
                "only external.reversible and external.irreversible tools can be reconciled".into()
            ),
        ]
    );
    assert!(
        e.message()
            .starts_with("The connector manifest is invalid: /id: ")
    );
    assert!(f.sc.repos.connectors.list().unwrap().is_empty());
    assert!(f.sc.repos.audit.list(None).unwrap().is_empty());
    assert_eq!(fs::read_dir(&f.sc.home.connectors).unwrap().count(), 0);

    // A second install of a live connector is refused and leaves the first untouched.
    let c = f.install();
    let src = f.source("files-again", &manifest());
    write(&src, "bin/server.exe", b"other", true);
    let e = f.host.install(&src, TrustTier::Pinned, &client()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::AlreadyExists);
    assert_eq!(e.message(), "Connector files is already installed.");
    assert_eq!(f.host.get(&c.id).unwrap(), c);
    f.host.manifest(&c.id).unwrap();
}

#[test]
fn lifecycle_follows_the_table_and_audits_every_move() {
    let f = Fixture::new();
    let c = f.install();
    let id = &c.id;
    let refused = |r: PortResult<ConnectorInstall>, message: &str| {
        let e = r.unwrap_err();
        assert_eq!(e.code(), ErrorCode::FailedPrecondition);
        assert_eq!(e.message(), message);
    };
    refused(
        f.host.enable(id, &client()),
        "Connector files cannot move from validated to enabled.",
    );
    let values = json!({"folders": ["/docs"], "api_token": "tok-123456"});
    assert_eq!(
        f.configure(id, values.clone()).unwrap().state,
        ConnectorState::Configured
    );
    assert_eq!(
        f.host.enable(id, &client()).unwrap().state,
        ConnectorState::Enabled
    );
    assert_eq!(f.host.degrade(id).unwrap().state, ConnectorState::Degraded);
    refused(
        f.configure(id, values.clone()),
        "Connector files cannot move from degraded to configured.",
    );
    assert_eq!(f.host.recover(id).unwrap().state, ConnectorState::Enabled);
    refused(
        f.host.recover(id),
        "Connector files cannot move from enabled to enabled.",
    );
    assert_eq!(
        f.host.disable(id, &client()).unwrap().state,
        ConnectorState::Disabled
    );
    assert_eq!(
        f.host.enable(id, &client()).unwrap().state,
        ConnectorState::Enabled
    );
    assert_eq!(
        f.host.disable(id, &client()).unwrap().state,
        ConnectorState::Disabled
    );
    assert_eq!(
        f.configure(id, json!({})).unwrap().state,
        ConnectorState::Configured
    );
    assert_eq!(
        f.audit()[2..],
        [
            audit_row("connector.configure", Some("validated"), Some("configured")),
            audit_row("connector.enable", Some("configured"), Some("enabled")),
            audit_row("connector.degrade", Some("enabled"), Some("degraded")),
            audit_row("connector.recover", Some("degraded"), Some("enabled")),
            audit_row("connector.disable", Some("enabled"), Some("disabled")),
            audit_row("connector.enable", Some("disabled"), Some("enabled")),
            audit_row("connector.disable", Some("enabled"), Some("disabled")),
            audit_row("connector.configure", Some("disabled"), Some("configured")),
        ]
    );
    let audit = f.sc.repos.audit.list(None).unwrap();
    assert_eq!(audit[4].actor.kind, AuditActorKind::Runtime);
    assert_eq!(audit[5].actor.kind, AuditActorKind::Runtime);
    assert_eq!(audit[6].actor, client());
    let missing = ConnectorInstallId::new("conn_999999").unwrap();
    let e = f.host.enable(&missing, &client()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotFound);
}

fn all_bytes(root: &Path) -> Vec<u8> {
    let mut out = vec![];
    for e in fs::read_dir(root).unwrap() {
        let p = e.unwrap().path();
        let meta = fs::symlink_metadata(&p).unwrap();
        if meta.is_dir() {
            out.extend(all_bytes(&p));
        } else if meta.is_file() {
            out.extend(fs::read(&p).unwrap());
        }
    }
    out
}

#[test]
fn inv_05_configuration_is_checked_and_secret_values_stay_out_of_records() {
    let sc_secrets = tempfile::tempdir().unwrap();
    let vault = EncryptedFileSecretStore::open(sc_secrets.path(), "correct horse battery staple").unwrap();
    let f = Fixture::with_secrets(Arc::new(vault));
    let c = f.install();
    let id = &c.id;
    const SECRET: &str = "tok-SECRET-7f3a9c";

    let e = f
        .configure(
            id,
            json!({"folders": "ALSO-NOT-ECHOED", "api_token": 42, "colour": "red", "Bad Key": 1}),
        )
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_eq!(
        pointers(&e),
        [
            (
                "/values/Bad Key".into(),
                "not a configuration field of this connector".into()
            ),
            ("/values/api_token".into(), "expected a non-empty string".into()),
            (
                "/values/colour".into(),
                "`colour` is not a configuration field of this connector".into()
            ),
            ("/values/folders".into(), "expected a list of strings".into()),
        ]
    );
    let shown = serde_json::to_string(&e).unwrap();
    assert!(!shown.contains("ALSO-NOT-ECHOED") && !shown.contains("42") && !shown.contains("red"));
    assert_eq!(
        pointers(&f.configure(id, json!({"note": "x"})).unwrap_err()),
        [
            ("/values/folders".into(), "`folders` is required".into()),
            ("/values/api_token".into(), "`api_token` is required".into()),
        ]
    );
    let change = ConnectorConfiguration {
        values: json!({"folders": ["/docs"], "api_token": SECRET})
            .as_object()
            .unwrap()
            .clone(),
        enabled_tools: Some(vec![
            ToolName::new("files.nope").unwrap(),
            ToolName::new("files.read").unwrap(),
            ToolName::new("files.read").unwrap(),
        ]),
    };
    assert!(!format!("{change:?}").contains(SECRET));
    assert_eq!(
        pointers(&f.host.configure(id, &change, &client()).unwrap_err()),
        [
            (
                "/enabledTools/0".into(),
                "`files.nope` is not a tool of this connector".into()
            ),
            ("/enabledTools/2".into(), "duplicate tool `files.read`".into()),
        ]
    );
    assert_eq!(f.host.get(id).unwrap().state, ConnectorState::Validated);
    assert!(!f.secrets.has("connector:files:config").unwrap());

    let change = ConnectorConfiguration {
        enabled_tools: Some(vec![
            ToolName::new("files.read").unwrap(),
            ToolName::new("files.write").unwrap(),
        ]),
        ..change
    };
    let c = f.host.configure(id, &change, &client()).unwrap();
    assert_eq!(c.state, ConnectorState::Configured);
    assert_eq!(json!(c.config), json!({"folders": ["/docs"], "max_files": 100}));
    assert_eq!(
        c.enabled_tools.iter().map(ToolName::as_str).collect::<Vec<_>>(),
        ["files.read", "files.write"]
    );
    let stored: Value =
        serde_json::from_slice(&f.secrets.get("connector:files:config").unwrap().unwrap()).unwrap();
    assert_eq!(stored, json!({"api_token": SECRET}));
    // Secret values reach neither the database nor any other home file; logs redact them.
    assert!(
        !all_bytes(&f.sc.root)
            .windows(SECRET.len())
            .any(|w| w == SECRET.as_bytes())
    );
    assert!(
        !all_bytes(sc_secrets.path())
            .windows(SECRET.len())
            .any(|w| w == SECRET.as_bytes())
    );
    assert_eq!(
        openchums_util::redact(&format!("token={SECRET}")),
        "token=[REDACTED]"
    );

    // Values merge: an omitted secret is kept, null clears, defaults return.
    let c = f.configure(id, json!({"note": "hello", "max_files": 7})).unwrap();
    assert_eq!(
        json!(c.config),
        json!({"folders": ["/docs"], "max_files": 7, "note": "hello"})
    );
    assert_eq!(c.enabled_tools.len(), 2);
    let c = f.configure(id, json!({"note": null, "max_files": null})).unwrap();
    assert_eq!(json!(c.config), json!({"folders": ["/docs"], "max_files": 100}));
    assert!(f.secrets.has("connector:files:config").unwrap());
    let e = f.configure(id, json!({"api_token": null})).unwrap_err();
    assert_eq!(
        pointers(&e),
        [("/values/api_token".into(), "`api_token` is required".into())]
    );
    assert!(f.secrets.has("connector:files:config").unwrap());
}

#[test]
fn removal_revokes_credentials_and_grants_then_deletes_the_package() {
    let f = Fixture::new();
    let c = f.install();
    let id = &c.id;
    f.configure(id, json!({"folders": ["/docs"], "api_token": "tok-123456"}))
        .unwrap();
    f.host.enable(id, &client()).unwrap();
    f.secrets
        .set("connector:files:auth", b"oauth-refresh-token")
        .unwrap();
    let (a, b) = (f.sc.add_chum().unwrap(), f.sc.add_chum().unwrap());
    let grant = |n: usize, chum: &Chum, tool: &str| -> Grant {
        serde_json::from_value(json!({"id": format!("grant_{n:06}"), "chumId": chum.id, "tool": tool,
            "constraints": {}, "effectCeiling": "external.reversible", "expiresAt": f.sc.clock.now().get() + 1000,
            "dailyLimit": 3, "allowTainted": false, "createdByClientId": "client_000001",
            "createdAt": f.sc.clock.now()}))
        .unwrap()
    };
    for g in [
        grant(1, &a, "files.write"),
        grant(2, &b, "files.read"),
        grant(3, &a, "mail.send"),
        grant(4, &b, "filesx.read"),
    ] {
        f.sc.repos.grants.insert(&g).unwrap();
    }

    let removed = f.host.remove(id, &client()).unwrap();
    assert_eq!(removed.state, ConnectorState::Removed);
    assert_eq!(f.host.get(id).unwrap(), removed);
    assert!(!f.secrets.has("connector:files:auth").unwrap());
    assert!(!f.secrets.has("connector:files:config").unwrap());
    for (n, revoked) in [(1, true), (2, true), (3, false), (4, false)] {
        let g =
            f.sc.repos
                .grants
                .get(&GrantId::new(format!("grant_{n:06}")).unwrap())
                .unwrap()
                .unwrap();
        assert_eq!(g.revoked_at.is_some(), revoked, "grant {n}");
    }
    assert!(!f.installed_dir().exists() && !f.sc.home.connectors.join("files").exists());
    let audit = f.audit();
    assert_eq!(
        audit[audit.len() - 4..],
        [
            audit_row("connector.disable", Some("enabled"), Some("disabled")),
            audit_row("connector.remove", Some("disabled"), Some("removed")),
            audit_row("grant.revoke", None, None),
            audit_row("grant.revoke", None, None),
        ]
    );
    let revokes: Vec<_> =
        f.sc.repos
            .audit
            .list(Some(&AuditFilter {
                what: Some("grant.revoke".into()),
                since: None,
            }))
            .unwrap();
    assert_eq!(revokes[0].refs["grantId"].as_str(), "grant_000001");
    assert_eq!(revokes[1].refs["tool"].as_str(), "files.read");

    let e = f.host.remove(id, &client()).unwrap_err();
    assert_eq!(
        e.message(),
        "Connector files cannot move from removed to removed."
    );

    // Reinstalling reuses the removed record, starting over with nothing enabled or configured.
    let again = f.install();
    assert_eq!(again.id, *id);
    assert_eq!(again.state, ConnectorState::Validated);
    assert!(again.config.is_empty() && again.enabled_tools.is_empty());
    assert_eq!(f.sc.repos.connectors.list().unwrap().len(), 1);
}

#[test]
fn removal_from_installed_and_a_tampered_package_are_handled() {
    let f = Fixture::new();
    let c = f.install();
    let dir = f.installed_dir();
    openchums_util::private_fs::set_mode(&dir.join("bin"), 0o700).unwrap();
    openchums_util::private_fs::set_mode(&dir.join("bin/server.exe"), 0o700).unwrap();
    fs::write(dir.join("bin/server.exe"), b"tampered").unwrap();
    for e in [
        f.host.manifest(&c.id).unwrap_err(),
        f.configure(&c.id, json!({})).unwrap_err(),
    ] {
        assert_eq!(e.code(), ErrorCode::FailedPrecondition);
        assert_eq!(
            e.message(),
            "The installed package of connector files no longer matches its recorded hash."
        );
    }
    // Removal needs no manifest, so a broken package can still be removed.
    assert_eq!(
        f.host.remove(&c.id, &client()).unwrap().state,
        ConnectorState::Removed
    );
    assert!(!dir.exists());
    assert_eq!(
        f.host.manifest(&c.id).unwrap_err().message(),
        "The installed package of connector files is missing or unreadable."
    );

    // An `installed` record left by an interrupted install is validated (or removed) later.
    let f = Fixture::new();
    let src = f.source("files", &manifest());
    let scanned = scan_package(&src).unwrap();
    copy_package(&src, &scanned.index, &f.installed_dir()).unwrap();
    let record: ConnectorInstall = serde_json::from_value(json!({"id": "conn_000042", "connector": "files",
        "version": "0.1.0", "packageHash": scanned.index.hash(), "trustTier": "pinned", "state": "installed",
        "enabledTools": [], "accountRefs": [], "config": {}, "toolEffects": {}, "installedAt": 0}))
    .unwrap();
    f.sc.repos.connectors.insert(&record).unwrap();
    assert_eq!(
        f.host.validate(&record.id, &client()).unwrap().state,
        ConnectorState::Validated
    );
}

#[test]
fn a_server_without_a_manifest_is_configured_on_the_runtime_side() {
    let f = Fixture::new();
    let spec = ServerSpec {
        id: ConnectorName::new("weather").unwrap(),
        name: Text::new("Weather").unwrap(),
        launch: serde_json::from_value(
            json!({"transport": "stdio", "command": "uvx", "args": ["weather-mcp"]}),
        )
        .unwrap(),
        config: vec![
            serde_json::from_value(
                json!({"key": "weather_api_key", "label": "API key", "type": "secret", "required": true}),
            )
            .unwrap(),
        ],
    };
    let c = f
        .host
        .install_server(&spec, TrustTier::Pinned, &client())
        .unwrap();
    assert_eq!(c.state, ConnectorState::Validated);
    assert!(!f.sc.home.connectors.join(".incoming-weather").exists());
    let m = f.host.manifest(&c.id).unwrap();
    assert_eq!(m.publisher.as_str(), "Added by the user");
    assert_eq!((m.version.as_str(), m.runtime.as_str()), ("0.0.0", ">=0.0.0"));
    assert!(m.tools.is_empty() && m.roles == [ConnectorRole::Capability]);

    // With no declared tools, any tool in the connector's namespace can be enabled.
    let change = |tools: &[&str]| ConnectorConfiguration {
        values: json!({"weather_api_key": "wk-123456"})
            .as_object()
            .unwrap()
            .clone(),
        enabled_tools: Some(tools.iter().map(|t| ToolName::new(*t).unwrap()).collect()),
    };
    assert_eq!(
        pointers(
            &f.host
                .configure(&c.id, &change(&["weather.forecast", "files.read"]), &client())
                .unwrap_err()
        ),
        [(
            "/enabledTools/1".into(),
            "`files.read` is not a tool of this connector".into()
        )]
    );
    let c = f
        .host
        .configure(&c.id, &change(&["weather.forecast"]), &client())
        .unwrap();
    assert_eq!(c.enabled_tools, [ToolName::new("weather.forecast").unwrap()]);

    // Classification of undeclared tools is the user's, audited, and reversible.
    let forecast = ToolName::new("weather.forecast").unwrap();
    let c = f
        .host
        .classify_tool(&c.id, &forecast, Some(EffectClass::Egress), &client())
        .unwrap();
    assert_eq!(c.tool_effects.get(&forecast), Some(&EffectClass::Egress));
    let c = f.host.classify_tool(&c.id, &forecast, None, &client()).unwrap();
    assert!(c.tool_effects.is_empty());
    let e = f
        .host
        .classify_tool(
            &c.id,
            &ToolName::new("files.read").unwrap(),
            Some(EffectClass::Read),
            &client(),
        )
        .unwrap_err();
    assert_eq!(e.message(), "files.read is not a tool of connector weather.");
    let classified: Vec<_> =
        f.sc.repos
            .audit
            .list(Some(&AuditFilter {
                what: Some("connector.classify".into()),
                since: None,
            }))
            .unwrap()
            .into_iter()
            .map(|a| {
                (
                    a.refs["tool"].as_str().to_owned(),
                    a.refs["effect"].as_str().to_owned(),
                )
            })
            .collect();
    assert_eq!(
        classified,
        [
            ("weather.forecast".to_owned(), "egress".to_owned()),
            ("weather.forecast".to_owned(), "unclassified".to_owned())
        ]
    );

    // A manifest's own declarations are not reclassified here.
    let files = f.install();
    let e = f
        .host
        .classify_tool(
            &files.id,
            &ToolName::new("files.read").unwrap(),
            Some(EffectClass::Egress),
            &client(),
        )
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::FailedPrecondition);

    // The HTTP credential lives only in the secret store; clearing it is audited too.
    assert_eq!(
        f.host
            .set_auth_token(&c.id, Some(""), &client())
            .unwrap_err()
            .code(),
        ErrorCode::InvalidArgument
    );
    f.host
        .set_auth_token(&c.id, Some("bearer-777777"), &client())
        .unwrap();
    assert_eq!(
        f.secrets.get("connector:weather:auth").unwrap().unwrap(),
        b"bearer-777777"
    );
    f.host.set_auth_token(&c.id, None, &client()).unwrap();
    assert!(!f.secrets.has("connector:weather:auth").unwrap());
    let removed = f.host.remove(&c.id, &client()).unwrap();
    assert_eq!(
        f.host
            .classify_tool(&removed.id, &forecast, None, &client())
            .unwrap_err()
            .message(),
        "Connector weather is removed."
    );
}
