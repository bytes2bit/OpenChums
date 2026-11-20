//! Dependency boundaries from AGENTS.md, checked from Cargo metadata and source.

#[derive(Clone, Debug)]
pub struct Dependency {
    pub name: String,
    pub dev: bool,
}

#[derive(Clone, Debug)]
pub struct Package {
    pub name: String,
    pub connector: bool,
    pub dependencies: Vec<Dependency>,
}

pub fn check_packages(packages: &[Package]) -> Vec<String> {
    let mut errors = Vec::new();
    let protocol = [
        "serde",
        "serde_json",
        "serde_path_to_error",
        "schemars",
        "thiserror",
        "jiff",
        "url",
    ];
    let core = ["serde", "serde_json", "sha2", "hex", "jiff", "thiserror"];
    let util = [
        "serde",
        "serde_json",
        "thiserror",
        "regex",
        "jiff",
        "windows-permissions",
    ];
    for package in packages {
        for dep in &package.dependencies {
            let name = dep.name.as_str();
            let workspace = name.starts_with("openchums-") || packages.iter().any(|p| p.name == name);
            let allowed = if name.starts_with("codex-") || name == "openchums-bridge" {
                false
            } else if name == "openchums-testkit" {
                dep.dev
                    && ![
                        "openchums-protocol",
                        "openchums-core",
                        "openchums-util",
                        "openchums-connector-sdk",
                    ]
                    .contains(&package.name.as_str())
            } else if package.name == "xtask" {
                !workspace || name == "openchums-protocol"
            } else if package.name == "openchums-protocol" {
                !workspace && protocol.contains(&name)
            } else if package.name == "openchums-core" {
                name == "openchums-protocol" || (!workspace && core.contains(&name))
            } else if package.name == "openchums-util" {
                name == "openchums-protocol" || (!workspace && util.contains(&name))
            } else if package.name == "openchums-cli" {
                // A client plus local `init`/`start`: the SDK, the protocol and the daemon library; its
                // tests may compose anything.
                !workspace
                    || dep.dev
                    || ["openchums-protocol", "openchums-client-sdk", "openchums-daemon"].contains(&name)
            } else if package.name == "openchums-connector-sdk" {
                matches!(name, "openchums-protocol" | "serde_json")
            } else if package.connector {
                !workspace || matches!(name, "openchums-protocol" | "openchums-connector-sdk")
            } else if package.name == "openchums-client-sdk" {
                !workspace || name == "openchums-protocol"
            } else if [
                "openchums-store",
                "openchums-engine",
                "openchums-gateway",
                "openchums-connector-host",
                "openchums-services",
                "openchums-client-api",
            ]
            .contains(&package.name.as_str())
            {
                !workspace || ["openchums-protocol", "openchums-core", "openchums-util"].contains(&name)
            } else {
                true // composition root, testkit and repository tooling
            };
            if !allowed {
                errors.push(format!(
                    "{}: forbidden {}dependency on {name}",
                    package.name,
                    if dep.dev { "dev-" } else { "" }
                ));
            }
        }
    }
    errors
}

