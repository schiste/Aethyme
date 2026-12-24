//! Links from the files live session holders have open.

use super::*;

/// The latest holder pid of every open session in one broker database.
fn open_session_holders(conn: &Connection) -> Result<Vec<(i64, u32)>, String> {
    let mut statement = conn
        .prepare(
            "SELECT s.id, (SELECT e.payload_json FROM events e
                           WHERE e.kind = ?1 AND e.session_id = s.id
                           ORDER BY e.id DESC LIMIT 1)
             FROM sessions s WHERE s.cleanup_state = 'open'",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([crate::events::SESSION_HOLDER_BOUND], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map_err(|error| error.to_string())?;
    let mut holders = Vec::new();
    for row in rows {
        let (session_id, payload) = row.map_err(|error| error.to_string())?;
        let pid = payload
            .and_then(|payload| serde_json::from_str::<serde_json::Value>(&payload).ok())
            .and_then(|value| value.get("pid").and_then(serde_json::Value::as_u64))
            .and_then(|pid| u32::try_from(pid).ok())
            .filter(|pid| *pid > 0);
        if let Some(pid) = pid {
            holders.push((session_id, pid));
        }
    }
    Ok(holders)
}

/// Link every transcript a live holder of an open session has open.
pub(crate) fn link_live_holders<P: OpenFileProbe>(
    index: &Index,
    broker_dbs: &[PathBuf],
    layout: &Layout,
    providers: &[Provider],
    open_files: &mut OpenFiles<P>,
    now_ms: i64,
) -> Result<LiveLinks, String> {
    let mut live = LiveLinks::default();
    let mut by_pid: BTreeMap<u32, Vec<(PathBuf, i64)>> = BTreeMap::new();
    for db in broker_dbs {
        let Ok(conn) = open_broker_db(db) else {
            live.incomplete = true;
            continue;
        };
        let Ok(holders) = open_session_holders(&conn) else {
            live.incomplete = true;
            continue;
        };
        for (session_id, pid) in holders {
            by_pid
                .entry(pid)
                .or_default()
                .push((db.clone(), session_id));
        }
    }
    if by_pid.is_empty() {
        return Ok(live);
    }
    let mut links = Vec::new();
    for provider in providers {
        let Some(root) = layout.open_root(*provider) else {
            continue;
        };
        let Ok(holders) = open_files.holders(&root) else {
            live.incomplete = true;
            continue;
        };
        for open in holders {
            let Some(sessions) = by_pid.get(&open.pid) else {
                continue;
            };
            for (db, session_id) in sessions {
                links.push(link_for_open_file(db, *session_id, *provider, &open.path));
            }
        }
    }
    // Written in one transaction once every listing is taken, so the index
    // is never held for writing while a listing runs.
    let transaction = index.transaction()?;
    for link in &links {
        if index.add_link(link, now_ms)? {
            live.added += 1;
        }
    }
    transaction
        .commit()
        .map_err(|error| format!("cannot record transcript links: {error}"))?;
    Ok(live)
}
