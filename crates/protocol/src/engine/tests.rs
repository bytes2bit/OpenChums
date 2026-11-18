use super::*;
use serde_json::json;
#[test]
fn accepts_well_formed_turn_event_stream() {
    for e in [
        json!({"type":"text_delta","text":"Ch"}),
        json!({"type":"tool_activity","callId":"c1","tool":"files.read","phase":"started"}),
        json!({"type":"approval_request","requestId":"r1","kind":"exec","summary":"run script"}),
        json!({"type":"usage","model":{"family":"luna","modelId":"gpt-luna-6","effort":"medium"},"usage":{"inputTokens":10,"outputTokens":2}}),
        json!({"type":"turn_end","status":"failed","failure":{"kind":"usage_limit","resetsAt":1}}),
    ] {
        let x: EngineEvent = serde_json::from_value(e.clone()).unwrap();
        assert_eq!(serde_json::to_value(x).unwrap(), e);
    }
}
#[test]
fn rejects_unknown_events_and_malformed_usage() {
    for e in [
        json!({"type":"approve_self","requestId":"r1"}),
        json!({"type":"usage","model":{"family":"luna","modelId":"m","effort":"low"},"usage":{"inputTokens":-1}}),
    ] {
        assert!(serde_json::from_value::<EngineEvent>(e).is_err());
    }
}
#[test]
fn models_are_limited_to_luna_terra_sol() {
    assert!(
        serde_json::from_value::<ModelSelection>(
            json!({"family":"astra","modelId":"gpt-6.1-astra","effort":"high"})
        )
        .is_err()
    );
}
#[test]
fn session_specs_carry_gateway_and_pinned_prefix() {
    let mut s = json!({"sessionId":"ses_000001","chumId":"chum_000001","kind":"task","model":{"family":"luna","modelId":"gpt-luna-6","effort":"medium"},"prefix":{"text":"# Runtime instructions","hash":"a".repeat(64)},"gateway":{"url":"http://127.0.0.1:4100/mcp/ses_000001","token":"t".repeat(32)},"workspaceDir":"/tmp/ws"});
    assert!(serde_json::from_value::<SessionSpec>(s.clone()).is_ok());
    s["prefix"]["hash"] = json!("nothex");
    assert!(serde_json::from_value::<SessionSpec>(s).is_err());
}
#[test]
fn rejects_null_optionals_and_unknown_nested_fields() {
    for e in [
        json!({"type":"turn_end","status":"completed","failure":null}),
        json!({"type":"tool_activity","callId":"c","tool":"x","phase":"finished","ok":null}),
        json!({"type":"turn_end","status":"failed","failure":{"kind":"usage_limit","extra":1}}),
    ] {
        assert!(serde_json::from_value::<EngineEvent>(e).is_err());
    }
    assert!(
        serde_json::from_str::<TurnInput>(r#"{"turnId":"turn_000001","text":"x","model":null}"#).is_err()
    );
    assert!(serde_json::from_str::<RawUsage>(r#"{"outputTokens":null}"#).is_err());
}

#[test]
fn capabilities_validate_full_auth_cache_models_usage_and_sandbox_shape() {
    let mut caps = json!({"engine":"fake","protocolVersion":1,"auth":{"method":"none","state":"not_applicable"},"models":[{"family":"luna","modelId":"gpt-luna-6","efforts":["high"],"defaultEffort":"high"}],"cache":{"promptCacheKey":"unverified","explicitBreakpoints":"unverified","retention":"unverified","appendedEffortUpdate":"unverified"},"usageMetrics":{"inputTokens":true,"cachedInputTokens":false,"cacheWriteTokens":false,"outputTokens":true,"reasoningTokens":false,"quota":false},"sandbox":{"workersEnforced":false,"detail":"fake"}});
    assert!(serde_json::from_value::<EngineCapabilities>(caps.clone()).is_ok());
    caps["models"][0]["family"] = json!("astra");
    caps["models"][0]["modelId"] = json!("gpt-6.1-astra");
    assert!(serde_json::from_value::<EngineCapabilities>(caps.clone()).is_err());
    caps["models"][0]["family"] = json!("luna");
    caps["models"][0]["efforts"] = json!([]);
    assert!(serde_json::from_value::<EngineCapabilities>(caps.clone()).is_err());
    caps["models"][0]["efforts"] = json!(["high"]);
    caps["protocolVersion"] = json!(0);
    assert!(serde_json::from_value::<EngineCapabilities>(caps.clone()).is_err());
    caps["protocolVersion"] = json!(1);
    caps["cache"]["credential"] = json!("hidden");
    assert!(serde_json::from_value::<EngineCapabilities>(caps.clone()).is_err());
    caps["cache"].as_object_mut().unwrap().remove("credential");
    // The catalog read: an outcome, an optional HTTP status and at most 64 listed IDs.
    caps["discovery"] = json!({"outcome":"rejected","httpStatus":400,"catalog":[]});
    let parsed = serde_json::from_value::<EngineCapabilities>(caps.clone()).unwrap();
    assert_eq!(parsed.discovery.unwrap().outcome, DiscoveryOutcome::Rejected);
    caps["discovery"] = json!({"outcome":"listed","catalog":vec!["m"; 64]});
    assert!(serde_json::from_value::<EngineCapabilities>(caps.clone()).is_ok());
    for bad in [
        json!({"outcome":"listed","catalog":vec!["m"; 65]}),
        json!({"outcome":"listed","catalog":[""]}),
        json!({"outcome":"listed","httpStatus":null,"catalog":[]}),
        json!({"outcome":"lost","catalog":[]}),
        json!({"outcome":"listed","catalog":[],"body":"x"}),
        json!(null),
    ] {
        caps["discovery"] = bad.clone();
        assert!(
            serde_json::from_value::<EngineCapabilities>(caps.clone()).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn all_event_and_failure_discriminants_roundtrip_with_exact_wire_names() {
    let mut events = vec![json!({"type":"message","text":"complete"})];
    for status in ["completed", "interrupted", "failed"] {
        events.push(json!({"type":"turn_end","status":status,"continuationRef":""}));
    }
    for kind in ["exec", "patch", "network", "other"] {
        events.push(json!({"type":"approval_request","requestId":"r1","kind":kind,"summary":""}));
    }
    events.push(
        json!({"type":"tool_activity","callId":"c1","tool":"files.read","phase":"finished","ok":false}),
    );
    for failure in [
        json!({"kind":"auth_required","detail":"sign in"}),
        json!({"kind":"model_not_entitled","model":"m"}),
        json!({"kind":"effort_unsupported","model":"m","effort":"ultra"}),
        json!({"kind":"usage_limit","resetsAt":0}),
        json!({"kind":"rate_limited","retryAfterMs":0}),
        json!({"kind":"engine_error","message":"unavailable"}),
    ] {
        events.push(json!({"type":"turn_end","status":"failed","failure":failure}));
    }
    for event in events {
        let parsed: EngineEvent = serde_json::from_value(event.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), event);
    }
}

#[test]
fn generated_optional_schemas_omit_absent_fields_without_accepting_null() {
    let usage = serde_json::to_value(schemars::schema_for!(RawUsage)).unwrap();
    assert_eq!(usage["additionalProperties"], false);
    assert!(usage["required"].is_null());
    assert_eq!(
        usage["properties"]["inputTokens"]["$ref"],
        "#/definitions/SafeInteger0"
    );
    assert_eq!(usage["definitions"]["SafeInteger0"]["type"], "integer");
    assert_eq!(usage["definitions"]["SafeInteger0"]["minimum"], 0.0);
    let input = serde_json::to_value(schemars::schema_for!(TurnInput)).unwrap();
    assert_eq!(input["required"], json!(["text", "turnId"]));
    assert!(input["properties"]["model"]["$ref"].is_string());
}

#[test]
fn gateway_urls_match_whatwg_authority_validation_without_normalizing_stored_text() {
    for url in [
        "http:example.com",
        "x:",
        " http://127.0.0.1/x ",
        "mailto:test@example.com",
    ] {
        let endpoint: GatewayEndpoint =
            serde_json::from_value(json!({"url":url,"token":"t".repeat(16)})).unwrap();
        assert_eq!(endpoint.url, url);
        assert_eq!(serde_json::to_value(endpoint).unwrap()["url"], url);
    }
    for url in [
        "http://",
        "http://?foo",
        "http://[invalid]",
        "http://127.0.0.1:bad",
        "https://example.com:99999",
        "https://ex ample.com",
    ] {
        assert!(
            serde_json::from_value::<GatewayEndpoint>(json!({"url":url,"token":"t".repeat(16)})).is_err()
        );
    }
}
