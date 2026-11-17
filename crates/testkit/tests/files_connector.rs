//! The packaged Files connector manifest is valid, and the gateway classifies its writes from it: a new-file
//! write is `external.reversible` and grantable, an overwrite is `external.irreversible` and needs an
//! exact-path grant or approval (SPEC §10.1, §10.3, ADR-0021).
mod common;
use common::*;
use openchums_connector_host::{scan_package, validate_manifest};
use std::path::Path;

fn package() -> ConnectorManifest {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../connectors/files/package");
    let scanned = scan_package(&dir).unwrap();
    validate_manifest(&scanned.manifest, &scanned.index, &SemVer::new("0.1.0").unwrap()).unwrap()
}

fn descriptor(m: &ConnectorManifest, name: &str) -> ToolDescriptor {
    let t = m.tools.iter().find(|t| t.name.as_str() == name).unwrap();
    ToolDescriptor {
        name: t.name.qualified(&m.id),
        description: name.into(),
        input_schema: json!({"type": "object"}),
        effect: Some(t.effect),
        destination_params: Some(
            t.destination_params
                .iter()
                .map(|p| p.as_str().to_owned())
                .collect(),
        ),
        account: None,
        output_trust: t.output_trust,
    }
}

#[tokio::test]
async fn overwrite_is_classified_irreversible_and_a_new_file_write_reversible() {
    let m = package();
    let f = Fixture::new();
    let (create, overwrite) = (descriptor(&m, "create"), descriptor(&m, "overwrite"));
    // A broad grant for new files in the reports folder (reversible ceiling, no exact destination).
    f.grant(json!({"tool": "files.create", "constraints": {}, "effectCeiling": "external.reversible"}));
    let args = json!({"path": "/home/u/reports/daily.csv", "content": "x"});
    let created = f.pipeline.handle(f.call(create, args.clone())).await.unwrap();
    assert!(!created.is_error, "{}", text_of(&created));
    let a = f.actions().remove(0);
    assert_eq!(a.effect_class, EffectClass::ExternalReversible);
    assert_eq!(a.state, ActionState::Succeeded);
    // The same kind of broad grant cannot cover an overwrite: it waits for approval.
    f.grant(json!({"tool": "files.overwrite", "constraints": {}, "effectCeiling": "external.reversible"}));
    let held = f
        .pipeline
        .handle(f.call(overwrite.clone(), args.clone()))
        .await
        .unwrap();
    assert_eq!(status(&held), Some("awaiting_approval"));
    let pending = f
        .actions()
        .into_iter()
        .find(|a| a.tool.as_str() == "files.overwrite")
        .unwrap();
    assert_eq!(pending.effect_class, EffectClass::ExternalIrreversible);
    // Only a grant naming the exact path lets an overwrite run without asking.
    f.grant(
        json!({"tool": "files.overwrite", "constraints": {"destinations": ["/home/u/reports/daily.csv"]},
        "effectCeiling": "external.irreversible"}),
    );
    let granted = f.pipeline.handle(f.call(overwrite.clone(), args)).await.unwrap();
    assert!(!granted.is_error, "{}", text_of(&granted));
    let elsewhere = f
        .pipeline
        .handle(f.call(
            overwrite,
            json!({"path": "/home/u/reports/other.csv", "content": "x"}),
        ))
        .await
        .unwrap();
    assert_eq!(status(&elsewhere), Some("awaiting_approval"));
    let executed: Vec<_> = f.calls().into_iter().map(|c| c.tool).collect();
    assert_eq!(executed, ["create", "overwrite"]);
}

#[test]
fn reads_and_staging_are_read_effects_with_untrusted_output() {
    let m = package();
    for name in ["list", "read", "stage"] {
        let d = descriptor(&m, name);
        assert_eq!(d.effect, Some(EffectClass::Read));
        assert!(output_taints_session(&d), "{name}");
    }
}
