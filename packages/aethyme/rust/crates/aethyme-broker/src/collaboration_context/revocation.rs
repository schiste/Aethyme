//! Revoking what a reader has cached.

use super::*;

/// The `meta` key recording when a reader class's cached answers were last
/// revoked by [`forget_reader`].
pub(super) fn revocation_key(visibility: &str) -> String {
    format!("context_cache_revoked:{visibility}")
}

// SQLite triggers witness every legacy marker write, including unchanged
// timestamps from older writers. The read snapshot and store transaction
// compare both the persisted serial and the legacy timestamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ReaderRevocation {
    pub(super) timestamp: Option<String>,
    pub(super) serial: i64,
}

fn revocation_serial_key(visibility: &str) -> String {
    format!("context_cache_revocation_serial:{visibility}")
}

pub(super) fn reader_revocation(
    conn: &rusqlite::Connection,
    visibility: &str,
) -> rusqlite::Result<ReaderRevocation> {
    let timestamp = conn
        .query_row(
            "SELECT value FROM meta WHERE key=?1",
            [revocation_key(visibility)],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    let value = conn
        .query_row(
            "SELECT value FROM meta WHERE key=?1",
            [revocation_serial_key(visibility)],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    let serial = match value {
        None => 0,
        Some(value) => value
            .parse::<i64>()
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
    };
    if serial < 0 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(ReaderRevocation { timestamp, serial })
}

// Install before the newer reader snapshot. DDL is transactional and serializes
// with older cache writers; all subsequent legacy marker writes are witnessed.
pub(super) fn ensure_revocation_triggers(
    connection: &rusqlite::Connection,
) -> rusqlite::Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    for (name, event) in [
        ("context_cache_revoke_insert", "INSERT"),
        ("context_cache_revoke_update", "UPDATE OF value"),
    ] {
        let sql=format!("CREATE TRIGGER {name} AFTER {event} ON meta
         WHEN substr(NEW.key,1,22)='context_cache_revoked:'
         BEGIN
           SELECT CASE WHEN EXISTS(SELECT 1 FROM meta WHERE key='context_cache_revocation_serial:'||substr(NEW.key,23)
              AND (CAST(CAST(value AS INTEGER) AS TEXT)<>value OR CAST(value AS INTEGER)<0 OR CAST(value AS INTEGER)=9223372036854775807))
              THEN RAISE(ABORT,'invalid context revocation serial') END;
           INSERT INTO meta(key,value) VALUES('context_cache_revocation_serial:'||substr(NEW.key,23),'1')
           ON CONFLICT(key) DO UPDATE SET value=CAST(CAST(value AS INTEGER)+1 AS TEXT);
         END");
        let existing: Option<String> = tx
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE type='trigger' AND name=?1",
                [name],
                |r| r.get(0),
            )
            .optional()?;
        match existing {
            Some(existing) if existing != sql => return Err(rusqlite::Error::InvalidQuery),
            Some(_) => {}
            None => tx.execute_batch(&sql)?,
        }
    }
    tx.commit()
}
