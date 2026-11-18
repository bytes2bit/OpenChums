use openchums_protocol::*;
use serde_json::{Value, json};

fn fixtures() -> Value {
    serde_json::from_str(include_str!("fixtures/entities.json")).unwrap()
}
fn valid(name: &str) -> Value {
    fixtures()[name]["valid"].clone()
}
fn parse(name: &str, value: Value) -> Result<Value, serde_json::Error> {
    match name {
        "Chum" => serde_json::from_value::<Chum>(value).and_then(serde_json::to_value),
        "Responsibility" => serde_json::from_value::<Responsibility>(value).and_then(serde_json::to_value),
        "Trigger" => serde_json::from_value::<Trigger>(value).and_then(serde_json::to_value),
        "Event" => serde_json::from_value::<Event>(value).and_then(serde_json::to_value),
        "Task" => serde_json::from_value::<Task>(value).and_then(serde_json::to_value),
        "Session" => serde_json::from_value::<Session>(value).and_then(serde_json::to_value),
        "ModelRoute" => serde_json::from_value::<ModelRoute>(value).and_then(serde_json::to_value),
        "PromptPrefixVersion" => {
            serde_json::from_value::<PromptPrefixVersion>(value).and_then(serde_json::to_value)
        }
        "UsageRecord" => serde_json::from_value::<UsageRecord>(value).and_then(serde_json::to_value),
        "Message" => serde_json::from_value::<Message>(value).and_then(serde_json::to_value),
        "MemoryRecord" => serde_json::from_value::<MemoryRecord>(value).and_then(serde_json::to_value),
        "SkillVersion" => serde_json::from_value::<SkillVersion>(value).and_then(serde_json::to_value),
        "Artifact" => serde_json::from_value::<Artifact>(value).and_then(serde_json::to_value),
        "Action" => serde_json::from_value::<Action>(value).and_then(serde_json::to_value),
        "Grant" => serde_json::from_value::<Grant>(value).and_then(serde_json::to_value),
        "Alert" => serde_json::from_value::<Alert>(value).and_then(serde_json::to_value),
        "ConnectorInstall" => {
            serde_json::from_value::<ConnectorInstall>(value).and_then(serde_json::to_value)
        }
        "AuditEntry" => serde_json::from_value::<AuditEntry>(value).and_then(serde_json::to_value),
        _ => panic!("unknown fixture"),
    }
}
fn rejects(name: &str, path: &str, value: Value) {
    let mut fixture = valid(name);
    *fixture.pointer_mut(path).expect("fixture path") = value;
    assert!(
        parse(name, fixture).is_err(),
        "{name}{path} accepted invalid value"
    );
}

#[test]
fn chum_valid_fixture() {
    assert!(parse("Chum", fixtures()["Chum"]["valid"].clone()).is_ok());
}

#[test]
fn chum_invalid_fixture() {
    assert!(parse("Chum", fixtures()["Chum"]["invalid"].clone()).is_err());
}

#[test]
fn responsibility_valid_fixture() {
    assert!(parse("Responsibility", fixtures()["Responsibility"]["valid"].clone()).is_ok());
}

#[test]
fn responsibility_invalid_fixture() {
    assert!(parse("Responsibility", fixtures()["Responsibility"]["invalid"].clone()).is_err());
}

#[test]
fn trigger_valid_fixture() {
    assert!(parse("Trigger", fixtures()["Trigger"]["valid"].clone()).is_ok());
}

#[test]
fn trigger_invalid_fixture() {
    assert!(parse("Trigger", fixtures()["Trigger"]["invalid"].clone()).is_err());
}

#[test]
fn event_valid_fixture() {
    assert!(parse("Event", fixtures()["Event"]["valid"].clone()).is_ok());
}

#[test]
fn event_invalid_fixture() {
    assert!(parse("Event", fixtures()["Event"]["invalid"].clone()).is_err());
}

#[test]
fn task_valid_fixture() {
    assert!(parse("Task", fixtures()["Task"]["valid"].clone()).is_ok());
}

