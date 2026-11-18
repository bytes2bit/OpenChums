mod support;
use openchums_core::*;
use openchums_protocol::*;
use openchums_store::*;
use serde_json::json;
use support::*;
fn memory(n: usize, c: &str, key: &str, statement: &str, time: i64) -> MemoryRecord {
    parse(
        json!({"id":format!("mem_{n:06}"),"chumId":c,"kind":"fact","subjectKey":key,"statement":statement,"epistemic":"observed","provenance":[{"kind":"artifact","ref":"a".repeat(64)}],"scope":"chum","createdAt":time}),
    )
}
fn remember(f: &Fixture, n: usize, c: &str, key: &str, statement: &str, time: i64) {
    let r = memory_repository(&f.db);
    let supersedes = r.active_for(&id(c), key).unwrap().map(|m| m.id);
    r.apply(&MemoryWrite::Insert {
        record: memory(n, c, key, statement, time),
        supersedes,
    })
    .unwrap();
}
#[test]
fn memory_supersession_keeps_history_and_one_active() {
    let f = Fixture::new();
    remember(
        &f,
        1,
        A,
        "report.daily.input_folder",
        "Inputs arrive in ~/Inbox/Reports.",
        T0,
    );
    remember(
        &f,
        2,
        A,
        "report.daily.input_folder",
        "Inputs arrive in ~/Inbox/Quantities.",
        T0 + 1,
    );
    let r = memory_repository(&f.db);
    assert_eq!(
        r.active_for(&id(A), "report.daily.input_folder")
            .unwrap()
            .unwrap()
            .statement
            .as_str(),
        "Inputs arrive in ~/Inbox/Quantities."
    );
    assert_eq!(
        r.history(&id(A), "report.daily.input_folder")
            .unwrap()
            .iter()
            .map(|m| m.superseded_by.is_some())
            .collect::<Vec<_>>(),
        vec![false, true]
    );
}
#[test]
fn database_refuses_second_active_memory_for_same_subject() {
    let f = Fixture::new();
    remember(&f, 1, A, "report.daily.count", "Twelve reports.", T0);
    let r = memory_repository(&f.db);
    assert!(
        r.apply(&MemoryWrite::Insert {
            record: memory(2, A, "report.daily.count", "Thirteen reports.", T0),
            supersedes: None
        })
        .unwrap_err()
        .message()
        .contains("UNIQUE")
    );
    assert_eq!(r.history(&id(A), "report.daily.count").unwrap().len(), 1);
}
#[test]
fn fts5_search_deterministic_scoped_and_active_only() {
    let f = Fixture::new();
    for (n, c, key, s, t) in [
        (
            1,
            A,
            "report.daily.input_folder",
            "Daily report inputs arrive in the Inbox folder.",
            T0,
        ),
        (
            2,
            A,
            "report.weekly.recipient",
            "The weekly report goes to the warehouse manager.",
            T0,
        ),
        (3, A, "pref.language", "The user prefers replies in French.", T0),
        (
            4,
            B,
            "report.daily.input_folder",
            "Chum B also has a daily report folder.",
            T0,
        ),
        (
            5,
            A,
            "report.daily.input_folder",
            "Daily report inputs now arrive in Quantities.",
            T0 + 5,
        ),
    ] {
        remember(&f, n, c, key, s, t)
    }
    let r = memory_repository(&f.db);
    let first = r.search(&id(A), "daily report folder", 10).unwrap();
    assert!(
        first
            .iter()
            .all(|m| m.chum_id == id(A) && m.superseded_by.is_none())
    );
    assert!(
        first
            .iter()
            .any(|m| m.subject_key.as_str() == "report.daily.input_folder")
    );
    assert!(
        !first
            .iter()
            .any(|m| m.statement.as_str() == "Daily report inputs arrive in the Inbox folder.")
    );
    for _ in 0..5 {
        assert_eq!(r.search(&id(A), "daily report folder", 10).unwrap(), first)
    }
    assert_eq!(
        r.search(&id(A), "français FRENCH", 10)
            .unwrap()
            .iter()
            .map(|m| m.subject_key.as_str())
            .collect::<Vec<_>>(),
        vec!["pref.language"]
    );
}
#[test]
fn queries_cannot_inject_fts_syntax() {
    let f = Fixture::new();
    // Operators arrive as quoted words, never as syntax; the short `OR` is not a content word.
    assert_eq!(
        fts_query("report\" OR chum_id:* NEAR("),
        Some("\"report\"* OR \"chum_id\"* OR \"near\"*".into())
    );
    assert_eq!(
        fts_query("\"AND\" NOT( reportage* \"x\""),
        Some("\"reportage\"*".into())
    );
    assert!(fts_query("  ").is_none());
    assert!(
        memory_repository(&f.db)
            .search(&id(A), "\") OR 1=1 --", 10)
            .unwrap()
            .is_empty()
    );
}
#[test]
fn sc_12_function_words_and_short_tokens_never_match_unrelated_records() {
    let f = Fixture::new();
    remember(&f, 1, A, "a.one", "The falcon near the harbor guards it", T0);
    remember(&f, 2, A, "a.two", "Daily report inputs arrive in the inbox", T0);
    assert_eq!(
        fts_query("Prepare the daily report for us"),
        Some("\"prepare\"* OR \"daily\"* OR \"report\"*".into())
    );
    let hits = memory_repository(&f.db)
        .search(&id(A), "Prepare the daily report for us", 10)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].subject_key.as_str(), "a.two");
    assert!(fts_query("the of a to it is").is_none());
    assert_eq!(
        fts_query("Où sont les rapports du jour ?"),
        Some("\"rapports\"* OR \"jour\"*".into())
    );
}
#[test]
fn memory_use_feeds_ranking_and_deletion_removes_fts_row() {
    let f = Fixture::new();
    remember(&f, 1, A, "a.one", "warehouse stock count", T0);
    remember(&f, 2, A, "a.two", "warehouse stock count", T0);
    let r = memory_repository(&f.db);
    let result = r.search(&id(A), "warehouse stock", 10).unwrap();
    let (x, y) = (&result[0], &result[1]);
    r.mark_used(std::slice::from_ref(&y.id), at(T0 + 100)).unwrap();
    assert_eq!(
        r.search(&id(A), "warehouse stock", 10)
            .unwrap()
            .iter()
            .map(|m| m.id.clone())
            .collect::<Vec<_>>(),
        vec![y.id.clone(), x.id.clone()]
    );
    r.delete(&y.id).unwrap();
    assert!(r.get(&y.id).unwrap().is_none());
    assert_eq!(r.search(&id(A), "warehouse stock", 10).unwrap()[0].id, x.id);
    assert_eq!(
        f.db.with_conn(|c| c.query_row("SELECT count(*) FROM memories_fts", [], |r| r.get::<_, i64>(0)))
            .unwrap(),
        1
    );
}
fn grant(n: usize) -> Grant {
    parse(
        json!({"id":format!("grant_{n:06}"),"chumId":A,"tool":"mail.send","constraints":{"destinations":["boss@example.test"]},"effectCeiling":"external.irreversible","expiresAt":T0+1000,"dailyLimit":3,"allowTainted":false,"createdByClientId":"client_000001","createdAt":T0}),
    )
}
#[test]
fn inv_03_inv_08_action_identity_immutable_execution_count_first_time() {
    let f = Fixture::new();
    task_repository(&f.db).insert_if_new(&task(1, "k")).unwrap();
    let r = action_repository(&f.db);
    let mut a = action();
    r.insert(&a).unwrap();
    let proposed = a.state;
    a.state = ActionState::Approved;
    a.grant_id = Some(id("grant_000001"));
    a.updated_at = at(T0 + 1);
    r.update(&a, proposed).unwrap();
    assert_eq!(r.count_executed_under_grant(&id("grant_000001"), T0).unwrap(), 0);
    a.state = ActionState::Executing;
    a.updated_at = at(T0 + 2);
    r.update(&a, ActionState::Approved).unwrap();
    a.state = ActionState::Succeeded;
    a.updated_at = at(T0 + 3);
    r.update(&a, ActionState::Executing).unwrap();
    assert_eq!(r.count_executed_under_grant(&id("grant_000001"), T0).unwrap(), 1);
    assert_eq!(
        r.count_executed_under_grant(&id("grant_000001"), T0 + 3).unwrap(),
        0
    );
    assert_eq!(r.list_by_state(&[ActionState::Succeeded], None).unwrap().len(), 1);
    let mut changed = a.clone();
    changed.payload_hash = Sha256::new("b".repeat(64)).unwrap();
    assert!(
        r.update(&changed, ActionState::Succeeded)
            .unwrap_err()
            .message()
            .contains("immutable")
    );
    a.id = id("act_000002");
    assert!(r.insert(&a).unwrap_err().message().contains("UNIQUE"));
}
#[test]
fn inv_08_action_update_is_compare_and_set_on_prior_state() {
    let f = Fixture::new();
    task_repository(&f.db).insert_if_new(&task(1, "k")).unwrap();
    let r = action_repository(&f.db);
    r.insert(&action()).unwrap();
    // Two writers both read the action as proposed; only the first write lands.
    let mut asked = action();
    asked.state = ActionState::AwaitingApproval;
    asked.updated_at = at(T0 + 1);
    r.update(&asked, ActionState::Proposed).unwrap();
    let mut granted = action();
    granted.state = ActionState::Approved;
    granted.grant_id = Some(id("grant_000001"));
    granted.updated_at = at(T0 + 2);
    let err = r.update(&granted, ActionState::Proposed).unwrap_err();
    assert_eq!(err.code(), ErrorCode::Conflict);
    assert!(err.message().contains("awaiting_approval, not proposed"));
    let stored = r.get(&asked.id).unwrap().unwrap();
    assert_eq!(stored.state, ActionState::AwaitingApproval);
    assert_eq!(stored.grant_id, None);
    assert_eq!(r.count_executed_under_grant(&id("grant_000001"), T0).unwrap(), 0);
}
#[test]
fn only_active_grants_listed() {
    let f = Fixture::new();
    let r = grant_repository(&f.db);
    r.insert(&grant(1)).unwrap();
    let mut g = grant(2);
    g.expires_at = at(T0);
    r.insert(&g).unwrap();
    let mut g = grant(3);
    r.insert(&g).unwrap();
    g.revoked_at = Some(at(T0));
    r.update(&g).unwrap();
    assert_eq!(
        r.list_active(&id(A), at(T0))
            .unwrap()
            .iter()
            .map(|g| g.id.as_str())
            .collect::<Vec<_>>(),
        vec!["grant_000001"]
    );
}
#[test]
fn removing_a_connector_revokes_its_namespace_for_every_chum() {
    let f = Fixture::new();
    let r = grant_repository(&f.db);
    let mk = |n: usize, chum: &str, tool: &str| {
        let mut g = grant(n);
        g.chum_id = id(chum);
        g.tool = ToolName::new(tool).unwrap();
        g
    };
    for g in [
        mk(1, A, "my_mail.send"),
        mk(2, B, "my_mail.drafts.save"),
        mk(3, A, "myxmail.send"), // `_` is not a wildcard
        mk(4, A, "my_mail2.send"),
        mk(5, B, "mail.send"),
    ] {
        r.insert(&g).unwrap();
    }
    let mut old = mk(6, A, "my_mail.send");
    old.revoked_at = Some(at(T0 - 5));
    r.insert(&old).unwrap();
    let revoked = r.revoke_namespace("my_mail", at(T0 + 7)).unwrap();
    assert_eq!(
        revoked.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
        ["grant_000001", "grant_000002"]
    );
    assert!(revoked.iter().all(|g| g.revoked_at == Some(at(T0 + 7))));
    for (n, revoked_at) in [
        (1, Some(T0 + 7)),
        (2, Some(T0 + 7)),
        (3, None),
        (4, None),
        (5, None),
        (6, Some(T0 - 5)),
    ] {
        let stored = r.get(&id(&format!("grant_{n:06}"))).unwrap().unwrap();
        assert_eq!(stored.revoked_at, revoked_at.map(at), "grant {n}");
    }
    assert!(
        r.list_active(&id(B), at(T0))
            .unwrap()
            .iter()
            .all(|g| g.tool.as_str() == "mail.send")
    );
    assert!(r.revoke_namespace("my_mail", at(T0 + 8)).unwrap().is_empty());
}
#[test]
fn alerts_and_connector_installs_roundtrip() {
    let f = Fixture::new();
    let r = alert_repository(&f.db);
    let mut a: Alert = parse(
        json!({"id":"alert_000001","chumId":A,"kind":"finding","state":"unread","title":"Twelve reports arrived","body":"","createdAt":T0}),
    );
    r.insert(&a).unwrap();
    a.state = AlertState::Seen;
    r.update(&a).unwrap();
    assert!(
        r.list_by_chum(&id(A), Some(&[AlertState::Unread]))
            .unwrap()
            .is_empty()
    );
    assert_eq!(r.list_by_chum(&id(A), None).unwrap().len(), 1);
    let mut c: ConnectorInstall = parse(
        json!({"id":"conn_000001","connector":"files","version":"0.1.0","packageHash":"a".repeat(64),"trustTier":"builtin","state":"installed","enabledTools":[],"accountRefs":[],"config":{},"toolEffects":{},"installedAt":T0}),
    );
    let r = connector_repository(&f.db);
    r.insert(&c).unwrap();
    assert_eq!(r.list().unwrap().len(), 1);
    c.id = id("conn_000002");
    assert!(r.insert(&c).unwrap_err().message().contains("UNIQUE"));
}
#[test]
fn audit_is_append_only_by_database_triggers() {
    let f = Fixture::new();
    let a: AuditEntry = parse(
        json!({"id":"audit_000001","at":T0,"actor":{"kind":"client","id":"client_000001"},"what":"grant.create","refs":{"grantId":"grant_000001"},"hashes":[]}),
    );
    let r = audit_log(&f.db);
    r.append(&a).unwrap();
    for sql in ["UPDATE audit_log SET what='x'", "DELETE FROM audit_log"] {
        assert!(
            f.db.execute_batch(sql)
                .unwrap_err()
                .message()
                .contains("append-only")
        )
    }
    assert_eq!(
        r.list(Some(&AuditFilter {
            what: Some("grant.create".into()),
            since: None
        }))
        .unwrap(),
        vec![a]
    );
}
#[test]
fn audit_rejects_payload_content() {
    assert!(serde_json::from_value::<AuditEntry>(json!({"id":"audit_000002","at":T0,"actor":{"kind":"runtime"},"what":"action.execute","refs":{},"hashes":[],"payload":{"body":"secret"}})).is_err());
}
#[test]
fn grant_execution_query_accepts_preepoch_local_midnight_lower_bound() {
    let f = Fixture::new();
    task_repository(&f.db).insert_if_new(&task(1, "k")).unwrap();
    let r = action_repository(&f.db);
    let mut a = action();
    a.state = ActionState::Executing;
    a.created_at = at(0);
    a.updated_at = at(0);
    a.grant_id = Some(id("grant_000001"));
    r.insert(&a).unwrap();
    assert_eq!(
        r.count_executed_under_grant(&id("grant_000001"), -3_600_000)
            .unwrap(),
        1
    );
    assert_eq!(r.count_executed_under_grant(&id("grant_000001"), 1).unwrap(), 0);
}
