use super::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;
fn ms(s: &str) -> EpochMs {
    EpochMs::new(s.parse::<jiff::Timestamp>().unwrap().as_millisecond()).unwrap()
}
fn at(n: i64) -> EpochMs {
    EpochMs::new(n).unwrap()
}
fn tz(s: &str) -> TimeZone {
    TimeZone::new(s).unwrap()
}
fn trigger(over: Value) -> Trigger {
    let mut v = json!({"id":"trg_000001","chumId":"chum_000001","title":"t","spec":{"kind":"schedule","cron":"30 7 * * *"}});
    v.as_object_mut()
        .unwrap()
        .extend(over.as_object().unwrap().clone());
    serde_json::from_value(v).unwrap()
}
fn event(over: Value) -> Event {
    let mut v = json!({"id":"evt_000001","source":"mail","type":"message.received","externalId":"<m1@example.test>","receivedAt":ms("2026-11-17T08:00:00Z").get()});
    v.as_object_mut()
        .unwrap()
        .extend(over.as_object().unwrap().clone());
    serde_json::from_value(v).unwrap()
}
fn et() -> Trigger {
    trigger(
        json!({"spec":{"kind":"event","source":"mail","eventType":"message.received","filter":{"label":"reports"}}}),
    )
}
fn simulate(t: &Trigger, z: &str, from: &str, to: &str) -> Vec<String> {
    let (mut last, end) = (ms(from).get(), ms(to).get());
    let zone = tz(z);
    let mut keys = vec![];
    while last + 60_000 <= end {
        let now = last + 60_000;
        keys.extend(
            due_fires(t, &zone, at(last), at(now), None)
                .unwrap()
                .into_iter()
                .map(|f| f.idempotency_key),
        );
        last = now;
    }
    keys
}
#[test]
fn inv_15_inv_08_sc_01_fake_clock_schedule_fires_once_per_day_across_dst() {
    let t = trigger(json!({"spec":{"kind":"schedule","cron":"30 2 * * *"}}));
    let keys = simulate(&t, "Europe/Paris", "2026-03-28T00:00:00Z", "2026-03-31T00:00:00Z");
    assert_eq!(keys.len(), 3);
    assert_eq!(keys.into_iter().collect::<BTreeSet<_>>().len(), 3);
}
#[test]
fn inv_15_inv_08_restart_reuses_schedule_keys() {
    let t = trigger(json!({}));
    let a = due_fires(
        &t,
        &tz("Europe/Paris"),
        ms("2026-11-17T00:00:00Z"),
        ms("2026-11-17T12:00:00Z"),
        None,
    )
    .unwrap();
    let b = due_fires(
        &t,
        &tz("Europe/Paris"),
        ms("2026-11-17T00:00:00Z"),
        ms("2026-11-17T12:00:00Z"),
        None,
    )
    .unwrap();
    assert_eq!(a.len(), 1);
    assert_eq!(b, a);
    assert_eq!(a[0].idempotency_key, "sched:trg_000001:1794897000000");
}
#[test]
fn inv_15_inv_08_downtime_defaults_to_latest_and_bounds_catch_up() {
    let t = trigger(json!({}));
    let fires = due_fires(
        &t,
        &tz("UTC"),
        ms("2026-11-10T00:00:00Z"),
        ms("2026-11-17T12:00:00Z"),
        None,
    )
    .unwrap();
    assert_eq!(
        fires.iter().map(|f| f.fire_at).collect::<Vec<_>>(),
        [ms("2026-11-17T07:30:00Z")]
    );
    assert_eq!(
        due_fires(
            &t,
            &tz("UTC"),
            ms("2026-11-10T00:00:00Z"),
            ms("2026-11-17T12:00:00Z"),
            Some(3)
        )
        .unwrap()
        .len(),
        3
    );
    assert_eq!(
        due_fires(
            &t,
            &tz("UTC"),
            ms("2026-11-10T00:00:00Z"),
            ms("2026-11-17T12:00:00Z"),
            Some(0)
        )
        .unwrap(),
        fires
    );
}
#[test]
fn inv_15_inv_08_disabled_never_fires_deadline_fires_once_at_lead() {
    assert!(
        due_fires(
            &trigger(json!({"enabled":false})),
            &tz("UTC"),
            ms("2026-11-17T00:00:00Z"),
            ms("2026-11-18T00:00:00Z"),
            None
        )
        .unwrap()
        .is_empty()
    );
    let d =
        trigger(json!({"spec":{"kind":"deadline","at":ms("2026-11-20T12:00:00Z").get(),"leadMs":3_600_000}}));
    assert_eq!(
        next_wake(&d, &tz("UTC"), ms("2026-11-17T00:00:00Z")).unwrap(),
        Some(ms("2026-11-20T11:00:00Z"))
    );
    let keys = simulate(&d, "UTC", "2026-11-20T10:00:00Z", "2026-11-20T13:00:00Z");
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0], "deadline:trg_000001:1795176000000");
}
#[test]
fn inv_08_event_redelivery_reuses_idempotency_key() {
    let first = event(json!({"payload":{"label":"reports"}}));
    let redelivered = event(
        json!({"id":"evt_000002","receivedAt":ms("2026-11-17T09:30:00Z").get(),"payload":{"label":"reports"}}),
    );
    assert_eq!(
        event_idempotency_key(&et(), &redelivered),
        event_idempotency_key(&et(), &first)
    );
    assert!(event_idempotency_key(&et(), &first).starts_with("evt:trg_000001:h"));
}
#[test]
fn inv_08_payload_dedupe_hashes_unsafe_values() {
    let mut t = et();
    t.dedupe_key = openchums_protocol::NonEmpty::new("payload.invoice").unwrap();
    let k1 = event_idempotency_key(
        &t,
        &event(json!({"externalId":"a","payload":{"invoice":"INV/2026 #7"}})),
    );
    let k2 = event_idempotency_key(
        &t,
        &event(json!({"externalId":"b","payload":{"invoice":"INV/2026 #7"}})),
    );
    assert_eq!(k1, k2);
    let hash = k1.strip_prefix("evt:trg_000001:h").unwrap();
    assert_eq!(hash.len(), 64);
    assert!(
        hash.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
}
#[test]
fn inv_08_tumbling_window_batches_events() {
    let mut t = et();
    t.batch_window_ms = DurationMs::new(15 * 60_000).unwrap();
    let a = event_idempotency_key(
        &t,
        &event(json!({"externalId":"a","receivedAt":ms("2026-11-17T08:01:00Z").get()})),
    );
    let b = event_idempotency_key(
        &t,
        &event(json!({"externalId":"b","receivedAt":ms("2026-11-17T08:14:59Z").get()})),
    );
    let c = event_idempotency_key(
        &t,
        &event(json!({"externalId":"c","receivedAt":ms("2026-11-17T08:15:00Z").get()})),
    );
    assert_eq!(a, b);
    assert_ne!(c, a);
    assert_eq!(a, "evt:trg_000001:batch:1794902400000");
}
#[test]
fn inv_08_filters_source_type_and_exact_payload_fields() {
    assert!(event_matches_trigger(
        &et(),
        &event(json!({"payload":{"label":"reports"}}))
    ));
    assert!(!event_matches_trigger(
        &et(),
        &event(json!({"payload":{"label":"spam"}}))
    ));
    assert!(!event_matches_trigger(
        &et(),
        &event(json!({"type":"message.deleted","payload":{"label":"reports"}}))
    ));
    assert!(!event_matches_trigger(
        &et(),
        &event(json!({"source":"other","payload":{"label":"reports"}}))
    ));
}
#[test]
fn inv_08_file_triggers_match_paths_by_minimal_glob() {
    let ft = trigger(json!({"spec":{"kind":"file","source":"files","pattern":"inbox/**/*.xlsx"}}));
    assert!(event_matches_trigger(
        &ft,
        &event(json!({"source":"files","type":"file.created","payload":{"path":"inbox/2026/11/q.xlsx"}}))
    ));
    assert!(!event_matches_trigger(
        &ft,
        &event(json!({"source":"files","type":"file.created","payload":{"path":"inbox/q.csv"}}))
    ));
    assert!(!glob_matches("a/*.txt", "a/b/c.txt"));
}
#[test]
fn inv_08_manual_request_retries_share_key() {
    assert_eq!(
        manual_idempotency_key("chum_000001", "req-1"),
        manual_idempotency_key("chum_000001", "req-1")
    );
    assert_ne!(
        manual_idempotency_key("chum_000001", "req-1"),
        manual_idempotency_key("chum_000001", "req-2")
    );
    assert_eq!(
        manual_idempotency_key("chum_000001", "req-1"),
        "manual:chum_000001:req-1"
    );
}
#[test]
fn glob_matches_archived_js_utf16_and_line_terminator_vectors() {
    let vectors: Value =
        serde_json::from_str(include_str!("../tests/fixtures/trigger-js-reference.json")).unwrap();
    for v in vectors["globCases"].as_array().unwrap() {
        assert_eq!(
            glob_matches(v["pattern"].as_str().unwrap(), v["path"].as_str().unwrap()),
            v["matches"].as_bool().unwrap(),
            "{v}"
        );
    }
}
#[test]
fn inv_08_key_parts_match_archived_hash_and_length_vectors() {
    let vectors: Value =
        serde_json::from_str(include_str!("../tests/fixtures/trigger-js-reference.json")).unwrap();
    for v in vectors["stringCases"].as_array().unwrap() {
        assert_eq!(
            manual_idempotency_key("scope", v["value"].as_str().unwrap()),
            format!("manual:scope:{}", v["keyPart"].as_str().unwrap())
        );
    }
}
#[test]
fn inv_08_payload_numbers_use_js_scalar_conversion() {
    let vectors: Value =
        serde_json::from_str(include_str!("../tests/fixtures/trigger-js-reference.json")).unwrap();
    let t = trigger(json!({"dedupeKey":"payload.value"}));
    for v in vectors["numbers"].as_array().unwrap() {
        let number: Value = serde_json::from_str(v["input"].as_str().unwrap()).unwrap();
        assert_eq!(
            dedupe_value(&t, &event(json!({"payload":{"value":number}}))).as_deref(),
            v["jsString"].as_str(),
            "{v}"
        );
    }
    assert_eq!(
        dedupe_value(&t, &event(json!({"payload":{"value":true}}))),
        Some("true".into())
    );
    assert_eq!(
        dedupe_value(&t, &event(json!({"payload":{"value":false}}))),
        Some("false".into())
    );
    assert_eq!(
        dedupe_value(
            &t,
            &event(serde_json::from_str(r#"{"payload":{"value":-0.0}}"#).unwrap())
        ),
        Some("0".into())
    );
}
#[test]
fn inv_08_dedupe_paths_traverse_objects_arrays_and_fallback() {
    let ev = event(
        json!({"externalId":"fallback","payload":{"nested":{"id":"same"},"items":[42,false],"empty":null}}),
    );
    for (path, want) in [
        ("payload.nested.id", Some("same")),
        ("payload.items.0", Some("42")),
        ("payload.items.length", Some("2")),
        ("payload.items.00", None),
        ("payload.empty", None),
        ("payload.nested", None),
        ("missing", None),
        ("payload.nested.id.length", None),
        ("payload.absent", None),
    ] {
        let t = trigger(json!({"dedupeKey":path}));
        assert_eq!(dedupe_value(&t, &ev).as_deref(), want, "{path}");
    }
    assert_eq!(
        event_idempotency_key(&trigger(json!({"dedupeKey":"payload.absent"})), &ev),
        "evt:trg_000001:fallback"
    );
}
#[test]
fn inv_15_inv_08_deadline_intervals_and_negative_lead_result() {
    let d = trigger(json!({"spec":{"kind":"deadline","at":100,"leadMs":40}}));
    assert!(
        due_fires(&d, &tz("UTC"), at(60), at(100), None)
            .unwrap()
            .is_empty()
    );
    let f = due_fires(&d, &tz("UTC"), at(59), at(60), None).unwrap();
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].fire_at, at(60));
    assert_eq!(f[0].idempotency_key, "deadline:trg_000001:100");
    assert_eq!(next_wake(&d, &tz("UTC"), at(60)).unwrap(), None);
    let negative = trigger(json!({"spec":{"kind":"deadline","at":20,"leadMs":40}}));
    assert_eq!(next_wake(&negative, &tz("UTC"), at(0)).unwrap(), None);
    assert!(
        due_fires(&negative, &tz("UTC"), at(0), at(100), None)
            .unwrap()
            .is_empty()
    );
}
#[test]
fn inv_15_schedule_next_wake_errors_and_non_time_trigger_branches() {
    let t = trigger(json!({}));
    assert_eq!(
        next_wake(&t, &tz("UTC"), ms("2026-11-17T07:30:00Z")).unwrap(),
        Some(ms("2026-11-18T07:30:00Z"))
    );
    let bad = trigger(json!({"spec":{"kind":"schedule","cron":"60 * * * *"}}));
    assert!(next_wake(&bad, &tz("UTC"), at(0)).is_err());
    assert!(due_fires(&bad, &tz("UTC"), at(0), at(1), None).is_err());
    let mut disabled = bad;
    disabled.enabled = false;
    assert_eq!(next_wake(&disabled, &tz("UTC"), at(0)).unwrap(), None);
    assert!(
        due_fires(&disabled, &tz("UTC"), at(0), at(1), None)
            .unwrap()
            .is_empty()
    );
    for t in [et(), trigger(json!({"spec":{"kind":"manual"}}))] {
        assert_eq!(next_wake(&t, &tz("UTC"), at(0)).unwrap(), None);
        assert!(due_fires(&t, &tz("UTC"), at(0), at(1), None).unwrap().is_empty());
    }
}
#[test]
fn inv_08_filter_scalars_are_strict_and_file_source_path_are_required() {
    let t = trigger(
        json!({"spec":{"kind":"event","source":"mail","eventType":"message.received","filter":{"n":1,"b":true}}}),
    );
    assert!(event_matches_trigger(
        &t,
        &event(json!({"payload":{"n":1.0,"b":true}}))
    ));
    assert!(!event_matches_trigger(
        &t,
        &event(json!({"payload":{"n":"1","b":true}}))
    ));
    assert!(!event_matches_trigger(&t, &event(json!({}))));
    let mut disabled = et();
    disabled.enabled = false;
    assert!(!event_matches_trigger(
        &disabled,
        &event(json!({"payload":{"label":"reports"}}))
    ));
    let f = trigger(json!({"spec":{"kind":"file","source":"files","pattern":"**"}}));
    for ev in [
        event(json!({"source":"mail","payload":{"path":"x"}})),
        event(json!({"source":"files","payload":{"path":1}})),
        event(json!({"source":"files"})),
    ] {
        assert!(!event_matches_trigger(&f, &ev));
    }
    assert!(!event_matches_trigger(&trigger(json!({})), &event(json!({}))));
}
#[test]
fn inv_08_batch_window_preserves_zero_nan_and_safe_integer_boundaries() {
    // Literal results from the exact archived helper evaluated with Node26.
    for (received, window, want) in [
        (899_999, 900_000, 0.0),
        (900_000, 900_000, 900_000.0),
        (9_007_199_254_740_991, 1, 9_007_199_254_740_991.0),
        (
            9_007_199_254_740_991,
            9_007_199_254_740_991,
            9_007_199_254_740_991.0,
        ),
        (9_007_199_254_740_991, 900_000, 9_007_199_253_900_000.0),
        (9_007_199_254_740_990, 9_007_199_254_740_991, 0.0),
    ] {
        assert_eq!(
            batch_window_start(at(received), DurationMs::new(window).unwrap()),
            want
        );
    }
    for received in [0, 1, 9_007_199_254_740_991] {
        assert!(batch_window_start(at(received), DurationMs::new(0).unwrap()).is_nan());
    }
    let mut t = et();
    t.batch_window_ms = DurationMs::new(1).unwrap();
    assert_eq!(
        event_idempotency_key(&t, &event(json!({"receivedAt":9_007_199_254_740_991_i64}))),
        "evt:trg_000001:batch:9007199254740991"
    );
    assert_eq!(
        schedule_idempotency_key(&trigger(json!({})).id, at(1)),
        "sched:trg_000001:1"
    );
    assert_eq!(
        deadline_idempotency_key(&trigger(json!({})).id, at(1)),
        "deadline:trg_000001:1"
    );
}

#[test]
fn inv_08_decimal_payload_json_keeps_js_roundtrip_number_value() {
    let t = trigger(json!({"dedupeKey":"payload.value"}));
    let ev:Event=serde_json::from_str(r#"{"id":"evt_000001","source":"mail","type":"message.received","externalId":"fallback","receivedAt":0,"payload":{"value":9007199254740991.0}}"#).unwrap();
    assert_eq!(dedupe_value(&t, &ev), Some("9007199254740991".into()));
}
#[test]
fn inv_08_js_number_midpoints_choose_even_shortest_decimal() {
    let t = trigger(json!({"dedupeKey":"payload.value"}));
    // Independent Node26 String(number) oracle, retaining exact IEEE-754 inputs.
    for (bits, want) in [
        (0xc2e6ea3c8367fff4, "-201562347225087.62"),
        (0xc31e5056541625a5, "-2133145252366697.2"),
        (0x430a8e5672bc7312, "934356417220194.2"),
        (0x42df1d0f3b298348, "136838680192525.12"),
        (0xc30eaa1a6deecd32, "-1078909973944742.2"),
        (0xc30dd2c289e5418a, "-1049313412950065.2"),
    ] {
        assert_eq!(
            dedupe_value(&t, &event(json!({"payload":{"value":f64::from_bits(bits)}}))).as_deref(),
            Some(want)
        );
    }
}
#[test]
fn inv_08_dedupe_array_prototype_length_matches_js_property_lookup() {
    let ev = event(json!({"payload":{"items":[1,2]}}));
    let t = trigger(json!({"dedupeKey":"payload.items.__proto__.length"}));
    assert_eq!(dedupe_value(&t, &ev), Some("0".into()));
    let t = trigger(json!({"dedupeKey":"payload.items.__proto__.length.valueOf"}));
    assert_eq!(dedupe_value(&t, &ev), None);
}