#[test]
fn task_invalid_fixture() {
    assert!(parse("Task", fixtures()["Task"]["invalid"].clone()).is_err());
}

#[test]
fn session_valid_fixture() {
    assert!(parse("Session", fixtures()["Session"]["valid"].clone()).is_ok());
}

#[test]
fn session_invalid_fixture() {
    assert!(parse("Session", fixtures()["Session"]["invalid"].clone()).is_err());
}

#[test]
fn model_route_valid_fixture() {
    assert!(parse("ModelRoute", fixtures()["ModelRoute"]["valid"].clone()).is_ok());
}

#[test]
fn model_route_invalid_fixture() {
    assert!(parse("ModelRoute", fixtures()["ModelRoute"]["invalid"].clone()).is_err());
}

#[test]
fn prompt_prefix_version_valid_fixture() {
    assert!(
        parse(
            "PromptPrefixVersion",
            fixtures()["PromptPrefixVersion"]["valid"].clone()
        )
        .is_ok()
    );
}

#[test]
fn prompt_prefix_version_invalid_fixture() {
    assert!(
        parse(
            "PromptPrefixVersion",
            fixtures()["PromptPrefixVersion"]["invalid"].clone()
        )
        .is_err()
    );
}

#[test]
fn usage_record_valid_fixture() {
    assert!(parse("UsageRecord", fixtures()["UsageRecord"]["valid"].clone()).is_ok());
}

#[test]
fn usage_record_invalid_fixture() {
    assert!(parse("UsageRecord", fixtures()["UsageRecord"]["invalid"].clone()).is_err());
}

#[test]
fn message_valid_fixture() {
    assert!(parse("Message", fixtures()["Message"]["valid"].clone()).is_ok());
}

#[test]
fn message_invalid_fixture() {
    assert!(parse("Message", fixtures()["Message"]["invalid"].clone()).is_err());
}

#[test]
fn memory_record_valid_fixture() {
    assert!(parse("MemoryRecord", fixtures()["MemoryRecord"]["valid"].clone()).is_ok());
}

#[test]
fn memory_record_invalid_fixture() {
    assert!(parse("MemoryRecord", fixtures()["MemoryRecord"]["invalid"].clone()).is_err());
}

#[test]
fn skill_version_valid_fixture() {
    assert!(parse("SkillVersion", fixtures()["SkillVersion"]["valid"].clone()).is_ok());
}

#[test]
fn skill_version_invalid_fixture() {
    assert!(parse("SkillVersion", fixtures()["SkillVersion"]["invalid"].clone()).is_err());
}

#[test]
fn artifact_valid_fixture() {
    assert!(parse("Artifact", fixtures()["Artifact"]["valid"].clone()).is_ok());
}

#[test]
fn artifact_invalid_fixture() {
    assert!(parse("Artifact", fixtures()["Artifact"]["invalid"].clone()).is_err());
}

#[test]
fn artifact_provenance_states_taint_explicitly() {
    // ADR-0016: a stored artifact always says whether a tainted session wrote it; no default applies.
    let mut v = fixtures()["Artifact"]["valid"].clone();
    v["provenance"]["tainted"] = json!(true);
    assert!(parse("Artifact", v.clone()).is_ok());
    v["provenance"].as_object_mut().unwrap().remove("tainted");
    assert!(parse("Artifact", v).is_err());
}

#[test]
fn output_trust_spellings() {
    assert_eq!(json!(OutputTrust::Trusted), json!("trusted"));
    assert_eq!(json!(OutputTrust::Untrusted), json!("untrusted"));
    assert!(serde_json::from_value::<OutputTrust>(json!("Trusted")).is_err());
}

#[test]
fn action_valid_fixture() {
    assert!(parse("Action", fixtures()["Action"]["valid"].clone()).is_ok());
}

#[test]
fn action_invalid_fixture() {
    assert!(parse("Action", fixtures()["Action"]["invalid"].clone()).is_err());
}

