//! Reading host operations and gate pidfiles.

use super::*;

/// Unresolved rows in the host ledger, read without creating or migrating it.
pub(super) fn unresolved_host_operations(
    database: &Path,
) -> Result<Vec<HostOperationRow>, rusqlite::Error> {
    if !database.exists() {
        return Ok(Vec::new());
    }
    let conn = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'host_operations'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT operation_id, remote_key, status, holder_pid FROM host_operations
         WHERE status IN ('running', 'outcome_unknown')
         ORDER BY created_at, operation_id",
    )?;
    stmt.query_map([], |row| {
        Ok(HostOperationRow {
            operation_id: row.get(0)?,
            remote_key: row.get(1)?,
            status: row.get(2)?,
            holder_pid: row.get(3)?,
        })
    })?
    .collect()
}

/// Pidfiles under `.aethyme/run/gates`, named `<session>-<gate>.pid` and
/// holding `<pgid> <tree>`.
pub(super) fn gate_pidfiles(main_root: &Path) -> Vec<GatePidfile> {
    let Ok(entries) = std::fs::read_dir(main_root.join(".aethyme/run/gates")) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".pid") else {
            continue;
        };
        let Some((session, gate)) = stem.split_once('-') else {
            continue;
        };
        let Ok(session_id) = session.parse::<i64>() else {
            continue;
        };
        let content = std::fs::read_to_string(entry.path()).unwrap_or_default();
        // The gate runner owns the format; a leader PID is recorded since
        // v0.8.x, and older files name only the group, whose leader it is.
        let record = crate::gates::GatePidRecord::parse(&content);
        let pid = record
            .as_ref()
            .map(|record| i64::from(record.pid.unwrap_or(record.pgid)));
        let tree = record.map(|record| record.tree);
        found.push(GatePidfile {
            path: entry.path(),
            session_id,
            gate: gate.to_string(),
            pid,
            tree,
        });
    }
    found.sort_by(|a, b| (a.session_id, &a.gate).cmp(&(b.session_id, &b.gate)));
    found
}
