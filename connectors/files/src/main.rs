#![forbid(unsafe_code)]

//! `openchums-connector-files`: the Files connector over stdio (ADR-0021).
use openchums_connector_files::{Files, serve_stdio};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let files = match Files::from_env() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("openchums-connector-files: {e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = serve_stdio(files).await {
        eprintln!("openchums-connector-files: {e}");
        std::process::exit(1);
    }
}
