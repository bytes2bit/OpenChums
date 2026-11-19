//! Native report fixture for tests that run skills under PSEC.
use openchums_protocol::{SkillMeta, Text};
use std::{collections::BTreeMap, path::Path};

pub const WINDOWS_WORKER_PATH: &str = "scripts/report_worker.exe";

pub fn windows_worker() -> Vec<u8> {
    use std::sync::OnceLock;

    static BINARY: OnceLock<Vec<u8>> = OnceLock::new();
    BINARY
        .get_or_init(|| {
            let temp = tempfile::tempdir().unwrap();
            let exe = temp.path().join("report_worker.exe");
            let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/report_worker.rs");
            let output = std::process::Command::new("rustc")
                .args(["--edition", "2024", "-O", "-C", "target-feature=+crt-static"])
                .arg(source)
                .arg("-o")
                .arg(&exe)
                .output()
                .expect("rustc is installed");
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            std::fs::read(exe).unwrap()
        })
        .clone()
}

/// Launch the staged executable directly from the child's workspace.
pub fn windows_worker_command(args: &[&str]) -> Vec<Text<1, 1024>> {
    let program = format!("{{skill}}/{WINDOWS_WORKER_PATH}");
    std::iter::once(program.as_str())
        .chain(args.iter().copied())
        .map(|arg| Text::new(arg).unwrap())
        .collect()
}

/// Replaces the example report's POSIX commands with their native equivalents.
pub fn native_report_package(
    (mut meta, mut files): (SkillMeta, BTreeMap<String, Vec<u8>>),
) -> (SkillMeta, BTreeMap<String, Vec<u8>>) {
    files.retain(|name, _| !name.starts_with("scripts/"));
    files.insert(WINDOWS_WORKER_PATH.into(), windows_worker());
    let run = meta.run.as_mut().unwrap();
    run.command = windows_worker_command(&[
        "report",
        "{input:movements}",
        "{input:period}",
        "{output:report.csv}",
        "{output:anomalies.txt}",
    ]);
    run.checks.get_mut("columns").unwrap().command =
        windows_worker_command(&["columns", "{input:movements}"]);
    run.checks.get_mut("values").unwrap().command = windows_worker_command(&["values", "{input:movements}"]);
    run.checks.get_mut("period").unwrap().command =
        windows_worker_command(&["period", "{input:movements}", "{input:period}"]);
    run.checks.get_mut("totals").unwrap().command = windows_worker_command(&[
        "totals",
        "{input:movements}",
        "{input:period}",
        "{output:report.csv}",
    ]);
    (meta, files)
}
