#![forbid(unsafe_code)]

//! `openchumsd [--home DIR] [--builtin-connectors DIR]`: run the daemon until SIGTERM or SIGINT, then shut
//! down gracefully. The home defaults to `$OPENCHUMS_HOME`, then `$HOME/.openchums`.
//!
//! Exit codes: 0 after a clean stop; 2 for an invalid command line, configuration or secret store; 3 when
//! another daemon holds the home; 1 for any other failure to start.
use openchums_daemon::*;
use openchums_util::SystemClock;
use serde_json::json;
use std::{path::PathBuf, sync::Arc};
#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};

struct Args {
    home: PathBuf,
    builtin_connectors: Option<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut home = std::env::var_os("OPENCHUMS_HOME").map(PathBuf::from);
    let mut builtin = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--home") => home = Some(args.next().ok_or("--home needs a directory")?.into()),
            Some("--builtin-connectors") => {
                builtin = Some(PathBuf::from(
                    args.next().ok_or("--builtin-connectors needs a directory")?,
                ))
            }
            _ => return Err(format!("unknown argument {}", a.to_string_lossy())),
        }
    }
    let home = match home {
        Some(h) => h,
        None => std::env::home_dir()
            .ok_or("set --home or OPENCHUMS_HOME")?
            .join(".openchums"),
    };
    Ok(Args {
        home,
        builtin_connectors: builtin,
    })
}

#[tokio::main]
async fn main() {
    let early = Logger::stderr(LogLevel::Info, Arc::new(SystemClock));
    let args = match parse_args() {
        Ok(a) => a,
        Err(message) => {
            early.error("daemon.failed", json!({"reason": "usage", "message": message}));
            std::process::exit(2);
        }
    };
    #[cfg(unix)]
    let signals = (signal(SignalKind::terminate()), signal(SignalKind::interrupt()));
    #[cfg(windows)]
    let signals = (
        tokio::signal::windows::ctrl_break(),
        tokio::signal::windows::ctrl_c(),
    );
    let (Ok(mut term), Ok(mut int)) = signals else {
        early.error(
            "daemon.failed",
            json!({"reason": "signals", "message": "signal handlers could not be installed"}),
        );
        std::process::exit(1);
    };
    let mut options = DaemonOptions::new(args.home);
    options.builtin_connectors = args.builtin_connectors;
    options.secrets_passphrase = std::env::var(SECRETS_PASSPHRASE_ENV).ok();
    let daemon = match Daemon::start(options).await {
        Ok(d) => d,
        Err(e) => {
            early.error(
                "daemon.failed",
                json!({"reason": format!("{:?}", e.kind).to_lowercase(), "message": e.message}),
            );
            std::process::exit(e.exit_code());
        }
    };
    let signal_name = tokio::select! {
        _ = term.recv() => if cfg!(windows) { "CTRL_BREAK" } else { "SIGTERM" },
        _ = int.recv() => if cfg!(windows) { "CTRL_C" } else { "SIGINT" },
    };
    daemon.log.info("daemon.signal", json!({"signal": signal_name}));
    daemon.shutdown().await;
}
