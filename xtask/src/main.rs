#![forbid(unsafe_code)]

use std::{
    env,
    process::{Command, ExitCode},
};

fn run() -> Result<(), String> {
    let args: Vec<_> = env::args().skip(1).collect();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    if args.first().is_some_and(|arg| arg == "check-commits") {
        return xtask::commits::check_args(root, &args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "gen") {
        return xtask::schema_docs::check_args(root, &args[1..]);
    }
    if let [cmd, checkout] = args.as_slice()
        && cmd == "source-spike"
    {
        return xtask::source_spike::verify(std::path::Path::new(checkout));
    }
    if args.first().is_some_and(|arg| arg == "connector-dev") {
        return xtask::connector_dev::run_args(&args[1..]);
    }
    if args == ["check-connector-boundary"] {
        return xtask::connector_boundary::sc_21_check(root);
    }
    if args == ["deps"] {
        return xtask::deps::check_workspace(root);
    }
    if args != ["check"] {
        return Err("usage: cargo xtask <check|deps|gen|check-commits|source-spike|connector-dev|check-connector-boundary>".into());
    }
    xtask::deps::check_workspace(root)?;
    xtask::schema_docs::generate(root, true)?;
    for directory in [root.to_owned(), root.join("harness")] {
        check_rust(&directory)?;
    }
    xtask::connector_boundary::sc_21_check(root)
}

fn check_rust(directory: &std::path::Path) -> Result<(), String> {
    for args in [
        vec!["fmt", "--all", "--check"],
        vec![
            "clippy",
            "--locked",
            "--workspace",
            "--all-targets",
            // Lints test-only feature code too, such as the bridge's synthetic transport.
            "--all-features",
            "--",
            "-D",
            "warnings",
        ],
        vec!["build", "--locked", "--workspace"],
        vec!["test", "--locked", "--workspace"],
    ] {
        eprintln!("+ {}: cargo {}", directory.display(), args.join(" "));
        let status = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
            .current_dir(directory)
            .args(&args)
            .env("CARGO_NET_OFFLINE", "true")
            .status()
            .map_err(|e| format!("could not run cargo: {e}"))?;
        if !status.success() {
            return Err(format!("cargo {} failed ({status})", args.join(" ")));
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
