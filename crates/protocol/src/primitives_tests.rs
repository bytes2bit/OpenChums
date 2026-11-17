use crate::*;

#[test]
fn ids_accept_right_kind_and_reject_malformed() {
    assert!(ChumId::new("chum_01h8xyz").is_ok());
    assert!(ChumId::new("task_01h8xyz").is_err());
    assert!(ChumId::new("chum_ABC123").is_err());
    assert!(TaskId::new("task_").is_err());
    assert!(serde_json::from_str::<TaskId>("\"chum_000001\"").is_err());
}
#[test]
fn make_id_builds_typed_ids_and_rejects_bad_bodies() {
    assert_eq!(TaskId::from_body("000001").unwrap().as_str(), "task_000001");
    assert!(TaskId::from_body("Not-OK").is_err());
    assert!(TaskId::from_body("12345").is_err());
    assert!(TaskId::from_body("a".repeat(49)).is_err());
}
#[test]
fn id_prefixes_are_unique() {
    assert_eq!(
        ID_PREFIXES
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        ID_PREFIXES.len()
    );
}
#[test]
fn sha256_validates_lowercase_hex() {
    assert!(Sha256::new("a".repeat(64)).is_ok());
    assert!(Sha256::new("A".repeat(64)).is_err());
    assert!(Sha256::new("a".repeat(63)).is_err());
}
#[test]
fn epoch_ms_are_nonnegative_integers() {
    assert_eq!(EpochMs::new(0).unwrap().get(), 0);
    assert!(EpochMs::new(-1).is_err());
    assert!(serde_json::from_str::<EpochMs>("1.5").is_err());
    assert!(serde_json::from_str::<EpochMs>("-1").is_err());
}
#[test]
fn timezones_and_locales_validate() {
    assert!(TimeZone::new("Europe/Paris").is_ok());
    assert!(TimeZone::new("Mars/Olympus").is_err());
    assert!(Locale::new("fr-FR").is_ok());
    assert!(Locale::new("not a locale!").is_err());
}
#[test]
fn blocked_errors_have_reason_and_message() {
    let e = ErrorEnvelope::blocked(
        BlockedReason::LeaseHeld,
        "Waiting for the SAP window; the monthly export is using it.",
    )
    .unwrap();
    let v = serde_json::to_value(&e).unwrap();
    assert_eq!(v["code"], "blocked");
    assert_eq!(v["blockedReason"], "lease_held");
    assert_eq!(serde_json::from_value::<ErrorEnvelope>(v).unwrap(), e);
    assert_eq!(
        serde_json::to_value(BlockedReason::SubscriptionLimited).unwrap(),
        "subscription_limited"
    );
}
#[test]
fn blocked_reason_required_exactly_for_blocked() {
    for v in [
        serde_json::json!({"code":"blocked","message":"x"}),
        serde_json::json!({"code":"internal","message":"x","blockedReason":"lease_held"}),
    ] {
        assert!(serde_json::from_value::<ErrorEnvelope>(v).is_err());
    }
}
#[test]
fn result_helpers_preserve_success_and_error_message() {
    let value: Outcome<u32> = Outcome::ok(3);
    assert_eq!(value.unwrap(), 3);
    let failure: Outcome<u32> = Outcome::err(ErrorEnvelope::new(ErrorCode::NotFound, "missing").unwrap());
    let panic = std::panic::catch_unwind(|| failure.unwrap()).unwrap_err();
    assert!(panic.downcast_ref::<String>().unwrap().contains("missing"));
}

#[test]
fn all_id_kinds_preserve_their_literal_wire_prefix() {
    macro_rules! roundtrip {
        ($($ty:ty => $wire:literal),+ $(,)?) => {$(
            let id = <$ty>::from_body("abc123").unwrap();
            assert_eq!(serde_json::to_value(&id).unwrap(), $wire);
            assert_eq!(serde_json::from_value::<$ty>(serde_json::json!($wire)).unwrap(), id);
            assert!(serde_json::from_value::<$ty>(serde_json::json!("wrong_abc123")).is_err());
        )+};
    }
    roundtrip! {
        ChumId => "chum_abc123", ResponsibilityId => "resp_abc123", TriggerId => "trg_abc123",
        EventId => "evt_abc123", TaskId => "task_abc123", SessionId => "ses_abc123",
        TurnId => "turn_abc123", MessageId => "msg_abc123", MemoryId => "mem_abc123",
        ActionId => "act_abc123", GrantId => "grant_abc123", AlertId => "alert_abc123",
        ConnectorInstallId => "conn_abc123", ClientId => "client_abc123", AuditId => "audit_abc123",
        PrefixVersionId => "pfx_abc123", RouteId => "route_abc123", LeaseId => "lease_abc123",
    }
    assert!(TaskId::from_body("a".repeat(48)).is_ok());
    for body in ["abc12_", "éééééé", "abc123\n", " abc123", "abc123-"] {
        assert!(TaskId::from_body(body).is_err(), "{body:?}");
    }
}

