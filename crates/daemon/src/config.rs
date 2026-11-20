//! `config.toml` (SPEC §4.5): strict, with defaults for every key. Secrets never go here.
use openchums_protocol::{ChumId, ConnectorName, SelectableModelId};
use serde::Deserialize;
use std::{net::SocketAddr, path::Path, path::PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Error,
    Warn,
    #[default]
    Info,
    Debug,
}

impl LogLevel {
    pub fn name(self) -> &'static str {
        match self {
            LogLevel::Error => "error",
            LogLevel::Warn => "warn",
            LogLevel::Info => "info",
            LogLevel::Debug => "debug",
        }
    }
}

/// Where connector and engine credentials are kept (§4.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SecretStoreKind {
    /// The OS keychain when one answers, otherwise the encrypted file.
    #[default]
    Auto,
    Keychain,
    /// An encrypted file whose passphrase is supplied at start (`OPENCHUMS_SECRETS_PASSPHRASE`).
    File,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RuntimeSection {
    /// The Client API address (S-070). Loopback by default (D-07); a private-network address only when set here.
    pub listen: String,
    /// Extra `Host` names the Client API accepts: the user's own TLS proxy or private network name (ADR-0027).
    pub allowed_hosts: Vec<String>,
    pub log_level: LogLevel,
    /// Chums that prepare a briefing when first contacted each local day (ADR-0056).
    pub briefing_chums: Vec<ChumId>,
}

impl Default for RuntimeSection {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:4317".into(),
            allowed_hosts: vec![],
            log_level: LogLevel::Info,
            briefing_chums: vec![],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ModelsSection {
    pub base: String,
    pub specialist_code: String,
    pub specialist_analysis: String,
}

impl ModelsSection {
    /// The configured roles as the bridge learns them: each transport ID with its family (D-34).
    pub fn configured(&self) -> Vec<openchums_protocol::ConfiguredModel> {
        use openchums_protocol::{ConfiguredModel, ModelFamily, NonEmpty};
        [
            (ModelFamily::Luna, &self.base),
            (ModelFamily::Terra, &self.specialist_code),
            (ModelFamily::Sol, &self.specialist_analysis),
        ]
        .into_iter()
        .filter_map(|(family, id)| {
            Some(ConfiguredModel {
                family,
                model_id: NonEmpty::new(id.clone()).ok()?,
            })
        })
        .collect()
    }
}

impl Default for ModelsSection {
    fn default() -> Self {
        Self {
            base: "gpt-6-luna".into(),
            specialist_code: "gpt-6.1-terra".into(),
            specialist_analysis: "gpt-6.2-sol".into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SecretsSection {
    pub store: SecretStoreKind,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ConnectorsSection {
    /// How often polled event sources are polled; at least 60 (§15.2, ADR-0019).
    pub poll_interval_seconds: u64,
    /// Where shipped connector packages are; each subdirectory holding `connector.json` (or
    /// `package/connector.json`) is installed as `builtin` (ADR-0020).
    pub builtin_dir: Option<PathBuf>,
    /// Enabled notification-role connector for newly committed alerts.
    pub notification: Option<ConnectorName>,
}

impl Default for ConnectorsSection {
    fn default() -> Self {
        Self {
            poll_interval_seconds: 300,
            builtin_dir: None,
            notification: None,
        }
    }
}

/// The model engine (§4.3, ADR-0039).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct EngineSection {
    /// The `openchums-bridge` executable. Without it the daemon has no engine and tasks wait with
    /// `model_unavailable`.
    pub bridge: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub runtime: RuntimeSection,
    pub models: ModelsSection,
    pub secrets: SecretsSection,
    pub connectors: ConnectorsSection,
    pub engine: EngineSection,
}

/// A configuration problem, in plain language. Configuration holds no secrets, but messages are still
/// redacted before they are logged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl Config {
    /// The Client API listen address (checked when the configuration was read).
    pub fn listen_addr(&self) -> SocketAddr {
        self.runtime.listen.parse().expect("checked at load")
    }
    /// Parse and check a configuration document.
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let config: Config = toml::from_str(text).map_err(|e| {
            ConfigError(format!(
                "config.toml is invalid: {}",
                e.message().trim_end_matches('\n')
            ))
        })?;
        config.check()?;
        Ok(config)
    }

    /// Read and check `config.toml`.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path)
            .map_err(|_| ConfigError(format!("{} cannot be read.", path.display())))?;
        Self::parse(&text)
    }

