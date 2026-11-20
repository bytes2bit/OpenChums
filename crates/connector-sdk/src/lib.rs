#![forbid(unsafe_code)]

//! Optional authoring helpers for the OpenChums manifest alongside a standard MCP server.
//! Use the official MCP SDK for the server itself.

pub use openchums_protocol::manifest_validation::{
    ValidationError, ValidationErrors, validate_manifest, validate_manifest_for_package,
};
pub use openchums_protocol::{
    ConfigFieldType, ConfigKey, ConnectorAuthMethod, ConnectorManifest, ConnectorName, ConnectorRole,
    ConnectorToolName, EffectClass, EventTypeName, MANIFEST_FILE_NAME, ManifestAuth, ManifestConfigField,
    ManifestEvent, ManifestLaunch, ManifestSkill, ManifestTool, McpTransport, NonEmpty, OutputTrust, SemVer,
    SkillName, Text, VersionRange,
};
use openchums_protocol::{MANIFEST_FORMAT_VERSION, PositiveInt};

/// Start a manifest with the current format and the required identity, compatibility range and roles.
/// Fill in launch, tools and other package metadata before calling [`generate_manifest`].
pub fn define_connector(
    id: ConnectorName,
    name: Text<1, 80>,
    publisher: Text<1, 120>,
    version: SemVer,
    runtime: VersionRange,
    roles: Vec<ConnectorRole>,
) -> ConnectorManifest {
    ConnectorManifest {
        manifest_version: PositiveInt::new(MANIFEST_FORMAT_VERSION).expect("manifest version is positive"),
        id,
        name,
        publisher,
        version,
        runtime,
        description: None,
        roles,
        launch: None,
        tools: vec![],
        events: vec![],
        poll_tool: None,
        auth: None,
        config: vec![],
        skills: vec![],
        templates: vec![],
        setup: None,
        failure_behavior: None,
        limitations: vec![],
    }
}

/// Generate validated `connector.json` text, with indentation and a final newline.
/// Use [`validate_manifest_for_package`] to check referenced files and a target runtime as well.
pub fn generate_manifest(manifest: &ConnectorManifest) -> Result<String, ValidationErrors> {
    let mut json = serde_json::to_string_pretty(manifest).map_err(|error| {
        ValidationErrors(vec![ValidationError::new(
            "",
            format!("could not serialize the manifest: {error}"),
        )])
    })?;
    validate_manifest(json.as_bytes())?;
    json.push('\n');
    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definition() -> ConnectorManifest {
        define_connector(
            ConnectorName::new("example").unwrap(),
            Text::new("Example").unwrap(),
            Text::new("Publisher").unwrap(),
            SemVer::new("1.0.0").unwrap(),
            VersionRange::new(">=0.1.0, <0.2.0").unwrap(),
            vec![ConnectorRole::WorkflowBundle],
        )
    }

    #[test]
    fn generates_a_manifest_the_validator_can_read() {
        let manifest = definition();
        let json = generate_manifest(&manifest).unwrap();
        assert!(json.ends_with('\n'));
        assert_eq!(validate_manifest(json.as_bytes()).unwrap(), manifest);
    }

    #[test]
    fn generation_and_validation_report_the_same_field_errors() {
        let mut manifest = definition();
        manifest.id = ConnectorName::new("chum").unwrap();
        manifest.roles = vec![ConnectorRole::EventSource];
        let errors = generate_manifest(&manifest).unwrap_err();
        assert_eq!(
            errors.0.iter().map(|e| e.pointer.as_str()).collect::<Vec<_>>(),
            ["/id", "/launch", "/events"]
        );
        assert_eq!(
            validate_manifest(&serde_json::to_vec(&manifest).unwrap()).unwrap_err(),
            errors
        );
    }
}
