//! Build the official-SDK MCP fixture as a standalone Cargo package with only registry dependencies.
use std::{fs, path::Path, process::Command};
use tempfile::TempDir;

pub const STANDALONE_MCP_PROGRAM: &str = "plain-standalone-mcp-server";

const MANIFEST: &str = r#"
[package]
name = "plain-standalone-mcp-server"
version = "0.1.0"
edition = "2024"

[workspace]

[dependencies]
rmcp = { version = "=3.5.1", default-features = false, features = ["server"] }
serde_json = { version = "=1.0.154", features = ["float_roundtrip"] }
tokio = { version = "=1.54.1", features = ["macros", "rt", "net", "io-std", "time"] }
"#;

pub fn standalone_mcp_program() -> TempDir {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let workspace = fixture.path().join("fixture");
    fs::create_dir_all(workspace.join("src")).unwrap();
    fs::write(workspace.join("Cargo.toml"), MANIFEST).unwrap();
    fs::write(
        workspace.join("src/main.rs"),
        include_str!("../fixtures/standalone-mcp.rs"),
    )
    .unwrap();
    fs::copy(root.join("Cargo.lock"), workspace.join("Cargo.lock")).unwrap();
    fs::copy(
        root.join("rust-toolchain.toml"),
        workspace.join("rust-toolchain.toml"),
    )
    .unwrap();
    let target = root.join("target");
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(&workspace)
        .args(["build", "--offline", "--message-format=json", "--target-dir"])
        .arg(target)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "standalone MCP fixture failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let executable = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|line| {
            line["reason"] == "compiler-artifact" && line["target"]["name"] == STANDALONE_MCP_PROGRAM
        })
        .find_map(|line| line["executable"].as_str().map(std::path::PathBuf::from))
        .expect("Cargo must build the standalone MCP binary");
    fs::copy(&executable, fixture.path().join(executable.file_name().unwrap())).unwrap();
    fixture
}
