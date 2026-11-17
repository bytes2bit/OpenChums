//! Connector trust tiers, hash pinning and update decisions (SPEC §11.5, ADR-0020).
use openchums_connector_host::*;
use openchums_core::*;
use openchums_protocol::*;
use openchums_testkit::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

const PLAIN: &str = env!("CARGO_BIN_EXE_plain-mcp-server");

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

fn client() -> AuditActor {
    AuditActor {
        kind: AuditActorKind::Client,
        id: Some(Text::new("client_000001").unwrap()),
    }
}
fn runtime() -> AuditActor {
    AuditActor {
        kind: AuditActorKind::Runtime,
        id: None,
    }
}

/// A connector served by testkit's official-SDK `plain-mcp-server`, with a real manifest.
fn manifest(version: &str, over: Value) -> Value {
    let mut m = json!({
        "manifestVersion": 1, "id": "plain", "name": "Plain", "publisher": "Test", "version": version,
        "runtime": ">=0.1.0", "roles": ["capability"],
        "launch": {"transport": "stdio", "command": "plain-mcp-server"},
        "auth": {"method": "api_key", "scopes": ["notes.read"]},
        "tools": [
            {"name": "echo", "effect": "read"},
            {"name": "add_note", "effect": "internal"}
        ],
        "config": [
            {"key": "plain_api_token", "label": "API token", "type": "secret", "required": true},
            {"key": "note", "label": "Note", "type": "string"}
        ]
    });
    m.as_object_mut()
        .unwrap()
        .extend(over.as_object().unwrap().clone());
    m
}

struct Rig {
    sc: Scenario,
    host: Arc<ConnectorHost>,
    rt: Arc<ConnectorRuntime>,
}

impl Rig {
    fn new() -> Self {
        let sc = start_scenario(ScenarioOptions::default()).unwrap();
        let host = Arc::new(ConnectorHost::new(ConnectorHostDeps {
            clock: sc.clock.clone(),
            ids: sc.ids.clone(),
            tx: Arc::new(sc.db.clone()),
            connectors: sc.repos.connectors.clone(),
            grants: sc.repos.grants.clone(),
            secrets: Arc::new(MemorySecrets::default()),
            audit: sc.repos.audit.clone(),
            packages: sc.home.connectors.clone(),
            runtime_version: SemVer::new("0.1.0").unwrap(),
        }));
        let mut deps = ConnectorRuntimeDeps::new(host.clone(), sc.clock.clone(), sc.clock.clone());
        let bin = Path::new(PLAIN).parent().unwrap().display().to_string();
        deps.path = Some(OsString::from(format!("{bin}:/usr/bin:/bin")));
        deps.connect_timeout = Duration::from_secs(20);
        deps.call_timeout = Duration::from_secs(20);
        let rt = ConnectorRuntime::new(deps);
        Self { sc, host, rt }
    }

    fn source(&self, name: &str, manifest: &Value) -> PathBuf {
        let root = self.sc.root.join("sources").join(name);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("connector.json"), serde_json::to_vec(manifest).unwrap()).unwrap();
        root
    }

    fn install(&self, tier: TrustTier) -> ConnectorInstall {
        let src = self.source("v1", &manifest("1.0.0", json!({})));
        let c = self.host.install(&src, tier, &client()).unwrap();
        let change = ConnectorConfiguration {
            values: json!({"plain_api_token": "plain-secret-token", "note": "kept"})
                .as_object()
                .unwrap()
                .clone(),
            enabled_tools: Some(vec![
                ToolName::new("plain.echo").unwrap(),
                ToolName::new("plain.add_note").unwrap(),
            ]),
        };
        self.host.configure(&c.id, &change, &client()).unwrap()
    }

    fn audit(&self, what: &str) -> Vec<AuditEntry> {
        self.sc
            .repos
            .audit
            .list(None)
            .unwrap()
            .into_iter()
            .filter(|e| e.what.as_str() == what)
            .collect()
    }

    fn package_dir(&self, version: &str) -> PathBuf {
        self.sc.home.connectors.join("plain").join(version)
    }
}

fn decision(plan: &UpdatePlan) -> UpdateDecision {
    UpdateDecision {
        package_hash: plan.to_hash.clone(),
    }
}

