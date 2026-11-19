use openchums_connector_host::*;
use openchums_protocol::*;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

fn runtime() -> SemVer {
    SemVer::new("0.1.0").unwrap()
}

fn manifest() -> Value {
    json!({
        "manifestVersion": 1,
        "id": "files",
        "name": "Files",
        "publisher": "OpenChums",
        "version": "0.1.0",
        "runtime": ">=0.1.0, <0.2.0",
        "roles": ["capability", "event-source", "workflow-bundle"],
        "launch": {"transport": "stdio", "command": "./bin/server.exe", "args": ["--stdio"]},
        "tools": [
            {"name": "read", "effect": "read"},
            {"name": "poll", "effect": "read"},
            {"name": "write", "effect": "external.reversible", "outputTrust": "trusted",
             "destinationParams": ["path"], "idempotencyKey": true, "reconcile": true}
        ],
        "events": [{"type": "file.changed", "dedupeKey": "payload.path"}],
        "pollTool": "poll",
        "auth": {"method": "api_key", "scopes": ["files.read"]},
        "config": [
            {"key": "folders", "label": "Folders", "type": "string_list", "required": true},
            {"key": "api_token", "label": "API token", "type": "secret", "required": true},
            {"key": "max_files", "label": "Most files per read", "type": "integer", "default": 100}
        ],
        "skills": [{"name": "tidy-folder", "path": "skills/tidy-folder"}],
        "templates": ["templates/report.md"]
    })
}

fn file(executable: bool) -> PackageEntry {
    PackageEntry::File {
        sha256: "0".repeat(64),
        size: 1,
        executable,
    }
}

fn package() -> PackageIndex {
    PackageIndex::new(BTreeMap::from([
        ("bin".into(), PackageEntry::Directory),
        ("bin/server.exe".into(), file(true)),
        ("connector.json".into(), file(false)),
        ("skills".into(), PackageEntry::Directory),
        ("skills/tidy-folder".into(), PackageEntry::Directory),
        ("skills/tidy-folder/SKILL.md".into(), file(false)),
        ("templates".into(), PackageEntry::Directory),
        ("templates/report.md".into(), file(false)),
    ]))
}

fn check(m: &Value) -> Result<ConnectorManifest, ValidationErrors> {
    validate_manifest(&serde_json::to_vec(m).unwrap(), &package(), &runtime())
}

fn errors(m: &Value) -> Vec<(String, String)> {
    check(m)
        .unwrap_err()
        .0
        .into_iter()
        .map(|e| (e.pointer, e.message))
        .collect()
}

fn set(m: &mut Value, pointer: &str, value: Value) {
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    match m.pointer_mut(parent).unwrap() {
        Value::Object(o) => {
            o.insert(key.into(), value);
        }
        Value::Array(a) => a[key.parse::<usize>().unwrap()] = value,
        _ => panic!("{pointer}"),
    }
}

#[test]
fn a_complete_manifest_is_accepted() {
    let m = check(&manifest()).unwrap();
    assert_eq!(m.id.as_str(), "files");
    assert_eq!(m.poll_tool.as_ref().unwrap().as_str(), "poll");
    let mut bundle = json!({"manifestVersion": 1, "id": "playbooks", "name": "Playbooks",
        "publisher": "Someone", "version": "2.0.0-rc.1", "runtime": ">=0.1.0", "roles": ["workflow-bundle"]});
    check(&bundle).unwrap();
    set(&mut bundle, "/roles", json!(["notification"]));
    set(
        &mut bundle,
        "/launch",
        json!({"transport": "streamable_http", "url": "https://notify.example.test/mcp"}),
    );
    set(
        &mut bundle,
        "/tools",
        json!([{"name": "notify.send", "effect": "external.irreversible"}]),
    );
    check(&bundle).unwrap();
}

#[test]
fn syntax_errors_report_their_line_and_column() {
    let e = validate_manifest(b"{\n  \"id\": \"files\",\n}", &package(), &runtime()).unwrap_err();
    assert_eq!(e.0.len(), 1);
    assert_eq!(e.0[0].pointer, "");
    assert!(
        e.0[0]
            .message
            .starts_with("not valid JSON: trailing comma at line 3 column 1"),
        "{e}"
    );
    let e = validate_manifest(b"[1]", &package(), &runtime()).unwrap_err();
    assert_eq!(e.to_string(), "expected a JSON object");
}

