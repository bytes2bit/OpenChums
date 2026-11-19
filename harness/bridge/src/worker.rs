//! Sandboxed workers for the `builtin.exec` tool (E2, ADR-0040).
//!
//! On Linux a worker runs under the system bubblewrap with the restricted-read layout of the pinned
//! `linux-sandbox/src/bwrap.rs` (`create_bwrap_flags`, `create_filesystem_args`): an empty root, the
//! platform's read-only system folders, a minimal `/dev`, a fresh `/proc`, the task workspace as the
//! only writable path (the root and `/dev` are remounted read-only, so `/tmp` is not writable), and new user, PID, IPC and network namespaces with every capability dropped.
//! It has no network (not even the host's loopback), no credentials and a cleared environment. The
//! trusted model transport stays in the bridge process, outside the sandbox.
//!
//! Windows uses the pinned native PSEC runner. A failed host probe omits the built-in (E2).
#[cfg(not(windows))]
use std::process::Stdio;
use std::{path::Path, time::Duration};
#[cfg(windows)]
mod windows;

/// Bounds what a worker can return to the model.
pub const MAX_WORKER_OUTPUT: usize = 64 * 1024;
pub const WORKER_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug)]
pub struct WorkerSandbox {
    #[cfg(target_os = "linux")]
    bwrap: std::path::PathBuf,
    #[cfg(windows)]
    system: std::path::PathBuf,
}

#[derive(Debug, PartialEq)]
pub struct WorkerOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

/// Read-only system folders, as upstream's `LINUX_PLATFORM_DEFAULT_READ_ROOTS`.
#[cfg(target_os = "linux")]
const READ_ROOTS: &[&str] = &[
    "/bin",
    "/sbin",
    "/usr",
    "/etc",
    "/lib",
    "/lib64",
    "/nix/store",
    "/run/current-system/sw",
];

/// Only fixed system locations: the bridge's environment is cleared, and a `PATH` lookup would let
/// a writable folder substitute the sandbox itself.
#[cfg(target_os = "linux")]
const BWRAP: &[&str] = &["/usr/bin/bwrap", "/bin/bwrap"];

impl WorkerSandbox {
    /// The worker sandbox, if this host enforces it: bubblewrap must exist and a probe that needs
    /// every namespace must succeed.
    pub async fn detect() -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            for candidate in BWRAP {
                let sandbox = Self {
                    bwrap: candidate.into(),
                };
                if !sandbox.bwrap.is_file() {
                    continue;
                }
                let probe = std::env::temp_dir();
                let ran = sandbox
                    .run(&probe, &["true".into()], Duration::from_secs(10))
                    .await;
                if ran.exit_code == Some(0) {
                    return Some(sandbox);
                }
            }
            None
        }
        #[cfg(windows)]
        {
            windows::detect().await
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        None
    }

    /// The bubblewrap arguments for one command in `workspace`.
    #[cfg(target_os = "linux")]
    pub fn args(&self, workspace: &Path, argv: &[String]) -> Vec<std::ffi::OsString> {
        let mut args: Vec<std::ffi::OsString> = vec!["--new-session".into(), "--die-with-parent".into()];
        args.extend(["--tmpfs".into(), "/".into(), "--dev".into(), "/dev".into()]);
        for root in READ_ROOTS {
            let path = Path::new(root);
            match std::fs::symlink_metadata(path) {
                Ok(m) if m.file_type().is_symlink() => {
                    if let Ok(target) = std::fs::read_link(path) {
                        args.extend(["--symlink".into(), target.into(), path.into()]);
                    }
                }
                Ok(m) if m.is_dir() => args.extend(["--ro-bind".into(), path.into(), path.into()]),
                _ => {}
            }
        }
        args.extend(["--bind".into(), workspace.into(), workspace.into()]);
        args.extend([
            "--unshare-user".into(),
            "--unshare-pid".into(),
            "--unshare-ipc".into(),
        ]);
        args.extend(["--unshare-net".into(), "--proc".into(), "/proc".into()]);
        // The empty root and `/dev` are private tmpfs mounts. Left writable, a write to `/tmp` or
        // `/` would succeed inside the sandbox and vanish with it; read-only, it fails, so the
        // workspace is the only place a worker can write (ADR-0040). Device nodes stay usable.
        args.extend([
            "--remount-ro".into(),
            "/dev".into(),
            "--remount-ro".into(),
            "/".into(),
        ]);
        args.extend(["--chdir".into(), workspace.into(), "--clearenv".into()]);
        args.extend(["--setenv".into(), "PATH".into(), "/usr/bin:/bin".into()]);
        args.extend(["--setenv".into(), "HOME".into(), workspace.into()]);
        args.extend(["--cap-drop".into(), "ALL".into(), "--".into()]);
        args.extend(argv.iter().map(Into::into));
        args
    }

    /// Runs `argv` in the sandbox with the workspace as its folder. Output is bounded and the
    /// worker is killed at the deadline.
    pub async fn run(&self, workspace: &Path, argv: &[String], deadline: Duration) -> WorkerOutput {
        #[cfg(target_os = "linux")]
        {
            let spawned = tokio::process::Command::new(&self.bwrap)
                .args(self.args(workspace, argv))
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn();
            let Ok(child) = spawned else {
                return failed("The worker sandbox could not start.");
            };
            match tokio::time::timeout(deadline, child.wait_with_output()).await {
                Ok(Ok(output)) => WorkerOutput {
                    exit_code: output.status.code(),
                    stdout: bounded(&output.stdout),
                    stderr: bounded(&output.stderr),
                    timed_out: false,
                },
                Ok(Err(_)) => failed("The worker failed."),
                Err(_) => WorkerOutput {
                    exit_code: None,
                    stdout: String::new(),
                    stderr: String::new(),
                    timed_out: true,
                },
            }
        }
        #[cfg(windows)]
        {
            windows::run(self, workspace, argv, deadline)
                .await
                .unwrap_or_else(|| failed("The confined worker could not run."))
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (workspace, argv, deadline, Stdio::null());
            failed("No worker sandbox exists on this platform.")
        }
    }
}

fn failed(message: &str) -> WorkerOutput {
    WorkerOutput {
        exit_code: None,
        stdout: String::new(),
        stderr: message.into(),
        timed_out: false,
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn bounded(bytes: &[u8]) -> String {
    let end = bytes.len().min(MAX_WORKER_OUTPUT);
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}