#[test]
fn grant_valid_fixture() {
    assert!(parse("Grant", fixtures()["Grant"]["valid"].clone()).is_ok());
}

#[test]
fn grant_invalid_fixture() {
    assert!(parse("Grant", fixtures()["Grant"]["invalid"].clone()).is_err());
}

#[test]
fn alert_valid_fixture() {
    assert!(parse("Alert", fixtures()["Alert"]["valid"].clone()).is_ok());
}

#[test]
fn alert_invalid_fixture() {
    assert!(parse("Alert", fixtures()["Alert"]["invalid"].clone()).is_err());
}

#[test]
fn connector_install_valid_fixture() {
    assert!(
        parse(
            "ConnectorInstall",
            fixtures()["ConnectorInstall"]["valid"].clone()
        )
        .is_ok()
    );
}

#[test]
fn connector_install_invalid_fixture() {
    assert!(
        parse(
            "ConnectorInstall",
            fixtures()["ConnectorInstall"]["invalid"].clone()
        )
        .is_err()
    );
}

#[test]
fn audit_entry_valid_fixture() {
    assert!(parse("AuditEntry", fixtures()["AuditEntry"]["valid"].clone()).is_ok());
}

#[test]
fn audit_entry_invalid_fixture() {
    assert!(parse("AuditEntry", fixtures()["AuditEntry"]["invalid"].clone()).is_err());
}

#[test]
fn fixtures_cover_all_eighteen_entities() {
    let mut actual: Vec<_> = entity_schemas().keys().cloned().collect();
    actual.sort();
    let mut expected: Vec<_> = fixtures().as_object().unwrap().keys().cloned().collect();
    expected.sort();
    assert_eq!(actual, expected);
    assert_eq!(actual.len(), 18);
}

fn is_usage_counter_field(field: &str) -> bool {
    field
        .strip_suffix("Tokens")
        .and_then(|prefix| prefix.as_bytes().last())
        .is_some_and(u8::is_ascii_lowercase)
}

#[test]
fn inv_05_usage_counter_exemption_requires_lowercase_ascii_before_tokens() {
    assert!(!is_usage_counter_field("api_key_Tokens"));
    assert!(!is_usage_counter_field("Tokens"));
    assert!(is_usage_counter_field("inputTokens"));
    assert!(!is_usage_counter_field("input1Tokens"));
    assert!(!is_usage_counter_field("input_Tokens"));
    assert!(!is_usage_counter_field("inputATokens"));
    assert!(!is_usage_counter_field("éTokens"));
}

#[test]
fn inv_05_entities_declare_no_credential_fields() {
    for (name, schema) in entity_schemas() {
        let fields = schema.schema.object.as_ref().expect("entity has fields");
        assert!(!fields.properties.is_empty(), "{name} exposes its fields");
        for field in fields.properties.keys() {
            if is_usage_counter_field(field) {
                continue;
            }
            let lower = field.to_lowercase();
            for forbidden in [
                "password",
                "secret",
                "token",
                "credential",
                "api_key",
                "apikey",
                "cookie",
            ] {
                assert!(!lower.contains(forbidden), "{name}.{field}");
            }
        }
    }
}

#[test]
fn lease_live_and_expiry_at_heartbeat() {
    let mut value = json!({"name":"device:laptop/desktop", "leaseId":"lease_000001", "holderTaskId":"task_000001", "acquiredAt":10,"heartbeatAt":20,"expiresAt":30});
    assert!(serde_json::from_value::<Lease>(value.clone()).is_ok());
    value["expiresAt"] = json!(20);
    assert!(serde_json::from_value::<Lease>(value).is_err());
}