#[test]
fn timestamps_preserve_javascript_safe_integer_boundaries() {
    const MAX: i64 = 9_007_199_254_740_991;
    assert_eq!(EpochMs::new(MAX).unwrap().get(), MAX);
    assert!(EpochMs::new(MAX + 1).is_err());
    assert!(serde_json::from_str::<EpochMs>("9007199254740992").is_err());
    assert_eq!(serde_json::to_value(EpochMs::new(123).unwrap()).unwrap(), 123);
    assert!(serde_json::from_str::<EpochMs>("\"123\"").is_err());
}

#[test]
fn primitive_schemas_describe_boundary_validation() {
    let timestamp = serde_json::to_value(schemars::schema_for!(EpochMs)).unwrap();
    assert_eq!(timestamp["type"], "integer");
    assert_eq!(timestamp["minimum"], 0.0);
    assert_eq!(timestamp["maximum"], 9_007_199_254_740_991_f64);
    let task = serde_json::to_value(schemars::schema_for!(TaskId)).unwrap();
    assert_eq!(task["type"], "string");
    assert_eq!(task["pattern"], "^task_[0-9a-z]{6,48}$");
    let digest = serde_json::to_value(schemars::schema_for!(Sha256)).unwrap();
    assert_eq!(digest["pattern"], "^[0-9a-f]{64}$");
}

#[test]
fn locales_preserve_unicode_locale_identifier_validation_and_spelling() {
    for locale in [
        "FR-fr",
        "zh-Hant-TW",
        "es-419",
        "de-CH-1901",
        "sl-rozaj-biske-1994",
        "en-a-abc",
        "en-x-a-123",
        "en-u-ca-gregory",
        "en-u-attr-attr",
        "en-u-ca-gregory-ca-buddhist",
        "en-t-en-us-h0-hybrid",
        "en-t-foo",
        "en-t-h0-hybrid-h0-foo",
        "abcde",
        "en-u-0a-foo",
        "en-t-en-u-ca-gregory",
    ] {
        let value = Locale::new(locale).unwrap_or_else(|error| panic!("{locale}: {error}"));
        assert_eq!(value.as_str(), locale);
        assert_eq!(serde_json::to_value(value).unwrap(), locale);
    }
    for locale in [
        "",
        "en_Us",
        "en--US",
        "en-",
        "-en",
        "e",
        "abcd",
        "abcdefghi",
        "zh-cmn",
        "i-klingon",
        "x-private",
        "en-GB-oed",
        "en-1901-1901",
        "en-1901-1901-x-a",
        "en-a-aa-a-bb",
        "en-A-aa-a-bb",
        "en-u",
        "en-x",
        "en-u-a1-foo",
        "en-u-12-foo",
        "en-t-a0",
        "en-US-US",
        "en-abcdefghi",
        "fr-🦀",
    ] {
        assert!(Locale::new(locale).is_err(), "accepted {locale}");
        assert!(
            serde_json::from_value::<Locale>(serde_json::json!(locale)).is_err(),
            "accepted {locale}"
        );
    }
}

#[test]
fn timezone_strings_roundtrip_without_normalizing_names() {
    for zone in [
        "UTC",
        "Europe/Paris",
        "America/New_York",
        "Africa/Casablanca",
        "US/Eastern",
        "europe/paris",
    ] {
        let value = TimeZone::new(zone).unwrap();
        assert_eq!(value.as_str(), zone);
        assert_eq!(serde_json::to_value(value).unwrap(), zone);
    }
    for zone in ["", " Europe/Paris", "Paris", "Mars/Olympus", "Europe/Paris\n"] {
        assert!(
            serde_json::from_value::<TimeZone>(serde_json::json!(zone)).is_err(),
            "{zone:?}"
        );
    }
}

#[test]
fn error_envelope_roundtrips_optional_retry_and_structured_details() {
    let wire = serde_json::json!({
        "code": "blocked", "message": "Please sign in again.", "blockedReason": "auth_required",
        "retryable": true, "retryAfterMs": 123, "details": {"recovery": "sign_in", "attempt": 2}
    });
    let parsed: ErrorEnvelope = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), wire);
    let plain = serde_json::json!({"code":"not_found", "message":"missing"});
    assert_eq!(
        serde_json::to_value(ErrorEnvelope::new(ErrorCode::NotFound, "missing").unwrap()).unwrap(),
        plain
    );
}

