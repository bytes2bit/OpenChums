//! Connector install lifecycle (SPEC §11.6, ADR-0017):
//! `installed → validated → configured → enabled ⇄ degraded → disabled → removed`.
//!
//! A running connector (enabled or degraded) is disabled before it is removed or reconfigured.
//! Configuration may be replaced while configured or disabled. `removed` is terminal; installing the
//! same connector again starts a new install record.
use ConnectorState::*;
use openchums_protocol::{
    ConnectorAuthMethod, ConnectorInstall, ConnectorManifest, ConnectorState, EffectClass, ErrorCode,
    ErrorEnvelope, OutputTrust, ToolName,
};
use std::collections::BTreeMap;

/// All seven states and their allowed successors.
pub const CONNECTOR_TRANSITIONS: &[(ConnectorState, &[ConnectorState])] = &[
    (Installed, &[Validated, Removed]),
    (Validated, &[Configured, Removed]),
    (Configured, &[Configured, Enabled, Removed]),
    (Enabled, &[Degraded, Disabled]),
    (Degraded, &[Enabled, Disabled]),
    (Disabled, &[Configured, Enabled, Removed]),
    (Removed, &[]),
];

/// Cleanup the caller performs when a transition commits; core performs no runtime effects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectorTransitionEffect {
    /// Delete the connector's credentials and secret configuration from the secret store (INV-05).
    RevokeCredentials,
    /// Revoke every grant whose tool is in the connector's namespace, for every Chum.
    RevokeGrants,
    /// Delete the installed package files.
    DeletePackage,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConnectorTransition {
    pub install: ConnectorInstall,
    pub effects: Vec<ConnectorTransitionEffect>,
}

pub fn can_transition_connector(from: ConnectorState, to: ConnectorState) -> bool {
    CONNECTOR_TRANSITIONS
        .iter()
        .any(|(state, next)| *state == from && next.contains(&to))
}

/// Apply a legal transition without changing the input record. Removal revokes credentials before
/// grants and deletes the package last, so a partly completed removal never leaves usable credentials.
pub fn transition_connector(
    install: &ConnectorInstall,
    to: ConnectorState,
) -> Result<ConnectorTransition, ErrorEnvelope> {
    if !can_transition_connector(install.state, to) {
        return Err(ErrorEnvelope::new(
            ErrorCode::FailedPrecondition,
            format!(
                "Connector {} cannot move from {} to {}.",
                install.connector,
                crate::enum_name(&install.state),
                crate::enum_name(&to)
            ),
        )
        .expect("message is not empty"));
    }
    let mut next = install.clone();
    next.state = to;
    let effects = if to == Removed {
        vec![
            ConnectorTransitionEffect::RevokeCredentials,
            ConnectorTransitionEffect::RevokeGrants,
            ConnectorTransitionEffect::DeletePackage,
        ]
    } else {
        vec![]
    };
    Ok(ConnectorTransition {
        install: next,
        effects,
    })
}

/// Something a connector update changes, listed on the user's update decision (§11.5, ADR-0020).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConnectorUpdateChange {
    /// The update requests an authentication scope the current version does not.
    ScopeAdded { scope: String },
    /// A tool's effect class becomes higher.
    EffectRaised {
        tool: ToolName,
        from: EffectClass,
        to: EffectClass,
    },
    /// A tool's effect class becomes lower, so its calls would need less approval.
    EffectLowered {
        tool: ToolName,
        from: EffectClass,
        to: EffectClass,
    },
    /// A tool's output becomes declared trusted, so reading it would no longer taint (§10.5).
    OutputTrusted { tool: ToolName },
    /// The connector authenticates differently.
    AuthMethodChanged {
        from: Option<ConnectorAuthMethod>,
        to: Option<ConnectorAuthMethod>,
    },
    /// The command, arguments, transport or URL changes.
    LaunchChanged,
    /// A tool is newly declared. It stays off until the user enables it.
    ToolAdded { tool: ToolName, effect: EffectClass },
    /// A tool is no longer declared; its effect falls back to the user's classification or
    /// `external.irreversible`.
    ToolRemoved { tool: ToolName },
}

