use crate::{Database, StoreResult, json::*, store_error};
use openchums_core::*;
use openchums_protocol::*;
use regex::Regex;
use rusqlite::{OptionalExtension, params};
use std::{collections::BTreeSet, sync::OnceLock};
/// Function words that would match nearly every record (English and French, the supported locales). A
/// query keeps only content words, so unrelated history cannot enter a context packet through them
/// (INV-06, SC-12, ADR-0048).
const STOP_WORDS: &[&str] = &[
    "about", "after", "all", "also", "and", "any", "are", "been", "before", "but", "can", "could", "did",
    "does", "for", "from", "had", "has", "have", "her", "his", "how", "into", "its", "may", "more", "not",
    "now", "our", "out", "she", "should", "than", "that", "the", "their", "them", "then", "there", "these",
    "they", "this", "those", "was", "were", "what", "when", "where", "which", "who", "why", "will", "with",
    "would", "you", "your", "aux", "avec", "ces", "dans", "des", "elle", "elles", "est", "eux", "ils", "les",
    "leur", "leurs", "lui", "mais", "mes", "moi", "mon", "nos", "notre", "nous", "par", "pas", "pour", "que",
    "qui", "sans", "ses", "son", "sont", "sur", "tes", "toi", "ton", "une", "vos", "votre", "vous",
];

/// The full-text query for free text: each content word quoted as a prefix term, joined with OR. Words
/// shorter than three characters and function words are left out; `None` when nothing is left.
pub fn fts_query(text: &str) -> Option<String> {
    static WORDS: OnceLock<Regex> = OnceLock::new();
    let lower = text.to_lowercase();
    let mut seen = BTreeSet::new();
    let words: Vec<_> = WORDS
        .get_or_init(|| Regex::new(r"[\p{L}\p{N}_]+").expect("FTS words"))
        .find_iter(&lower)
        .map(|m| m.as_str())
        .filter(|w| w.chars().count() >= 3 && !STOP_WORDS.contains(w))
        .filter(|w| seen.insert(*w))
        .take(32)
        .map(|w| format!("\"{w}\"*"))
        .collect();
    if words.is_empty() {
        None
    } else {
        Some(words.join(" OR "))
    }
}
#[derive(Clone)]
pub struct SqliteMemoryRepository(Database);
pub fn memory_repository(db: &Database) -> SqliteMemoryRepository {
    SqliteMemoryRepository(db.clone())
}
impl MemoryRepository for SqliteMemoryRepository {
    fn active_for(&self, id: &ChumId, key: &str) -> StoreResult<Option<MemoryRecord>> {
        one(
            &self.0,
            "SELECT data FROM memories WHERE chum_id=? AND subject_key=? AND superseded_by IS NULL",
            [id.as_str(), key],
        )
    }
    fn apply(&self, write: &MemoryWrite) -> StoreResult<()> {
        let (rec, supersedes) = match write {
            MemoryWrite::Unchanged { .. } => return Ok(()),
            MemoryWrite::Insert { record, supersedes } => (record, supersedes.as_ref()),
        };
        let data = encode(rec)?;
        self.0.transaction(||{if let Some(id)=supersedes{let mut old=self.get(id)?.ok_or_else(||store_error("Memory not found."))?;old.superseded_by=Some(rec.id.clone());let n=self.0.with_conn(|c|c.execute("UPDATE memories SET superseded_by=?,data=? WHERE id=? AND superseded_by IS NULL",params![rec.id.as_str(),encode(&old).expect("valid memory"),old.id.as_str()]))?;if n!=1{return Err(store_error("Memory is no longer active."))}}self.0.execute("INSERT INTO memories(id,chum_id,subject_key,superseded_by,epistemic,created_at,last_used_at,data) VALUES(?,?,?,NULL,?,?,?,?)",params![rec.id.as_str(),rec.chum_id.as_str(),rec.subject_key.as_str(),enum_str(&rec.epistemic),rec.created_at.get(),rec.last_used_at.map(|t|t.get()),data])?;let row:i64=self.0.with_conn(|c|c.query_row("SELECT rowid FROM memories WHERE id=?",[rec.id.as_str()],|r|r.get(0)))?;self.0.execute("INSERT INTO memories_fts(rowid,statement,subject_key) VALUES(?,?,?)",params![row,rec.statement.as_str(),rec.subject_key.as_str().replace('.' ," ")])})
    }
    fn search(&self, id: &ChumId, query: &str, limit: usize) -> StoreResult<Vec<MemoryRecord>> {
        let Some(q) = fts_query(query) else {
            return Ok(vec![]);
        };
        many(
            &self.0,
            "SELECT m.data FROM memories_fts f JOIN memories m ON m.rowid=f.rowid WHERE memories_fts MATCH ? AND m.chum_id=? AND m.superseded_by IS NULL ORDER BY bm25(memories_fts) ASC,coalesce(m.last_used_at,m.created_at) DESC,m.id ASC LIMIT ?",
            params![q, id.as_str(), limit as i64],
        )
    }
    fn mark_used(&self, ids: &[MemoryId], at: EpochMs) -> StoreResult<()> {
        self.0.transaction(|| {
            for id in ids {
                self.0.execute(
                    "UPDATE memories SET last_used_at=?,data=json_set(data,'$.lastUsedAt',?) WHERE id=?",
                    params![at.get(), at.get(), id.as_str()],
                )?
            }
            Ok(())
        })
    }
    fn history(&self, id: &ChumId, key: &str) -> StoreResult<Vec<MemoryRecord>> {
        many(
            &self.0,
            "SELECT data FROM memories WHERE chum_id=? AND subject_key=? ORDER BY created_at DESC,id DESC",
            [id.as_str(), key],
        )
    }
    fn count_created_since(&self, id: &ChumId, at: EpochMs) -> StoreResult<u64> {
        let n: i64 = self.0.with_conn(|c| {
            c.query_row(
                "SELECT count(*) FROM memories WHERE chum_id=? AND created_at>=?",
                params![id.as_str(), at.get()],
                |r| r.get(0),
            )
        })?;
        Ok(n as u64)
    }
    fn get(&self, id: &MemoryId) -> StoreResult<Option<MemoryRecord>> {
        one(&self.0, "SELECT data FROM memories WHERE id=?", [id.as_str()])
    }
    fn delete(&self, id: &MemoryId) -> StoreResult<()> {
        self.0.transaction(|| {
            let row: Option<i64> = self.0.with_conn(|c| {
                c.query_row("SELECT rowid FROM memories WHERE id=?", [id.as_str()], |r| {
                    r.get(0)
                })
                .optional()
            })?;
            if let Some(row) = row {
                self.0.execute("DELETE FROM memories_fts WHERE rowid=?", [row])?;
                self.0.execute("DELETE FROM memories WHERE id=?", [id.as_str()])?
            }
            Ok(())
        })
    }
}
