#![forbid(unsafe_code)]

//! Generate the builtin Files connector's package metadata.
use openchums_connector_sdk::{
    ConfigFieldType, ConfigKey, ConnectorManifest, ConnectorName, ConnectorRole, ConnectorToolName,
    EffectClass, ManifestConfigField, ManifestLaunch, ManifestTool, McpTransport, OutputTrust, SemVer, Text,
    ValidationErrors, VersionRange, define_connector, generate_manifest,
};

fn tool(name: &str, effect: EffectClass, output_trust: Option<OutputTrust>) -> ManifestTool {
    ManifestTool {
        name: ConnectorToolName::new(name).unwrap(),
        effect,
        output_trust,
        destination_params: vec![Text::new("path").unwrap()],
        idempotency_key: false,
        reconcile: false,
    }
}

fn definition() -> ConnectorManifest {
    let mut manifest = define_connector(
        ConnectorName::new("files").unwrap(),
        Text::new("Files").unwrap(),
        Text::new("OpenChums").unwrap(),
        SemVer::new(env!("CARGO_PKG_VERSION")).unwrap(),
        VersionRange::new(">=0.1.0, <0.2.0").unwrap(),
        vec![ConnectorRole::Capability],
    );
    manifest.description = Some(
        Text::new("Read and stage files from folders you grant, and write new or replacement files there.")
            .unwrap(),
    );
    manifest.launch = Some(ManifestLaunch {
        transport: McpTransport::Stdio,
        command: Some(Text::new(env!("CARGO_PKG_NAME")).unwrap()),
        args: vec![],
        url: None,
    });
    manifest.tools = vec![
        tool("list", EffectClass::Read, None),
        tool("read", EffectClass::Read, None),
        tool("stage", EffectClass::Read, None),
        tool(
            "create",
            EffectClass::ExternalReversible,
            Some(OutputTrust::Trusted),
        ),
        tool(
            "overwrite",
            EffectClass::ExternalIrreversible,
            Some(OutputTrust::Trusted),
        ),
    ];
    manifest.config = vec![ManifestConfigField {
        key: ConfigKey::new("folders").unwrap(),
        label: Text::new("Folders").unwrap(),
        r#type: ConfigFieldType::StringList,
        required: true,
        description: Some(
            Text::new("Absolute paths of the folders this connector may read and write.").unwrap(),
        ),
        default: None,
    }];
    manifest.setup = Some(
        Text::new(
            "List the folders you want your Chums to work with. Reading and staging are allowed inside them; creating a file asks first unless you grant it, and replacing a file always asks unless you grant that exact path.",
        )
        .unwrap(),
    );
    manifest.failure_behavior = Some(
        Text::new(
            "A refused or failed call reports why and changes nothing. A new file appears complete or not at all, and a replacement is atomic.",
        )
        .unwrap(),
    );
    manifest.limitations = [
        "Reads return UTF-8 text of at most 1 MiB; larger or binary files are staged.",
        "Staged files and written content are at most 16 MiB.",
        "Paths must be absolute and stay inside the granted folders after symlinks are resolved.",
    ]
    .map(|text| Text::new(text).unwrap())
    .to_vec();
    manifest
}

fn main() -> Result<(), ValidationErrors> {
    print!("{}", generate_manifest(&definition())?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use openchums_connector_sdk::validate_manifest;

    #[test]
    fn generated_manifest_matches_the_shipped_package_metadata() {
        let generated = generate_manifest(&definition()).unwrap();
        let shipped = include_bytes!("../package/connector.json");
        assert_eq!(
            validate_manifest(generated.as_bytes()).unwrap(),
            validate_manifest(shipped).unwrap(),
        );
    }
}