impl ConnectorUpdateChange {
    /// Whether the change widens what the connector may do or weakens a check on it. The rest are listed
    /// for information; every update still needs a decision because it changes the package hash.
    pub fn escalates(&self) -> bool {
        !matches!(self, Self::ToolAdded { .. } | Self::ToolRemoved { .. })
    }

    /// A plain-language clause, e.g. "requests the new scope `mail.send`".
    pub fn describe(&self) -> String {
        let name = |e: &EffectClass| crate::enum_name(e);
        let auth = |a: &Option<ConnectorAuthMethod>| a.as_ref().map_or("none".to_owned(), crate::enum_name);
        match self {
            Self::ScopeAdded { scope } => format!("requests the new scope `{scope}`"),
            Self::EffectRaised { tool, from, to } => {
                format!("raises {tool} from {} to {}", name(from), name(to))
            }
            Self::EffectLowered { tool, from, to } => format!(
                "lowers {tool} from {} to {}, so its calls would need less approval",
                name(from),
                name(to)
            ),
            Self::OutputTrusted { tool } => format!("declares the output of {tool} trusted"),
            Self::AuthMethodChanged { from, to } => {
                format!("changes its authentication from {} to {}", auth(from), auth(to))
            }
            Self::LaunchChanged => "changes how it is launched or reached".into(),
            Self::ToolAdded { tool, effect } => format!("adds the tool {tool} ({})", name(effect)),
            Self::ToolRemoved { tool } => format!("removes the tool {tool}"),
        }
    }
}

