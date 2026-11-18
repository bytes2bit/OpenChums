//! S-082: the composed daemon runs conversations on the real bridge process (ADR-0039). The bridge
//! is the test-only synthetic build streaming from a scripted loopback Responses server; its tools
//! are the daemon's own session gateway. Offline: no account, network or `codex`.
mod common;

use common::*;
use openchums_client_sdk::Client;
use openchums_engine::{BridgeConfig, BridgeEngine};
use openchums_protocol::*;
use openchums_testkit::bridge::*;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc, time::Duration};

fn bridge_engine(home: &Path, responses: &SyntheticResponses) -> Arc<BridgeEngine> {
    Arc::new(BridgeEngine::new(BridgeConfig {
        program: synthetic_bridge(),
        extra_args: synthetic_args(responses.addr),
        state_dir: home.join("engine/harness"),
    }))
}

/// Replies `Re: <message>`, first asking the gateway for `chum.memory.search` when the message says `look`.
fn responder() -> Responder {
    Arc::new(|request: &Value| {
        let text = last_user_text(request);
        let called = request["input"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["type"] == "function_call_output");
        if text.contains("tally") && !called {
            let command = json!({"command": ["sh", "-c", "echo ran > marker.txt"]});
            return Reply::Events(function_call("call-2", "builtin__exec", command));
        }
        if text.contains("look") && !called {
            return Reply::Events(function_call(
                "call-1",
                "chum__memory__search",
                json!({"query":"report"}),
            ));
        }
        Reply::Events(answer(&format!(
            "Re: {}",
            text.lines().last().unwrap_or_default()
        )))
    })
}

async fn chat(c: &Client, chum: &ChumId, text: &str, replies: usize) -> Vec<String> {
    c.call::<ConversationSend>(ConversationSendParams {
        chum_id: chum.clone(),
        text: Text::new(text).unwrap(),
        task_id: None,
    })
    .await
    .unwrap();
    for _ in 0..400 {
        let history = c
            .call::<ConversationHistoryMethod>(serde_json::from_value(json!({"chumId": chum})).unwrap())
            .await
            .unwrap();
        let texts: Vec<String> = history
            .messages
            .iter()
            .map(|m| {
                serde_json::to_value(&m.content).unwrap()["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect();
        if history
            .messages
            .iter()
            .filter(|m| m.role == MessageRole::Chum)
            .count()
            >= replies
        {
            return texts;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no reply from the Chum");
}

#[tokio::test(flavor = "multi_thread")]
async fn e5_a_conversation_runs_on_the_bridge_and_continues_after_a_restart_from_runtime_state() {
    let responses = SyntheticResponses::start(responder()).await;
    let mut home = None;
    let l = local_daemon(|o| {
        home = Some(o.home.clone());
        o.engine = Some(bridge_engine(&o.home, &responses));
    })
    .await;
    let home = home.unwrap();
    let c = l.sdk().await;
    let chum = c
        .call::<ChumCreate>(ChumCreateParams {
            name: Text::new("Ledger").unwrap(),
            timezone: TimeZone::new("Europe/Paris").unwrap(),
            locale: Locale::new("en-GB").unwrap(),
            appearance: None,
        })
        .await
        .unwrap()
        .id;
    let texts = chat(&c, &chum, "Please look around.", 1).await;
    assert_eq!(texts, ["Please look around.", "Re: Please look around."]);
    // The model's call went through the daemon's session gateway and its answer came back.
    let requests = responses.requests();
    assert_eq!(requests.len(), 2);
    let output = requests[1]["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["type"] == "function_call_output")
        .unwrap();
    assert!(
        !output["output"].as_str().unwrap().contains("Unknown tool"),
        "{output}"
    );
    assert!(
        requests[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "chum__memory__search")
    );
    // E4: the turn's two requests are recorded as one turn with their summed counters; the cache
    // write count no request reported stays unmeasured.
    let usage = c
        .call::<RuntimeUsage>(serde_json::from_value(json!({"chumId": chum})).unwrap())
        .await
        .unwrap();
    assert_eq!(usage.totals.turns.get(), 1);
    assert_eq!(usage.totals.cache_read_tokens.get(), 4);
    assert_eq!(usage.totals.reasoning_tokens.get(), 1);
    assert!(!usage.totals.estimated);
    assert_eq!(usage.totals.unmeasured, ["cacheWriteTokens"]);
    let record = serde_json::to_value(&usage.records[0]).unwrap();
    // Stored input is the uncached part: 8 + 10 reported, less 4 read from cache (§15.2).
    assert_eq!(
        record["inputTokens"],
        json!({"availability":"provider","value":14})
    );
    assert_eq!(
        record["outputTokens"],
        json!({"availability":"provider","value":3})
    );
    c.close().await;

    // Restart: a new daemon and a new bridge process. Nothing of the old bridge session survives,
    // and the conversation continues from the runtime's store.
    let l = l
        .restart(|o| o.engine = Some(bridge_engine(&home, &responses)))
        .await;
    let c = l.sdk().await;
    let texts = chat(&c, &chum, "And now?", 2).await;
    assert_eq!(
        texts,
        [
            "Please look around.",
            "Re: Please look around.",
            "And now?",
            "Re: And now?"
        ]
    );
    let requests = responses.requests();
    let after = &requests[2];
    for key in ["previous_response_id", "service_tier", "prompt_cache_key"] {
        assert!(after.get(key).is_none(), "{key}");
    }
    assert_eq!(after["store"], false);
    c.close().await;
    l.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_configured_bridge_is_the_engine_and_reports_its_sign_in_state() {
    let program = synthetic_bridge();
    let l = local_daemon(|o| {
        std::fs::create_dir_all(&o.home).unwrap();
        std::fs::write(
            o.home.join("config.toml"),
            format!("[engine]\nbridge = {:?}\n", program.display().to_string()),
        )
        .unwrap();
    })
    .await;
    let c = l.sdk().await;
    let health = c.call::<RuntimeHealth>(NoParams {}).await.unwrap();
    let checks = serde_json::to_value(&health).unwrap()["checks"].clone();
    let find = |name: &str| {
        checks
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .cloned()
            .unwrap()
    };
    assert!(
        find("engine")["detail"].as_str().unwrap().contains("codex"),
        "{checks}"
    );
    assert_ne!(find("auth")["status"], "ok", "{checks}");
    assert!(l.daemon.home.engine_state.is_dir());
    c.close().await;
    l.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn e3_the_runtime_answers_worker_approvals_and_by_default_nothing_runs() {
    let responses = SyntheticResponses::start(responder()).await;
    let l = local_daemon(|o| o.engine = Some(bridge_engine(&o.home, &responses))).await;
    let c = l.sdk().await;
    let chum = c
        .call::<ChumCreate>(ChumCreateParams {
            name: Text::new("Ledger").unwrap(),
            timezone: TimeZone::new("Europe/Paris").unwrap(),
            locale: Locale::new("en-GB").unwrap(),
            appearance: None,
        })
        .await
        .unwrap()
        .id;
    let texts = chat(&c, &chum, "Please run the tally.", 1).await;
    assert_eq!(texts[1], "Re: Please run the tally.");
    let requests = responses.requests();
    let output = requests[1]["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["type"] == "function_call_output")
        .unwrap()["output"]
        .clone();
    // Built-in workers need the runtime's approval (ADR-0040), which it withholds by default.
    assert_eq!(output, "The runtime declined to run this command.");
    let workspace = l.daemon.home.chums.join(chum.as_str()).join("workspace");
    assert!(!workspace.join("marker.txt").exists());
    c.close().await;
    l.stop().await;
}
