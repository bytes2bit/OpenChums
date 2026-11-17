use openchums_protocol::*;
use serde_json::json;
use std::cmp::Ordering;

fn v(s: &str) -> SemVer {
    SemVer::new(s).unwrap()
}

#[test]
fn semantic_versions_follow_semver_2_syntax() {
    for ok in [
        "0.0.0",
        "1.2.3",
        "10.20.30",
        "1.0.0-alpha.1",
        "1.0.0-0.3.7",
        "1.0.0+build.5",
        "1.0.0-rc.1+b",
    ] {
        assert!(SemVer::new(ok).is_ok(), "{ok}");
    }
    for bad in [
        "",
        "1",
        "1.2",
        "1.2.3.4",
        "01.2.3",
        "1.02.3",
        "v1.2.3",
        "1.2.3-",
        "1.2.3-01",
        "1.2.3-a..b",
        "1.2.3+",
        "1.2.3-a_b",
        " 1.2.3",
        "99999999999999999999.0.0",
    ] {
        assert!(SemVer::new(bad).is_err(), "{bad}");
    }
    assert!(SemVer::new(format!("1.0.0-{}", "a".repeat(60))).is_err());
}

#[test]
fn semantic_version_precedence_matches_the_specification_example() {
    let ordered = [
        "1.0.0-alpha",
        "1.0.0-alpha.1",
        "1.0.0-alpha.beta",
        "1.0.0-beta",
        "1.0.0-beta.2",
        "1.0.0-beta.11",
        "1.0.0-rc.1",
        "1.0.0",
        "1.0.1",
        "1.1.0",
        "2.0.0",
    ];
    for pair in ordered.windows(2) {
        assert_eq!(v(pair[0]).precedence(&v(pair[1])), Ordering::Less, "{pair:?}");
        assert_eq!(v(pair[1]).precedence(&v(pair[0])), Ordering::Greater, "{pair:?}");
    }
    assert_eq!(v("1.0.0+a").precedence(&v("1.0.0+b")), Ordering::Equal);
}

#[test]
fn version_ranges_admit_by_precedence() {
    let r = VersionRange::new(">=0.1.0, <0.2.0").unwrap();
    assert!(r.admits(&v("0.1.0")) && r.admits(&v("0.1.9")));
    assert!(!r.admits(&v("0.2.0")) && !r.admits(&v("0.0.9")) && !r.admits(&v("0.2.0-rc.1")));
    assert!(VersionRange::new("=1.0.0").unwrap().admits(&v("1.0.0+build")));
    assert!(!VersionRange::new(">1.0.0").unwrap().admits(&v("1.0.1-alpha")));
    let pre = VersionRange::new(">=1.0.1-alpha, <1.1.0").unwrap();
    assert!(pre.admits(&v("1.0.1-beta")) && pre.admits(&v("1.0.1")) && !pre.admits(&v("1.0.2-alpha")));
    assert!(!VersionRange::new("<= 1.0.0").unwrap().admits(&v("1.0.1")));
    for bad in [
        "",
        "0.1.0",
        ">=0.1",
        ">=0.1.0,",
        "~0.1.0",
        "^1.0.0",
        ">=0.1.0 <0.2.0",
        "=>1.0.0",
    ] {
        assert!(VersionRange::new(bad).is_err(), "{bad}");
    }
}

#[test]
fn connector_tool_names_qualify_into_the_connector_namespace() {
    let name = ConnectorToolName::new("notify.send").unwrap();
    assert_eq!(
        name.qualified(&ConnectorName::new("mail").unwrap()).as_str(),
        "mail.notify.send"
    );
    for bad in ["", "Read", "1read", "read.", ".read", "read..x", "read file"] {
        assert!(ConnectorToolName::new(bad).is_err(), "{bad}");
    }
    assert!(ConfigKey::new("root_folder").is_ok());
    assert!(ConfigKey::new("root-folder").is_err());
}

fn manifest() -> serde_json::Value {
    json!({
        "manifestVersion": 1,
        "id": "files",
        "name": "Files",
        "publisher": "OpenChums",
        "version": "0.1.0",
        "runtime": ">=0.1.0, <0.2.0",
        "roles": ["capability", "event-source", "workflow-bundle"],
        "launch": {"transport": "stdio", "command": "./bin/files", "args": ["--serve"]},
        "tools": [
            {"name": "read", "effect": "read"},
            {"name": "write", "effect": "external.reversible", "outputTrust": "trusted",
             "destinationParams": ["path"], "idempotencyKey": true, "reconcile": true}
        ],
        "events": [{"type": "file.changed", "dedupeKey": "payload.path"}, {"type": "file.removed"}],
        "auth": {"method": "none"},
        "config": [{"key": "folders", "label": "Folders", "type": "string_list", "required": true}],
        "skills": [{"name": "tidy-folder", "path": "skills/tidy-folder"}],
        "templates": ["templates/report.md"],
        "setup": "Choose the folders the Chum may read.",
        "failureBehavior": "Reads fail when a folder is missing.",
        "limitations": ["No network drives."]
    })
}

#[test]
fn manifests_round_trip_with_their_documented_spellings() {
    let m: ConnectorManifest = serde_json::from_value(manifest()).unwrap();
    assert_eq!(
        m.roles,
        [
            ConnectorRole::Capability,
            ConnectorRole::EventSource,
            ConnectorRole::WorkflowBundle
        ]
    );
    assert_eq!(m.launch.as_ref().unwrap().transport, McpTransport::Stdio);
    assert_eq!(m.tools[0].output_trust, None);
    assert!(!m.tools[0].idempotency_key && m.tools[1].reconcile);
    assert_eq!(m.events[1].dedupe_key.as_str(), "externalId");
    assert_eq!(
        m.tool_names().iter().map(ToolName::as_str).collect::<Vec<_>>(),
        ["files.read", "files.write"]
    );
    let mut back = serde_json::to_value(&m).unwrap();
    back["events"][1].as_object_mut().unwrap().remove("dedupeKey");
    for t in back["tools"].as_array_mut().unwrap() {
        let t = t.as_object_mut().unwrap();
        t.retain(|k, v| !(matches!(k.as_str(), "idempotencyKey" | "reconcile") && v == &json!(false)));
    }
    back["config"][0].as_object_mut().unwrap().remove("required");
    let mut original = manifest();
    original["config"][0].as_object_mut().unwrap().remove("required");
    assert_eq!(back, original);
}

#[test]
fn manifests_are_strict() {
    for (pointer, value) in [
        ("/extra", json!(true)),
        ("/tools/0/efect", json!("read")),
        ("/launch/env", json!({"TOKEN": "x"})),
        ("/description", json!(null)),
        ("/config/0/default", json!(null)),
        ("/roles/0", json!("client")),
        ("/launch/transport", json!("sse")),
        ("/auth/method", json!("password")),
    ] {
        let mut m = manifest();
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        let target = m.pointer_mut(parent).unwrap();
        match target {
            serde_json::Value::Array(a) => a[key.parse::<usize>().unwrap()] = value,
            serde_json::Value::Object(o) => {
                o.insert(key.into(), value);
            }
            _ => unreachable!(),
        }
        assert!(
            serde_json::from_value::<ConnectorManifest>(m).is_err(),
            "{pointer}"
        );
    }
}
