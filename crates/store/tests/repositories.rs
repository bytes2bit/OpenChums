mod support;
use openchums_core::*;
use openchums_protocol::*;
use openchums_store::*;
use serde_json::json;
use std::sync::Arc;
use support::*;
#[test]
fn chum_roundtrips_appearance_updates_and_absence() {
    let f = Fixture::new();
    let r = chum_repository(&f.db);
    let mut c = chum("chum_000001");
    c.appearance = Some(parse(json!({"palette":"sea","mascot":{"pose":"wave"}})));
    r.insert(&c).unwrap();
    assert_eq!(r.get(&c.id).unwrap(), Some(c.clone()));
    c.paused = true;
    r.update(&c).unwrap();
    assert!(r.get(&c.id).unwrap().unwrap().paused);
    assert_eq!(r.list().unwrap().len(), 3);
    assert!(r.get(&id("chum_000404")).unwrap().is_none());
}
#[test]
fn chum_rejects_invalid_entities_and_duplicate_ids() {
    let f = Fixture::new();
    assert!(serde_json::from_value::<Chum>(json!({"id":"chum_000001","name":"Ledger","timezone":"Nowhere/Land","locale":"fr-FR","paused":false,"createdAt":T0})).is_err());
    assert!(
        chum_repository(&f.db)
            .insert(&chum(A))
            .unwrap_err()
            .message()
            .contains("UNIQUE")
    );
}
#[test]
fn responsibilities_triggers_cursor_and_foreign_key() {
    let f = Fixture::new();
    let resp: Responsibility = parse(
        json!({"id":"resp_000001","chumId":A,"title":"Daily report","description":"Prepare the quantity report.","triggerIds":["trg_000001"],"skillNames":["quantity-report"]}),
    );
    let rr = responsibility_repository(&f.db);
    rr.insert(&resp).unwrap();
    assert_eq!(rr.list_by_chum(&id(A)).unwrap(), vec![resp]);
    let mut t: Trigger = parse(
        json!({"id":"trg_000001","chumId":A,"title":"Weekdays 07:30","spec":{"kind":"schedule","cron":"30 7 * * 1-5"}}),
    );
    let r = trigger_repository(&f.db);
    r.insert(&t).unwrap();
    assert_eq!(r.get(&t.id).unwrap(), Some(t.clone()));
    assert_eq!(r.list_enabled().unwrap(), vec![t.clone()]);
    assert_eq!(r.list_by_chum(&id(A)).unwrap(), vec![t.clone()]);
    t.enabled = false;
    r.update(&t).unwrap();
    assert!(r.list_enabled().unwrap().is_empty());
    assert!(r.get_evaluated_until(&t.id).unwrap().is_none());
    r.set_evaluated_until(&t.id, at(123)).unwrap();
    assert_eq!(r.get_evaluated_until(&t.id).unwrap(), Some(at(123)));
    t.id = id("trg_000002");
    t.chum_id = id("chum_000404");
    assert!(r.insert(&t).unwrap_err().message().contains("FOREIGN KEY"));
}
#[test]
fn detects_corrupted_entity_on_read() {
    let f = Fixture::new();
    f.db.execute(
        "UPDATE chums SET data=json_set(data,'$.locale',42) WHERE id=?",
        [A],
    )
    .unwrap();
    assert!(
        chum_repository(&f.db)
            .get(&id(A))
            .unwrap_err()
            .message()
            .contains("fails validation")
    );
}
fn event(n: usize) -> Event {
    parse(
        json!({"id":format!("evt_{n:06}"),"source":"mail","type":"message.received","externalId":"<m1@example.test>","receivedAt":T0}),
    )
}
#[test]
fn inv_08_event_deduplicated_by_source_and_external_id() {
    let f = Fixture::new();
    let r = event_repository(&f.db);
    assert!(r.insert_if_new(&event(1)).unwrap());
    assert!(!r.insert_if_new(&event(2)).unwrap());
    assert_eq!(
        r.get_by_source_external_id("mail", "<m1@example.test>")
            .unwrap()
            .unwrap()
            .id,
        id("evt_000001")
    );
    assert!(f.db.execute_batch("INSERT INTO events(id,source,external_id,type,received_at,data) VALUES('evt_x','mail','<m1@example.test>','t',0,'{}')").unwrap_err().message().contains("UNIQUE"));
}
#[test]
fn inv_08_duplicate_task_returns_existing_and_sql_uniqueness() {
    let f = Fixture::new();
    let r = task_repository(&f.db);
    assert!(r.insert_if_new(&task(1, "k")).unwrap().created);
    let again = r.insert_if_new(&task(2, "k")).unwrap();
    assert!(!again.created);
    assert_eq!(again.task.id, id("task_000001"));
    assert!(f.db.execute("INSERT INTO tasks(id,chum_id,idempotency_key,state,created_at,updated_at,data) VALUES('task_x',?,'k','queued',0,0,'{}')",[A]).unwrap_err().message().contains("UNIQUE"));
}
#[test]
fn task_updates_filter_state_and_preserve_identity() {
    let f = Fixture::new();
    let r = task_repository(&f.db);
    let mut t = task(1, "k");
    r.insert_if_new(&t).unwrap();
    t.state = TaskState::Blocked;
    t.blocked = Some(parse(
        json!({"reason":"missing_input","message":"Put the files in the folder."}),
    ));
    r.update(&t).unwrap();
    assert_eq!(r.list_by_state(&[TaskState::Blocked], None).unwrap().len(), 1);
    assert!(
        r.list_by_state(&[TaskState::Blocked], Some(&id(B)))
            .unwrap()
            .is_empty()
    );
    t.idempotency_key = Text::new("other").unwrap();
    assert!(r.update(&t).unwrap_err().message().contains("immutable"));
}
fn tasks(f: &Fixture) {
    let r = task_repository(&f.db);
    r.insert_if_new(&task(1, "k1")).unwrap();
    r.insert_if_new(&task(2, "k2")).unwrap();
}
#[test]
fn inv_09_lease_exclusion_across_two_connections() {
    let f = Fixture::new();
    tasks(&f);
    let other = Database::open(&f.home.database).unwrap();
    let a = lease_repository(&f.db, Arc::new(Ids::default()))
        .acquire(&[id("sap:main")], &id("task_000001"), at(T0), 60000)
        .unwrap();
    let b = lease_repository(&other, Arc::new(Ids::default()))
        .acquire(&[id("sap:main")], &id("task_000002"), at(T0 + 1), 60000)
        .unwrap();
    assert!(matches!(a, AcquireResult::Acquired { .. }));
    assert!(matches!(b, AcquireResult::Conflicts(_)));
}
#[test]
fn inv_09_lease_heartbeat_expiry_release() {
    let f = Fixture::new();
    tasks(&f);
    let r = lease_repository(&f.db, Arc::new(Ids::default()));
    r.acquire(&[id("sap:main")], &id("task_000001"), at(T0), 10000)
        .unwrap();
    assert!(r.heartbeat(&id("task_000001"), at(T0 + 9000), 10000).unwrap());
    assert_eq!(r.list().unwrap()[0].expires_at, at(T0 + 19000));
    assert!(!r.heartbeat(&id("task_000001"), at(T0 + 19000), 10000).unwrap());
    assert_eq!(
        r.expire(at(T0 + 19000))
            .unwrap()
            .iter()
            .map(|l| l.name.as_str())
            .collect::<Vec<_>>(),
        vec!["sap:main"]
    );
    assert!(r.list().unwrap().is_empty());
    r.acquire(&[id("sap:main")], &id("task_000002"), at(T0 + 20000), 10000)
        .unwrap();
    r.release(&id("task_000002")).unwrap();
    assert!(r.list().unwrap().is_empty());
}
fn sessions(f: &Fixture) {
    for (s, c) in [("ses_00000a", A), ("ses_00000b", B)] {
        session_repository(&f.db).insert(&session(s, c)).unwrap();
    }
}
fn msg(n: usize, c: &str, s: &str) -> Message {
    parse(
        json!({"id":format!("msg_{n:06}"),"chumId":c,"seq":1,"sessionId":s,"role":"user","content":{"text":"hi"},"createdAt":T0}),
    )
}
#[test]
fn sessions_roundtrip_foreground_pointer_and_task_lookup() {
    let f = Fixture::new();
    sessions(&f);
    let r = session_repository(&f.db);
    let mut s = r.get(&id("ses_00000a")).unwrap().unwrap();
    s.state = SessionState::Parked;
    r.update(&s).unwrap();
    assert_eq!(r.get(&s.id).unwrap().unwrap().state, SessionState::Parked);
    assert!(r.get_foreground(&id(A)).unwrap().is_none());
    r.set_foreground(&id(A), Some(&s.id)).unwrap();
    assert_eq!(r.get_foreground(&id(A)).unwrap(), Some(s.id));
    r.set_foreground(&id(A), None).unwrap();
    assert!(r.get_foreground(&id(A)).unwrap().is_none());
    assert_eq!(r.list_by_chum(&id(A)).unwrap().len(), 1);
    assert!(r.list_by_task(&id("task_000001")).unwrap().is_empty());
}
#[test]
fn session_taint_mark_is_atomic_and_sticky() {
    let f = Fixture::new();
    sessions(&f);
    let r = session_repository(&f.db);
    let stale = r.get(&id("ses_00000a")).unwrap().unwrap();
    assert!(r.mark_tainted(&stale.id).unwrap());
    assert!(!r.mark_tainted(&stale.id).unwrap());
    // A writer that read the session before the mark cannot clear it (§10.5, ADR-0016).
    let mut s = stale;
    s.turns = NonNegInt::new(3).unwrap();
    r.update(&s).unwrap();
    let got = r.get(&s.id).unwrap().unwrap();
    assert!(got.tainted);
    assert_eq!(got.turns.get(), 3);
    assert!(!r.get(&id("ses_00000b")).unwrap().unwrap().tainted);
    assert!(r.mark_tainted(&id("ses_00000c")).is_err());
    let mut missing = got.clone();
    missing.id = id("ses_00000c");
    assert!(r.update(&missing).is_err());
}
#[test]
fn inv_07_two_connections_assign_gap_free_per_chum_sequences() {
    let f = Fixture::new();
    sessions(&f);
    let other = Database::open(&f.home.database).unwrap();
    let a = message_repository(&f.db);
    let b = message_repository(&other);
    let workers: Vec<_> = (0..2)
        .map(|writer| {
            let r = if writer == 0 { a.clone() } else { b.clone() };
            std::thread::spawn(move || {
                for n in 1..=20 {
                    let c = if writer == 0 { A } else { B };
                    let s = if writer == 0 { "ses_00000a" } else { "ses_00000b" };
                    r.append(&msg(n + writer * 20, c, s)).unwrap();
                }
            })
        })
        .collect();
    for h in workers {
        h.join().unwrap()
    }
    for c in [A, B] {
        assert_eq!(
            a.list_by_chum(&id(c), None, None)
                .unwrap()
                .iter()
                .map(|m| m.seq.get())
                .collect::<Vec<_>>(),
            (1..=20).collect::<Vec<_>>()
        );
    }
}
#[test]
fn inv_07_failed_message_append_leaves_no_gap() {
    let f = Fixture::new();
    sessions(&f);
    let r = message_repository(&f.db);
    r.append(&msg(1, A, "ses_00000a")).unwrap();
    assert!(
        r.append(&msg(2, A, "ses_404404"))
            .unwrap_err()
            .message()
            .contains("FOREIGN KEY")
    );
    r.append(&msg(3, A, "ses_00000a")).unwrap();
    assert_eq!(
        r.list_by_chum(&id(A), None, None)
            .unwrap()
            .iter()
            .map(|m| m.seq.get())
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(r.list_by_chum(&id(A), Some(1), None).unwrap()[0].seq.get(), 2);
    assert_eq!(r.list_by_session(&id("ses_00000a")).unwrap().len(), 2);
}
#[test]
fn event_stream_gap_free_scoped_and_resumable() {
    let f = Fixture::new();
    let r = event_stream(&f.db);
    for i in 0..5 {
        r.publish(&id(A), "task.updated", &parse(json!({"i":i})), at(T0))
            .unwrap();
    }
    r.publish(&id(B), "task.updated", &parse(json!({"i":0})), at(T0))
        .unwrap();
    assert_eq!(
        r.since(&id(A), 0, None)
            .unwrap()
            .iter()
            .map(|e| e.seq)
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5]
    );
    let resumed = r.since(&id(A), 3, None).unwrap();
    assert_eq!(resumed.len(), 2);
    for (e, i) in resumed.iter().zip(3..5) {
        assert_eq!(e.chum_id, id(A));
        assert_eq!(e.seq, i + 1);
        assert_eq!(e.at, at(T0));
        assert_eq!(e.kind, "task.updated");
        assert_eq!(serde_json::to_value(&e.data).unwrap(), json!({"i":i}));
    }
    assert_eq!(r.since(&id(B), 0, None).unwrap()[0].seq, 1);
}
#[test]
fn event_stream_reports_its_latest_sequence_per_chum() {
    let f = Fixture::new();
    let r = event_stream(&f.db);
    assert_eq!(r.latest_seq(&id(A)).unwrap(), 0);
    for _ in 0..3 {
        r.publish(&id(A), "chum.updated", &parse(json!({})), at(T0))
            .unwrap();
    }
    assert_eq!(r.latest_seq(&id(A)).unwrap(), 3);
    assert_eq!(r.latest_seq(&id(B)).unwrap(), 0);
}
fn client(id_: &str, hash: char) -> ClientRecord {
    parse(json!({"id": id_, "name": "Phone", "tokenHash": hash.to_string().repeat(64), "createdAt": T0}))
}
#[test]
fn inv_05_clients_store_unique_token_hashes_and_revoke_once() {
    let f = Fixture::new();
    let r = client_repository(&f.db);
    let phone = client("client_000001", 'a');
    r.insert(&phone).unwrap();
    let hash = Sha256::new("a".repeat(64)).unwrap();
    assert_eq!(r.get_by_token_hash(&hash).unwrap(), Some(phone.clone()));
    // Neither the id nor the token hash may be reused.
    assert_eq!(r.insert(&phone).unwrap_err().code(), ErrorCode::AlreadyExists);
    assert_eq!(
        r.insert(&client("client_000002", 'a')).unwrap_err().code(),
        ErrorCode::AlreadyExists
    );
    r.insert(&client("client_000002", 'b')).unwrap();
    assert_eq!(r.list().unwrap().len(), 2);
    let revoked = r.revoke(&phone.id, at(T0 + 10)).unwrap().unwrap();
    assert_eq!(revoked.revoked_at, Some(at(T0 + 10)));
    // Revocation is permanent and keeps its first time.
    assert_eq!(
        r.revoke(&phone.id, at(T0 + 99)).unwrap().unwrap().revoked_at,
        Some(at(T0 + 10))
    );
    assert_eq!(r.get(&phone.id).unwrap().unwrap().revoked_at, Some(at(T0 + 10)));
    assert!(r.revoke(&id("client_000404"), at(T0)).unwrap().is_none());
}
