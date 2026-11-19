use openchums_protocol::{Clock, EpochMs};
use openchums_store::*;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
struct Fixed;
impl Clock for Fixed {
    fn now(&self) -> EpochMs {
        EpochMs::new(123).unwrap()
    }
}
fn migrations() -> Vec<Migration> {
    vec![
        Migration {
            version: 1,
            name: "a".into(),
            sql: "CREATE TABLE a (id INTEGER PRIMARY KEY) STRICT".into(),
        },
        Migration {
            version: 2,
            name: "b".into(),
            sql: "CREATE TABLE b (id INTEGER PRIMARY KEY, a_id INTEGER REFERENCES a(id)) STRICT".into(),
        },
    ]
}
#[test]
fn creates_and_migrates_fresh_private_home() {
    let temp = tempfile::tempdir().unwrap();
    let home = init_home(temp.path().join("home")).unwrap();
    for p in [
        &home.config,
        &home.engine_state,
        &home.connectors,
        &home.chums,
        &home.secrets,
    ] {
        assert!(p.exists());
    }
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(home.root.join("engine"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(&home.config).unwrap().permissions().mode() & 0o777,
        0o600
    );
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(&home.root).unwrap().permissions().mode() & 0o777,
        0o700
    );
    #[cfg(windows)]
    assert!(openchums_util::private_fs::read_private_string(&home.config).is_ok());
    let db = Database::open(&home.database).unwrap();
    assert_eq!(db.journal_mode().unwrap(), "wal");
    assert_eq!(migrate(&db, &migrations(), &Fixed).unwrap(), vec![1, 2]);
    assert!(migrate(&db, &migrations(), &Fixed).unwrap().is_empty());
    assert_eq!(applied_versions(&db).unwrap(), vec![1, 2]);
}
#[test]
fn existing_config_is_preserved() {
    let t = tempfile::tempdir().unwrap();
    let h = init_home(t.path()).unwrap();
    fs::write(&h.config, "# mine\n").unwrap();
    init_home(t.path()).unwrap();
    assert_eq!(fs::read_to_string(h.config).unwrap(), "# mine\n");
}
#[test]
fn failed_migration_rolls_back_and_is_not_recorded() {
    let db = Database::open(":memory:").unwrap();
    let mut ms = migrations();
    ms.push(Migration {
        version: 3,
        name: "bad".into(),
        sql: "CREATE TABLE c (id INTEGER PRIMARY KEY); INSERT INTO nope VALUES (1);".into(),
    });
    assert!(migrate(&db, &ms, &Fixed).is_err());
    assert_eq!(applied_versions(&db).unwrap(), vec![1, 2]);
    assert_eq!(
        db.with_conn(
            |c| c.query_row("SELECT count(*) FROM sqlite_master WHERE name='c'", [], |r| r
                .get::<_, i64>(0))
        )
        .unwrap(),
        0
    );
}
#[test]
fn refuses_unknown_and_duplicate_migrations() {
    let db = Database::open(":memory:").unwrap();
    migrate(&db, &migrations(), &Fixed).unwrap();
    assert!(
        migrate(&db, &migrations()[..1], &Fixed)
            .unwrap_err()
            .message()
            .contains("unknown to this runtime")
    );
    let mut ms = migrations();
    ms.push(ms[0].clone());
    assert!(migrate(&db, &ms, &Fixed).is_err());
}
#[test]
fn nested_transactions_join_outer_rollback() {
    let db = Database::open(":memory:").unwrap();
    migrate(&db, &migrations(), &Fixed).unwrap();
    let result: StoreResult<()> = db.transaction(|| {
        db.execute("INSERT INTO a VALUES (1)", [])?;
        db.transaction(|| db.execute("INSERT INTO a VALUES (2)", []))?;
        Err(store_error("boom"))
    });
    assert_eq!(result.unwrap_err().message(), "boom");
    assert_eq!(
        db.with_conn(|c| c.query_row("SELECT count(*) FROM a", [], |r| r.get::<_, i64>(0)))
            .unwrap(),
        0
    );
}
#[test]
fn panic_rolls_back_and_connection_remains_usable() {
    let db = Database::open(":memory:").unwrap();
    migrate(&db, &migrations(), &Fixed).unwrap();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _: StoreResult<()> = db.transaction(|| {
            db.execute("INSERT INTO a VALUES(1)", [])?;
            panic!("boom")
        });
    }));
    assert!(caught.is_err());
    db.transaction(|| db.execute("INSERT INTO a VALUES(2)", []))
        .unwrap();
    assert_eq!(
        db.with_conn(|c| c.query_row("SELECT count(*) FROM a", [], |r| r.get::<_, i64>(0)))
            .unwrap(),
        1
    );
}
#[test]
fn caught_nested_error_joins_outer_without_savepoint() {
    let db = Database::open(":memory:").unwrap();
    migrate(&db, &migrations(), &Fixed).unwrap();
    db.transaction(|| {
        let inner: StoreResult<()> = db.transaction(|| {
            db.execute("INSERT INTO a VALUES(1)", [])?;
            Err(store_error("caught"))
        });
        assert!(inner.is_err());
        db.execute("INSERT INTO a VALUES(2)", [])
    })
    .unwrap();
    assert_eq!(
        db.with_conn(|c| c.query_row("SELECT count(*) FROM a", [], |r| r.get::<_, i64>(0)))
            .unwrap(),
        2
    );
}
#[test]
fn shared_connection_serializes_transactions_across_threads() {
    let db = Database::open(":memory:").unwrap();
    db.execute_batch("CREATE TABLE tally(n INTEGER) STRICT;INSERT INTO tally VALUES(0)")
        .unwrap();
    let mut handles = vec![];
    for _ in 0..2 {
        let db = db.clone();
        handles.push(std::thread::spawn(move || {
            for _ in 0..100 {
                db.transaction(|| db.execute("UPDATE tally SET n=n+1", []))
                    .unwrap()
            }
        }))
    }
    for h in handles {
        h.join().unwrap()
    }
    assert_eq!(
        db.with_conn(|c| c.query_row("SELECT n FROM tally", [], |r| r.get::<_, i64>(0)))
            .unwrap(),
        200
    );
}
