//! The event interface of event-source connectors (SPEC §11.2, ADR-0019).
use openchums_protocol::*;
use serde_json::json;

fn event(n: usize) -> serde_json::Value {
    json!({"type": "message.received", "externalId": format!("m{n}")})
}

#[test]
fn connector_events_are_strict() {
    let ok: ConnectorEvent =
        serde_json::from_value(json!({"type": "message.received", "externalId": "m1", "payload": {"a": 1}}))
            .unwrap();
    assert_eq!(ok.external_id.as_str(), "m1");
    for bad in [
        json!({"type": "message.received", "externalId": "m1", "source": "other"}),
        json!({"type": "Message", "externalId": "m1"}),
        json!({"type": "message.received", "externalId": ""}),
        json!({"type": "message.received", "externalId": "x".repeat(513)}),
        json!({"type": "message.received", "externalId": "m1", "payload": null}),
        json!({"type": "message.received", "externalId": "m1", "payload": [1]}),
    ] {
        assert!(
            serde_json::from_value::<ConnectorEvent>(bad.clone()).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn emit_batches_carry_one_to_a_hundred_events() {
    let many = |n: usize| json!({"events": (0..n).map(event).collect::<Vec<_>>()});
    assert!(serde_json::from_value::<ConnectorEventBatch>(many(1)).is_ok());
    assert!(serde_json::from_value::<ConnectorEventBatch>(many(MAX_EVENTS_PER_BATCH)).is_ok());
    assert!(serde_json::from_value::<ConnectorEventBatch>(many(0)).is_err());
    assert!(serde_json::from_value::<ConnectorEventBatch>(many(MAX_EVENTS_PER_BATCH + 1)).is_err());
}

#[test]
fn poll_results_may_be_empty_and_carry_a_cursor() {
    let r: PollResult = serde_json::from_value(json!({"events": [], "cursor": "c-1"})).unwrap();
    assert!(r.events.is_empty());
    assert_eq!(r.cursor.unwrap().as_str(), "c-1");
    let full = json!({"events": (0..=MAX_EVENTS_PER_BATCH).map(event).collect::<Vec<_>>()});
    assert!(serde_json::from_value::<PollResult>(full).is_err());
    assert!(serde_json::from_value::<PollResult>(json!({"events": [], "cursor": ""})).is_err());
    assert!(serde_json::from_value::<PollResult>(json!({"events": [], "next": "c"})).is_err());
}

#[test]
fn event_interface_schemas_are_published() {
    let schemas = supporting_schemas();
    for name in ["ConnectorEventBatch", "PollResult"] {
        assert!(schemas.contains_key(name), "{name}");
    }
}
