//! Links read from recorded broker commands.

use super::*;

/// Links named by one holder's command: every standalone UUID in it.
pub(crate) fn links_from_command(broker_db: &Path, session_id: i64, command: &str) -> Vec<Link> {
    providers::uuids_in(command)
        .into_iter()
        .map(|uuid| Link {
            broker_db: broker_db.to_path_buf(),
            session_id,
            agent_session_id: Some(uuid),
            transcript_path: None,
            source: SOURCE_COMMAND,
        })
        .collect()
}

/// A link for a transcript file a session's holder has open.
pub(super) fn link_for_open_file(
    broker_db: &Path,
    session_id: i64,
    provider: Provider,
    path: &Path,
) -> Link {
    Link {
        broker_db: broker_db.to_path_buf(),
        session_id,
        agent_session_id: path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| providers::session_id_from_file_name(provider, name)),
        transcript_path: Some(path.to_path_buf()),
        source: SOURCE_OPEN_FILES,
    }
}

/// Read holder events newer than the stored cursor from one broker database
/// into the index. Returns the number of new links.
pub(crate) fn backfill(index: &Index, broker_db: &Path, now_ms: i64) -> Result<u64, String> {
    let conn = open_broker_db(broker_db)?;
    let cursor = index.backfill_cursor(broker_db)?;
    let unreadable = |error: rusqlite::Error| format!("cannot read a broker database: {error}");
    let mut statement = conn
        .prepare(
            "SELECT id, session_id, payload_json FROM events
             WHERE kind = ?1 AND id > ?2 ORDER BY id LIMIT ?3",
        )
        .map_err(unreadable)?;
    let rows = statement
        .query_map(
            rusqlite::params![crate::events::SESSION_HOLDER_BOUND, cursor, BACKFILL_BATCH],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .map_err(unreadable)?;
    let mut last = cursor;
    let mut added = 0;
    // One transaction for the whole batch: a first backfill can add
    // thousands of links, and one commit each is one sync each.
    let transaction = index.transaction()?;
    for row in rows {
        let (id, session_id, payload) = row.map_err(unreadable)?;
        last = last.max(id);
        let (Some(session_id), Some(payload)) = (session_id, payload) else {
            continue;
        };
        let Some(command) = serde_json::from_str::<serde_json::Value>(&payload)
            .ok()
            .and_then(|value| {
                value
                    .get("command")
                    .and_then(serde_json::Value::as_str)
                    .map(String::from)
            })
        else {
            continue;
        };
        for link in links_from_command(broker_db, session_id, &command) {
            if index.add_link(&link, now_ms)? {
                added += 1;
            }
        }
    }
    if last > cursor {
        index.set_backfill_cursor(broker_db, last)?;
    }
    transaction
        .commit()
        .map_err(|error| format!("cannot record transcript links: {error}"))?;
    Ok(added)
}
