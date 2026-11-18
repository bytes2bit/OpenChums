#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let harness = match args.as_slice() {
        [stdio] if stdio == "--stdio" => openchums_bridge::Harness::signed_out(),
        // Refresh the runtime's credentials once before first use (the live check, S-085).
        [stdio, refresh] if stdio == "--stdio" && refresh == "--refresh-first" => {
            openchums_bridge::Harness::signed_out().refresh_first()
        }
        #[cfg(feature = "synthetic")]
        [stdio, flag, addr]
            if stdio == "--stdio" && (flag == "--synthetic-responses" || flag == "--synthetic-account") =>
        {
            match synthetic(addr, flag == "--synthetic-responses") {
                Some(harness) => harness,
                None => {
                    eprintln!("Expected a loopback address for the synthetic Responses server.");
                    return ExitCode::FAILURE;
                }
            }
        }
        _ => {
            eprintln!("Expected --stdio, optionally followed by --refresh-first.");
            return ExitCode::FAILURE;
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(_) => {
            eprintln!("The engine bridge could not start its runtime.");
            return ExitCode::FAILURE;
        }
    };
    let served = runtime.block_on(openchums_bridge::serve(
        tokio::io::stdin(),
        tokio::io::stdout(),
        harness,
    ));
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Engine bridge connection closed after a protocol or I/O error.");
            ExitCode::FAILURE
        }
    }
}

/// A bridge whose model, catalog and sign-in paths go to a synthetic loopback server:
/// `--synthetic-responses` starts signed in with synthetic tokens, `--synthetic-account` signed out.
#[cfg(feature = "synthetic")]
fn synthetic(addr: &std::ffi::OsStr, signed_in: bool) -> Option<openchums_bridge::Harness> {
    let addr: std::net::SocketAddr = addr.to_str()?.parse().ok()?;
    addr.ip()
        .is_loopback()
        .then(|| openchums_bridge::Harness::loopback(addr, signed_in))
}