#[test]
fn all_entities_reject_unknown_fields() {
    for name in fixtures().as_object().unwrap().keys() {
        let mut value = valid(name);
        value["unexpected"] = json!(true);
        assert!(parse(name, value).is_err(), "{name}");
    }
}
#[test]
fn nested_objects_reject_unknown_fields() {
    for (name, path) in [
        ("Task", "/budget"),
        ("Task", "/routePolicy"),
        ("Task", "/blocked"),
        ("Trigger", "/spec"),
        ("Session", "/continuations/0"),
        ("SkillVersion", "/meta"),
        ("SkillVersion", "/meta/checks/0"),
        ("SkillVersion", "/meta/statusHistory/0"),
        ("MemoryRecord", "/provenance/0"),
        ("Artifact", "/provenance"),
        ("Artifact", "/provenance/skill"),
        ("Grant", "/constraints"),
        ("AuditEntry", "/actor"),
        ("Message", "/content"),
        ("UsageRecord", "/inputTokens"),
    ] {
        let mut value = valid(name);
        value.pointer_mut(path).unwrap()["unexpected"] = json!(true);
        assert!(parse(name, value).is_err(), "{name}{path}");
    }
}
#[test]
fn optional_fields_reject_explicit_null() {
    for (name, fields) in [
        ("Chum", vec!["appearance"]),
        ("Trigger", vec!["skill"]),
        ("Event", vec!["payload", "payloadRef"]),
        (
            "Task",
            vec![
                "triggerId",
                "parentId",
                "blocked",
                "skillPin",
                "ownerSessionId",
                "input",
                "outcome",
            ],
        ),
        (
            "Session",
            vec![
                "taskId",
                "engineRef",
                "prefixVersionId",
                "previousSessionId",
                "handoff",
                "closedAt",
            ],
        ),
        ("ModelRoute", vec!["taskId", "detail", "continuationRef"]),
        ("UsageRecord", vec!["taskId", "routineId", "quotaSnapshot"]),
        ("Message", vec!["clientId"]),
        ("MemoryRecord", vec!["supersededBy", "lastUsedAt"]),
        (
            "Action",
            vec!["account", "destination", "approval", "grantId", "outcome"],
        ),
        ("Grant", vec!["revokedAt"]),
        ("Alert", vec!["actionId", "taskId"]),
    ] {
        for field in fields {
            let mut value = valid(name);
            value[field] = Value::Null;
            assert!(parse(name, value).is_err(), "{name}.{field}");
        }
    }
    for (name, path, fields) in [
        (
            "Task",
            "/budget",
            vec!["tokens", "specialistCalls", "turns", "retries", "wallClockMs"],
        ),
        (
            "Grant",
            "/constraints",
            vec!["destinations", "account", "filenamePattern", "params"],
        ),
        ("Artifact", "/provenance", vec!["skill", "scriptHash", "taskId"]),
        ("AuditEntry", "/actor", vec!["id"]),
        ("SkillVersion", "/meta/statusHistory/0", vec!["note"]),
    ] {
        for field in fields {
            let mut value = valid(name);
            value.pointer_mut(path).unwrap()[field] = Value::Null;
            assert!(parse(name, value).is_err(), "{name}{path}.{field}");
        }
    }
}
#[test]
fn defaults_are_serialized_and_null_is_not_a_default() {
    let output = parse("Trigger", valid("Trigger")).unwrap();
    assert_eq!(output["dedupeKey"], json!("externalId"));
    assert_eq!(output["batchWindowMs"], json!(0));
    assert_eq!(output["triage"], json!("none"));
    assert_eq!(output["enabled"], json!(true));
    for field in ["dedupeKey", "batchWindowMs", "triage", "enabled"] {
        let mut v = valid("Trigger");
        v[field] = Value::Null;
        assert!(parse("Trigger", v).is_err());
    }
    let output = parse("Task", valid("Task")).unwrap();
    assert_eq!(
        output["routePolicy"],
        json!({"allowedRoles":["base","specialist_code","specialist_analysis"],"maxEscalations":2})
    );
    let mut v = valid("Task");
    v["outcome"] = json!({"summary":"done"});
    assert_eq!(parse("Task", v).unwrap()["outcome"]["artifacts"], json!([]));
    let mut v = valid("AuditEntry");
    v.as_object_mut().unwrap().remove("hashes");
    assert_eq!(parse("AuditEntry", v).unwrap()["hashes"], json!([]));
}
#[test]
fn cross_field_refinements_reject_both_directions_and_empty_destinations() {
    rejects("Task", "/state", json!("running"));
    rejects("Grant", "/constraints/destinations", json!([]));
    for kind in ["approval_request", "action_executed", "action_in_doubt"] {
        let mut v = valid("Alert");
        v["kind"] = json!(kind);
        v.as_object_mut().unwrap().remove("actionId");
        assert!(parse("Alert", v).is_err());
    }
    for kind in ["finding", "blocker"] {
        let mut v = valid("Alert");
        v["kind"] = json!(kind);
        v.as_object_mut().unwrap().remove("actionId");
        assert!(parse("Alert", v).is_ok());
    }
    let mut v = valid("Session");
    v["kind"] = json!("conversation");
    v.as_object_mut().unwrap().remove("taskId");
    assert!(parse("Session", v).is_ok());
}
#[test]
fn safe_integer_counters_reject_fraction_negative_and_overflow() {
    for (name, path) in [
        ("Message", "/seq"),
        ("SkillVersion", "/version"),
        ("PromptPrefixVersion", "/serializationVersion"),
        ("Grant", "/dailyLimit"),
        ("Task", "/budget/tokens"),
        ("Artifact", "/size"),
        ("Session", "/turns"),
        ("UsageRecord", "/inputTokens/value"),
    ] {
        for v in [json!(-1), json!(1.5), json!(9007199254740992_u64)] {
            rejects(name, path, v);
        }
        let mut v = valid(name);
        *v.pointer_mut(path).unwrap() = json!(9007199254740991_u64);
        assert!(parse(name, v).is_ok());
        let mut v = valid(name);
        *v.pointer_mut(path).unwrap() = json!(1.0);
        assert!(parse(name, v).is_ok());
    }
}
#[test]
fn string_bounds_count_utf16_units() {
    let mut v = valid("Chum");
    v["name"] = json!("😀".repeat(40));
    assert!(parse("Chum", v).is_ok());
    rejects("Chum", "/name", json!("😀".repeat(41)));
    rejects("Responsibility", "/title", json!("x".repeat(201)));
    rejects("Responsibility", "/description", json!("x".repeat(4001)));
    rejects("MemoryRecord", "/statement", json!(""));
    rejects("MemoryRecord", "/provenance", json!([]));
    rejects("Task", "/routePolicy", json!({"allowedRoles":[]}));
    rejects("Message", "/content/text", json!("x".repeat(32001)));
}
#[test]
fn discriminated_unions_preserve_strict_variants() {
    for spec in [
        json!({"kind":"event","source":"mail","eventType":"new","filter":{"x":1,"b":true,"s":"s"}}),
        json!({"kind":"file","source":"files","pattern":"*"}),
        json!({"kind":"deadline","at":1,"leadMs":0}),
        json!({"kind":"manual"}),
    ] {
        let mut v = valid("Trigger");
        v["spec"] = spec;
        assert!(parse("Trigger", v).is_ok());
    }
    for spec in [
        json!({"kind":"manual","cron":"* * * * *"}),
        json!({"kind":"event","source":"mail","eventType":"new","filter":{"x":null}}),
        json!({"kind":"file","source":"","pattern":"*"}),
    ] {
        let mut v = valid("Trigger");
        v["spec"] = spec;
        assert!(parse("Trigger", v).is_err());
    }
    rejects("Message", "/content", json!({"text":"x","ref":"a".repeat(64)}));
    let mut v = valid("Message");
    v["content"] = json!({"ref":"a".repeat(64)});
    assert!(parse("Message", v).is_ok());
}
#[test]
fn inv_18_model_route_rejects_astra_case_insensitively_only_where_archive_does() {
    rejects("ModelRoute", "/resolvedModelId", json!("GPT-ASTRA"));
    let mut v = valid("UsageRecord");
    v["modelId"] = json!("historical-astra");
    assert!(parse("UsageRecord", v).is_ok());
}
#[test]
fn supporting_continuation_and_lease_validate_all_fields() {
    let base = json!({"sessionId":"ses_000001","family":"luna","modelId":"gpt-6-luna","prefixHash":"a".repeat(64),"effort":"low","cacheKey":format!("oc_{}","a".repeat(40)),"turns":0,"tokens":0,"generation":0});
    assert!(serde_json::from_value::<ContinuationState>(base.clone()).is_ok());
    for (field, value) in [
        ("cacheKey", json!("oc_bad")),
        ("turns", json!(-1)),
        ("tokens", json!(9007199254740992_u64)),
        ("ref", Value::Null),
        ("unexpected", json!(true)),
    ] {
        let mut v = base.clone();
        v[field] = value;
        assert!(serde_json::from_value::<ContinuationState>(v).is_err());
    }
    let base = json!({"name":"file:/x","leaseId":"lease_000001","holderTaskId":"task_000001","acquiredAt":10,"heartbeatAt":20,"expiresAt":30});
    for (field, value) in [
        ("acquiredAt", json!(21)),
        ("expiresAt", json!(19)),
        ("unexpected", json!(true)),
    ] {
        let mut v = base.clone();
        v[field] = value;
        assert!(serde_json::from_value::<Lease>(v).is_err());
    }
    assert_eq!(
        supporting_schemas().into_keys().collect::<Vec<_>>(),
        [
            "ConnectorEventBatch",
            "ConnectorManifest",
            "ContinuationState",
            "Lease",
            "PollResult"
        ]
    );
}
#[test]
fn pattern_values_enforce_archived_grammars() {
    for s in ["a", "0", "quantity-report"] {
        assert!(SkillName::new(s).is_ok());
    }
    for s in ["", "-bad", "A", "a_b"] {
        assert!(SkillName::new(s).is_err());
    }
    for s in ["files.read", "chum.artifact.put", "a_1.b-c"] {
        assert!(ToolName::new(s).is_ok());
    }
    for s in ["read", "A.b", "a..b", "a.1"] {
        assert!(ToolName::new(s).is_err());
    }
    assert!(LeaseName::new("file:x\ny").is_err());
    assert!(LeaseName::new("file:x:y").is_ok());
    for s in ["chum", "skill:quantity-report", "responsibility:resp_000001"] {
        assert!(MemoryScope::new(s).is_ok());
    }
    for s in ["skill:Bad", "responsibility:task_000001", "other"] {
        assert!(MemoryScope::new(s).is_err());
    }
    assert!(CronExpression::new("  *  * * * * ").is_ok());
    assert!(CronExpression::new("* * * * * *").is_err());
}