/// Remove comments (including nested block comments) and literals before scanning Rust tokens.
pub fn source_tokens(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut output = bytes.to_vec();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        if bytes[i..].starts_with(b"//") {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if bytes[i..].starts_with(b"/*") {
            let mut depth = 1;
            i += 2;
            while i < bytes.len() && depth > 0 {
                if bytes[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else if bytes[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
        } else if bytes[i] == b'r'
            && bytes
                .get(i.wrapping_sub(1))
                .is_none_or(|b| !b.is_ascii_alphanumeric())
        {
            let mut end = i + 1;
            while bytes.get(end) == Some(&b'#') {
                end += 1;
            }
            if bytes.get(end) != Some(&b'"') {
                i += 1;
                continue;
            }
            let hashes = end - i - 1;
            i = end + 1;
            while i < bytes.len() {
                if bytes[i] == b'"'
                    && bytes
                        .get(i + 1..i + 1 + hashes)
                        .is_some_and(|s| s.iter().all(|b| *b == b'#'))
                {
                    i += 1 + hashes;
                    break;
                }
                i += 1;
            }
        } else if bytes[i] == b'"' {
            i += 1;
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' => i = (i + 2).min(bytes.len()),
                    b'"' => {
                        i += 1;
                        break;
                    }
                    _ => i += 1,
                }
            }
        } else {
            i += 1;
            continue;
        }
        for byte in &mut output[start..i] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    }
    String::from_utf8(output).expect("literal/comment replacement preserves UTF-8")
}

pub fn check_core_source(source: &str) -> Vec<String> {
    let code = source_tokens(source);
    let mut errors = Vec::new();
    for module in ["fs", "net", "process", "env", "thread"] {
        let direct = regex::Regex::new(&format!(r"\bstd\s*::\s*{module}\b")).unwrap();
        let grouped = regex::Regex::new(&format!(r"\buse\s+std\s*::\s*\{{[^;]*\b{module}\b")).unwrap();
        if direct.is_match(&code) || grouped.is_match(&code) {
            errors.push(format!("core forbids std::{module}"));
        }
    }
    for name in ["SystemTime", "Instant", "Timestamp", "Zoned"] {
        let re = regex::Regex::new(&format!(r"\b{name}\s*::\s*now\s*\(")).unwrap();
        if re.is_match(&code) {
            errors.push(format!("core forbids {name}::now"));
        }
    }
    if regex::Regex::new(r"\b(rand|rand_core|rand_chacha|getrandom|fastrand)\b")
        .unwrap()
        .is_match(&code)
    {
        errors.push("core forbids randomness".into());
    }
    errors
}

pub fn check_workspace(root: &std::path::Path) -> Result<(), String> {
    use serde_json::Value;
    let output = std::process::Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(["metadata", "--offline", "--format-version", "1", "--no-deps"])
        .current_dir(root)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let metadata: Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let members = metadata["workspace_members"]
        .as_array()
        .ok_or("metadata has no workspace members")?;
    let mut packages = Vec::new();
    let mut errors = Vec::new();
    for package in metadata["packages"]
        .as_array()
        .ok_or("metadata has no packages")?
    {
        if !members.contains(&package["id"]) {
            continue;
        }
        let manifest =
            std::path::Path::new(package["manifest_path"].as_str().ok_or("missing manifest path")?);
        let directory = manifest.parent().ok_or("manifest has no directory")?;
        packages.push(Package {
            name: package["name"].as_str().ok_or("missing package name")?.into(),
            connector: directory.starts_with(root.join("connectors")),
            dependencies: package["dependencies"]
                .as_array()
                .ok_or("missing dependencies")?
                .iter()
                .map(|dep| {
                    Ok(Dependency {
                        name: {
                            if dep["path"].as_str().is_some_and(|path| {
                                std::path::Path::new(path).starts_with(root.join("harness"))
                            }) {
                                return Err("root workspace depends on the harness workspace".to_string());
                            }
                            dep["name"].as_str().ok_or("missing dependency name")?.into()
                        },
                        dev: dep["kind"].as_str() == Some("dev"),
                    })
                })
                .collect::<Result<_, String>>()?,
        });
        for target in package["targets"].as_array().ok_or("missing targets")? {
            if target["kind"].as_array().is_some_and(|kinds| {
                kinds
                    .iter()
                    .any(|k| k == "lib" || k == "bin" || k == "proc-macro")
            }) {
                let path = target["src_path"].as_str().ok_or("missing target source")?;
                let source = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
                if !source.starts_with("#![forbid(unsafe_code)]") {
                    errors.push(format!("{path}: must start with #![forbid(unsafe_code)]"));
                }
            }
        }
        if package["name"] == "openchums-core" {
            scan_core(&directory.join("src"), &mut errors)?;
        }
    }
    crate::harness::audit(root)?;
    errors.extend(check_packages(&packages));
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

fn scan_core(directory: &std::path::Path, errors: &mut Vec<String>) -> Result<(), String> {
    for entry in std::fs::read_dir(directory).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            scan_core(&path, errors)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            errors.extend(
                check_core_source(&source)
                    .into_iter()
                    .map(|error| format!("{}: {error}", path.display())),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, deps: &[(&str, bool)]) -> Package {
        Package {
            name: name.into(),
            connector: name.starts_with("connector-"),
            dependencies: deps
                .iter()
                .map(|(name, dev)| Dependency {
                    name: (*name).into(),
                    dev: *dev,
                })
                .collect(),
        }
    }
    fn illegal(name: &str, dependency: &str, dev: bool) -> bool {
        !check_packages(&[package(name, &[(dependency, dev)])]).is_empty()
    }

    #[test]
    fn accepts_legal_shapes() {
        assert!(
            check_packages(&[
                package("openchums-protocol", &[("serde", false)]),
                package(
                    "openchums-core",
                    &[("openchums-protocol", false), ("sha2", false)]
                ),
                package(
                    "openchums-store",
                    &[
                        ("openchums-core", false),
                        ("openchums-util", false),
                        ("rusqlite", false),
                        ("openchums-testkit", true)
                    ]
                ),
                package("openchums-testkit", &[("openchums-store", false)]),
                package(
                    "openchums-daemon",
                    &[("openchums-store", false), ("openchums-engine", false)]
                ),
            ])
            .is_empty()
        );
    }
    #[test]
    fn tooling_depends_on_protocol_but_no_subsystems() {
        assert!(!illegal("xtask", "openchums-protocol", false));
        for dep in [
            "openchums-core",
            "openchums-store",
            "openchums-engine",
            "openchums-daemon",
        ] {
            assert!(illegal("xtask", dep, false));
            assert!(illegal("xtask", dep, true));
        }
    }
    #[test]
    fn protocol_allows_standard_pure_url_validation() {
        assert!(!illegal("openchums-protocol", "url", false));
        assert!(illegal("openchums-core", "url", false));
    }

    #[test]
    fn protocol_has_no_workspace_dependencies() {
        assert!(illegal("openchums-protocol", "openchums-core", false));
        assert!(illegal("openchums-protocol", "openchums-core", true));
        assert!(illegal("openchums-protocol", "openchums-testkit", true));
    }
    #[test]
    fn pure_crates_reject_undeclared_allowlist_dependencies() {
        for dep in ["tokio", "rusqlite", "reqwest", "std-fs", "rand"] {
            assert!(illegal("openchums-protocol", dep, false));
            assert!(illegal("openchums-core", dep, false));
        }
        assert!(illegal("openchums-util", "tokio", false));
        assert!(illegal("openchums-core", "tempfile", true));
    }
    #[test]
    fn core_only_depends_on_protocol_workspace_crate() {
        assert!(illegal("openchums-core", "openchums-store", false));
    }
    #[test]
    fn subsystems_never_depend_on_one_another() {
        for from in [
            "store",
            "engine",
            "gateway",
            "connector-host",
            "services",
            "client-api",
            "util",
        ] {
            for to in [
                "store",
                "engine",
                "gateway",
                "connector-host",
                "services",
                "client-api",
                "daemon",
            ] {
                if from != to {
                    assert!(illegal(
                        &format!("openchums-{from}"),
                        &format!("openchums-{to}"),
                        false
                    ));
                }
            }
        }
    }
    #[test]
    fn testkit_is_only_a_dev_dependency() {
        assert!(illegal("openchums-store", "openchums-testkit", false));
        assert!(!illegal("openchums-store", "openchums-testkit", true));
    }
    #[test]
    fn inv_13_connectors_do_not_depend_on_core_or_subsystems() {
        for dep in [
            "openchums-core",
            "openchums-store",
            "openchums-engine",
            "openchums-daemon",
            "openchums-gateway",
        ] {
            assert!(illegal("connector-files", dep, false));
        }
        assert!(!illegal("connector-files", "openchums-protocol", false));
        assert!(!illegal("connector-files", "openchums-connector-sdk", true));
    }
    #[test]
    fn the_connector_sdk_depends_only_on_protocol_and_json() {
        let sdk = "openchums-connector-sdk";
        assert!(!illegal(sdk, "openchums-protocol", false));
        assert!(!illegal(sdk, "serde_json", false));
        for dep in [
            "openchums-core",
            "openchums-connector-host",
            "openchums-testkit",
            "openchums-daemon",
            "rmcp",
        ] {
            assert!(illegal(sdk, dep, false), "{dep}");
            assert!(illegal(sdk, dep, true), "{dep}");
        }
    }
    #[test]
    fn the_client_sdk_depends_on_the_protocol_only() {
        for dep in [
            "openchums-core",
            "openchums-util",
            "openchums-store",
            "openchums-client-api",
            "openchums-services",
            "openchums-daemon",
        ] {
            assert!(illegal("openchums-client-sdk", dep, false), "{dep}");
            assert!(illegal("openchums-client-sdk", dep, true), "{dep}");
        }
        assert!(!illegal("openchums-client-sdk", "openchums-protocol", false));
        assert!(!illegal("openchums-client-sdk", "tokio-tungstenite", false));
    }
    #[test]
    fn the_cli_reaches_the_runtime_through_the_sdk_and_the_daemon_library_only() {
        for dep in ["openchums-protocol", "openchums-client-sdk", "openchums-daemon"] {
            assert!(!illegal("openchums-cli", dep, false), "{dep}");
        }
        for dep in [
            "openchums-core",
            "openchums-store",
            "openchums-client-api",
            "openchums-services",
            "openchums-gateway",
        ] {
            assert!(illegal("openchums-cli", dep, false), "{dep}");
            assert!(!illegal("openchums-cli", dep, true), "{dep}");
        }
    }
    #[test]
    fn core_rejects_all_io_paths() {
        for module in ["fs", "net", "process", "env", "thread"] {
            assert!(!check_core_source(&format!("std::{module}::some_call();")).is_empty());
            assert!(!check_core_source(&format!("use std::{{{module}}};")).is_empty());
            assert!(
                !check_core_source(&format!("use std::{{time::Duration, {module}::some_call}};")).is_empty()
            );
        }
    }
    #[test]
    fn core_rejects_ambient_time_and_randomness() {
        for call in [
            "SystemTime::now()",
            "Instant :: now ()",
            "jiff::Timestamp::now()",
            "Timestamp::now()",
            "jiff::Zoned::now()",
            "Zoned::now()",
            "rand::random()",
            "use rand::Rng;",
            "getrandom::fill(&mut b)",
        ] {
            assert!(!check_core_source(call).is_empty(), "{call}");
        }
        assert!(check_core_source("clock.now(); ids.next(); sha2::Sha256::digest(bytes);").is_empty());
    }
    #[test]
    fn core_scan_strips_line_nested_block_comments_and_literals() {
        assert!(
            check_core_source(
                r##"// std::fs::read()
/* SystemTime::now() /* rand::random() */ std::net */
let text = "std::process";
let raw = r#"Timestamp::now()"#;
clock.now();"##
            )
            .is_empty()
        );
        assert!(!check_core_source("/* safe */ std::fs::read(); // harmless").is_empty());
    }
}
