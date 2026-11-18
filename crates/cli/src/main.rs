#![forbid(unsafe_code)]
//! `openchums`: the command-line client (SPEC §15.3, ADR-0031). `openchums help` lists the commands.
#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut out = std::io::stdout();
    if let Err(e) = openchums_cli::run(&args, openchums_cli::Env::from_process(), &mut out).await {
        eprintln!("openchums: {}", e.message);
        std::process::exit(e.code);
    }
}
