//! INV-04: authority comes only from the user, through the Client API. No production code outside
//! `grant.create` and `grant.revoke` creates or changes a grant, and the one other path that touches grants
//! (removing a connector) only revokes. Test files may write grants as fixtures and are not scanned.
use regex::Regex;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every `.rs` file under `<root>/{crates,connectors,xtask}/**/src`, outside `tests/` directories and the
/// test-only modules (`*_tests.rs`, `*test_helpers.rs`).
fn sources() -> Vec<(String, String)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let p = entry.path();
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            if p.is_dir() {
                if name != "tests" && name != "target" {
                    walk(&p, out);
                }
            } else if name.ends_with(".rs")
                && !name.ends_with("_tests.rs")
                && !name.ends_with("test_helpers.rs")
            {
                out.push(p);
            }
        }
    }
    let mut files = vec![];
    for top in ["crates", "connectors", "xtask"] {
        walk(&root().join(top), &mut files);
    }
    files
        .into_iter()
        .filter(|p| p.components().any(|c| c.as_os_str() == "src"))
        .map(|p| {
            let rel = p
                .strip_prefix(root())
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read_to_string(&p).unwrap();
            // Drop unit-test modules kept in the same file.
            let code = text.split("#[cfg(test)]").next().unwrap().to_owned();
            (rel, code)
        })
        .collect()
}

fn sites(pattern: &str) -> BTreeSet<String> {
    let re = Regex::new(pattern).unwrap();
    sources()
        .into_iter()
        .filter(|(_, code)| re.is_match(code))
        .map(|(f, _)| f)
        .collect()
}

fn set(files: &[&str]) -> BTreeSet<String> {
    files.iter().map(|f| f.to_string()).collect()
}

#[test]
fn inv_04_grants_are_created_and_changed_only_by_the_client_api() {
    // The scan sees the whole workspace.
    assert!(sources().len() > 50);
    assert!(
        sources()
            .iter()
            .any(|(f, _)| f == "crates/client-api/src/control.rs")
    );
    // A grant record is built in one place: grant.create.
    assert_eq!(sites(r"\bGrant\s*\{"), set(&["crates/client-api/src/control.rs"]));
    // Only grant.create inserts and only grant.revoke updates, through the repository port.
    assert_eq!(
        sites(r"grants\s*\.\s*insert\s*\("),
        set(&["crates/client-api/src/control.rs"])
    );
    assert_eq!(
        sites(r"grants\s*\.\s*update\s*\("),
        set(&["crates/client-api/src/control.rs"])
    );
    // Removing a connector revokes its grants (§11.6); the daemon's publishing decorator passes it through.
    assert_eq!(
        sites(r"\.\s*revoke_namespace\s*\("),
        set(&[
            "crates/connector-host/src/host.rs",
            "crates/daemon/src/publish.rs"
        ])
    );
    // The repository port is implemented only by the store and that decorator.
    assert_eq!(
        sites(r"impl\s+GrantRepository\s+for"),
        set(&[
            "crates/daemon/src/publish.rs",
            "crates/store/src/repos_control.rs"
        ])
    );
    // And only the store writes the table.
    assert_eq!(
        sites(r"(?i)(insert\s+into|update)\s+grants\b"),
        set(&["crates/store/src/repos_control.rs"])
    );
}
