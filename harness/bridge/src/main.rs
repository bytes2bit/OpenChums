#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    if std::env::args_os().skip(1).ne(["--stdio"]) {
        eprintln!("Expected --stdio.");
        return ExitCode::FAILURE;
    }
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
        openchums_bridge::Harness::signed_out(),
    ));
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Engine bridge connection closed after a protocol or I/O error.");
            ExitCode::FAILURE
        }
    }
}
