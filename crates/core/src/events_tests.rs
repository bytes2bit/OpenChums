use super::*;
use serde_json::{Value, json};

fn at(n: i64) -> EpochMs {
    EpochMs::new(n).unwrap()
}
fn manifest() -> ConnectorManifest {
    serde_json::from_value(json!({
        "manifestVersion": 1, "id": "mail", "name": "Mail", "publisher": "Test", "version": "1.0.0",
        "runtime": ">=0.1.0", "roles": ["event-source"],
        "launch": {"transport": "stdio", "command": "mail-server"},
        "events": [
            {"type": "message.received"},
            {"type": "message.flagged", "dedupeKey": "payload.message.id"}
        ]
    }))
    .unwrap()
}
fn emitted(v: Value) -> ConnectorEvent {
    serde_json::from_value(v).unwrap()
}
fn eid() -> EventId {
    EventId::new("evt_000001").unwrap()
}
fn trigger(over: Value) -> Trigger {
    let mut v = json!({"id":"trg_000001","chumId":"chum_000001","title":"Inbox",
        "spec":{"kind":"event","source":"mail","eventType":"message.received"}});
    v.as_object_mut()
        .unwrap()
        .extend(over.as_object().unwrap().clone());
    serde_json::from_value(v).unwrap()
}
fn reference(e: &Event) -> EventTaskRef {
    EventTaskRef {
        event_id: e.id.clone(),
        source: e.source.as_str().into(),
        r#type: e.r#type.as_str().into(),
        external_id: e.external_id.as_str().into(),
        received_at: e.received_at,
        payload: None,
    }
}

