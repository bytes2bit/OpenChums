#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let harness = match args.as_slice() {
        [stdio] if stdio == "--stdio" => openchums_bridge::Harness::signed_out(),
        #[cfg(feature = "synthetic")]
        [stdio, flag, addr] if stdio == "--stdio" && flag == "--synthetic-responses" => {
            match synthetic(addr) {
                Some(harness) => harness,
                None => {
                    eprintln!("Expected a loopback address for the synthetic Responses server.");
                    return ExitCode::FAILURE;
                }
            }
        }
        _ => {
            eprintln!("Expected --stdio.");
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

/// A bridge signed in with synthetic credentials against a loopback Responses server.
#[cfg(feature = "synthetic")]
fn synthetic(addr: &std::ffi::OsStr) -> Option<openchums_bridge::Harness> {
    let addr = addr.to_str()?.parse().ok()?;
    let client = codex_api::responses_client::ResponsesClient::loopback(
        addr,
        "synthetic-access-token",
        "synthetic-account",
    )
    .ok()?;
    Some(openchums_bridge::Harness::with_client(client))
}
