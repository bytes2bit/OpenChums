use crate::{Database, StoreResult, store_error};
use rusqlite::{OptionalExtension, Params};
use serde::{Serialize, de::DeserializeOwned};
pub(crate) fn encode<T: Serialize + DeserializeOwned>(value: &T) -> StoreResult<String> {
    let text = serde_json::to_string(value).map_err(|_| store_error("Entity cannot be encoded."))?;
    let _: T = decode(&text)?;
    Ok(text)
}
pub(crate) fn decode<T: DeserializeOwned>(text: &str) -> StoreResult<T> {
    serde_json::from_str(text).map_err(|_| store_error("Stored entity fails validation."))
}
pub(crate) fn one<T: DeserializeOwned>(
    db: &Database,
    sql: &str,
    args: impl Params,
) -> StoreResult<Option<T>> {
    let text: Option<String> = db.with_conn(|c| c.query_row(sql, args, |r| r.get(0)).optional())?;
    text.map(|s| decode(&s)).transpose()
}
pub(crate) fn many<T: DeserializeOwned>(db: &Database, sql: &str, args: impl Params) -> StoreResult<Vec<T>> {
    let texts: Vec<String> = db.with_conn(|c| c.prepare(sql)?.query_map(args, |r| r.get(0))?.collect())?;
    texts.iter().map(|s| decode(s)).collect()
}
pub(crate) fn enum_str<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .expect("enum serialization")
        .as_str()
        .expect("enum string")
        .into()
}
pub(crate) fn changed(db: &Database, sql: &str, args: impl Params) -> StoreResult<()> {
    let n = db.with_conn(|c| c.execute(sql, args))?;
    if n != 1 {
        Err(store_error("Entity not found."))
    } else {
        Ok(())
    }
}
