mod support;
use openchums_core::*;
use openchums_protocol::*;
use openchums_store::*;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::Arc,
};
use support::*;
#[test]
fn crash_child() {
    let Ok(root) = std::env::var("OPENCHUMS_STORE_CRASH_CHILD") else {
        return;
    };
    let h = init_home(root).unwrap();
    let db = Database::open(&h.database).unwrap();
    migrate(&db, &migrations(), &Fixed(T0)).unwrap();
    chum_repository(&db).insert(&chum(A)).unwrap();
    task_repository(&db).insert_if_new(&task(1, "k")).unwrap();
    lease_repository(&db, Arc::new(Ids::default()))
        .acquire(
            &[id("report:daily"), id("sap:main")],
            &id("task_000001"),
            at(T0),
            30000,
        )
        .unwrap();
    let mut a = action();
    a.state = ActionState::Approved;
    action_repository(&db).insert(&a).unwrap();
    a.state = ActionState::Executing;
    a.updated_at = at(T0 + 2);
    action_repository(&db).update(&a, ActionState::Approved).unwrap();
    db.execute_batch("CREATE TABLE crash_probe(id INTEGER PRIMARY KEY) STRICT")
        .unwrap();
    let _: StoreResult<()> = db.transaction(|| {
        db.execute_batch("INSERT INTO crash_probe VALUES(1)")?;
        println!("executing");
        std::io::stdout().flush().unwrap();
        loop {
            std::thread::park();
        }
    });
}
fn kill_child(root: &std::path::Path) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash_child", "--nocapture"])
        .env("OPENCHUMS_STORE_CRASH_CHILD", root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    loop {
        assert!(
            stdout.read_line(&mut line).unwrap() > 0,
            "child stopped before executing: {line}"
        );
        if line.contains("executing") {
            break;
        }
        line.clear();
    }
    child.kill().unwrap();
    let status = child.wait().unwrap();
    #[cfg(unix)]
    assert_eq!(std::os::unix::process::ExitStatusExt::signal(&status), Some(9));
    #[cfg(windows)]
    assert_eq!(status.code(), Some(1));
}
#[test]
fn inv_08_sigkill_recovers_in_doubt_and_expired_leases_idempotently() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("home");
    kill_child(&root);
    let db = Database::open(init_home(&root).unwrap().database).unwrap();
    migrate(&db, &migrations(), &Fixed(T0 + 60000)).unwrap();
    let report = recover_on_open(&db, &Fixed(T0 + 60000)).unwrap();
    assert_eq!(report.in_doubt.len(), 1);
    assert_eq!(report.in_doubt[0].id, id("act_000001"));
    assert_eq!(report.in_doubt[0].state, ActionState::InDoubt);
    assert_eq!(
        action_repository(&db)
            .get(&id("act_000001"))
            .unwrap()
            .unwrap()
            .state,
        ActionState::InDoubt
    );
    assert_eq!(
        report
            .released_leases
            .iter()
            .map(|l| l.name.as_str())
            .collect::<Vec<_>>(),
        vec!["report:daily", "sap:main"]
    );
    assert!(
        lease_repository(&db, Arc::new(Ids::default()))
            .list()
            .unwrap()
            .is_empty()
    );
    assert!(
        recover_on_open(&db, &Fixed(T0 + 60000))
            .unwrap()
            .in_doubt
            .is_empty()
    );
    assert_eq!(
        action_repository(&db)
            .get(&id("act_000001"))
            .unwrap()
            .unwrap()
            .state,
        ActionState::InDoubt
    );
    assert_eq!(
        db.with_conn(|c| c.query_row("SELECT count(*) FROM crash_probe", [], |r| r.get::<_, i64>(0)))
            .unwrap(),
        0
    );
}
#[test]
fn inv_09_live_leases_survive_process_restart() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("home");
    kill_child(&root);
    let db = Database::open(init_home(root).unwrap().database).unwrap();
    let report = recover_on_open(&db, &Fixed(T0 + 1000)).unwrap();
    assert!(report.released_leases.is_empty());
    assert_eq!(
        lease_repository(&db, Arc::new(Ids::default()))
            .list()
            .unwrap()
            .iter()
            .map(|l| l.holder_task_id.as_str())
            .collect::<Vec<_>>(),
        vec!["task_000001", "task_000001"]
    );
}