    fn check(&self) -> Result<(), ConfigError> {
        self.runtime.listen.parse::<SocketAddr>().map_err(|_| {
            ConfigError("config.toml: [runtime] listen must be an address such as 127.0.0.1:4317.".into())
        })?;
        for host in &self.runtime.allowed_hosts {
            let valid = !host.is_empty()
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'[' | b']' | b':'));
            if !valid {
                return Err(ConfigError(
                    "config.toml: [runtime] allowed_hosts must list host names such as chums.example.org."
                        .into(),
                ));
            }
        }
        for (key, value) in [
            ("base", &self.models.base),
            ("specialist_code", &self.models.specialist_code),
            ("specialist_analysis", &self.models.specialist_analysis),
        ] {
            // Astra is never selectable (D-34, INV-18).
            SelectableModelId::new(value.as_str()).map_err(|_| {
                ConfigError(format!(
                    "config.toml: [models] {key} must name a selectable model; Astra is never used."
                ))
            })?;
        }
        if self.engine.bridge.as_ref().is_some_and(|p| !p.is_absolute()) {
            return Err(ConfigError(
                "config.toml: [engine] bridge must be the absolute path of openchums-bridge.".into(),
            ));
        }
        if self.connectors.poll_interval_seconds < 60 {
            return Err(ConfigError(
                "config.toml: [connectors] poll_interval_seconds must be at least 60.".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_file_written_by_the_store_parses_to_the_defaults() {
        let c = Config::parse(openchums_store::DEFAULT_CONFIG_TOML).unwrap();
        assert_eq!(c, Config::default());
        assert_eq!(c.connectors.poll_interval_seconds, 300);
        assert_eq!(c.secrets.store, SecretStoreKind::Auto);
        assert_eq!(c.models.specialist_analysis, "gpt-6.2-sol", "ADR-0026");
    }

    #[test]
    fn every_key_is_read() {
        let root = if cfg!(windows) { "C:/opt" } else { "/opt" };
        let c = Config::parse(&format!(
            r#"
[runtime]
listen = "127.0.0.1:5000"
allowed_hosts = ["chums.example.org"]
log_level = "debug"
[models]
base = "gpt-6-luna-mini"
[secrets]
store = "file"
[connectors]
poll_interval_seconds = 60
builtin_dir = "{root}/openchums/connectors"
[engine]
bridge = "{root}/openchums/bin/openchums-bridge"
"#
        ))
        .unwrap();
        assert_eq!(c.runtime.log_level, LogLevel::Debug);
        assert_eq!(c.runtime.allowed_hosts, ["chums.example.org"]);
        assert_eq!(c.listen_addr().port(), 5000);
        assert_eq!(c.models.base, "gpt-6-luna-mini");
        assert_eq!(c.models.specialist_code, "gpt-6.1-terra");
        assert_eq!(c.secrets.store, SecretStoreKind::File);
        assert_eq!(
            c.connectors.builtin_dir,
            Some(PathBuf::from(root).join("openchums/connectors"))
        );
        assert_eq!(
            c.engine.bridge,
            Some(PathBuf::from(root).join("openchums/bin/openchums-bridge"))
        );
        assert!(Config::parse("[engine]\nbridge = \"openchums-bridge\"\n").is_err());
    }

    #[test]
    fn unknown_keys_and_bad_values_are_refused_with_the_key_named() {
        let cases = [
            ("[runtime]\nlisten = \"nowhere\"\n", "listen"),
            ("[runtime]\nlog_level = \"loud\"\n", "loud"),
            ("[runtime]\ncolour = \"blue\"\n", "colour"),
            ("[runtime]\nallowed_hosts = [\"evil host/x\"]\n", "allowed_hosts"),
            ("[models]\nbase = \"gpt-6.1-astra\"\n", "Astra"),
            (
                "[connectors]\npoll_interval_seconds = 10\n",
                "poll_interval_seconds",
            ),
            ("[unknown]\n", "unknown"),
            ("not toml", "invalid"),
        ];
        for (text, named) in cases {
            let e = Config::parse(text).unwrap_err();
            assert!(e.0.contains(named), "{text}: {}", e.0);
        }
    }
}