/// Everything an update from `old` to `new` changes that the user decides on, in a stable order. A
/// tool's effect is its declared one, else the user's classification in `tool_effects`.
pub fn connector_update_changes(
    old: &ConnectorManifest,
    new: &ConnectorManifest,
    tool_effects: &BTreeMap<ToolName, EffectClass>,
) -> Vec<ConnectorUpdateChange> {
    use ConnectorUpdateChange::*;
    let mut out = vec![];
    let scopes = |m: &ConnectorManifest| -> Vec<String> {
        m.auth
            .as_ref()
            .map(|a| a.scopes.iter().map(|s| s.as_str().to_owned()).collect())
            .unwrap_or_default()
    };
    let old_scopes = scopes(old);
    for scope in scopes(new) {
        if !old_scopes.contains(&scope) {
            out.push(ScopeAdded { scope });
        }
    }
    let mut names: Vec<ToolName> = old.tool_names();
    for n in new.tool_names() {
        if !names.contains(&n) {
            names.push(n);
        }
    }
    names.sort();
    let declared =
        |m: &ConnectorManifest, n: &ToolName| m.tools.iter().find(|t| t.name.qualified(&m.id) == *n).cloned();
    for tool in names {
        let (before, after) = (declared(old, &tool), declared(new, &tool));
        let classified = tool_effects.get(&tool).copied();
        let from = before.as_ref().map(|t| t.effect).or(classified);
        match (&before, &after) {
            (_, Some(a)) => {
                match from {
                    Some(f) if crate::effect_rank(a.effect) > crate::effect_rank(f) => {
                        out.push(EffectRaised {
                            tool: tool.clone(),
                            from: f,
                            to: a.effect,
                        })
                    }
                    Some(f) if crate::effect_rank(a.effect) < crate::effect_rank(f) => {
                        out.push(EffectLowered {
                            tool: tool.clone(),
                            from: f,
                            to: a.effect,
                        })
                    }
                    Some(_) => {}
                    None => out.push(ToolAdded {
                        tool: tool.clone(),
                        effect: a.effect,
                    }),
                }
                let was_trusted = before.as_ref().and_then(|b| b.output_trust) == Some(OutputTrust::Trusted);
                if a.output_trust == Some(OutputTrust::Trusted) && !was_trusted {
                    out.push(OutputTrusted { tool: tool.clone() });
                }
            }
            (Some(_), None) => out.push(ToolRemoved { tool }),
            (None, None) => {}
        }
    }
    let method = |m: &ConnectorManifest| m.auth.as_ref().map(|a| a.method);
    if method(old) != method(new) {
        out.push(AuthMethodChanged {
            from: method(old),
            to: method(new),
        });
    }
    if old.launch != new.launch {
        out.push(LaunchChanged);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ALL: [ConnectorState; 7] = [
        Installed, Validated, Configured, Enabled, Degraded, Disabled, Removed,
    ];

    fn install(state: ConnectorState) -> ConnectorInstall {
        serde_json::from_value(json!({"id":"conn_000001","connector":"files","version":"0.1.0",
            "packageHash":"a".repeat(64),"trustTier":"builtin","state":state,"enabledTools":[],
            "accountRefs":[],"config":{},"toolEffects":{},"installedAt":1}))
        .unwrap()
    }

    #[test]
    fn every_state_pair_follows_the_lifecycle_table() {
        let allowed = [
            (Installed, Validated),
            (Installed, Removed),
            (Validated, Configured),
            (Validated, Removed),
            (Configured, Configured),
            (Configured, Enabled),
            (Configured, Removed),
            (Enabled, Degraded),
            (Enabled, Disabled),
            (Degraded, Enabled),
            (Degraded, Disabled),
            (Disabled, Configured),
            (Disabled, Enabled),
            (Disabled, Removed),
        ];
        for from in ALL {
            for to in ALL {
                let legal = allowed.contains(&(from, to));
                assert_eq!(can_transition_connector(from, to), legal, "{from:?} -> {to:?}");
                let result = transition_connector(&install(from), to);
                match result {
                    Ok(t) => {
                        assert!(legal);
                        assert_eq!(t.install.state, to);
                        assert_eq!(t.install.id, install(from).id);
                    }
                    Err(e) => {
                        assert!(!legal);
                        assert_eq!(e.code(), ErrorCode::FailedPrecondition);
                    }
                }
            }
        }
        assert_eq!(CONNECTOR_TRANSITIONS.len(), ALL.len());
    }

    #[test]
    fn running_connectors_are_disabled_before_removal_or_reconfiguration() {
        for running in [Enabled, Degraded] {
            for to in [Removed, Configured] {
                let e = transition_connector(&install(running), to).unwrap_err();
                assert!(
                    e.message().starts_with("Connector files cannot move from"),
                    "{}",
                    e.message()
                );
            }
        }
    }

    #[test]
    fn removal_revokes_credentials_then_grants_then_deletes_the_package() {
        for from in [Installed, Validated, Configured, Disabled] {
            assert_eq!(
                transition_connector(&install(from), Removed).unwrap().effects,
                [
                    ConnectorTransitionEffect::RevokeCredentials,
                    ConnectorTransitionEffect::RevokeGrants,
                    ConnectorTransitionEffect::DeletePackage
                ]
            );
        }
        assert!(
            transition_connector(&install(Configured), Enabled)
                .unwrap()
                .effects
                .is_empty()
        );
    }

    fn manifest(over: serde_json::Value) -> ConnectorManifest {
        let mut v = json!({
            "manifestVersion": 1, "id": "mail", "name": "Mail", "publisher": "Test", "version": "1.0.0",
            "runtime": ">=0.1.0", "roles": ["capability"],
            "launch": {"transport": "stdio", "command": "mail-server"},
            "auth": {"method": "oauth2", "scopes": ["mail.read"]},
            "tools": [
                {"name": "read", "effect": "read"},
                {"name": "send", "effect": "external.irreversible", "destinationParams": ["to"]},
                {"name": "label", "effect": "internal"}
            ]
        });
        v.as_object_mut()
            .unwrap()
            .extend(over.as_object().unwrap().clone());
        serde_json::from_value(v).unwrap()
    }
    fn tool(s: &str) -> ToolName {
        ToolName::new(s).unwrap()
    }

    #[test]
    fn an_identical_manifest_changes_nothing() {
        assert!(
            connector_update_changes(
                &manifest(json!({})),
                &manifest(json!({"version": "1.1.0"})),
                &BTreeMap::new()
            )
            .is_empty()
        );
    }

    #[test]
    fn new_scopes_and_raised_effects_escalate() {
        let new = manifest(json!({
            "auth": {"method": "oauth2", "scopes": ["mail.read", "mail.send"]},
            "tools": [
                {"name": "read", "effect": "read"},
                {"name": "send", "effect": "external.irreversible", "destinationParams": ["to"]},
                {"name": "label", "effect": "external.reversible"}
            ]
        }));
        let changes = connector_update_changes(&manifest(json!({})), &new, &BTreeMap::new());
        assert_eq!(
            changes,
            [
                ConnectorUpdateChange::ScopeAdded {
                    scope: "mail.send".into()
                },
                ConnectorUpdateChange::EffectRaised {
                    tool: tool("mail.label"),
                    from: EffectClass::Internal,
                    to: EffectClass::ExternalReversible
                },
            ]
        );
        assert!(changes.iter().all(ConnectorUpdateChange::escalates));
        assert_eq!(changes[0].describe(), "requests the new scope `mail.send`");
        assert_eq!(
            changes[1].describe(),
            "raises mail.label from internal to external.reversible"
        );
    }

    #[test]
    fn lowered_effects_and_newly_trusted_output_escalate_too() {
        let new = manifest(json!({
            "tools": [
                {"name": "read", "effect": "read", "outputTrust": "trusted"},
                {"name": "send", "effect": "read"},
                {"name": "label", "effect": "internal"}
            ]
        }));
        let changes = connector_update_changes(&manifest(json!({})), &new, &BTreeMap::new());
        assert_eq!(
            changes,
            [
                ConnectorUpdateChange::OutputTrusted {
                    tool: tool("mail.read")
                },
                ConnectorUpdateChange::EffectLowered {
                    tool: tool("mail.send"),
                    from: EffectClass::ExternalIrreversible,
                    to: EffectClass::Read
                },
            ]
        );
        assert!(changes.iter().all(ConnectorUpdateChange::escalates));
        assert!(changes[1].describe().contains("need less approval"));
    }

    #[test]
    fn tools_added_or_removed_are_listed_and_classifications_count_as_the_old_effect() {
        let new = manifest(json!({
            "tools": [
                {"name": "read", "effect": "read"},
                {"name": "send", "effect": "external.irreversible", "destinationParams": ["to"]},
                {"name": "archive", "effect": "external.reversible"},
                {"name": "move", "effect": "external.reversible"}
            ]
        }));
        // `mail.move` was undeclared, and the user had classified it as `internal`.
        let classified = BTreeMap::from([(tool("mail.move"), EffectClass::Internal)]);
        let changes = connector_update_changes(&manifest(json!({})), &new, &classified);
        assert_eq!(
            changes,
            [
                ConnectorUpdateChange::ToolAdded {
                    tool: tool("mail.archive"),
                    effect: EffectClass::ExternalReversible
                },
                ConnectorUpdateChange::ToolRemoved {
                    tool: tool("mail.label")
                },
                ConnectorUpdateChange::EffectRaised {
                    tool: tool("mail.move"),
                    from: EffectClass::Internal,
                    to: EffectClass::ExternalReversible
                },
            ]
        );
        assert!(!changes[0].escalates() && !changes[1].escalates() && changes[2].escalates());
    }

    #[test]
    fn authentication_and_launch_changes_escalate() {
        let new = manifest(json!({
            "auth": {"method": "api_key"},
            "launch": {"transport": "streamable_http", "url": "https://mail.example.test/mcp"}
        }));
        let changes = connector_update_changes(&manifest(json!({})), &new, &BTreeMap::new());
        assert_eq!(
            changes,
            [
                ConnectorUpdateChange::AuthMethodChanged {
                    from: Some(ConnectorAuthMethod::Oauth2),
                    to: Some(ConnectorAuthMethod::ApiKey)
                },
                ConnectorUpdateChange::LaunchChanged,
            ]
        );
        assert_eq!(
            changes[0].describe(),
            "changes its authentication from oauth2 to api_key"
        );
        let json = serde_json::to_value(&changes[0]).unwrap();
        assert_eq!(
            json,
            json!({"kind": "auth_method_changed", "from": "oauth2", "to": "api_key"})
        );
    }
}