#[test]
fn errors_reject_empty_messages_and_invalid_optional_fields() {
    assert!(ErrorEnvelope::new(ErrorCode::Internal, "").is_err());
    assert!(ErrorEnvelope::blocked(BlockedReason::MissingInput, "").is_err());
    assert!(ErrorEnvelope::new(ErrorCode::Blocked, "reason missing").is_err());
    for invalid in [
        serde_json::json!({"code":"internal","message":""}),
        serde_json::json!({"code":"other","message":"x"}),
        serde_json::json!({"code":"internal","message":"x","blockedReason":null}),
        serde_json::json!({"code":"blocked","message":"x","blockedReason":"other"}),
        serde_json::json!({"code":"internal","message":"x","retryable":null}),
        serde_json::json!({"code":"internal","message":"x","retryable":1}),
        serde_json::json!({"code":"internal","message":"x","retryAfterMs":-1}),
        serde_json::json!({"code":"internal","message":"x","retryAfterMs":1.5}),
        serde_json::json!({"code":"internal","message":"x","retryAfterMs":9007199254740992_i64}),
        serde_json::json!({"code":"internal","message":"x","details":[]}),
        serde_json::json!({"code":"internal","message":"x","details":null}),
    ] {
        assert!(
            serde_json::from_value::<ErrorEnvelope>(invalid.clone()).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn inv_05_primitive_validation_errors_do_not_echo_rejected_inputs() {
    let secret = "secret-token-should-not-be-logged";
    let errors = [
        TaskId::new(secret).unwrap_err(),
        TimeZone::new(secret).unwrap_err(),
        Sha256::new(secret).unwrap_err(),
    ];
    for error in errors {
        assert!(!error.to_string().contains(secret));
    }
}

#[test]
fn durations_are_nonnegative_safe_integer_json_numbers() {
    assert_eq!(DurationMs::new(0).unwrap().get(), 0);
    assert_eq!(
        DurationMs::new(9_007_199_254_740_991).unwrap().get(),
        9_007_199_254_740_991
    );
    assert!(DurationMs::new(-1).is_err());
    assert!(DurationMs::new(9_007_199_254_740_992).is_err());
    for wire in ["-1", "1.5", "9007199254740992", "\"2\""] {
        assert!(serde_json::from_str::<DurationMs>(wire).is_err());
    }
    assert_eq!(serde_json::to_value(DurationMs::new(25).unwrap()).unwrap(), 25);
}

#[test]
fn dyn_ports_inject_time_and_kind_checked_identifiers() {
    struct Fixed;
    impl Clock for Fixed {
        fn now(&self) -> EpochMs {
            EpochMs::new(123).unwrap()
        }
    }
    impl IdGen for Fixed {
        fn next_body(&self, kind: IdKind) -> String {
            match kind {
                IdKind::Task => "task01",
                IdKind::Chum => "chum01",
                _ => "other1",
            }
            .into()
        }
    }
    let clock: &dyn Clock = &Fixed;
    assert_eq!(clock.now().get(), 123);
    let ids: &dyn IdGen = &Fixed;
    let task: TaskId = ids.next().unwrap();
    let chum: ChumId = ids.next().unwrap();
    assert_eq!(task.as_str(), "task_task01");
    assert_eq!(chum.as_str(), "chum_chum01");
    struct Invalid;
    impl IdGen for Invalid {
        fn next_body(&self, _: IdKind) -> String {
            "INVALID".into()
        }
    }
    assert!(Invalid.next::<TaskId>().is_err());
}

#[test]
fn outcome_preserves_tagged_boolean_json_for_success_and_failure() {
    let success: Outcome<u32> = Outcome::ok(3);
    assert_eq!(
        serde_json::to_value(&success).unwrap(),
        serde_json::json!({"ok":true,"value":3})
    );
    assert_eq!(
        serde_json::from_value::<Outcome<u32>>(serde_json::json!({"ok":true,"value":3})).unwrap(),
        success
    );
    let failure: Outcome<u32> = Outcome::err(ErrorEnvelope::new(ErrorCode::NotFound, "missing").unwrap());
    let wire = serde_json::json!({"ok":false,"error":{"code":"not_found","message":"missing"}});
    assert_eq!(serde_json::to_value(&failure).unwrap(), wire);
    assert_eq!(serde_json::from_value::<Outcome<u32>>(wire).unwrap(), failure);
    let null: Outcome<()> = serde_json::from_value(serde_json::json!({"ok":true,"value":null})).unwrap();
    assert_eq!(null.unwrap(), ());
    for invalid in [
        serde_json::json!({"ok":true,"error":{"code":"internal","message":"x"}}),
        serde_json::json!({"ok":false,"value":3}),
        serde_json::json!({"ok":0,"value":3}),
    ] {
        assert!(serde_json::from_value::<Outcome<u32>>(invalid).is_err());
    }
}

#[test]
fn integer_json_spellings_match_archived_number_validation() {
    for (wire, expected) in [("1.0", 1), ("1e3", 1000), ("-0.0", 0)] {
        assert_eq!(serde_json::from_str::<EpochMs>(wire).unwrap().get(), expected);
        assert_eq!(serde_json::from_str::<DurationMs>(wire).unwrap().get(), expected);
    }
}

#[test]
fn error_envelope_strips_unknown_fields_as_the_archived_primitive_did() {
    let parsed: ErrorEnvelope = serde_json::from_value(serde_json::json!({
        "code":"internal", "message":"x", "futureField":"ignored"
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_value(parsed).unwrap(),
        serde_json::json!({"code":"internal","message":"x"})
    );
}

#[test]
fn error_builders_preserve_recovery_metadata() {
    let details = serde_json::json!({"recovery":"sign_in"})
        .as_object()
        .unwrap()
        .clone();
    let instant = EpochMs::new(123).unwrap();
    let error = ErrorEnvelope::blocked(BlockedReason::AuthRequired, "Sign in.")
        .unwrap()
        .with_retryable(true)
        .with_retry_after_ms(instant)
        .with_details(details.clone());
    assert_eq!(error.code(), ErrorCode::Blocked);
    assert_eq!(error.message(), "Sign in.");
    assert_eq!(error.blocked_reason(), Some(BlockedReason::AuthRequired));
    assert_eq!(error.retryable(), Some(true));
    assert_eq!(error.retry_after_ms(), Some(instant));
    assert_eq!(error.details(), Some(&details));
    assert_eq!(
        serde_json::to_value(error).unwrap(),
        serde_json::json!({
            "code":"blocked", "message":"Sign in.", "blockedReason":"auth_required",
            "retryable":true, "retryAfterMs":123, "details":{"recovery":"sign_in"}
        })
    );
}

#[test]
fn timezone_validation_preserves_archived_fixed_offsets_and_spelling() {
    for zone in [
        "+01:00", "-0230", "+01", "−01:00", "+0100", "+00", "-00", "+23:59", "-23:59",
    ] {
        let parsed = TimeZone::new(zone).unwrap_or_else(|error| panic!("{zone}: {error}"));
        assert_eq!(parsed.as_str(), zone);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), zone);
        assert_eq!(
            serde_json::from_value::<TimeZone>(serde_json::json!(zone)).unwrap(),
            parsed
        );
    }
    for zone in [
        "+24:00",
        "-24",
        "+01:02:03",
        "+1",
        "+001",
        "+01:",
        "+00:60",
        " +01",
        "+01\n",
    ] {
        assert!(TimeZone::new(zone).is_err(), "accepted {zone:?}");
    }
}

#[test]
fn timezone_validation_rejects_factory_while_preserving_intl_named_zones() {
    for zone in ["Factory", "factory", "FACTORY"] {
        assert!(TimeZone::new(zone).is_err(), "accepted {zone}");
        assert!(serde_json::from_value::<TimeZone>(serde_json::json!(zone)).is_err());
    }
    for zone in ["GMT0", "EST", "CET", "US/Eastern", "europe/paris"] {
        assert_eq!(TimeZone::new(zone).unwrap().as_str(), zone);
    }
}

#[test]
fn validated_timezones_convert_to_jiff_for_named_and_fixed_offset_schedules() {
    for (zone, seconds) in [
        ("Europe/Paris", 3600),
        ("UTC", 0),
        ("+01:00", 3600),
        ("-0230", -9000),
        ("+01", 3600),
        ("−01:00", -3600),
        ("-00", 0),
        ("+23:59", 86340),
        ("-23:59", -86340),
    ] {
        let converted = TimeZone::new(zone).unwrap().to_jiff();
        assert_eq!(
            converted.to_offset(jiff::Timestamp::UNIX_EPOCH).seconds(),
            seconds,
            "{zone}"
        );
    }
}
