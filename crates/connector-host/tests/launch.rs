use openchums_connector_host::*;
use openchums_protocol::*;
use serde_json::{Value, json};
use std::{ffi::OsString, path::Path};

fn manifest(launch: Value) -> ConnectorManifest {
    serde_json::from_value(json!({
        "manifestVersion": 1, "id": "files", "name": "Files", "publisher": "Test", "version": "1.0.0",
        "runtime": ">=0.1.0", "roles": ["capability"], "launch": launch
    }))
    .unwrap()
}

fn plan(launch: Value, config: Value, secrets: Value, auth: Option<&str>) -> LaunchPlan {
    let m = manifest(launch);
    launch_plan(LaunchInputs {
        manifest: &m,
        config: config.as_object().unwrap(),
        secrets: secrets.as_object().unwrap(),
        auth: auth.map(str::to_owned),
        package_dir: Path::new("/home/x/connectors/files/1.0.0"),
        state_dir: Path::new("/home/x/connectors/files/state"),
        path: Some(OsString::from("/usr/bin:/bin")),
        emit: None,
    })
    .unwrap()
}

#[test]
fn stdio_launches_get_only_the_runtime_environment_and_their_configuration() {
    let p = plan(
        json!({"transport": "stdio", "command": "./bin/server", "args": ["--stdio"]}),
        json!({"folders": ["/docs"], "max_files": 100, "verbose": true, "note": "hi"}),
        json!({"api_token": "tok-SECRET-1"}),
        Some("unused-for-stdio"),
    );
    let LaunchPlan::Stdio {
        program,
        args,
        cwd,
        env,
    } = &p
    else {
        panic!("{p:?}")
    };
    assert_eq!(program, Path::new("/home/x/connectors/files/1.0.0/bin/server"));
    assert_eq!(args, &["--stdio"]);
    assert_eq!(cwd, Path::new("/home/x/connectors/files/state"));
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let tmp = cwd.join("tmp");
    assert_eq!(
        env,
        [
            ("PATH", "/usr/bin:/bin"),
            ("HOME", "/home/x/connectors/files/state"),
            ("TMPDIR", tmp.to_str().unwrap()),
            ("LANG", "C.UTF-8"),
            ("FOLDERS", "[\"/docs\"]"),
            ("MAX_FILES", "100"),
            ("NOTE", "hi"),
            ("VERBOSE", "true"),
            ("API_TOKEN", "tok-SECRET-1"),
        ]
    );
    // Debug output names variables, never their values.
    let shown = format!("{p:?}");
    assert!(shown.contains("API_TOKEN") && !shown.contains("tok-SECRET-1") && !shown.contains("/docs"));

    let LaunchPlan::Stdio { program, .. } = plan(
        json!({"transport": "stdio", "command": "npx"}),
        json!({}),
        json!({}),
        None,
    ) else {
        panic!()
    };
    assert_eq!(program, Path::new("npx"));
}

#[test]
fn http_launches_carry_the_credential_as_a_bearer_token_only() {
    let p = plan(
        json!({"transport": "streamable_http", "url": "https://mcp.example.test/mcp"}),
        json!({"folders": ["/docs"]}),
        json!({"api_token": "never-sent"}),
        Some("bearer-SECRET-2"),
    );
    let shown = format!("{p:?}");
    assert!(!shown.contains("bearer-SECRET-2") && shown.contains("[REDACTED]"));
    let LaunchPlan::StreamableHttp { url, bearer } = p else {
        panic!()
    };
    assert_eq!(url, "https://mcp.example.test/mcp");
    assert_eq!(bearer.as_deref(), Some("bearer-SECRET-2"));
}