#[test]
fn remaining_pattern_types_preserve_their_boundaries() {
    for s in ["acct:a", "acct:mail:work", "acct:a.b_c-d:1"] {
        assert!(AccountRef::new(s).is_ok());
    }
    for s in ["acct:", "acct:A", "acct:a/", "mail:work"] {
        assert!(AccountRef::new(s).is_err());
    }
    assert!(AccountRef::new(format!("acct:{}", "a".repeat(128))).is_ok());
    assert!(AccountRef::new(format!("acct:{}", "a".repeat(129))).is_err());
    for s in ["low", "custom-effort_2"] {
        assert!(Effort::new(s).is_ok());
    }
    for s in ["", "Low", "0low", "a.b"] {
        assert!(Effort::new(s).is_err());
    }
    assert!(Effort::new("a".repeat(32)).is_ok());
    assert!(Effort::new("a".repeat(33)).is_err());
    for s in ["a", "a_1.b2", "0._"] {
        assert!(SubjectKey::new(s).is_ok());
    }
    for s in ["", ".a", "a.", "a..b", "a-b", "A"] {
        assert!(SubjectKey::new(s).is_err());
    }
    for s in ["files", "a_1-2"] {
        assert!(ConnectorName::new(s).is_ok());
    }
    for s in ["", "Files", "1files", "a.b"] {
        assert!(ConnectorName::new(s).is_err());
    }
    assert!(ConnectorName::new("a".repeat(64)).is_ok());
    assert!(ConnectorName::new("a".repeat(65)).is_err());
    for s in ["grant.create", "a_b.c_2"] {
        assert!(AuditVerb::new(s).is_ok());
    }
    for s in ["grant", "a-b.c", "a.1", "a..b"] {
        assert!(AuditVerb::new(s).is_err());
    }
    for s in ["text/csv", "APPLICATION/VND.X+JSON", "a!#$&^_.+-/b"] {
        assert!(MediaType::new(s).is_ok());
    }
    for s in [
        "text",
        "/csv",
        "text/",
        "text/csv; charset=utf8",
        "a/b/c",
        "é/csv",
    ] {
        assert!(MediaType::new(s).is_err());
    }
    for s in [
        format!("oc_{}", "a".repeat(39)),
        format!("oc_{}", "a".repeat(41)),
        format!("oc_{}", "A".repeat(40)),
    ] {
        assert!(CacheKey::new(s).is_err());
    }
    assert!(SkillName::new("a".repeat(64)).is_ok());
    assert!(SkillName::new("a".repeat(65)).is_err());
    assert!(CronExpression::new("\u{feff}*\u{a0}* * * *").is_ok());
    assert!(CronExpression::new("*\u{85}* * * *").is_err());
}

