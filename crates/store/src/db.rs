use openchums_protocol::{ErrorCode, ErrorEnvelope};
use openchums_util::redact;
use rusqlite::{Connection, Params};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
pub type StoreResult<T> = Result<T, ErrorEnvelope>;
pub fn store_error(message: impl AsRef<str>) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::Internal, redact(message.as_ref())).expect("nonempty store error")
}
pub(crate) fn sql_error(error: rusqlite::Error) -> ErrorEnvelope {
    store_error(error.to_string())
}
pub(crate) fn io_error(_: std::io::Error) -> ErrorEnvelope {
    store_error("The store could not access its private files.")
}
static NEXT_ID: AtomicUsize = AtomicUsize::new(1);
thread_local! {static ACTIVE:RefCell<HashMap<usize,Rc<RefCell<Connection>>>>=RefCell::new(HashMap::new());}
/// A synchronous connection. Transactions serialize callers and join nested calls on the owning thread.
#[derive(Clone)]
pub struct Database {
    id: usize,
    connection: Arc<Mutex<Option<Connection>>>,
    pub path: PathBuf,
}
impl Database {
    pub fn open(path: impl AsRef<Path>) -> StoreResult<Self> {
        let raw = Connection::open(path.as_ref()).map_err(sql_error)?;
        raw.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;").map_err(sql_error)?;
        Ok(Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            connection: Arc::new(Mutex::new(Some(raw))),
            path: path.as_ref().into(),
        })
    }
    fn active(&self) -> Option<Rc<RefCell<Connection>>> {
        ACTIVE.with(|map| map.borrow().get(&self.id).cloned())
    }
    pub fn with_conn<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> StoreResult<T> {
        if let Some(conn) = self.active() {
            return f(&conn.borrow()).map_err(sql_error);
        }
        let lock = self
            .connection
            .lock()
            .map_err(|_| store_error("Store connection lock failed."))?;
        f(lock.as_ref().expect("connection held outside transaction")).map_err(sql_error)
    }
    pub fn execute(&self, sql: &str, params: impl Params) -> StoreResult<()> {
        self.with_conn(|c| c.execute(sql, params)).map(|_| ())
    }
    pub fn execute_batch(&self, sql: &str) -> StoreResult<()> {
        self.with_conn(|c| c.execute_batch(sql))
    }
    pub fn journal_mode(&self) -> StoreResult<String> {
        self.with_conn(|c| c.query_row("PRAGMA journal_mode", [], |r| r.get(0)))
    }
    pub fn transaction<T>(&self, f: impl FnOnce() -> StoreResult<T>) -> StoreResult<T> {
        if self.active().is_some() {
            return f();
        }
        let mut lock = self
            .connection
            .lock()
            .map_err(|_| store_error("Store connection lock failed."))?;
        let conn = Rc::new(RefCell::new(lock.take().expect("connection available")));
        ACTIVE.with(|m| m.borrow_mut().insert(self.id, conn.clone()));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.execute_batch("BEGIN IMMEDIATE")?;
            match f() {
                Ok(value) => match self.execute_batch("COMMIT") {
                    Ok(()) => Ok(value),
                    Err(e) => {
                        let _ = self.execute_batch("ROLLBACK");
                        Err(e)
                    }
                },
                Err(error) => {
                    let _ = self.execute_batch("ROLLBACK");
                    Err(error)
                }
            }
        }));
        if result.is_err() {
            let _ = self.execute_batch("ROLLBACK");
        }
        ACTIVE.with(|m| m.borrow_mut().remove(&self.id));
        *lock = Some(
            Rc::try_unwrap(conn)
                .expect("transaction connection has no escaped references")
                .into_inner(),
        );
        drop(lock);
        match result {
            Ok(value) => value,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }
}
impl openchums_core::Transactor for Database {
    fn transaction(
        &self,
        operation: &mut dyn FnMut() -> openchums_core::PortResult<()>,
    ) -> openchums_core::PortResult<()> {
        Database::transaction(self, operation)
    }
}
