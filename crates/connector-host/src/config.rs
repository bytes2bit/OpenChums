//! Connector configuration (ADR-0017). Values are checked against the manifest's fields. Error messages
//! name keys and expected types, never values. Secret values never leave the secret store's entry.
use crate::errors::{ValidationError, ValidationErrors};
use openchums_protocol::manifest_validation::{config_type_mismatch, escape_pointer_token};
use openchums_protocol::*;
use std::collections::BTreeSet;

/// A configuration change. Values merge into the stored configuration; `null` clears a stored value and
/// an omitted secret keeps its stored value. Debug output lists keys only.
#[derive(Clone, Default)]
pub struct ConnectorConfiguration {
    pub values: JsonObject,
    /// The tools to enable, by runtime name; `None` keeps the current set.
    pub enabled_tools: Option<Vec<ToolName>>,
}

impl std::fmt::Debug for ConnectorConfiguration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectorConfiguration")
            .field("keys", &self.values.keys().collect::<Vec<_>>())
            .field("enabled_tools", &self.enabled_tools)
            .finish()
    }
}

/// The configuration to store once a change is accepted.
pub(crate) struct ConfigPlan {
    pub config: JsonObject,
    pub secrets: JsonObject,
    pub enabled_tools: Vec<ToolName>,
}

pub(crate) fn plan_configuration(
    m: &ConnectorManifest,
    install: &ConnectorInstall,
    stored_secrets: &JsonObject,
    change: &ConnectorConfiguration,
) -> Result<ConfigPlan, ValidationErrors> {
    let mut errors = vec![];
    // A key whose new value is refused is not also reported as missing.
    let mut refused = BTreeSet::new();
    let mut config = install.config.clone();
    let mut secrets = stored_secrets.clone();
    for (key, value) in &change.values {
        let pointer = format!("/values/{}", escape_pointer_token(key));
        let Some(field) = m.config.iter().find(|f| f.key.as_str() == key) else {
            // Echo the key only when it is a well-formed key, never arbitrary input.
            let message = if ConfigKey::new(key.as_str()).is_ok() {
                format!("`{key}` is not a configuration field of this connector")
            } else {
                "not a configuration field of this connector".into()
            };
            errors.push(ValidationError::new(pointer, message));
            continue;
        };
        let target = if field.r#type == ConfigFieldType::Secret {
            &mut secrets
        } else {
            &mut config
        };
        if value.is_null() {
            target.remove(key);
        } else if let Some(expected) = config_type_mismatch(field.r#type, value) {
            errors.push(ValidationError::new(pointer, expected));
            refused.insert(key.as_str());
        } else {
            target.insert(key.clone(), value.clone());
        }
    }
    // Stored values for fields a manifest no longer declares are dropped.
    let declared: BTreeSet<_> = m.config.iter().map(|f| f.key.as_str()).collect();
    config.retain(|k, _| declared.contains(k.as_str()));
    secrets.retain(|k, _| declared.contains(k.as_str()));
    for field in &m.config {
        let key = field.key.as_str();
        let has = if field.r#type == ConfigFieldType::Secret {
            secrets.contains_key(key)
        } else {
            if !config.contains_key(key)
                && let Some(default) = &field.default
            {
                config.insert(key.to_owned(), default.clone());
            }
            config.contains_key(key)
        };
        if field.required && !has && !refused.contains(key) {
            errors.push(ValidationError::new(
                format!("/values/{}", escape_pointer_token(key)),
                format!("`{key}` is required"),
            ));
        }
    }
    let declared_tools = m.tool_names();
    let enabled_tools = match &change.enabled_tools {
        None => install.enabled_tools.clone(),
        Some(tools) => {
            let mut seen = BTreeSet::new();
            // A manifest that declares no tools (such as one written for a server without a manifest)
            // lets the user enable any tool in its namespace; only served tools are exposed (ADR-0018).
            let namespace = format!("{}.", m.id);
            for (i, t) in tools.iter().enumerate() {
                let known = if m.tools.is_empty() {
                    t.as_str().starts_with(&namespace)
                } else {
                    declared_tools.contains(t)
                };
                if !known {
                    errors.push(ValidationError::new(
                        format!("/enabledTools/{i}"),
                        format!("`{t}` is not a tool of this connector"),
                    ));
                } else if !seen.insert(t.clone()) {
                    errors.push(ValidationError::new(
                        format!("/enabledTools/{i}"),
                        format!("duplicate tool `{t}`"),
                    ));
                }
            }
            tools.clone()
        }
    };
    if errors.is_empty() {
        Ok(ConfigPlan {
            config,
            secrets,
            enabled_tools,
        })
    } else {
        Err(ValidationErrors(errors))
    }
}