#[test]
fn nested_records_not_present_in_minimal_fixtures_remain_strict() {
    let mut task = valid("Task");
    task["outcome"] = json!({"summary":"done","unexpected":true});
    assert!(parse("Task", task).is_err());
    let mut session = valid("Session");
    session["handoff"] = json!({"goal":"","state":"","decisions":[],"openQuestions":[],"unexpected":true});
    assert!(parse("Session", session).is_err());
    let mut action = valid("Action");
    action["approval"] = json!({"payloadHash":"a".repeat(64),"clientId":"client_000001","approvedAt":1,"expiresAt":2,"unexpected":true});
    assert!(parse("Action", action).is_err());
    for field in ["filter", "source", "eventType"] {
        let mut trigger = valid("Trigger");
        trigger["spec"] = json!({"kind":"event","source":"mail","eventType":"new"});
        trigger["spec"][field] = Value::Null;
        assert!(parse("Trigger", trigger).is_err());
    }
}

#[test]
fn defaults_and_optional_schema_metadata_retain_wire_constraints() {
    let schemas = entity_schemas();
    let trigger = serde_json::to_value(&schemas["Trigger"]).unwrap();
    assert_eq!(trigger["additionalProperties"], json!(false));
    assert_eq!(trigger["properties"]["enabled"]["default"], json!(true));
    let chum = serde_json::to_value(&schemas["Chum"]).unwrap();
    assert!(
        !chum["required"]
            .as_array()
            .unwrap()
            .contains(&json!("appearance"))
    );
    assert_eq!(chum["properties"]["appearance"]["type"], json!("object"));
    let message = serde_json::to_value(&schemas["Message"]).unwrap();
    assert_eq!(message["definitions"]["SafeInteger1"]["minimum"], json!(1.0));
    assert_eq!(
        message["definitions"]["SafeInteger1"]["maximum"],
        json!(9007199254740991.0)
    );
    assert_eq!(chum["definitions"]["Text1To80"]["maxLength"], json!(80));
    assert_eq!(chum["definitions"]["Text1To80"]["x-length-unit"], json!("utf16"));
}

