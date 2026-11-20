//! SC-21 builds and exercises a new connector inside an isolated copy of the checkout.
use crate::connector_dev::verify_walkthrough;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const TEMPLATE: &str = "connectors/walkthrough";
const EXAMPLE: &str = "connectors/sc21-walkthrough";
const PACKAGE: &str = "openchums-connector-sc21-walkthrough";

// The scenario may add its package and update shared Cargo packaging metadata in the lockfile.
// Everything else is protected, including every existing runtime component identified in AGENTS.md,
// wherever its source lives. New files outside the connector package are protected as well.
pub fn sc_21_check(root: &Path) -> Result<(), String> {
    let scratch = tempfile::tempdir().map_err(io_error)?;
    let checkout = scratch.path().join("checkout");
    let listing = checked(
        Command::new("git")
            .current_dir(root)
            .args(["ls-files", "-z", "--cached"]),
    )?;
    let files = std::str::from_utf8(&listing.stdout).map_err(io_error)?;
    for name in files.split_terminator('\0') {
        let source = root.join(name);
        if source.is_file() {
            copy_file(&source, &checkout.join(name))?;
        }
    }
    let before = snapshot(&checkout)?;
    let example = checkout.join(EXAMPLE);
    if example.exists() {
        return Err("SC-21's sc21-walkthrough fixture path is already in use.".into());
    }
    copy_template(&checkout.join(TEMPLATE), &example)?;
    let executable = build(root, &checkout)?;
    verify_walkthrough(&example.join("package"), &executable)?;
    check_boundary(&before, &snapshot(&checkout)?)?;
    println!("SC-21 passed: a new connector ran without changing any runtime implementation.");
    Ok(())
}

fn checked(command: &mut Command) -> Result<Output, String> {
    let output = command.output().map_err(io_error)?;
    if !output.status.success() {
        return Err(format!(
            "SC-21 command failed: {command:?}\n{}{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout),
        ));
    }
    Ok(output)
}

fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to.parent().expect("file has parent")).map_err(io_error)?;
    fs::copy(from, to).map_err(io_error)?;
    Ok(())
}

fn walk(directory: &Path, visit: &mut impl FnMut(&Path) -> Result<(), String>) -> Result<(), String> {
    for entry in fs::read_dir(directory).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let kind = entry.file_type().map_err(io_error)?;
        if kind.is_dir() {
            walk(&entry.path(), visit)?;
        } else {
            visit(&entry.path())?;
        }
    }
    Ok(())
}

fn copy_template(template: &Path, example: &Path) -> Result<(), String> {
    walk(template, &mut |path| {
        let relative = path.strip_prefix(template).expect("template child");
        copy_file(path, &example.join(relative))
    })?;
    for path in [
        "Cargo.toml",
        "package/connector.json",
        "package/skills/summarize-status/SKILL.md",
        "package/skills/summarize-status/skill.meta.json",
    ] {
        let file = example.join(path);
        let text = fs::read_to_string(&file).map_err(io_error)?;
        fs::write(
            file,
            text.replace("openchums-connector-walkthrough", PACKAGE)
                .replace("\"walkthrough\"", "\"sc21-walkthrough\"")
                .replace("walkthrough.read", "sc21-walkthrough.read"),
        )
        .map_err(io_error)?;
    }
    Ok(())
}

type Snapshot = BTreeMap<PathBuf, Vec<u8>>;

fn snapshot(root: &Path) -> Result<Snapshot, String> {
    let mut files = BTreeMap::new();
    walk(root, &mut |file| {
        let path = file.strip_prefix(root).expect("checkout child");
        if path != Path::new("Cargo.lock") {
            if !fs::symlink_metadata(file)
                .map_err(io_error)?
                .file_type()
                .is_file()
            {
                return Err(format!("SC-21 encountered a non-file at {}.", path.display()));
            }
            files.insert(path.to_owned(), fs::read(file).map_err(io_error)?);
        }
        Ok(())
    })?;
    Ok(files)
}

fn check_boundary(before: &Snapshot, after: &Snapshot) -> Result<(), String> {
    let changed = before
        .iter()
        .find(|(path, bytes)| after.get(*path) != Some(*bytes))
        .map(|(path, _)| path)
        .or_else(|| {
            after
                .keys()
                .find(|path| !before.contains_key(*path) && !path.starts_with(EXAMPLE))
        });
    match changed {
        Some(path) => Err(format!(
            "SC-21 changed a file outside the new connector: {}.",
            path.display()
        )),
        None => Ok(()),
    }
}

fn cargo() -> Command {
    Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
}

fn build(root: &Path, checkout: &Path) -> Result<PathBuf, String> {
    let metadata = checked(cargo().current_dir(root).args([
        "metadata",
        "--offline",
        "--no-deps",
        "--format-version=1",
    ]))?;
    let metadata: Value = serde_json::from_slice(&metadata.stdout).map_err(io_error)?;
    let target = metadata["target_directory"]
        .as_str()
        .ok_or("Cargo did not report the target directory.")?;
    let output = checked(cargo().current_dir(checkout).args([
        "build",
        "--offline",
        "--message-format=json",
        "--package",
        PACKAGE,
        "--target-dir",
        target,
    ]))?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|value| value["reason"] == "compiler-artifact" && value["target"]["name"] == PACKAGE)
        .find_map(|value| value["executable"].as_str().map(PathBuf::from))
        .ok_or("Cargo did not build the new connector binary.".into())
}

fn io_error(error: impl std::fmt::Display) -> String {
    format!("SC-21 could not prepare or check the copied checkout: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sc_21_rejects_changes_and_additions_to_a_relocated_runtime() {
        let source = PathBuf::from("relocated/runtime/src/main.rs");
        let before = Snapshot::from([(source.clone(), vec![1])]);
        let mut after = before.clone();
        after.insert(Path::new(EXAMPLE).join("src/main.rs"), vec![2]);
        assert!(check_boundary(&before, &after).is_ok());
        after.insert(source.clone(), vec![3]);
        assert!(check_boundary(&before, &after).is_err());
        after.insert(source, vec![1]);
        after.insert(PathBuf::from("relocated/runtime/src/new.rs"), vec![4]);
        assert!(check_boundary(&before, &after).is_err());
    }
}