#[test]
fn malformed_unicode_is_rejected_without_repair() {
    // D-37: a lone surrogate escape and invalid UTF-8 bytes are both refused.
    for lone in [
        &br#"{"manifestVersion":1,"id":"files","name":"\ud800"}"#[..],
        br#"{"manifestVersion":1,"id":"files","name":"a\udc00b"}"#,
    ] {
        let e = validate_manifest(lone, &package(), &runtime()).unwrap_err();
        assert_eq!(e.0.len(), 1);
        assert!(e.0[0].message.starts_with("not valid JSON: "), "{e}");
        assert!(e.0[0].message.contains("line 1 column"), "{e}");
    }
    let mut bytes = serde_json::to_vec(&manifest()).unwrap();
    let at = bytes.windows(5).position(|w| w == b"Files").unwrap();
    bytes[at] = 0xff;
    let e = validate_manifest(&bytes, &package(), &runtime()).unwrap_err();
    assert!(e.0[0].message.starts_with("not valid JSON"), "{e}");
}

#[test]
fn an_unsupported_manifest_version_is_the_only_error() {
    let mut m = manifest();
    set(&mut m, "/manifestVersion", json!(2));
    set(&mut m, "/futureField", json!(true));
    assert_eq!(
        errors(&m),
        [(
            "/manifestVersion".into(),
            "this runtime reads manifest version 1, not 2".into()
        )]
    );
}

#[test]
fn shape_errors_point_at_the_offending_value() {
    let cases: Vec<(&str, Value, &str, &str)> = vec![
        (
            "/tools/2/effect",
            json!("external.maybe"),
            "/tools/2/effect",
            "unknown variant `external.maybe`",
        ),
        (
            "/tools/0/efect",
            json!("read"),
            "/tools/0/efect",
            "unknown field `efect`",
        ),
        (
            "/launch/env",
            json!({"TOKEN": "x"}),
            "/launch/env",
            "unknown field `env`",
        ),
        (
            "/roles",
            json!("capability"),
            "/roles",
            "invalid type: string \"capability\", expected a sequence",
        ),
        (
            "/roles/1",
            json!("client"),
            "/roles/1",
            "unknown variant `client`",
        ),
        (
            "/id",
            json!("Files"),
            "/id",
            "value does not match its required pattern",
        ),
        (
            "/version",
            json!("1.0"),
            "/version",
            "expected a semantic version such as 1.2.0",
        ),
        (
            "/runtime",
            json!("^0.1"),
            "/runtime",
            "expected comma-separated comparators",
        ),
        (
            "/tools/0/name",
            json!("Read"),
            "/tools/0/name",
            "expected a tool name of lowercase letters",
        ),
        (
            "/config/0/key",
            json!("Folders"),
            "/config/0/key",
            "expected 1-64 lowercase letters",
        ),
        ("/description", json!(null), "/description", "invalid type: null"),
        (
            "/config/2/default",
            json!(null),
            "/config/2/default",
            "invalid type: null, expected a value",
        ),
        (
            "/name",
            json!(""),
            "/name",
            "string length is outside its allowed UTF-16 bounds",
        ),
        (
            "/manifestVersion",
            json!("1"),
            "/manifestVersion",
            "invalid type: string \"1\"",
        ),
    ];
    for (at, value, pointer, message) in cases {
        let mut m = manifest();
        set(&mut m, at, value);
        let e = errors(&m);
        assert_eq!(e.len(), 1, "{at}: {e:?}");
        assert_eq!(e[0].0, pointer, "{at}: {e:?}");
        assert!(e[0].1.starts_with(message), "{at}: {e:?}");
    }
    let mut m = manifest();
    m.as_object_mut().unwrap().remove("publisher");
    assert_eq!(errors(&m), [("".into(), "missing field `publisher`".into())]);
    let mut m = manifest();
    m["tools"][1].as_object_mut().unwrap().remove("effect");
    assert_eq!(errors(&m), [("/tools/1".into(), "missing field `effect`".into())]);
}