#[test]
fn inv_18_selectable_model_schema_records_the_same_string_constraints() {
    let schema = serde_json::to_value(schemars::schema_for!(SelectableModelId)).unwrap();
    assert_eq!(schema["minLength"], json!(1));
    assert_eq!(schema["not"]["pattern"], json!("[aA][sS][tT][rR][aA]"));
}

fn chum_json_with_name(name_json: &str, extra_fields: &str) -> String {
    format!(
        r#"{{"id":"chum_000001","name":{name_json},"timezone":"Europe/Paris","locale":"fr-FR","paused":false,"createdAt":1763337600000{extra_fields}}}"#
    )
}

#[test]
fn json_boundary_rejects_lone_high_surrogate_escapes() {
    for name in [r#""\ud800""#, r#""\udbff""#] {
        assert!(serde_json::from_str::<Chum>(&chum_json_with_name(name, "")).is_err());
    }
}

#[test]
fn json_boundary_rejects_lone_low_surrogate_escapes() {
    for name in [r#""\udc00""#, r#""\udfff""#] {
        assert!(serde_json::from_str::<Chum>(&chum_json_with_name(name, "")).is_err());
    }
}

#[test]
fn json_boundary_rejects_malformed_surrogate_pairs() {
    for name in [
        r#""\ud800\ud800""#,
        r#""\udc00\ud800""#,
        r#""\ud800\u0041""#,
        r#""\ud800x""#,
        r#""\ud83d\ude00\ud800""#,
    ] {
        assert!(serde_json::from_str::<Chum>(&chum_json_with_name(name, "")).is_err());
    }
}

