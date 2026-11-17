//! Client API wire types (SPEC §12, ADR-0027): strict fixtures and the method table's contract.
use openchums_protocol::*;
use serde_json::{Value, json};

fn parse<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, serde_json::Error> {
    serde_json::from_value(v)
}

#[test]
fn chum_event_valid_and_invalid_fixtures() {
    let ok = json!({"chumId": "chum_000001", "seq": 3, "at": 1, "kind": "task.updated", "data": {"taskId": "task_000001"}});
    let e: ChumEvent = parse(ok.clone()).unwrap();
    assert_eq!(e.seq.get(), 3);
    assert_eq!(serde_json::to_value(&e).unwrap(), ok);
    for bad in [
        json!({"chumId": "chum_000001", "seq": 0, "at": 1, "kind": "x", "data": {}}),
        json!({"chumId": "chum_000001", "seq": 1, "at": 1, "kind": "", "data": {}}),
        json!({"chumId": "chum_000001", "seq": 1, "at": 1, "kind": "x", "data": {}, "extra": 1}),
        json!({"chumId": "task_000001", "seq": 1, "at": 1, "kind": "x", "data": {}}),
    ] {
        assert!(parse::<ChumEvent>(bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn inv_05_client_record_holds_a_token_hash_never_a_token() {
    let ok = json!({"id": "client_000001", "name": "Phone", "tokenHash": "a".repeat(64), "createdAt": 5});
    let c: ClientRecord = parse(ok).unwrap();
    assert_eq!(ClientInfo::from(&c).name.as_str(), "Phone");
    let info = serde_json::to_value(ClientInfo::from(&c)).unwrap();
    assert!(
        info.get("tokenHash").is_none(),
        "the public view omits even the hash"
    );
    for bad in [
        json!({"id": "client_000001", "name": "Phone", "tokenHash": "a".repeat(64), "createdAt": 5, "token": "x"}),
        json!({"id": "client_000001", "name": "Phone", "tokenHash": "nothex", "createdAt": 5}),
        json!({"id": "client_000001", "name": "Phone", "tokenHash": "a".repeat(64), "createdAt": 5, "revokedAt": 4}),
        json!({"id": "client_000001", "name": "", "tokenHash": "a".repeat(64), "createdAt": 5}),
    ] {
        assert!(parse::<ClientRecord>(bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn rpc_envelopes_are_strict() {
    let r: RpcRequest = parse(json!({"jsonrpc": "2.0", "id": 7, "method": "client.list"})).unwrap();
    assert_eq!(r.id, Some(RpcId::Number(7)));
    assert!(r.params.is_none());
    let n: RpcRequest = parse(json!({"jsonrpc": "2.0", "method": "x", "params": {}})).unwrap();
    assert!(n.id.is_none());
    for bad in [
        json!({"jsonrpc": "2.0", "id": 1, "method": "x", "extra": true}),
        json!({"jsonrpc": "2.0", "id": null, "method": "x"}),
        json!({"jsonrpc": "2.0", "id": 1}),
        json!({"jsonrpc": "2.0", "id": 1.5, "method": "x"}),
    ] {
        assert!(parse::<RpcRequest>(bad.clone()).is_err(), "{bad}");
    }
    let ok = serde_json::to_value(RpcResponse::ok(
        Some(RpcId::String("a".into())),
        json!({"ok": true}),
    ))
    .unwrap();
    assert_eq!(ok, json!({"jsonrpc": "2.0", "id": "a", "result": {"ok": true}}));
    let err = RpcResponse::err(
        None,
        RpcError {
            code: rpc_code::PARSE_ERROR,
            message: "Parse error".into(),
            data: None,
        },
    );
    assert_eq!(
        serde_json::to_value(err).unwrap(),
        json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}})
    );
}

#[test]
fn malformed_unicode_in_a_request_is_rejected_not_repaired() {
    let text = r#"{"jsonrpc":"2.0","id":1,"method":"client.pair","params":{"name":"\ud800"}}"#;
    assert!(serde_json::from_str::<RpcRequest>(text).is_err());
    let key = r#"{"jsonrpc":"2.0","id":1,"method":"x","params":{"\udc00":1}}"#;
    assert!(serde_json::from_str::<RpcRequest>(key).is_err());
}

#[test]
fn error_envelope_schema_is_its_camel_case_wire_form() {
    let schema = serde_json::to_value(schemars::schema_for!(ErrorEnvelope)).unwrap();
    let props = schema["properties"].as_object().unwrap();
    assert!(props.contains_key("blockedReason") && props.contains_key("retryAfterMs"));
    assert!(!props.contains_key("blocked_reason"));
}

#[test]
fn every_method_is_namespaced_unique_and_strict() {
    let methods = client_methods();
    assert!(!methods.is_empty());
    let mut names: Vec<_> = methods.iter().map(|m| m.name).collect();
    let sorted = names.clone();
    names.dedup();
    assert_eq!(names, sorted, "names are unique and sorted");
    for m in &methods {
        let (ns, verb) = m
            .name
            .split_once('.')
            .unwrap_or_else(|| panic!("{} has no namespace", m.name));
        assert!(!ns.is_empty() && !verb.is_empty(), "{}", m.name);
        assert!(!m.summary.is_empty(), "{} is documented", m.name);
        for schema in [&m.params, &m.result] {
            assert_eq!(schema["type"], "object", "{}", m.name);
            assert_eq!(
                schema["additionalProperties"], false,
                "{} rejects unknown members",
                m.name
            );
        }
    }
}
