//! The packaged manifest classifies new-file writes as reversible and overwrites as irreversible (§10.1).
use openchums_protocol::*;

fn manifest() -> ConnectorManifest {
    let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/package/connector.json")).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn overwrite_is_irreversible_and_a_new_file_write_is_reversible() {
    let m = manifest();
    let effect = |name: &str| m.tools.iter().find(|t| t.name.as_str() == name).unwrap();
    assert_eq!(effect("create").effect, EffectClass::ExternalReversible);
    assert_eq!(effect("overwrite").effect, EffectClass::ExternalIrreversible);
    for read in ["list", "read", "stage"] {
        assert_eq!(effect(read).effect, EffectClass::Read);
        // Files may be authored by others: their content is untrusted (§10.5).
        assert_eq!(effect(read).output_trust, None);
    }
    for write in ["create", "overwrite"] {
        assert_eq!(effect(write).output_trust, Some(OutputTrust::Trusted));
        assert_eq!(effect(write).destination_params[0].as_str(), "path");
    }
}

#[test]
fn the_package_launches_this_crates_binary() {
    let m = manifest();
    let launch = m.launch.unwrap();
    assert_eq!(launch.transport, McpTransport::Stdio);
    let built = std::path::Path::new(env!("CARGO_BIN_EXE_openchums-connector-files"));
    assert_eq!(
        launch.command.unwrap().as_str(),
        built.file_stem().unwrap().to_str().unwrap()
    );
    assert_eq!(m.version.as_str(), env!("CARGO_PKG_VERSION"));
}