#[test]
fn json_boundary_rejects_malformed_unicode_in_arbitrary_nested_values_and_keys() {
    for extra in [
        r#", "appearance":{"nested":{"text":"\ud800"}}"#,
        r#", "appearance":{"nested":{"\udc00":"text"}}"#,
    ] {
        assert!(serde_json::from_str::<Chum>(&chum_json_with_name(r#""Ledger""#, extra)).is_err());
    }
}

#[test]
fn json_boundary_valid_surrogate_pairs_decode_and_roundtrip_losslessly() {
    let json = chum_json_with_name(
        r#""a\ud83d\ude00z""#,
        r#", "appearance":{"nested":{"\ud83d\ude00":"\ud834\udd1e"}}"#,
    );
    let chum: Chum = serde_json::from_str(&json).unwrap();
    assert_eq!(chum.name.as_str(), "a😀z");
    assert_eq!(chum.appearance.as_ref().unwrap()["nested"]["😀"], json!("𝄞"));
    let persisted_json = serde_json::to_vec(&chum).unwrap();
    let restored: Chum = serde_json::from_slice(&persisted_json).unwrap();
    assert_eq!(restored.name.as_str(), "a😀z");
    assert_eq!(restored.appearance.as_ref().unwrap()["nested"]["😀"], json!("𝄞"));
    assert_eq!(restored, chum);
}

#[test]
fn json_boundary_rejects_invalid_utf8_bytes_without_replacement() {
    let mut bytes = chum_json_with_name(r#""x""#, "").into_bytes();
    let name_position = bytes.windows(3).position(|part| part == b"\"x\"").unwrap() + 1;
    bytes[name_position] = 0xff;
    assert!(serde_json::from_slice::<Chum>(&bytes).is_err());
}

#[test]
fn connector_installs_keep_tools_in_their_own_namespace() {
    // ADR-0018: enabled tools and user classifications belong to the install's connector.
    let valid = fixtures()["ConnectorInstall"]["valid"].clone();
    let install: ConnectorInstall = serde_json::from_value(valid.clone()).unwrap();
    assert_eq!(
        install.tool_effects.get(&ToolName::new("files.stat").unwrap()),
        Some(&EffectClass::Read)
    );
    for (field, value) in [
        ("enabledTools", json!(["mail.send"])),
        ("enabledTools", json!(["filesx.read"])),
        ("toolEffects", json!({"mail.send": "read"})),
        ("toolEffects", json!({"files.stat": "unknown"})),
        ("toolEffects", json!({"files": "read"})),
    ] {
        let mut v = valid.clone();
        v[field] = value;
        assert!(serde_json::from_value::<ConnectorInstall>(v).is_err(), "{field}");
    }
    let mut v = valid;
    v.as_object_mut().unwrap().remove("toolEffects");
    assert!(serde_json::from_value::<ConnectorInstall>(v).is_err());
}
