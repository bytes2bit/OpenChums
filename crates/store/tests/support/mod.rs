#![allow(dead_code)]
use openchums_core::*;
use openchums_protocol::*;
use openchums_store::*;
use serde::de::DeserializeOwned;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};
pub const T0: i64 = 1_763_337_600_000;
pub const A: &str = "chum_00000a";
pub const B: &str = "chum_00000b";
pub fn parse<T: DeserializeOwned>(v: serde_json::Value) -> T {
    serde_json::from_value(v).unwrap()
}
pub fn id<T: DeserializeOwned>(s: &str) -> T {
    parse(serde_json::json!(s))
}
pub fn at(n: i64) -> EpochMs {
    EpochMs::new(n).unwrap()
}
pub struct Fixed(pub i64);
impl Clock for Fixed {
    fn now(&self) -> EpochMs {
        at(self.0)
    }
}
#[derive(Default)]
pub struct Ids(AtomicUsize);
impl IdGen for Ids {
    fn next_body(&self, _: IdKind) -> String {
        format!("{:06}", self.0.fetch_add(1, Ordering::SeqCst) + 1)
    }
}
pub fn chum(c: &str) -> Chum {
    parse(serde_json::json!({"id":c,"name":c,"timezone":"UTC","locale":"en","paused":false,"createdAt":T0}))
}
pub fn task(n: usize, key: &str) -> Task {
    parse(
        serde_json::json!({"id":format!("task_{n:06}"),"chumId":A,"idempotencyKey":key,"title":"Daily report","state":"queued","leases":[],"budget":{},"routePolicy":{},"createdAt":T0,"updatedAt":T0}),
    )
}
pub fn session(s: &str, c: &str) -> Session {
    parse(
        serde_json::json!({"id":s,"chumId":c,"kind":"conversation","state":"active","tainted":false,"continuations":[],"turns":0,"createdAt":T0}),
    )
}
pub fn action() -> Action {
    parse(
        serde_json::json!({"id":"act_000001","chumId":A,"taskId":"task_000001","sessionId":"ses_000001","tool":"mail.send","effectClass":"external.irreversible","destination":"boss@example.test","payloadHash":"a".repeat(64),"idempotencyKey":"openchums-act_000001","state":"proposed","tainted":false,"createdAt":T0,"updatedAt":T0}),
    )
}
pub struct Fixture {
    pub db: Database,
    pub home: HomeLayout,
    _dir: tempfile::TempDir,
}
impl Fixture {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = init_home(dir.path().join("home")).unwrap();
        let db = Database::open(&home.database).unwrap();
        migrate(&db, &migrations(), &Fixed(T0)).unwrap();
        for c in [A, B] {
            chum_repository(&db).insert(&chum(c)).unwrap();
            init_chum_dirs(&home, &id(c)).unwrap();
        }
        Self { db, home, _dir: dir }
    }
}
fn unfreeze(p: &Path) {
    if p.is_dir() {
        fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
        for e in fs::read_dir(p).unwrap() {
            unfreeze(&e.unwrap().path())
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        unfreeze(&self.home.root)
    }
}
