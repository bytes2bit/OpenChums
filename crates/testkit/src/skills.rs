//! Skill packages from the repository and a worker that runs their scripts on this host, for tests
//! (§9.1, ADR-0053, ADR-0054).
use openchums_engine::FakeWorker;
use openchums_protocol::*;
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

/// The repository's `skills/` folder.
pub fn repository_skills_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills")
}

/// A skill package folder as the store takes it: `skill.meta.json` as the metadata, and every other file
/// (`SKILL.md`, `scripts/`, `templates/`, `fixtures/`) by its `/`-separated relative path.
pub fn load_skill_package(dir: &Path) -> (SkillMeta, BTreeMap<String, Vec<u8>>) {
    let meta: SkillMeta = serde_json::from_slice(
        &std::fs::read(dir.join("skill.meta.json")).expect("the package has skill.meta.json"),
    )
    .expect("skill.meta.json is valid");
    let mut files = BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(d) = pending.pop() {
        for entry in std::fs::read_dir(&d).expect("readable package folder") {
            let path = entry.expect("package entry").path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let relative: Vec<String> = path
                .strip_prefix(dir)
                .expect("inside the package")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            let relative = relative.join("/");
            if relative != "skill.meta.json" {
                files.insert(relative, std::fs::read(&path).expect("readable package file"));
            }
        }
    }
    (meta, files)
}

/// Stands in for the sandboxed worker by running the command as a process on this host, in the session
/// workspace, with a cleared environment holding only `PATH` and `LC_ALL=C`. It confines nothing, so it
/// is for tests of skills the repository ships; the real boundary is the bridge's worker (ADR-0040).
pub fn host_worker() -> FakeWorker {
    Arc::new(|spec: &SessionSpec, argv: &[String]| {
        let fail = |message: String| WorkerResult {
            exit_code: None,
            stdout: String::new(),
            stderr: message,
            timed_out: false,
        };
        let Some((program, args)) = argv.split_first() else {
            return fail("no command".into());
        };
        let mut child = match Command::new(program)
            .args(args)
            .current_dir(spec.workspace_dir.as_str())
            .env_clear()
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => return fail(format!("{program}: {e}")),
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let mut stdout = String::new();
        let mut stderr = String::new();
        if let Some(mut o) = child.stdout.take() {
            let _ = o.read_to_string(&mut stdout);
        }
        if let Some(mut e) = child.stderr.take() {
            let _ = e.read_to_string(&mut stderr);
        }
        WorkerResult {
            exit_code: status.and_then(|s| s.code()),
            stdout,
            stderr,
            timed_out: status.is_none(),
        }
    })
}