#[tokio::test]
async fn inv_04_an_update_that_adds_a_scope_or_raises_an_effect_needs_a_decision() {
    let r = Rig::new();
    let c = r.install(TrustTier::Pinned);
    let v2 = r.source(
        "v2",
        &manifest(
            "1.1.0",
            json!({
                "auth": {"method": "api_key", "scopes": ["notes.read", "notes.write"]},
                "tools": [
                    {"name": "echo", "effect": "read"},
                    {"name": "add_note", "effect": "external.reversible"}
                ]
            }),
        ),
    );
    let plan = r.host.plan_update(&c.id, &v2).unwrap();
    assert_eq!(
        plan.changes,
        [
            ConnectorUpdateChange::ScopeAdded {
                scope: "notes.write".into()
            },
            ConnectorUpdateChange::EffectRaised {
                tool: ToolName::new("plain.add_note").unwrap(),
                from: EffectClass::Internal,
                to: EffectClass::ExternalReversible
            },
        ]
    );
    // No decision, a decision for another package, or one not made by the user: refused, nothing changes.
    let other = UpdateDecision {
        package_hash: c.package_hash.clone(),
    };
    for (d, actor) in [
        (None, client()),
        (Some(&other), client()),
        (Some(&decision(&plan)), runtime()),
    ] {
        let e = r
            .host
            .update(&c.id, &v2, d, &Default::default(), &actor)
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::FailedPrecondition);
        assert!(
            e.message().contains("needs your decision")
                && e.message().contains("requests the new scope `notes.write`")
                && e.message()
                    .contains("raises plain.add_note from internal to external.reversible"),
            "{}",
            e.message()
        );
        let details = e.details().unwrap();
        assert_eq!(details["packageHash"], plan.to_hash.as_str());
        assert_eq!(details["changes"][0]["kind"], "scope_added");
        assert_eq!(details["changes"][1]["kind"], "effect_raised");
        let now = r.host.get(&c.id).unwrap();
        assert_eq!(
            (now.version.as_str(), &now.package_hash),
            ("1.0.0", &c.package_hash)
        );
        assert!(!r.package_dir("1.1.0").exists());
    }
    assert!(r.audit("connector.update").is_empty());
    let updated = r
        .host
        .update(&c.id, &v2, Some(&decision(&plan)), &Default::default(), &client())
        .unwrap();
    assert_eq!(updated.version.as_str(), "1.1.0");
    assert_eq!(updated.package_hash, plan.to_hash);
    assert_eq!(updated.trust_tier, TrustTier::Pinned);
    assert_eq!(updated.state, ConnectorState::Configured);
    assert!(r.package_dir("1.1.0").exists() && !r.package_dir("1.0.0").exists());
    let audit = r.audit("connector.update");
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].hashes, [c.package_hash.clone(), plan.to_hash.clone()]);
    assert_eq!(audit[0].refs["fromVersion"].as_str(), "1.0.0");
    assert_eq!(audit[0].actor, client());
    // The new manifest is what the runtime now reads.
    assert_eq!(r.host.manifest(&c.id).unwrap().version.as_str(), "1.1.0");
}

#[tokio::test]
async fn every_update_needs_a_decision_even_without_escalation() {
    let r = Rig::new();
    let c = r.install(TrustTier::Builtin);
    let v2 = r.source("v2", &manifest("1.0.1", json!({})));
    let plan = r.host.plan_update(&c.id, &v2).unwrap();
    assert!(plan.changes.is_empty());
    let e = r
        .host
        .update(&c.id, &v2, None, &Default::default(), &client())
        .unwrap_err();
    assert_eq!(
        e.message(),
        format!(
            "Updating connector plain from 1.0.0 to 1.0.1 needs your decision for package {}.",
            plan.to_hash
        )
    );
    r.host
        .update(&c.id, &v2, Some(&decision(&plan)), &Default::default(), &client())
        .unwrap();
}

#[tokio::test]
async fn an_update_replans_configuration_tools_and_classifications() {
    let r = Rig::new();
    let c = r.install(TrustTier::Pinned);
    // `plain.whoami` is undeclared in 1.0.0, so the user classified it; 2.0.0 declares it.
    let whoami = ToolName::new("plain.whoami").unwrap();
    let c = r
        .host
        .classify_tool(&c.id, &whoami, Some(EffectClass::Internal), &client())
        .unwrap();
    assert_eq!(c.tool_effects.len(), 1);
    let v2 = r.source(
        "v2",
        &manifest(
            "2.0.0",
            json!({
                "tools": [{"name": "echo", "effect": "read"}, {"name": "whoami", "effect": "read"}],
                "config": [
                    {"key": "plain_api_token", "label": "API token", "type": "secret", "required": true},
                    {"key": "region", "label": "Region", "type": "string", "required": true}
                ]
            }),
        ),
    );
    let plan = r.host.plan_update(&c.id, &v2).unwrap();
    assert!(plan.changes.contains(&ConnectorUpdateChange::ToolRemoved {
        tool: ToolName::new("plain.add_note").unwrap()
    }));
    let d = decision(&plan);
    // A new required value is missing, so even a decided update is refused.
    let e = r
        .host
        .update(&c.id, &v2, Some(&d), &Default::default(), &client())
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_eq!(r.host.get(&c.id).unwrap().version.as_str(), "1.0.0");
    let change = ConnectorConfiguration {
        values: json!({"region": "eu"}).as_object().unwrap().clone(),
        enabled_tools: None,
    };
    let u = r.host.update(&c.id, &v2, Some(&d), &change, &client()).unwrap();
    assert_eq!(u.enabled_tools, [ToolName::new("plain.echo").unwrap()]);
    assert_eq!(u.config, *json!({"region": "eu"}).as_object().unwrap());
    // The manifest now sets whoami's effect, so the user's classification is dropped.
    assert!(u.tool_effects.is_empty());
    assert!(plan.changes.contains(&ConnectorUpdateChange::EffectLowered {
        tool: whoami.clone(),
        from: EffectClass::Internal,
        to: EffectClass::Read
    }));
    // The update is refused for a running connector at the host level.
    let v3 = r.source("v3", &manifest("3.0.0", json!({})));
    r.host.enable(&c.id, &client()).unwrap();
    let p3 = r.host.plan_update(&c.id, &v3).unwrap();
    let e = r
        .host
        .update(&c.id, &v3, Some(&decision(&p3)), &Default::default(), &client())
        .unwrap_err();
    assert!(
        e.message().contains("can be updated only while stopped"),
        "{}",
        e.message()
    );
    // Same version, or another connector's package: refused before any decision.
    let same = r.source("same", &manifest("2.0.0", json!({})));
    assert!(
        r.host
            .plan_update(&c.id, &same)
            .unwrap_err()
            .message()
            .contains("already at version")
    );
    let foreign = r.source("foreign", &manifest("9.0.0", json!({"id": "other"})));
    assert_eq!(
        r.host.plan_update(&c.id, &foreign).unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
}

#[tokio::test]
async fn an_untrusted_connector_runs_only_when_the_user_explicitly_allows_it() {
    let r = Rig::new();
    let c = r.install(TrustTier::Untrusted);
    let e = r.host.enable(&c.id, &client()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::FailedPrecondition);
    assert!(e.message().contains("untrusted"), "{}", e.message());
    let allow = EnableOptions {
        allow_untrusted: true,
    };
    // Only the user, through a client, can make that decision.
    assert!(r.host.enable_with(&c.id, allow, &runtime()).is_err());
    assert_eq!(r.host.get(&c.id).unwrap().state, ConnectorState::Configured);
    let enabled = r.host.enable_with(&c.id, allow, &client()).unwrap();
    assert_eq!(enabled.state, ConnectorState::Enabled);
    let audit = r.audit("connector.enable");
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].refs["allowUntrusted"].as_str(), "true");
    // Pinned and builtin connectors need no such flag.
    let r2 = Rig::new();
    let p = r2.install(TrustTier::Pinned);
    assert_eq!(
        r2.host.enable(&p.id, &client()).unwrap().state,
        ConnectorState::Enabled
    );
}

