mod support;
use openchums_core::*;
use openchums_protocol::*;
use openchums_store::*;
use serde_json::json;
use support::*;
#[test]
fn routing_prefixes_continuations_and_usage_restored_after_restart() {
    let temp = tempfile::tempdir().unwrap();
    let home = init_home(temp.path()).unwrap();
    let db = Database::open(&home.database).unwrap();
    migrate(&db, &migrations(), &Fixed(T0)).unwrap();
    chum_repository(&db).insert(&chum(A)).unwrap();
    let token = "chatgpt-access-token-6d1f2a9e8b7c";
    EncryptedFileSecretStore::open(&home.secrets, "correct horse battery staple")
        .unwrap()
        .set("auth:chatgpt", token.as_bytes())
        .unwrap();
    let r = routing_repository(&db);
    for (n, family, role, model, effort, reason) in [
        (1, "luna", "base", "gpt-luna-6", "medium", "routine"),
        (
            2,
            "sol",
            "specialist_analysis",
            "gpt-6.1-sol",
            "high",
            "task_requirement",
        ),
    ] {
        r.insert_route(&parse(json!({"id":format!("route_{n:06}"),"sessionId":"ses_000001","taskId":"task_000001","role":role,"family":family,"resolvedModelId":model,"effort":effort,"reason":reason,"budget":{},"createdAt":T0+n-1}))).unwrap();
    }
    let mut prefix: PromptPrefixVersion = parse(
        json!({"id":"pfx_000001","chumId":A,"profileHash":"a".repeat(64),"instructionsHash":"b".repeat(64),"skillPins":[{"name":"quantity-report","version":2}],"toolSchemaHash":"c".repeat(64),"serializationVersion":1,"createdAt":T0}),
    );
    let p = r.intern_prefix_version(&prefix).unwrap();
    prefix.id = id("pfx_000002");
    assert_eq!(r.intern_prefix_version(&prefix).unwrap().id, p.id);
    let continuation: ContinuationState = parse(
        json!({"sessionId":"ses_000001","family":"luna","modelId":"gpt-luna-6","prefixHash":"d".repeat(64),"effort":"medium","cacheKey":format!("oc_{}","e".repeat(40)),"turns":3,"tokens":1500,"ref":"resp_abc","generation":0}),
    );
    r.save_continuation(&continuation).unwrap();
    let unavailable = json!({"availability":"unavailable"});
    for (n, family, model, input, output, cache) in [
        (
            1,
            "luna",
            "gpt-luna-6",
            json!({"availability":"provider","value":200}),
            100,
            json!({"availability":"provider","value":800}),
        ),
        (
            2,
            "sol",
            "gpt-6.1-sol",
            unavailable.clone(),
            50,
            unavailable.clone(),
        ),
    ] {
        usage_repository(&db).insert(&parse(json!({"turnId":format!("turn_{n:06}"),"sessionId":"ses_000001","chumId":A,"taskId":"task_000001","category":"execution","family":family,"modelId":model,"effort":"medium","inputTokens":input,"outputTokens":{"availability":"provider","value":output},"cacheReadTokens":cache,"cacheWriteTokens":unavailable,"reasoningTokens":unavailable,"recordedAt":T0}))).unwrap();
    }
    let filter = UsageRepositoryFilter {
        task_id: Some(id("task_000001")),
        ..Default::default()
    };
    let before = sum_usage(&usage_repository(&db).list(&filter).unwrap());
    drop(r);
    drop(db);
    let db = Database::open(&home.database).unwrap();
    migrate(&db, &migrations(), &Fixed(T0)).unwrap();
    let r = routing_repository(&db);
    let routes = r.routes_by_task(&id("task_000001")).unwrap();
    assert_eq!(
        routes
            .iter()
            .map(|r| format!(
                "{}:{}",
                serde_json::to_value(r.family).unwrap().as_str().unwrap(),
                serde_json::to_value(r.reason).unwrap().as_str().unwrap()
            ))
            .collect::<Vec<_>>(),
        vec!["luna:routine", "sol:task_requirement"]
    );
    assert_eq!(r.get_prefix_version(&p.id).unwrap(), Some(p));
    assert_eq!(r.continuations(&id("ses_000001")).unwrap(), vec![continuation]);
    let after = usage_repository(&db).list(&filter).unwrap();
    let totals = sum_usage(&after);
    assert_eq!(totals, before);
    assert!(totals.unmeasured.contains(&"inputTokens".to_string()));
    assert!(matches!(after[1].input_tokens, Metric::Unavailable {}));
    assert!(
        db.execute_batch("UPDATE prefix_versions SET data='{}'")
            .unwrap_err()
            .message()
            .contains("immutable")
    );
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    assert!(
        !std::fs::read(&home.database)
            .unwrap()
            .windows(token.len())
            .any(|b| b == token.as_bytes())
    );
}