#[test]
fn normalize_sets_the_connector_as_source_and_keeps_the_payload() {
    let e = normalize_connector_event(
        &manifest(),
        &emitted(json!({"type":"message.received","externalId":"<m1@x.test>","payload":{"subject":"Hi"}})),
        eid(),
        at(5),
    )
    .unwrap();
    assert_eq!(e.source.as_str(), "mail");
    assert_eq!(e.r#type.as_str(), "message.received");
    assert_eq!(e.external_id.as_str(), "<m1@x.test>");
    assert_eq!(e.payload.unwrap()["subject"], "Hi");
    assert_eq!(e.received_at, at(5));
    assert!(e.payload_ref.is_none());
}

#[test]
fn normalize_rejects_an_undeclared_event_type() {
    let err = normalize_connector_event(
        &manifest(),
        &emitted(json!({"type":"message.deleted","externalId":"1"})),
        eid(),
        at(1),
    )
    .unwrap_err();
    assert_eq!(err.code(), ErrorCode::InvalidArgument);
    assert!(
        err.message()
            .contains("does not declare the event type message.deleted")
    );
}

#[test]
fn inv_08_normalize_takes_identity_from_the_manifest_dedupe_key() {
    let a = normalize_connector_event(
        &manifest(),
        &emitted(
            json!({"type":"message.flagged","externalId":"delivery-1","payload":{"message":{"id":"m-9"}}}),
        ),
        eid(),
        at(1),
    )
    .unwrap();
    let b = normalize_connector_event(
        &manifest(),
        &emitted(
            json!({"type":"message.flagged","externalId":"delivery-2","payload":{"message":{"id":"m-9"}}}),
        ),
        EventId::new("evt_000002").unwrap(),
        at(2),
    )
    .unwrap();
    // Two deliveries of one occurrence share (source, externalId), so the store keeps one.
    assert_eq!((a.source, a.external_id), (b.source, b.external_id.clone()));
    assert_eq!(b.external_id.as_str(), "m-9");
}

#[test]
fn normalize_rejects_an_event_without_its_dedupe_value() {
    for payload in [
        json!({}),
        json!({"message":{"id":""}}),
        json!({"message":{"id":{"x":1}}}),
    ] {
        let err = normalize_connector_event(
            &manifest(),
            &emitted(json!({"type":"message.flagged","externalId":"d","payload":payload})),
            eid(),
            at(1),
        )
        .unwrap_err();
        assert!(
            err.message()
                .contains("no value at its dedupe key payload.message.id")
        );
    }
}

#[test]
fn normalize_bounds_the_payload_and_hashes_long_identities() {
    let big = "x".repeat(MAX_EVENT_PAYLOAD_BYTES);
    let err = normalize_connector_event(
        &manifest(),
        &emitted(json!({"type":"message.received","externalId":"1","payload":{"body":big}})),
        eid(),
        at(1),
    )
    .unwrap_err();
    assert!(err.message().contains("larger than"));
    let long = "y".repeat(600);
    let e = normalize_connector_event(
        &manifest(),
        &emitted(json!({"type":"message.flagged","externalId":"1","payload":{"message":{"id":long}}})),
        eid(),
        at(1),
    )
    .unwrap();
    assert!(e.external_id.as_str().starts_with('h'));
    assert_eq!(e.external_id.as_str().len(), 65);
}

#[test]
fn inv_08_planned_task_key_is_stable_across_redelivery() {
    let t = trigger(json!({}));
    let m = manifest();
    let first = normalize_connector_event(
        &m,
        &emitted(json!({"type":"message.received","externalId":"m1"})),
        eid(),
        at(10),
    )
    .unwrap();
    let again = normalize_connector_event(
        &m,
        &emitted(json!({"type":"message.received","externalId":"m1"})),
        EventId::new("evt_000002").unwrap(),
        at(99),
    )
    .unwrap();
    let a = plan_event_task(
        &t,
        &first,
        reference(&first),
        TaskId::new("task_000001").unwrap(),
        at(10),
    );
    let b = plan_event_task(
        &t,
        &again,
        reference(&again),
        TaskId::new("task_000002").unwrap(),
        at(99),
    );
    assert_eq!(a.idempotency_key, b.idempotency_key);
    assert_eq!(a.state, TaskState::Queued);
    assert_eq!(a.trigger_id, Some(t.id.clone()));
    assert_eq!(a.title, t.title);
    a.validate().unwrap();
}

#[test]
fn event_tasks_carry_the_untrusted_marker() {
    let t = trigger(json!({}));
    let e = normalize_connector_event(
        &manifest(),
        &emitted(json!({"type":"message.received","externalId":"m1"})),
        eid(),
        at(10),
    )
    .unwrap();
    let task = plan_event_task(&t, &e, reference(&e), TaskId::new("task_000001").unwrap(), at(10));
    assert!(task_has_untrusted_input(&task));
    let input = EventTaskInput::from_task(&task).unwrap();
    assert!(input.untrusted);
    assert_eq!(input.events, vec![reference(&e)]);
    assert_eq!(input.not_before, None);
    let mut plain = task.clone();
    plain.input = None;
    assert!(!task_has_untrusted_input(&plain));
}

#[test]
fn batched_events_join_one_queued_task_until_it_starts() {
    let t = trigger(json!({"batchWindowMs": 60_000}));
    let m = manifest();
    let e1 = normalize_connector_event(
        &m,
        &emitted(json!({"type":"message.received","externalId":"m1"})),
        eid(),
        at(120_500),
    )
    .unwrap();
    let e2 = normalize_connector_event(
        &m,
        &emitted(json!({"type":"message.received","externalId":"m2"})),
        EventId::new("evt_000002").unwrap(),
        at(150_000),
    )
    .unwrap();
    let task = plan_event_task(
        &t,
        &e1,
        reference(&e1),
        TaskId::new("task_000001").unwrap(),
        at(120_500),
    );
    assert_eq!(
        EventTaskInput::from_task(&task).unwrap().not_before,
        Some(at(180_000))
    );
    assert_eq!(
        plan_event_task(
            &t,
            &e2,
            reference(&e2),
            TaskId::new("task_000002").unwrap(),
            at(1)
        )
        .idempotency_key,
        task.idempotency_key
    );
    let joined = join_event_task(&task, reference(&e2), at(150_000)).unwrap();
    let input = EventTaskInput::from_task(&joined).unwrap();
    assert_eq!(input.events.len(), 2);
    assert_eq!(joined.updated_at, at(150_000));
    // The same event never joins twice, and a started task takes no more events.
    assert!(join_event_task(&joined, reference(&e2), at(150_001)).is_none());
    let e3 = normalize_connector_event(
        &m,
        &emitted(json!({"type":"message.received","externalId":"m3"})),
        EventId::new("evt_000003").unwrap(),
        at(150_001),
    )
    .unwrap();
    assert!(join_event_task(&joined, reference(&e3), at(150_001)).is_some());
    for state in [TaskState::Ready, TaskState::Running, TaskState::Succeeded] {
        let mut started = joined.clone();
        started.state = state;
        assert!(join_event_task(&started, reference(&e3), at(150_001)).is_none());
    }
}

#[test]
fn a_full_batch_counts_further_events() {
    let t = trigger(json!({"batchWindowMs": 60_000}));
    let m = manifest();
    let make = |n: usize| {
        normalize_connector_event(
            &m,
            &emitted(json!({"type":"message.received","externalId":format!("m{n}")})),
            EventId::new(format!("evt_{n:06}")).unwrap(),
            at(1),
        )
        .unwrap()
    };
    let first = make(0);
    let mut task = plan_event_task(
        &t,
        &first,
        reference(&first),
        TaskId::new("task_000001").unwrap(),
        at(1),
    );
    for n in 1..=MAX_EVENTS_PER_TASK + 2 {
        task = join_event_task(&task, reference(&make(n)), at(2)).unwrap();
    }
    let input = EventTaskInput::from_task(&task).unwrap();
    assert_eq!(input.events.len(), MAX_EVENTS_PER_TASK);
    assert_eq!(input.omitted, 3);
}
