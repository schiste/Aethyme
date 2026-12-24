//! Opening the index database.

use super::*;

pub(super) fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub(super) fn sql(error: rusqlite::Error) -> String {
    crate::host_state::describe_host_state_sqlite(&error)
}

impl Index {
    /// Open (creating when absent) the index under `host_dir`.
    pub fn open(host_dir: &Path) -> Result<Self, String> {
        // The index names transcripts: it is created 0600 in a 0700
        // directory before SQLite opens it (SQLite gives its journal the
        // database file's mode).
        super::super::ensure_private_directory(host_dir)
            .map_err(|error| format!("cannot create the transcript state directory: {error}"))?;
        let path = host_dir.join(INDEX_FILE);
        super::super::ensure_private_file(&path)
            .map_err(|error| format!("cannot create the transcript index: {error}"))?;
        let conn = Connection::open(&path).map_err(sql)?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(sql)?;
        conn.execute_batch(SCHEMA).map_err(sql)?;
        Ok(Self { conn })
    }

    /// Open the index read-only; `None` when it does not exist yet.
    pub fn open_existing(host_dir: &Path) -> Result<Option<Self>, String> {
        let path = host_dir.join(INDEX_FILE);
        if !path.is_file() {
            return Ok(None);
        }
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(sql)?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(sql)?;
        Ok(Some(Self { conn }))
    }
}
