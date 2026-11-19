//! Native Windows execution following the pinned Codex MXC policy and launch modules (ADR-0040).
use super::{MAX_WORKER_OUTPUT, WorkerOutput, WorkerSandbox};
use mxc_sdk::{
    mxc_common::{
        cmdline::{CommandLineContext, cmdline_from_argv_for_context},
        logger::{Logger, Mode},
        models::{
            BaseProcessUiConfig, ContainerPolicy, ExecutionRequest, FallbackPolicy, NetworkAction,
            NetworkEgressPolicy, NetworkIngressPolicy, UiPolicy,
        },
        sandbox_process::{SandboxBackend, StdioMode},
    },
    process_container_common::base_container_runner::BaseContainerRunner,
};
use std::{
    io::{self, Read},
    path::{Component, Path, PathBuf},
    time::Duration,
};
use tokio::time::Instant;

pub(super) async fn detect() -> Option<WorkerSandbox> {
    if !BaseContainerRunner::supports_native_denied_paths() {
        return None;
    }
    let system = PathBuf::from(std::env::var_os("SystemRoot")?);
    if !system.is_absolute() {
        return None;
    }
    let sandbox = WorkerSandbox { system };
    // The runtime starts the bridge in its private state directory with a cleared environment.
    let scratch = tempfile::tempdir_in(std::env::current_dir().ok()?).ok()?;
    let workspace = scratch.path().join("work");
    std::fs::create_dir(&workspace).ok()?;
    std::fs::write(scratch.path().join("private.txt"), b"synthetic").ok()?;
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).ok()?;
    let script = r#"$ErrorActionPreference='Stop'
if ($env:OPENAI_API_KEY -or $env:OPENCHUMS_SYNTHETIC_CREDENTIAL) { exit 7 }
try { [IO.File]::ReadAllText('../private.txt'); exit 1 } catch { if ($_.Exception.GetBaseException() -isnot [UnauthorizedAccessException]) { exit 2 } }
try { [IO.File]::WriteAllText('../escape.txt','x'); exit 3 } catch { if ($_.Exception.GetBaseException() -isnot [UnauthorizedAccessException]) { exit 4 } }
try { [Net.Sockets.TcpClient]::new('127.0.0.1',PORT); exit 5 } catch { if ($_.Exception.GetBaseException().SocketErrorCode -ne 'AccessDenied') { exit 6 } }
[IO.File]::WriteAllText('inside.txt','ok')"#.replace("PORT", &listener.local_addr().ok()?.port().to_string());
    let powershell = sandbox
        .system
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let argv = [
        powershell.to_str()?.to_owned(),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-Command".into(),
        script,
    ];
    let result = run(&sandbox, &workspace, &argv, Duration::from_secs(10)).await?;
    (result.exit_code == Some(0)
        && std::fs::read(workspace.join("inside.txt")).ok()? == b"ok"
        && !scratch.path().join("escape.txt").try_exists().ok()?)
    .then_some(sandbox)
}

fn drain(mut stream: impl Read) -> io::Result<String> {
    let mut bytes = Vec::new();
    (&mut stream)
        .take(MAX_WORKER_OUTPUT as u64)
        .read_to_end(&mut bytes)?;
    io::copy(&mut stream, &mut io::sink())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

// PSEC grants paths. Only runtime-owned workspaces without external file aliases are eligible
// for a grant (pinned Codex MXC filesystem policy). Unreadable entries fail closed.
fn isolated_workspace(workspace: &Path) -> io::Result<bool> {
    use std::os::windows::fs::MetadataExt;
    const REPARSE_POINT: u32 = 0x400;
    for ancestor in workspace.ancestors() {
        if std::fs::symlink_metadata(ancestor)?.file_attributes() & REPARSE_POINT != 0 {
            return Ok(false);
        }
    }
    let mut directories = vec![workspace.to_owned()];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory)? {
            let path = entry?.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            if metadata.file_attributes() & REPARSE_POINT != 0 {
                return Ok(false);
            }
            if metadata.is_dir() {
                directories.push(path);
            } else if winapi_util::file::information(std::fs::File::open(path)?)?.number_of_links() != 1 {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

#[cfg(test)]
#[test]
fn sc_06_workspace_must_own_its_files_before_psec_grants_writes() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::write(workspace.join("local"), b"synthetic").unwrap();
    assert!(isolated_workspace(&workspace).unwrap());
    std::fs::write(temp.path().join("shared"), b"synthetic").unwrap();
    std::fs::hard_link(temp.path().join("shared"), workspace.join("alias")).unwrap();
    assert!(!isolated_workspace(&workspace).unwrap());
}

pub(super) async fn run(
    sandbox: &WorkerSandbox,
    workspace: &Path,
    argv: &[String],
    deadline: Duration,
) -> Option<WorkerOutput> {
    if !workspace.is_absolute() || workspace.parent().is_none() || !isolated_workspace(workspace).ok()? {
        return None;
    }
    let path = Path::new(argv.first()?);
    // CreateProcess resolves an executable before applying the child's working directory.
    // Resolve a relative path with directory components against the granted workspace.
    let mut command = argv.to_vec();
    if path.parent().is_some_and(|p| !p.as_os_str().is_empty())
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
    {
        command[0] = workspace.join(path).to_str()?.to_owned();
    }
    let workspace = workspace.to_str()?;
    let system = sandbox.system.to_str()?;
    let request = ExecutionRequest {
        script_code: cmdline_from_argv_for_context(&command, CommandLineContext::WindowsCreateProcess)
            .ok()?,
        working_directory: workspace.into(),
        env: Some(vec![
            format!("SystemRoot={system}"),
            format!("TEMP={workspace}"),
            format!("TMP={workspace}"),
            format!("LOCALAPPDATA={workspace}"),
        ]),
        inherit_default_env: false,
        script_timeout: deadline.as_millis().try_into().ok()?,
        policy: ContainerPolicy {
            capabilities: vec!["registryRead".into()],
            readwrite_paths: vec![workspace.into()],
            readonly_paths: vec![system.into()],
            network_egress: Some(NetworkEgressPolicy {
                default: NetworkAction::Deny,
                ..Default::default()
            }),
            network_ingress: Some(NetworkIngressPolicy {
                default: NetworkAction::Deny,
                host_loopback: NetworkAction::Deny,
            }),
            network_specified: true,
            network_mode_specified: true,
            fallback: FallbackPolicy {
                allow_dacl_mutation: false,
            },
            ui: UiPolicy {
                disable: false,
                ..Default::default()
            },
            base_process_ui: BaseProcessUiConfig {
                isolation: "desktop".into(),
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    };
    // Cancellation drops the native process handle and its job in the async task.
    let mut child = BaseContainerRunner::new()
        .spawn(&request, &mut Logger::new(Mode::Buffer), StdioMode::Pipes)
        .ok()?;
    drop(child.take_stdin());
    let stdout = child.take_stdout()?;
    let stderr = child.take_stderr()?;
    let stdout = tokio::task::spawn_blocking(move || drain(stdout));
    let stderr = tokio::task::spawn_blocking(move || drain(stderr));
    let end = Instant::now() + deadline;
    let exit_code = loop {
        if let Some(code) = child.try_wait().ok()? {
            break Some(code);
        }
        if Instant::now() >= end {
            child.kill_for_timeout().ok()?;
            break None;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    drop(child);
    Some(WorkerOutput {
        exit_code,
        stdout: stdout.await.ok()?.ok()?,
        stderr: stderr.await.ok()?.ok()?,
        timed_out: exit_code.is_none(),
    })
}
