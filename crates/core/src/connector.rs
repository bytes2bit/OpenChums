//! Connector install lifecycle (SPEC §11.6, ADR-0017):
//! `installed → validated → configured → enabled ⇄ degraded → disabled → removed`.
//!
//! A running connector (enabled or degraded) is disabled before it is removed or reconfigured.
//! Configuration may be replaced while configured or disabled. `removed` is terminal; installing the
//! same connector again starts a new install record.
use ConnectorState::*;
use openchums_protocol::{ConnectorInstall, ConnectorState, ErrorCode, ErrorEnvelope};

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
}
