use crate::{Database, StoreResult, json::*, store_error};
use openchums_core::*;
use openchums_protocol::*;
use rusqlite::{OptionalExtension, params};
#[derive(Clone)]
pub struct SqliteSessionRepository(Database);
pub fn session_repository(db: &Database) -> SqliteSessionRepository {
    SqliteSessionRepository(db.clone())
}
impl SessionRepository for SqliteSessionRepository {
    fn insert(&self, v: &Session) -> StoreResult<()> {
        self.0.execute(
            "INSERT INTO sessions(id,chum_id,kind,task_id,state,created_at,data) VALUES(?,?,?,?,?,?,?)",
            params![
                v.id.as_str(),
                v.chum_id.as_str(),
                enum_str(&v.kind),
                v.task_id.as_ref().map(|v| v.as_str()),
                enum_str(&v.state),
                v.created_at.get(),
                encode(v)?
            ],
        )
    }
    fn update(&self, v: &Session) -> StoreResult<()> {
        // Taint is sticky (§10.5, ADR-0016): a writer holding an older copy keeps a concurrent mark.
        self.0.transaction(|| {
            let prev = self.get(&v.id)?.ok_or_else(|| store_error("Entity not found."))?;
            let mut v = v.clone();
            v.tainted |= prev.tainted;
            changed(
                &self.0,
                "UPDATE sessions SET state=?,task_id=?,data=? WHERE id=?",
                params![
                    enum_str(&v.state),
                    v.task_id.as_ref().map(|v| v.as_str()),
                    encode(&v)?,
                    v.id.as_str()
                ],
            )
        })
    }
    fn mark_tainted(&self, id: &SessionId) -> StoreResult<bool> {
        self.0.transaction(|| {
            let mut s = self.get(id)?.ok_or_else(|| store_error("Session not found."))?;
            if s.tainted {
                return Ok(false);
            }
            s.tainted = true;
            changed(
                &self.0,
                "UPDATE sessions SET data=? WHERE id=?",
                params![encode(&s)?, id.as_str()],
            )?;
            Ok(true)
        })
    }
    fn get(&self, id: &SessionId) -> StoreResult<Option<Session>> {
        one(&self.0, "SELECT data FROM sessions WHERE id=?", [id.as_str()])
    }
    fn list_by_chum(&self, id: &ChumId) -> StoreResult<Vec<Session>> {
        many(
            &self.0,
            "SELECT data FROM sessions WHERE chum_id=? ORDER BY created_at,id",
            [id.as_str()],
        )
    }
    fn list_by_task(&self, id: &TaskId) -> StoreResult<Vec<Session>> {
        many(
            &self.0,
            "SELECT data FROM sessions WHERE task_id=? ORDER BY created_at,id",
            [id.as_str()],
        )
    }
    fn get_foreground(&self, id: &ChumId) -> StoreResult<Option<SessionId>> {
        let id: Option<String> = self.0.with_conn(|c| {
            c.query_row(
                "SELECT session_id FROM foreground_sessions WHERE chum_id=?",
                [id.as_str()],
                |r| r.get(0),
            )
            .optional()
        })?;
        id.map(|id| SessionId::new(id).map_err(|_| store_error("Stored session ID fails validation.")))
            .transpose()
    }
    fn set_foreground(&self, id: &ChumId, session: Option<&SessionId>) -> StoreResult<()> {
        match session{Some(s)=>self.0.execute("INSERT INTO foreground_sessions(chum_id,session_id) VALUES(?,?) ON CONFLICT(chum_id) DO UPDATE SET session_id=excluded.session_id",params![id.as_str(),s.as_str()]),None=>self.0.execute("DELETE FROM foreground_sessions WHERE chum_id=?",[id.as_str()])}
    }
}
fn next_seq(db: &Database, id: &ChumId, col: &str) -> StoreResult<i64> {
    db.with_conn(|c|c.query_row(&format!("INSERT INTO chum_sequences(chum_id,{col}) VALUES(?,1) ON CONFLICT(chum_id) DO UPDATE SET {col}={col}+1 RETURNING {col}"),[id.as_str()],|r|r.get(0)))
}
#[derive(Clone)]
pub struct SqliteMessageRepository(Database);
pub fn message_repository(db: &Database) -> SqliteMessageRepository {
    SqliteMessageRepository(db.clone())
}
impl MessageRepository for SqliteMessageRepository {
    fn append(&self, v: &Message) -> StoreResult<Message> {
        self.0.transaction(|| {
            let mut v = v.clone();
            v.seq = PositiveInt::new(next_seq(&self.0, &v.chum_id, "message_seq")? as u64)
                .map_err(|_| store_error("Message sequence overflow."))?;
            self.0.execute(
                "INSERT INTO messages(id,chum_id,seq,session_id,created_at,data) VALUES(?,?,?,?,?,?)",
                params![
                    v.id.as_str(),
                    v.chum_id.as_str(),
                    v.seq.get() as i64,
                    v.session_id.as_str(),
                    v.created_at.get(),
                    encode(&v)?
                ],
            )?;
            Ok(v)
        })
    }
    fn list_by_chum(
        &self,
        id: &ChumId,
        after: Option<u64>,
        limit: Option<usize>,
    ) -> StoreResult<Vec<Message>> {
        many(
            &self.0,
            "SELECT data FROM messages WHERE chum_id=? AND seq>? ORDER BY seq LIMIT ?",
            params![
                id.as_str(),
                after.unwrap_or(0) as i64,
                limit.unwrap_or(1000) as i64
            ],
        )
    }
    fn list_by_session(&self, id: &SessionId) -> StoreResult<Vec<Message>> {
        many(
            &self.0,
            "SELECT data FROM messages WHERE session_id=? ORDER BY seq",
            [id.as_str()],
        )
    }
    fn delete_transcript(&self, id: &SessionId) -> StoreResult<u64> {
        self.0.transaction(|| {
            self.0.execute(
                "DELETE FROM stream_events WHERE kind='message.created' AND json_extract(data,'$.message.sessionId')=?",
                [id.as_str()],
            )?;
            let deleted = self
                .0
                .with_conn(|c| c.execute("DELETE FROM messages WHERE session_id=?", [id.as_str()]))?;
            Ok(deleted as u64)
        })
    }
}
#[derive(Clone)]
pub struct SqliteEventStream(Database);
pub fn event_stream(db: &Database) -> SqliteEventStream {
    SqliteEventStream(db.clone())
}
impl EventStream for SqliteEventStream {
    fn publish(&self, id: &ChumId, kind: &str, data: &JsonObject, at: EpochMs) -> StoreResult<StreamEvent> {
        self.0.transaction(|| {
            let seq = next_seq(&self.0, id, "stream_seq")?;
            self.0.execute(
                "INSERT INTO stream_events(chum_id,seq,at,kind,data) VALUES(?,?,?,?,?)",
                params![id.as_str(), seq, at.get(), kind, encode(data)?],
            )?;
            Ok(StreamEvent {
                chum_id: id.clone(),
                seq: seq as u64,
                at,
                kind: kind.into(),
                data: data.clone(),
            })
        })
    }
    fn latest_seq(&self, id: &ChumId) -> StoreResult<u64> {
        let seq: Option<i64> = self.0.with_conn(|c| {
            c.query_row(
                "SELECT stream_seq FROM chum_sequences WHERE chum_id=?",
                [id.as_str()],
                |r| r.get(0),
            )
            .optional()
        })?;
        Ok(seq.unwrap_or(0) as u64)
    }
    fn since(&self, id: &ChumId, after: u64, limit: Option<usize>) -> StoreResult<Vec<StreamEvent>> {
        let rows: Vec<(i64, i64, String, String)> = self.0.with_conn(|c| {
            c.prepare(
                "SELECT seq,at,kind,data FROM stream_events WHERE chum_id=? AND seq>? ORDER BY seq LIMIT ?",
            )?
            .query_map(
                params![id.as_str(), after as i64, limit.unwrap_or(1000) as i64],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?
            .collect()
        })?;
        rows.into_iter()
            .map(|(seq, at, kind, data)| {
                Ok(StreamEvent {
                    chum_id: id.clone(),
                    seq: seq as u64,
                    at: EpochMs::new(at)
                        .map_err(|_| store_error("Stored event timestamp fails validation."))?,
                    kind,
                    data: decode(&data)?,
                })
            })
            .collect()
    }
}
