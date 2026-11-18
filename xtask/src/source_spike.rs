//! Reproduce the source-only Phase 7 spike in a detached upstream checkout.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use serde_json::Value;

const PIN: &str = "d32c2ba608b18f82c92cb266ab51060d4059212c";
const EVIDENCE: &str = include_str!("../../docs/upstream/evidence.tsv");
const CLOSURE: &str = include_str!("../../docs/upstream/closure.tsv");
const GROUPS: [&str; 8] = ["licence", "E1", "E2-linux", "E2-windows", "E3", "E4", "E5", "E6"];

fn output(command: &mut Command) -> Result<String, String> {
    let result = command.output().map_err(|e| e.to_string())?;
    if !result.status.success() {
        return Err(String::from_utf8_lossy(&result.stderr).into_owned());
    }
    String::from_utf8(result.stdout).map_err(|e| e.to_string())
}

fn evidence_rows(ledger: &str) -> Result<Vec<[&str; 4]>, String> {
    let mut rows = Vec::new();
    let mut groups = BTreeSet::new();
    for line in ledger.lines() {
        let row: [&str; 4] = line
            .split('\t')
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| line)?;
        let [group, path, hash, symbol] = row;
        if !GROUPS.contains(&group)
            || path.is_empty()
            || hash.len() != 40
            || !hash.bytes().all(|c| c.is_ascii_hexdigit())
            || symbol.is_empty()
        {
            return Err(format!("invalid source evidence for {group} at {path}"));
        }
        groups.insert(group);
        rows.push(row);
    }
    if groups.len() != GROUPS.len() {
        return Err("missing contract or attribution evidence".into());
    }
    Ok(rows)
}

fn dependency_closure(metadata: &Value, workspace: &Path) -> Result<String, String> {
    let mut packages = BTreeMap::new();
    for pkg in metadata["packages"].as_array().ok_or("missing packages")? {
        packages.insert(pkg["name"].as_str().ok_or("missing package name")?, pkg);
    }
    let mut pending = vec!["codex-core", "codex-login"];
    let mut inventory = BTreeMap::new();
    while let Some(name) = pending.pop() {
        if inventory.contains_key(name) {
            continue;
        }
        let pkg = packages.get(name).ok_or_else(|| format!("missing {name}"))?;
        let dir = Path::new(pkg["manifest_path"].as_str().ok_or("missing manifest")?)
            .parent()
            .ok_or("missing directory")?
            .strip_prefix(workspace)
            .map_err(|_| format!("outside the workspace: {name}"))?
            .to_string_lossy()
            .replace('\\', "/");
        if matches!(
            dir.split('/').next(),
            Some(
                "cli"
                    | "tui"
                    | "exec"
                    | "app-server"
                    | "app-server-client"
                    | "app-server-daemon"
                    | "app-server-transport"
                    | "app-server-test-client"
                    | "gui"
            )
        ) {
            return Err(format!("product surface in the harness closure: {dir}"));
        }
        let mut deps = BTreeSet::new();
        for dep in pkg["dependencies"].as_array().ok_or("missing dependencies")? {
            if dep["kind"] != "dev" && dep["path"].is_string() {
                deps.insert(dep["name"].as_str().ok_or("missing dependency name")?);
            }
        }
        pending.extend(deps.iter().copied());
        inventory.insert(
            name,
            format!(
                "{name}\t{dir}\t{}\n",
                if deps.is_empty() {
                    "-".into()
                } else {
                    deps.into_iter().collect::<Vec<_>>().join(",")
                }
            ),
        );
    }
    Ok(inventory.into_values().collect())
}

fn verify_pin(actual: &str) -> Result<(), String> {
    if actual != PIN {
        return Err(format!("expected upstream commit {PIN}"));
    }
    Ok(())
}

fn verify_blob(path: &str, hash: &str, symbol: &str, actual: &str, content: &str) -> Result<(), String> {
    if actual != hash || !content.contains(symbol) {
        return Err(format!("upstream evidence changed: {path}"));
    }
    Ok(())
}

pub fn verify(checkout: &Path) -> Result<(), String> {
    let git = |args: &[&str]| output(Command::new("git").current_dir(checkout).args(args));
    verify_pin(git(&["rev-parse", "HEAD"])?.trim())?;
    git(&["diff", "--quiet", "HEAD", "--"])?;
    for [_, path, hash, symbol] in evidence_rows(EVIDENCE)? {
        let object = format!("HEAD:{path}");
        verify_blob(
            path,
            hash,
            symbol,
            git(&["rev-parse", &object])?.trim(),
            &git(&["show", &object])?,
        )?;
    }
    let workspace = checkout
        .join("codex-rs")
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let data = output(
        Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
            .current_dir(&workspace)
            .args([
                "metadata",
                "--offline",
                "--locked",
                "--no-deps",
                "--format-version",
                "1",
            ]),
    )?;
    let metadata = serde_json::from_str(&data).map_err(|e| format!("cargo metadata: {e}"))?;
    if dependency_closure(&metadata, &workspace)? != CLOSURE {
        return Err("production/build dependency graph differs from closure.tsv".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn spike_rejects_wrong_revision_blob_or_source_anchor() {
        assert!(verify_pin("other").is_err());
        assert!(verify_blob("file", "expected", "anchor", "changed", "anchor").is_err());
        assert!(verify_blob("file", "expected", "anchor", "expected", "other").is_err());
    }

    #[test]
    fn spike_requires_both_worker_platforms_and_every_engine_obligation() {
        evidence_rows(EVIDENCE).unwrap();
        for group in GROUPS {
            let missing = EVIDENCE
                .lines()
                .filter(|line| line.split('\t').next() != Some(group))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(evidence_rows(&missing).is_err(), "accepted missing {group}");
        }
    }

    #[test]
    fn spike_traces_platform_and_build_edges_and_rejects_product_crates() {
        let pkg = |name, dir: &str, deps: Value| json!({"name":name,"manifest_path":format!("workspace/{dir}/Cargo.toml"),"dependencies":deps});
        let edge = |name, kind| json!({"name":name,"kind":kind,"target":"cfg(windows)","path":"workspace"});
        let mut metadata = json!({"packages":[
            pkg("codex-core","core",json!([edge("helper","build"),edge("test-only","dev")])),
            pkg("codex-login","login",json!([])),
            pkg("helper","tools/helper",json!([]))
        ]});
        let check = |m: &Value| dependency_closure(m, Path::new("workspace"));
        assert_eq!(
            check(&metadata).unwrap(),
            "codex-core\tcore\thelper\ncodex-login\tlogin\t-\nhelper\ttools/helper\t-\n"
        );
        metadata["packages"][2]["manifest_path"] = json!("workspace/app-server/Cargo.toml");
        assert!(check(&metadata).is_err());
    }
}
