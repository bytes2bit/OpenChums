#![forbid(unsafe_code)]
use openchums_protocol::*;
use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

fn bridge(input: &[u8]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_openchums-bridge"));
    command.arg("--stdio").env_clear();
    #[cfg(windows)]
    command.env("SystemRoot", std::env::var_os("SystemRoot").unwrap());
    let mut child = command
        .env("PATH", "")
        .env("OPENAI_API_KEY", "synthetic-unused-key")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn request(id: u32, body: &str) -> Vec<u8> {
    let text = format!(r#"{{"requestId":{id},"version":1,"body":{body}}}"#);
    let mut bytes = (text.len() as u32).to_be_bytes().to_vec();
    bytes.extend(text.as_bytes());
    bytes
}

#[test]
fn sc_27_headless_process_negotiates_with_empty_path_and_no_account() {
    let mut input = request(7, r#"{"op":"capabilities"}"#);
    input.extend(request(9, r#"{"op":"close","sessionId":"ses_000001"}"#));
    let output = bridge(&input);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let mut bytes = output.stdout.as_slice();
    for expected in [7, 9] {
        let header = bytes[..4].try_into().unwrap();
        let length = bridge_body_length(header).unwrap();
        let (body, rest) = bytes[4..].split_at(length);
        let reply = BridgeFrame::<BridgeReply>::decode(header, body).unwrap();
        assert_eq!(reply.request_id.get(), expected);
        match (expected, reply.body) {
            (7, BridgeReply::Capabilities { capabilities: c }) => {
                assert_eq!(
                    c.auth,
                    EngineAuth {
                        method: AuthMethod::Chatgpt,
                        state: AuthState::SignedOut
                    }
                );
                assert!(c.models.is_empty());
                // The process reports what this host enforces, even with an empty PATH (E2).
                let host = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(openchums_bridge::worker::WorkerSandbox::detect())
                    .is_some();
                assert_eq!(c.sandbox.workers_enforced, host);
                #[cfg(target_os = "linux")]
                assert!(host, "Linux test hosts need the worker sandbox");
                assert_eq!(c.cache.prompt_cache_key, Support::Unverified);
            }
            (9, BridgeReply::Error { error }) => assert_eq!(error.code(), ErrorCode::NotFound),
            _ => panic!("unexpected bridge reply"),
        }
        bytes = rest;
    }
    assert!(bytes.is_empty());
}

#[test]
fn inv_05_corrupt_partial_and_oversize_frames_terminate_without_echoing_input() {
    let bad = request(1, r#"{"op":"unknown","detail":"synthetic-secret"}"#);
    for input in [
        bad.as_slice(),
        &bad[..bad.len() - 1],
        &[0, 0],
        &[255, 255, 255, 255],
        &[0, 0, 0, 0],
    ] {
        let output = bridge(input);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap().trim(),
            "Engine bridge connection closed after a protocol or I/O error."
        );
    }
}

#[test]
fn inv_18_start_requires_chatgpt_even_with_an_environment_api_key() {
    let input = request(
        1,
        r#"{"op":"start","spec":{"sessionId":"ses_000001","chumId":"chum_000001","kind":"conversation","model":{"family":"luna","modelId":"gpt-6-luna","effort":"low"},"prefix":{"text":"test","hash":"0000000000000000000000000000000000000000000000000000000000000000"},"gateway":{"url":"http://127.0.0.1:1","token":"synthetic-gateway-token"},"workspaceDir":"test"}}"#,
    );
    let output = bridge(&input);
    assert!(output.status.success());
    let reply =
        BridgeFrame::<BridgeReply>::decode(output.stdout[..4].try_into().unwrap(), &output.stdout[4..])
            .unwrap();
    let BridgeReply::Error { error } = reply.body else {
        panic!("signed-out session accepted")
    };
    assert_eq!(error.blocked_reason(), Some(BlockedReason::AuthRequired));
}

#[test]
fn inv_18_only_a_synthetic_build_accepts_the_synthetic_transport() {
    let output = Command::new(env!("CARGO_BIN_EXE_openchums-bridge"))
        .args(["--stdio", "--synthetic-responses", "127.0.0.1:1"])
        .env_clear()
        .stdin(Stdio::null())
        .output()
        .unwrap();
    if cfg!(feature = "synthetic") {
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
    } else {
        assert!(!output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "Expected --stdio, optionally followed by --refresh-first.\n"
        );
    }
}

#[test]
fn the_release_bridge_takes_refresh_first_only_after_stdio() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_openchums-bridge"))
            .args(args)
            .env_clear()
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    // Closed input at a frame boundary is a clean exit.
    assert!(run(&["--stdio", "--refresh-first"]).status.success());
    for args in [
        &["--refresh-first"][..],
        &["--refresh-first", "--stdio"],
        &["--stdio", "--refresh-first", "--refresh-first"],
    ] {
        assert!(!run(args).status.success(), "{args:?}");
    }
}