async fn eventually(what: &str, check: impl Fn() -> bool) {
    for _ in 0..500 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_package_changed_on_disk_is_never_launched_or_retried() {
    let r = Rig::new();
    let c = r.install(TrustTier::Pinned);
    let c = r.rt.enable(&c.id, &client()).await.unwrap();
    assert!(r.rt.status("plain").unwrap().connected);
    r.rt.disable(&c.id, &client()).await.unwrap();
    // Tamper with the installed copy after it was pinned.
    let file = r.package_dir("1.0.0").join("connector.json");
    fs::set_permissions(r.package_dir("1.0.0"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let mut tampered: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    tampered["tools"][1]["effect"] = json!("read");
    fs::write(&file, serde_json::to_vec(&tampered).unwrap()).unwrap();
    let after = r.rt.enable(&c.id, &client()).await.unwrap();
    assert_eq!(after.state, ConnectorState::Degraded);
    let status = r.rt.status("plain").unwrap();
    assert!(!status.connected);
    assert!(
        status
            .last_error
            .as_deref()
            .unwrap()
            .contains("no longer matches its recorded hash")
    );
    assert!(r.rt.client("plain").is_none());
    // Retrying cannot repair the files, so nothing is scheduled.
    assert_eq!(r.sc.clock.pending_timers(), 0);
    r.sc.clock.advance(600_000).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!r.rt.status("plain").unwrap().connected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_connector_is_updated_and_started_again() {
    let r = Rig::new();
    let c = r.install(TrustTier::Untrusted);
    let allow = EnableOptions {
        allow_untrusted: true,
    };
    r.rt.enable_with(&c.id, allow, &client()).await.unwrap();
    eventually("connected", || r.rt.status("plain").is_some_and(|s| s.connected)).await;
    let v2 = r.source(
        "v2",
        &manifest(
            "1.1.0",
            json!({"auth": {"method": "api_key", "scopes": ["notes.read", "notes.admin"]}}),
        ),
    );
    // A refused update leaves the connector running on its old version.
    let e =
        r.rt.update(&c.id, v2.clone(), None, Default::default(), &client())
            .await
            .unwrap_err();
    assert!(e.message().contains("notes.admin"));
    assert_eq!(r.host.get(&c.id).unwrap().state, ConnectorState::Enabled);
    assert!(
        r.audit("connector.disable").is_empty(),
        "a refused update never stops the connector"
    );
    assert!(r.rt.status("plain").unwrap().connected);
    let plan = r.host.plan_update(&c.id, &v2).unwrap();
    let u =
        r.rt.update(&c.id, v2, Some(decision(&plan)), Default::default(), &client())
            .await
            .unwrap();
    assert_eq!(u.version.as_str(), "1.1.0");
    assert_eq!(u.state, ConnectorState::Enabled);
    assert!(r.rt.status("plain").unwrap().connected);
    assert!(r.rt.tools().iter().any(|t| t.name.as_str() == "plain.echo"));
    r.rt.disable(&c.id, &client()).await.unwrap();
}
