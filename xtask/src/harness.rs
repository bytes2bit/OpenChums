//! Physical extraction boundary. Cargo resolves all target platforms in this audit.
use std::{path::Path, process::Command};

use serde_json::Value;

fn check_package(root: &Path, pkg: &Value) -> Result<(), String> {
    let name = pkg["name"].as_str().ok_or("package name missing")?;
    let manifest = Path::new(pkg["manifest_path"].as_str().ok_or("manifest missing")?);
    if pkg["source"].is_null() {
        let path = match name {
            "openchums-bridge" => "harness/bridge/Cargo.toml",
            "openchums-protocol" => "crates/protocol/Cargo.toml",
            "codex-api" => "harness/codex-api/Cargo.toml",
            _ => return Err(format!("unreviewed harness path dependency: {name}")),
        };
        if manifest != root.join(path) {
            return Err(format!("unexpected source for {name}: {}", manifest.display()));
        }
    } else if name.starts_with("codex-") || name.starts_with("openchums-") {
        return Err(format!("external harness or daemon dependency: {name}"));
    }
    Ok(())
}

pub fn audit(root: &Path) -> Result<(), String> {
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(["metadata", "--offline", "--locked", "--format-version", "1"])
        .current_dir(root.join("harness"))
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let metadata: Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    for pkg in metadata["packages"].as_array().ok_or("missing package graph")? {
        check_package(root, pkg)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sc_27_harness_graph_rejects_external_product_crates_and_unreviewed_local_paths() {
        let root = Path::new("repo");
        let pkg = |name, source, path| json!({"name":name, "source":source, "manifest_path":path});
        assert!(
            check_package(
                root,
                &pkg("codex-api", Value::Null, "repo/harness/codex-api/Cargo.toml")
            )
            .is_ok()
        );
        assert!(
            check_package(
                root,
                &pkg("codex-api", Value::Null, "outside/codex-api/Cargo.toml")
            )
            .is_err()
        );
        assert!(
            check_package(
                root,
                &pkg(
                    "codex-app-server",
                    Value::Null,
                    "repo/harness/app-server/Cargo.toml"
                )
            )
            .is_err()
        );
        assert!(check_package(root, &pkg("codex-tui", json!("registry"), "cache/Cargo.toml")).is_err());
        assert!(check_package(root, &pkg("http", json!("registry"), "cache/Cargo.toml")).is_ok());
    }

    #[test]
    fn sc_27_root_crates_cannot_depend_directly_on_the_codex_fork() {
        let daemon = crate::deps::Package {
            name: "openchums-daemon".into(),
            connector: false,
            dependencies: vec![crate::deps::Dependency {
                name: "codex-api".into(),
                dev: false,
            }],
        };
        assert!(!crate::deps::check_packages(&[daemon]).is_empty());
    }
}

#[cfg(test)]
mod attribution {
    use super::*;

    #[test]
    fn imported_licence_and_notice_match_the_pinned_blobs() {
        let harness = Path::new(env!("CARGO_MANIFEST_DIR")).join("../harness");
        for row in include_str!("../../docs/upstream/evidence.tsv").lines() {
            let fields: Vec<_> = row.split('\t').collect();
            if fields[0] == "licence" {
                let result = Command::new("git")
                    .current_dir(&harness)
                    .args(["hash-object", "--no-filters", "--", fields[1]])
                    .output()
                    .unwrap();
                assert!(result.status.success());
                assert_eq!(
                    String::from_utf8(result.stdout).unwrap().trim(),
                    fields[2],
                    "{}",
                    fields[1]
                );
            }
        }
        assert!(harness.join("LICENSE").is_file() && harness.join("NOTICE").is_file());
    }
}
