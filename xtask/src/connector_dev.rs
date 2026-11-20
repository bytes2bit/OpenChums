//! A local stdio MCP client with the runtime's manifest and polling conventions.
use openchums_protocol::{
    ConnectorManifest, JsonObject, McpTransport, PollResult, SemVer,
    manifest_validation::{config_type_mismatch, validate_manifest_for_package},
};
use rmcp::{
    RoleClient,
    model::{
        CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, Implementation,
        ProtocolVersion,
    },
    service::{ClientLifecycleMode, ClientServiceExt, RunningService},
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

const TIMEOUT: Duration = Duration::from_secs(10);

pub fn run_args(args: &[String]) -> Result<(), String> {
    let [package, executable, tool, arguments, rest @ ..] = args else {
        return Err(usage());
    };
    let config = match rest {
        [] => JsonObject::new(),
        [config] => parse_object(config, "configuration")?,
        _ => return Err(usage()),
    };
    let result = run(
        Path::new(package),
        Path::new(executable),
        tool,
        parse_object(arguments, "tool arguments")?,
        config,
    )?;
    println!(
        "{}",
        serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn usage() -> String {
    "usage: cargo xtask connector-dev <package-dir> <executable> <tool> <arguments-json> [config-json]".into()
}

fn parse_object(input: &str, label: &str) -> Result<JsonObject, String> {
    serde_json::from_str(input).map_err(|e| format!("Invalid {label}: {e}"))
}

/// Build the walkthrough's Cargo binary and exercise the documented command's implementation.
pub fn verify_walkthrough(root: &Path) -> Result<(), String> {
    let package = root.join("connectors/walkthrough");
    let executable = build_binary(root, &package.join("Cargo.toml"), true)?;
    let result = run(
        &package.join("package"),
        &executable,
        "read",
        JsonObject::new(),
        JsonObject::new(),
    )?;
    if result["result"]["structuredContent"] != json!({"status": "ready"})
        || result["firstPoll"]["events"]
            != json!([{
                "type": "status.changed",
                "externalId": "sample-1",
                "payload": {"status": "ready"}
            }])
        || result["nextPoll"]["events"] != json!([])
        || result["nextPoll"]["cursor"] != "sample-1"
        || result["skills"] != json!(["summarize-status"])
    {
        return Err("The connector walkthrough did not produce the documented result.".into());
    }
    println!("Connector walkthrough passed.");
    Ok(())
}

fn build_binary(root: &Path, manifest: &Path, locked: bool) -> Result<PathBuf, String> {
    let mut cargo = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cargo
        .current_dir(root)
        .args(["build", "--offline", "--message-format=json", "--manifest-path"])
        .arg(manifest);
    if locked {
        cargo.arg("--locked");
    }
    let output = cargo.output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "The connector failed to build.\n{}{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        ));
    }
    let artifacts: Vec<_> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|value| value["reason"] == "compiler-artifact")
        .filter_map(|value| value["executable"].as_str().map(PathBuf::from))
        .collect();
    match artifacts.as_slice() {
        [executable] => Ok(executable.clone()),
        _ => Err("Expected Cargo to build exactly one executable.".into()),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn run(
    package: &Path,
    executable: &Path,
    tool: &str,
    arguments: JsonObject,
    config: JsonObject,
) -> Result<Value, String> {
    let package = package
        .canonicalize()
        .map_err(|e| format!("Could not open package: {e}"))?;
    let executable = executable
        .canonicalize()
        .map_err(|e| format!("Could not find connector executable: {e}"))?;
    let bytes =
        fs::read(package.join("connector.json")).map_err(|e| format!("Could not read manifest: {e}"))?;
    let version = SemVer::new(env!("CARGO_PKG_VERSION")).expect("xtask version");
    let manifest = validate_manifest_for_package(&bytes, &version, |name| package_file(&package, name))
        .map_err(|e| e.to_string())?;
    let launch = manifest
        .launch
        .as_ref()
        .filter(|launch| launch.transport == McpTransport::Stdio)
        .ok_or("The dev runner expects a stdio connector.")?;
    let home = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut command = tokio::process::Command::new(executable);
    command
        .args(launch.args.iter().map(|arg| arg.as_str()))
        .current_dir(home.path())
        .env_clear()
        .env("HOME", home.path())
        .env("TMPDIR", home.path())
        .env("LANG", "C.UTF-8")
        .envs(launch_config(&manifest, config)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("Could not start connector: {e}"))?;
    let stdio = (
        child.stdout.take().expect("piped stdout"),
        child.stdin.take().expect("piped stdin"),
    );
    let client = ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new("connector-dev", "0"),
    );
    let lifecycle = ClientLifecycleMode::Auto {
        preferred_versions: vec![ProtocolVersion::V_2026_07_28],
        legacy_version: Some(ProtocolVersion::V_2025_11_25),
    };
    let client = tokio::time::timeout(TIMEOUT, client.serve_with_lifecycle(stdio, lifecycle))
        .await
        .map_err(|_| "MCP discovery timed out.")?
        .map_err(|e| format!("MCP discovery failed: {e}"))?;
    let result = tokio::time::timeout(TIMEOUT, exercise(&client, &manifest, tool, arguments))
        .await
        .map_err(|_| "The connector did not complete its calls in time.")?;
    drop(client);
    child
        .kill()
        .await
        .map_err(|e| format!("Could not stop connector: {e}"))?;
    result
}

fn package_file(root: &Path, name: &str) -> Option<bool> {
    let path = root.join(name).canonicalize().ok()?;
    if !path.starts_with(root) {
        return None;
    }
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(metadata.permissions().mode() & 0o111 != 0)
    }
    #[cfg(windows)]
    {
        Some(
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
        )
    }
}

fn launch_config(manifest: &ConnectorManifest, config: JsonObject) -> Result<Vec<(String, String)>, String> {
    for key in config.keys() {
        if !manifest.config.iter().any(|field| field.key.as_str() == key) {
            return Err(format!("Unknown connector configuration key: {key}"));
        }
    }
    let mut vars = Vec::new();
    for field in &manifest.config {
        let key = field.key.as_str();
        let value = match config.get(key).or(field.default.as_ref()) {
            Some(value) => value,
            None if field.required => return Err(format!("Missing connector configuration key: {key}")),
            None => continue,
        };
        if let Some(reason) = config_type_mismatch(field.r#type, value) {
            return Err(format!("Invalid connector configuration for {key}: {reason}"));
        }
        let encoded = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
        vars.push((key.to_ascii_uppercase(), encoded));
    }
    Ok(vars)
}

async fn exercise(
    client: &RunningService<RoleClient, ClientConfig>,
    manifest: &ConnectorManifest,
    tool: &str,
    arguments: JsonObject,
) -> Result<Value, String> {
    let discovered = client.list_all_tools().await.map_err(|e| e.to_string())?;
    for t in &manifest.tools {
        if !discovered.iter().any(|served| served.name == t.name.as_str()) {
            return Err(format!(
                "Declared tool {} is missing from MCP tools/list.",
                t.name
            ));
        }
    }
    if !discovered.iter().any(|t| t.name == tool) {
        return Err(format!("MCP server did not list tool {tool}."));
    }
    let result = call(client, tool, arguments).await?;
    let mut report = json!({
        "tools": discovered.iter().map(|t| t.name.as_ref()).collect::<Vec<_>>(),
        "skills": manifest.skills.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        "result": result
    });
    if let Some(poll_tool) = &manifest.poll_tool {
        let first = poll(client, manifest, poll_tool.as_str(), JsonObject::new()).await?;
        if let Some(cursor) = &first.cursor {
            let arguments = JsonObject::from_iter([("cursor".into(), json!(cursor))]);
            let next = poll(client, manifest, poll_tool.as_str(), arguments).await?;
            report["nextPoll"] = json!(next);
        }
        report["firstPoll"] = json!(first);
    }
    Ok(report)
}

async fn call(
    client: &RunningService<RoleClient, ClientConfig>,
    name: &str,
    args: JsonObject,
) -> Result<CallToolResult, String> {
    let result = client
        .call_tool(CallToolRequestParams::new(name.to_owned()).with_arguments(args))
        .await
        .map_err(|e| e.to_string())?;
    if result.is_error == Some(true) {
        return Err(format!(
            "The connector tool {name} returned an error: {}",
            json!(result)
        ));
    }
    Ok(result)
}

async fn poll(
    client: &RunningService<RoleClient, ClientConfig>,
    manifest: &ConnectorManifest,
    name: &str,
    args: JsonObject,
) -> Result<PollResult, String> {
    let result = call(client, name, args).await?;
    let invalid = "The poll tool did not return a valid poll result.";
    let poll: PollResult = if let Some(structured) = result.structured_content {
        serde_json::from_value(structured).map_err(|_| invalid)?
    } else {
        let text = result
            .content
            .iter()
            .find_map(|content| content.as_text())
            .ok_or(invalid)?;
        serde_json::from_str(&text.text).map_err(|_| invalid)?
    };
    for event in &poll.events {
        if !manifest
            .events
            .iter()
            .any(|declared| declared.r#type == event.r#type)
        {
            return Err(format!(
                "The poll tool returned undeclared event {}.",
                event.r#type
            ));
        }
    }
    Ok(poll)
}