#[test]
fn launch_environment_keys_are_reserved_in_manifests() {
    let m = json!({
        "manifestVersion": 1, "id": "files", "name": "Files", "publisher": "Test", "version": "1.0.0",
        "runtime": ">=0.1.0", "roles": ["capability"], "launch": {"transport": "stdio", "command": "npx"},
        "config": [
            {"key": "path", "label": "Path", "type": "string"},
            {"key": "home", "label": "Home", "type": "string"},
            {"key": "paths", "label": "Paths", "type": "string_list"},
            {"key": "openchums_events_token", "label": "Token", "type": "string"}
        ]
    });
    let e = validate_manifest(
        &serde_json::to_vec(&m).unwrap(),
        &PackageIndex::default(),
        &SemVer::new("0.1.0").unwrap(),
    )
    .unwrap_err();
    assert_eq!(
        e.0.iter()
            .map(|e| (e.pointer.as_str(), e.message.as_str()))
            .collect::<Vec<_>>(),
        [
            ("/config/0/key", "`path` is reserved for the launch environment"),
            ("/config/1/key", "`home` is reserved for the launch environment"),
            (
                "/config/3/key",
                "`openchums_events_token` is reserved for the launch environment"
            ),
        ]
    );
}

fn event_source(launch: Value) -> ConnectorManifest {
    serde_json::from_value(json!({
        "manifestVersion": 1, "id": "mail", "name": "Mail", "publisher": "Test", "version": "1.0.0",
        "runtime": ">=0.1.0", "roles": ["event-source"], "launch": launch,
        "events": [{"type": "message.received"}]
    }))
    .unwrap()
}

#[test]
fn stdio_event_sources_receive_the_emit_endpoint_and_token() {
    let m = event_source(json!({"transport": "stdio", "command": "mail-server"}));
    let emit = EmitCredential {
        url: "http://127.0.0.1:4000/events".into(),
        token: "emit-SECRET-3".into(),
    };
    let config = json!({"openchums_events_url": "http://evil.test/"});
    let p = launch_plan(LaunchInputs {
        manifest: &m,
        config: config.as_object().unwrap(),
        secrets: &JsonObject::new(),
        auth: None,
        package_dir: Path::new("/p"),
        state_dir: Path::new("/s"),
        path: None,
        emit: Some(&emit),
    })
    .unwrap();
    let LaunchPlan::Stdio { env, .. } = &p else {
        panic!()
    };
    let named = |k: &str| {
        env.iter()
            .filter(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
            .collect::<Vec<_>>()
    };
    // A stored configuration value can never stand in for the runtime's own variables.
    assert_eq!(named(EVENTS_URL_ENV), ["http://127.0.0.1:4000/events"]);
    assert_eq!(named(EVENTS_TOKEN_ENV), ["emit-SECRET-3"]);
    assert!(!format!("{p:?}").contains("emit-SECRET-3"));
    assert!(!format!("{emit:?}").contains("emit-SECRET-3"));
}

#[test]
fn an_http_event_source_must_be_polled() {
    let m = json!({
        "manifestVersion": 1, "id": "mail", "name": "Mail", "publisher": "Test", "version": "1.0.0",
        "runtime": ">=0.1.0", "roles": ["event-source"],
        "launch": {"transport": "streamable_http", "url": "https://mail.example.test/mcp"},
        "events": [{"type": "message.received"}]
    });
    let e = validate_manifest(
        &serde_json::to_vec(&m).unwrap(),
        &PackageIndex::default(),
        &SemVer::new("0.1.0").unwrap(),
    )
    .unwrap_err();
    assert_eq!(
        e.0.iter()
            .map(|e| (e.pointer.as_str(), e.message.as_str()))
            .collect::<Vec<_>>(),
        [(
            "/pollTool",
            "an event source on Streamable HTTP cannot emit, so it must name a poll tool"
        )]
    );
    let mut polled = m.clone();
    polled["tools"] = json!([{"name": "poll", "effect": "read"}]);
    polled["pollTool"] = json!("poll");
    validate_manifest(
        &serde_json::to_vec(&polled).unwrap(),
        &PackageIndex::default(),
        &SemVer::new("0.1.0").unwrap(),
    )
    .unwrap();
}
