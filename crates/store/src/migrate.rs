use crate::{Database, StoreResult, store_error};
use openchums_protocol::Clock;
use rusqlite::params;
#[derive(Clone, Debug)]
pub struct Migration {
    pub version: i64,
    pub name: String,
    pub sql: String,
}
pub fn migrations() -> Vec<Migration> {
    vec![
        Migration {
            version: 1,
            name: "chums, responsibilities, triggers".into(),
            sql: include_str!("migrations/0001-chums-triggers.sql").into(),
        },
        Migration {
            version: 2,
            name: "events, tasks, leases".into(),
            sql: include_str!("migrations/0002-events-tasks-leases.sql").into(),
        },
        Migration {
            version: 3,
            name: "sessions, messages, per-chum sequences, client event stream".into(),
            sql: include_str!("migrations/0003-sessions-messages-stream.sql").into(),
        },
        Migration {
            version: 4,
            name: "memories with full-text search".into(),
            sql: include_str!("migrations/0004-memories.sql").into(),
        },
        Migration {
            version: 5,
            name: "skill versions and artifacts".into(),
            sql: include_str!("migrations/0005-skills-artifacts.sql").into(),
        },
        Migration {
            version: 6,
            name: "actions, grants, alerts, connector installs, audit log".into(),
            sql: include_str!("migrations/0006-actions-grants-alerts-audit.sql").into(),
        },
        Migration {
            version: 7,
            name: "model routes, prefix versions, continuations, usage".into(),
            sql: include_str!("migrations/0007-routing-usage.sql").into(),
        },
        Migration {
            version: 8,
            name: "paired clients".into(),
            sql: include_str!("migrations/0008-clients.sql").into(),
        },
    ]
}
pub fn applied_versions(db: &Database) -> StoreResult<Vec<i64>> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at INTEGER NOT NULL) STRICT")?;
    db.with_conn(|c| {
        c.prepare("SELECT version FROM schema_migrations ORDER BY version")?
            .query_map([], |r| r.get(0))?
            .collect()
    })
}
pub fn migrate(db: &Database, migrations: &[Migration], clock: &dyn Clock) -> StoreResult<Vec<i64>> {
    let mut sorted = migrations.to_vec();
    sorted.sort_by_key(|m| m.version);
    if sorted.windows(2).any(|p| p[0].version == p[1].version) {
        return Err(store_error("duplicate migration version"));
    }
    let applied = applied_versions(db)?;
    if applied.iter().any(|v| !sorted.iter().any(|m| m.version == *v)) {
        return Err(store_error(
            "database migration unknown to this runtime (downgrade?)",
        ));
    }
    let mut ran = vec![];
    for m in sorted {
        if applied.contains(&m.version) {
            continue;
        }
        db.transaction(|| {
            db.execute_batch(&m.sql)?;
            db.execute(
                "INSERT INTO schema_migrations (version,name,applied_at) VALUES(?,?,?)",
                params![m.version, m.name, clock.now().get()],
            )
        })?;
        ran.push(m.version)
    }
    Ok(ran)
}
