//! The connector binary over standard MCP stdio, with an official-SDK client (§11.4).
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, ClientCapabilities, ClientConfig, Implementation},
};
use serde_json::{Value, json};
use std::{fs, process::Stdio};

#[tokio::test]
async fn the_binary_serves_its_tools_over_stdio() {
    let temp = tempfile::tempdir().unwrap();
    let granted = temp.path().join("granted");
    fs::create_dir_all(&granted).unwrap();
    fs::write(granted.join("in.csv"), "x,y\n").unwrap();
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_openchums-connector-files"))
        .env_clear()
        .env("FOLDERS", json!([granted]).to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (stdout, stdin) = (child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let client = ClientConfig::new(ClientCapabilities::default(), Implementation::new("test", "0"))
        .serve((stdout, stdin))
        .await
        .unwrap();
    let mut names: Vec<String> = client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    names.sort();
    assert_eq!(names, ["create", "list", "overwrite", "read", "stage"]);
    let call = |name: &str, args: Value| {
        CallToolRequestParams::new(name.to_owned()).with_arguments(args.as_object().unwrap().clone())
    };
    let out = |r: rmcp::model::CallToolResult| serde_json::to_value(r).unwrap();
    let path = granted.join("in.csv").display().to_string();
    let staged = out(client
        .call_tool(call("stage", json!({"path": path})))
        .await
        .unwrap());
    assert_eq!(staged["content"][1]["type"], "resource");
    assert_eq!(staged["content"][1]["resource"]["mimeType"], "text/csv");
    assert_eq!(staged["content"][1]["resource"]["blob"], "eCx5Cg==");
    let new = granted.join("out.txt").display().to_string();
    let created = out(client
        .call_tool(call("create", json!({"path": new, "content": "done"})))
        .await
        .unwrap());
    assert_eq!(created["structuredContent"]["status"], "created");
    let again = out(client
        .call_tool(call("create", json!({"path": new, "content": "other"})))
        .await
        .unwrap());
    assert_eq!(again["isError"], true);
    let replaced = out(client
        .call_tool(call("overwrite", json!({"path": new, "content": "other"})))
        .await
        .unwrap());
    assert_eq!(replaced["structuredContent"]["status"], "overwritten");
    assert_eq!(fs::read_to_string(granted.join("out.txt")).unwrap(), "other");
    let outside = out(client
        .call_tool(call("read", json!({"path": "/etc/hostname"})))
        .await
        .unwrap());
    assert_eq!(outside["isError"], true);
    client.cancel().await.unwrap();
}
