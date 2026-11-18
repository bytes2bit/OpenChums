#![forbid(unsafe_code)]

//! Stands in for an engine bridge to show what a child process receives: it writes its argument list,
//! environment variable names and working directory as JSON to the file named by its last argument,
//! then exits without speaking the bridge protocol.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let keys: Vec<String> = std::env::vars_os()
        .filter_map(|(k, _)| k.into_string().ok())
        .collect();
    let cwd = std::env::current_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_default();
    let report = serde_json::json!({"args": args, "keys": keys, "cwd": cwd});
    std::fs::write(args.last().expect("output file"), report.to_string()).expect("report written");
}
