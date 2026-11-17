//! How the runtime launches or reaches a connector (ADR-0018). This is OpenChums' lifecycle interface,
//! outside MCP: the process environment is cleared and carries only what the runtime gives it.
use crate::errors::envelope;
use openchums_core::PortResult;
use openchums_protocol::*;
use serde_json::Value;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// Configuration keys the launch environment uses itself; manifests may not declare them.
pub const RESERVED_CONFIG_KEYS: [&str; 4] = ["path", "home", "tmpdir", "lang"];

/// Where a connector's MCP server is. Debug output never shows environment values or credentials.
#[derive(Clone)]
pub enum LaunchPlan {
    Stdio {
        program: PathBuf,
        args: Vec<String>,
        cwd: PathBuf,
        env: Vec<(String, String)>,
    },
    StreamableHttp {
        url: String,
        bearer: Option<String>,
    },
}

impl std::fmt::Debug for LaunchPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LaunchPlan::Stdio {
                program,
                args,
                cwd,
                env,
            } => f
                .debug_struct("Stdio")
                .field("program", program)
                .field("args", args)
                .field("cwd", cwd)
                .field("env", &env.iter().map(|(k, _)| k).collect::<Vec<_>>())
                .finish(),
            LaunchPlan::StreamableHttp { url, bearer } => f
                .debug_struct("StreamableHttp")
                .field("url", url)
                .field("bearer", &bearer.as_ref().map(|_| "[REDACTED]"))
                .finish(),
        }
    }
}

/// Everything needed to launch one connector.
pub struct LaunchInputs<'a> {
    pub manifest: &'a ConnectorManifest,
    pub config: &'a JsonObject,
    pub secrets: &'a JsonObject,
    pub auth: Option<String>,
    /// The installed package directory, for `./` commands.
    pub package_dir: &'a Path,
    /// The connector's writable state directory: working directory, `HOME` and `TMPDIR`.
    pub state_dir: &'a Path,
    /// The daemon's `PATH`, passed on so bare program names resolve.
    pub path: Option<OsString>,
}

fn env_value(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub fn launch_plan(i: LaunchInputs<'_>) -> PortResult<LaunchPlan> {
    let unusable = || {
        envelope(
            ErrorCode::FailedPrecondition,
            format!("Connector {} has no usable launch configuration.", i.manifest.id),
        )
    };
    let launch = i.manifest.launch.as_ref().ok_or_else(unusable)?;
    match launch.transport {
        McpTransport::Stdio => {
            let command = launch.command.as_ref().ok_or_else(unusable)?.as_str();
            let program = match command.strip_prefix("./") {
                Some(rel) => i.package_dir.join(rel),
                None => PathBuf::from(command),
            };
            let mut env = vec![];
            if let Some(path) = &i.path {
                env.push(("PATH".to_owned(), path.to_string_lossy().into_owned()));
            }
            env.push(("HOME".into(), i.state_dir.display().to_string()));
            env.push(("TMPDIR".into(), i.state_dir.join("tmp").display().to_string()));
            env.push(("LANG".into(), "C.UTF-8".into()));
            for (key, value) in i.config.iter().chain(i.secrets.iter()) {
                if !RESERVED_CONFIG_KEYS.contains(&key.as_str()) {
                    env.push((key.to_ascii_uppercase(), env_value(value)));
                }
            }
            Ok(LaunchPlan::Stdio {
                program,
                args: launch.args.iter().map(|a| a.as_str().to_owned()).collect(),
                cwd: i.state_dir.to_path_buf(),
                env,
            })
        }
        McpTransport::StreamableHttp => Ok(LaunchPlan::StreamableHttp {
            url: launch.url.as_ref().ok_or_else(unusable)?.as_str().to_owned(),
            bearer: i.auth,
        }),
    }
}