#[test]
fn every_rule_violation_is_reported_with_its_location() {
    let m = json!({
        "manifestVersion": 1,
        "id": "chum",
        "name": "Bad",
        "publisher": "Someone",
        "version": "0.1.0",
        "runtime": ">=0.2.0",
        "roles": ["capability", "notification", "capability"],
        "launch": {"transport": "stdio", "command": "bin/server.exe", "url": "https://x.example.test"},
        "tools": [
            {"name": "read", "effect": "read"},
            {"name": "read", "effect": "read", "reconcile": true},
            {"name": "write", "effect": "external.reversible", "destinationParams": ["path", "path"]}
        ],
        "events": [{"type": "file.changed", "dedupeKey": "payload."}, {"type": "file.changed"}],
        "pollTool": "write",
        "auth": {"method": "none", "scopes": ["a", "a"]},
        "config": [
            {"key": "folders", "label": "Folders", "type": "string_list", "default": "x"},
            {"key": "folders", "label": "Folders again", "type": "string"},
            {"key": "token", "label": "Token", "type": "secret", "default": "y"}
        ],
        "skills": [{"name": "tidy-folder", "path": "../escape"}, {"name": "tidy-folder", "path": "skills/missing"}],
        "templates": ["templates/report.md", "templates/report.md", "/abs"]
    });
    let expected = [
        ("/id", "`chum` is reserved for the runtime's own tools"),
        (
            "/roles/2",
            "duplicate role `capability`, first declared at /roles/0",
        ),
        (
            "/launch/url",
            "the stdio transport takes command and args, not url",
        ),
        (
            "/launch/command",
            "expected a program name without `/`, or a path inside the package starting with `./`",
        ),
        (
            "/tools/1/name",
            "duplicate tool `read`, first declared at /tools/0/name",
        ),
        (
            "/tools/1/reconcile",
            "only external.reversible and external.irreversible tools can be reconciled",
        ),
        (
            "/tools/2/destinationParams/1",
            "duplicate destination parameter `path`, first declared at /tools/2/destinationParams/0",
        ),
        ("/tools", "the notification role needs a tool named `notify.send`"),
        ("/events", "events need the event-source role"),
        (
            "/events/1/type",
            "duplicate event type `file.changed`, first declared at /events/0/type",
        ),
        (
            "/events/0/dedupeKey",
            "expected `externalId` or a payload path such as `payload.messageId`",
        ),
        ("/pollTool", "only an event source can be polled"),
        ("/pollTool", "the poll tool `write` must have effect `read`"),
        ("/auth/scopes", "the `none` method takes no scopes"),
        (
            "/auth/scopes/1",
            "duplicate scope `a`, first declared at /auth/scopes/0",
        ),
        (
            "/config/1/key",
            "duplicate configuration key `folders`, first declared at /config/0/key",
        ),
        ("/config/0/default", "expected a list of strings"),
        ("/config/2/default", "a secret field cannot have a default"),
        (
            "/skills/1/name",
            "duplicate skill `tidy-folder`, first declared at /skills/0/name",
        ),
        (
            "/skills/0/path",
            "expected a package-relative path such as `skills/name`, without `.` or `..` parts",
        ),
        (
            "/templates/2",
            "expected a package-relative path such as `skills/name`, without `.` or `..` parts",
        ),
        (
            "/templates/1",
            "duplicate package path `templates/report.md`, first declared at /templates/0",
        ),
        (
            "/skills/1/path",
            "`skills/missing` is not a directory with a SKILL.md in the package",
        ),
        (
            "/runtime",
            "this runtime is version 0.1.0, which `>=0.2.0` does not admit",
        ),
    ];
    assert_eq!(
        errors(&m),
        expected
            .iter()
            .map(|(p, m)| (p.to_string(), m.to_string()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn launch_rules_follow_the_transport_and_roles() {
    let cases: Vec<(Value, &str, &str)> = vec![
        (
            json!(null),
            "/launch",
            "missing: every role except workflow-bundle needs an MCP server to launch or reach",
        ),
        (
            json!({"transport": "stdio"}),
            "/launch/command",
            "the stdio transport needs a command",
        ),
        (
            json!({"transport": "stdio", "command": "./bin/../x"}),
            "/launch/command",
            "expected a program name",
        ),
        (
            json!({"transport": "stdio", "command": "/usr/bin/x"}),
            "/launch/command",
            "expected a program name",
        ),
        (
            json!({"transport": "stdio", "command": "uv run"}),
            "/launch/command",
            "expected a program name",
        ),
        (
            json!({"transport": "stdio", "command": "./bin/missing"}),
            "/launch/command",
            "`bin/missing` is not a file in the package",
        ),
        (
            json!({"transport": "stdio", "command": "./connector.json"}),
            "/launch/command",
            "`connector.json` is not executable",
        ),
        (
            json!({"transport": "streamable_http"}),
            "/launch/url",
            "the streamable_http transport needs a url",
        ),
        (
            json!({"transport": "streamable_http", "url": "ftp://x.test/"}),
            "/launch/url",
            "expected an http or https URL with a host",
        ),
        (
            json!({"transport": "streamable_http", "url": "not a url"}),
            "/launch/url",
            "expected an http or https URL with a host",
        ),
        (
            json!({"transport": "streamable_http", "url": "https://me:pw@x.test/"}),
            "/launch/url",
            "must not embed credentials; the runtime supplies them",
        ),
        (
            json!({"transport": "streamable_http", "url": "https://x.test/#a"}),
            "/launch/url",
            "must not have a fragment",
        ),
        (
            json!({"transport": "streamable_http", "url": "https://x.test/", "command": "x"}),
            "/launch/command",
            "the streamable_http transport takes url, not command",
        ),
        (
            json!({"transport": "streamable_http", "url": "https://x.test/", "args": ["a"]}),
            "/launch/args",
            "the streamable_http transport takes url, not args",
        ),
    ];
    for (launch, pointer, message) in cases {
        let mut m = manifest();
        if launch.is_null() {
            m.as_object_mut().unwrap().remove("launch");
        } else {
            set(&mut m, "/launch", launch.clone());
        }
        let e = errors(&m);
        assert_eq!(e.len(), 1, "{launch}: {e:?}");
        assert_eq!(e[0].0, pointer, "{launch}");
        assert!(e[0].1.starts_with(message), "{launch}: {e:?}");
    }
    for command in ["npx", "./bin/server.exe", "python3"] {
        let mut m = manifest();
        set(&mut m, "/launch/command", json!(command));
        check(&m).unwrap();
    }
    let mut m = json!({"manifestVersion": 1, "id": "playbooks", "name": "Playbooks", "publisher": "Someone",
        "version": "1.0.0", "runtime": ">=0.1.0", "roles": ["workflow-bundle"],
        "launch": {"transport": "stdio", "command": "npx"}});
    assert_eq!(
        errors(&m),
        [(
            "/launch".into(),
            "a workflow bundle runs no code; remove launch".into()
        )]
    );
    set(&mut m, "/roles", json!([]));
    assert_eq!(
        errors(&m)[0],
        ("/roles".into(), "declare at least one role".into())
    );
}

#[test]
fn roles_tools_and_events_must_agree() {
    let mut m = manifest();
    set(&mut m, "/roles", json!(["workflow-bundle", "device"]));
    m.as_object_mut().unwrap().remove("events");
    m.as_object_mut().unwrap().remove("pollTool");
    check(&m).unwrap();
    set(&mut m, "/roles", json!(["workflow-bundle"]));
    m.as_object_mut().unwrap().remove("launch");
    assert_eq!(
        errors(&m),
        [(
            "/tools".into(),
            "tools need a capability, device, notification or event-source role".into()
        )]
    );
    let mut m = manifest();
    m.as_object_mut().unwrap().remove("events");
    assert_eq!(
        errors(&m),
        [(
            "/events".into(),
            "the event-source role needs at least one event type".into()
        )]
    );
    let mut m = manifest();
    set(&mut m, "/pollTool", json!("missing"));
    assert_eq!(
        errors(&m),
        [("/pollTool".into(), "`missing` is not a declared tool".into())]
    );
    let mut m = manifest();
    set(&mut m, "/events/0/dedupeKey", json!("messageId"));
    assert_eq!(errors(&m)[0].0, "/events/0/dedupeKey");
    set(&mut m, "/events/0/dedupeKey", json!("externalId"));
    check(&m).unwrap();
}

#[test]
fn configuration_defaults_match_their_types() {
    for (ty, ok, bad, message) in [
        ("string", json!("x"), json!(1), "expected a string"),
        (
            "string_list",
            json!(["a"]),
            json!(["a", 1]),
            "expected a list of strings",
        ),
        ("integer", json!(3), json!(1.5), "expected a whole number"),
        (
            "integer",
            json!(-9007199254740991i64),
            json!(9007199254740992u64),
            "expected a whole number",
        ),
        ("boolean", json!(false), json!("false"), "expected true or false"),
    ] {
        let mut m = manifest();
        set(
            &mut m,
            "/config/0",
            json!({"key": "f", "label": "F", "type": ty, "default": ok}),
        );
        check(&m).unwrap_or_else(|e| panic!("{ty}: {e}"));
        set(&mut m, "/config/0/default", bad);
        assert_eq!(errors(&m), [("/config/0/default".into(), message.into())], "{ty}");
    }
}

#[test]
fn errors_become_an_invalid_argument_envelope_listing_every_problem() {
    let mut m = manifest();
    set(&mut m, "/id", json!("chum"));
    set(&mut m, "/runtime", json!(">=9.0.0"));
    let e = check(&m).unwrap_err().into_envelope("connector manifest");
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_eq!(
        e.message(),
        "The connector manifest is invalid: /id: `chum` is reserved for the runtime's own tools (and 1 more problem)."
    );
    assert_eq!(
        e.details().unwrap()["errors"],
        json!([
            {"pointer": "/id", "message": "`chum` is reserved for the runtime's own tools"},
            {"pointer": "/runtime", "message": "this runtime is version 0.1.0, which `>=9.0.0` does not admit"}
        ])
    );
}

fn write(root: &Path, rel: &str, bytes: &[u8], executable: bool) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, bytes).unwrap();
    let mode = if executable { 0o755 } else { 0o644 };
    openchums_util::private_fs::set_mode(&path, mode).unwrap();
}

fn package_dir(root: &Path) {
    write(
        root,
        "connector.json",
        &serde_json::to_vec(&manifest()).unwrap(),
        false,
    );
    write(root, "bin/server.exe", b"#!/bin/sh\n", true);
    write(root, "skills/tidy-folder/SKILL.md", b"# Tidy\n", false);
    write(root, "templates/report.md", b"Report\n", false);
}

#[test]
fn scanned_packages_hash_their_files_and_validate_against_them() {
    let t = tempfile::tempdir().unwrap();
    package_dir(t.path());
    fs::create_dir(t.path().join("empty")).unwrap();
    let p = scan_package(t.path()).unwrap();
    validate_manifest(&p.manifest, &p.index, &runtime()).unwrap();
    assert!(p.index.is_dir("empty") && p.index.is_file("bin/server.exe"));
    let hash = p.index.hash();
    assert_eq!(scan_package(t.path()).unwrap().index.hash(), hash);
    // Empty directories do not count; file bytes and the executable bit do.
    fs::remove_dir(t.path().join("empty")).unwrap();
    assert_eq!(scan_package(t.path()).unwrap().index.hash(), hash);
    #[cfg(unix)]
    {
        write(t.path(), "templates/report.md", b"Report\n", true);
        assert_ne!(scan_package(t.path()).unwrap().index.hash(), hash);
    }
    #[cfg(windows)]
    {
        assert!(matches!(
            p.index.get("bin/server.exe"),
            Some(PackageEntry::File { executable: true, .. })
        ));
        assert!(matches!(
            p.index.get("templates/report.md"),
            Some(PackageEntry::File {
                executable: false,
                ..
            })
        ));
    }
    write(t.path(), "templates/report.md", b"Report!\n", false);
    assert_ne!(scan_package(t.path()).unwrap().index.hash(), hash);
    write(t.path(), "templates/report.md", b"Report\n", false);
    assert_eq!(scan_package(t.path()).unwrap().index.hash(), hash);
}

#[test]
fn packages_refuse_links_missing_manifests_and_non_directories() {
    let t = tempfile::tempdir().unwrap();
    package_dir(t.path());
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    #[cfg(windows)]
    use std::os::windows::fs::symlink_file as symlink;
    symlink(t.path().join("connector.json"), t.path().join("skills/link")).unwrap();
    let e = scan_package(t.path()).unwrap_err();
    assert_eq!(
        e.message(),
        "The connector package is invalid: `skills/link` is a symbolic link."
    );
    assert!(!e.message().contains(t.path().to_str().unwrap()));
    fs::remove_file(t.path().join("skills/link")).unwrap();
    fs::remove_file(t.path().join("connector.json")).unwrap();
    assert_eq!(
        scan_package(t.path()).unwrap_err().message(),
        "The connector package is invalid: there is no connector.json at its root."
    );
    assert_eq!(
        scan_package(&t.path().join("bin/server.exe"))
            .unwrap_err()
            .message(),
        "The connector package is invalid: it is not a directory."
    );
    let big = vec![b' '; MAX_MANIFEST_BYTES as usize + 1];
    write(t.path(), "connector.json", &big, false);
    assert!(
        scan_package(t.path())
            .unwrap_err()
            .message()
            .contains("connector.json is larger than")
    );
}
