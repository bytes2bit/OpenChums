//! Usage metering end to end (SPEC §15.2, S-092): what a model response reports (token counters, the model
//! the provider served, its quota windows) reaches the stored usage record and `runtime.usage`, held to
//! the published Client API schema.
mod common;
use common::*;
use openchums_engine::*;
use openchums_protocol::*;
use serde_json::json;
use std::{sync::Arc, time::Duration};

#[tokio::test]
async fn s_092_a_turns_counters_served_model_and_quota_reach_the_usage_report() {
    let engine = FakeEngine::new(FakeEngineOptions {
        script: Arc::new(|_: &TurnInput, _: &FakeTurnContext| {
            vec![
                FakeStep::Served {
                    usage: serde_json::from_value(json!({"inputTokens": 100, "cachedInputTokens": 40,
                        "cacheWriteTokens": 60, "outputTokens": 10, "reasoningTokens": 5}))
                    .unwrap(),
                    served_model: Some("gpt-6-luna-2026-11".into()),
                    quota: Some(
                        serde_json::from_value(json!({"limits": [{"limitId": "codex",
                            "primary": {"usedPercent": 12.5, "windowMinutes": 300,
                                "resetsAt": 1_795_000_000_000u64}}]}))
                        .unwrap(),
                    ),
                },
                FakeStep::Say("Hello.".into()),
            ]
        }),
        ..Default::default()
    });
    let l = local_daemon(move |o| o.engine = Some(Arc::new(engine))).await;
    let mut c = l.client().await;
    let chum = c
        .call(
            "chum.create",
            json!({"name": "Ledger", "timezone": "Europe/Paris", "locale": "fr-FR"}),
        )
        .await["id"]
        .clone();
    c.call("events.subscribe", json!({"chumId": chum, "afterSeq": 0}))
        .await;
    c.call("conversation.send", json!({"chumId": chum, "text": "Hi"}))
        .await;
    for _ in 0..200 {
        if !l.daemon.repos.usage.list(&Default::default()).unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let report = c.call("runtime.usage", json!({"chumId": chum})).await;
    // Cache reads and writes are parts of the 100 input tokens and reasoning of the 10 output: 110 in all.
    assert_eq!(report["totals"]["tokens"], 110, "{report:#}");
    assert_eq!(report["totals"]["reasoningTokens"], 5);
    let record = &report["records"][0];
    assert_eq!(record["servedModelId"], "gpt-6-luna-2026-11");
    assert_eq!(
        record["inputTokens"],
        json!({"availability": "provider", "value": 0})
    );
    assert_eq!(record["cacheReadTokens"]["value"], 40);
    assert_eq!(record["cacheWriteTokens"]["value"], 60);
    let group = &report["groups"][0];
    assert_eq!(group["modelId"], "gpt-6-luna");
    assert_eq!(group["servedModels"], json!(["gpt-6-luna-2026-11"]));
    assert_eq!(group["tokens"], 110);
    assert_eq!(
        group["reasoning"],
        json!({"value": 5, "providerTurns": 1, "estimatedTurns": 0, "unavailableTurns": 0})
    );
    assert_eq!(report["quota"]["limits"][0]["primary"]["usedPercent"], 12.5);
    // ADR-0051: the record names its continuation by its opaque key and marks the cold start.
    assert!(record["continuationKey"].as_str().unwrap().starts_with("oc_"));
    assert_eq!(record["cacheBoundary"], "new_continuation");
    assert_eq!(group["coldTurns"], 1);
    assert_eq!(report["quotaReportedAt"], record["recordedAt"]);
    l.stop().await;
}
