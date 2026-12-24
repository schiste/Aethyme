//! Opening the host operation database.

use super::*;

pub(super) fn configure_database_wait(
    conn: &Connection,
    deadline: Option<std::time::Instant>,
) -> Result<(), HostOperationError> {
    let maximum = std::time::Duration::from_secs(5);
    let remaining = deadline
        .map(|at| at.saturating_duration_since(std::time::Instant::now()))
        .unwrap_or(maximum)
        .min(maximum);
    conn.busy_timeout(remaining)?;
    Ok(())
}

pub(super) fn open_database(path: &Path) -> Result<Connection, HostOperationError> {
    open_database_with_deadline(path, None)
}

pub(super) fn open_database_with_deadline(
    path: &Path,
    deadline: Option<std::time::Instant>,
) -> Result<Connection, HostOperationError> {
    let parent = path
        .parent()
        .ok_or(HostOperationError::StateDirectoryUnavailable)?;
    create_private_directory(parent)?;
    let conn = Connection::open(path)?;
    protect(path, false)?;
    configure_database_wait(&conn, deadline)?;
    conn.pragma_update(None, "journal_mode", "wal")?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.execute_batch(SCHEMA)?;
    let version: i64 = conn.query_row(
        "SELECT value FROM meta WHERE key='schema_version'",
        [],
        |row| row.get(0),
    )?;
    if version == 1 {
        // The row shape stays compatible, but v1 writers do not understand
        // parent/resource crash barriers. Their existing version check must
        // fence future writes before scoped Git coordination is enabled.
        conn.execute(
            "UPDATE meta SET value=?1 WHERE key='schema_version' AND value=1",
            [SCHEMA_VERSION],
        )?;
    } else if version != SCHEMA_VERSION {
        return Err(HostOperationError::UnsupportedSchema(version));
    }
    Ok(conn)
}

pub(super) fn recover_or_block(
    conn: &Connection,
    remote_key: &str,
) -> Result<(), HostOperationError> {
    let mut stmt = conn.prepare(
        "SELECT operation_id, status FROM host_operations
         WHERE (remote_key=?1 OR remote_key=?2
           OR (?2 IS NULL AND substr(remote_key, 1, length(?1 || '::git-ref/')) = ?1 || '::git-ref/'))
           AND status IN ('prepared', 'running', 'outcome_unknown')
         ORDER BY created_at, operation_id",
    )?;
    let rows = stmt
        .query_map(
            params![
                remote_key,
                remote_key
                    .split_once("::git-ref/")
                    .map(|(parent, _)| parent)
            ],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    for (operation_id, status) in rows {
        if status == "prepared" {
            let now = now_ms();
            conn.execute(
                "UPDATE host_operations SET status='failed', updated_at=?2, finished_at=?2
                 WHERE operation_id=?1 AND status='prepared'",
                params![operation_id, now],
            )?;
            continue;
        }
        if status == "running" {
            let now = now_ms();
            conn.execute(
                "UPDATE host_operations SET status='outcome_unknown', updated_at=?2, finished_at=?2
                 WHERE operation_id=?1 AND status='running'",
                params![operation_id, now],
            )?;
        }
        return Err(HostOperationError::Blocked {
            operation_id,
            remote_key: remote_key.into(),
        });
    }
    Ok(())
}
