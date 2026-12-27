//! Recording, removing and listing archive rows.

use super::*;

impl Index {
    pub fn record_archive(&self, row: &ArchiveRow) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO archives
                 (original_path, archive_path, provider, agent_session_id,
                  bytes_in, bytes_out, sha256, archived_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(original_path) DO UPDATE SET
                   archive_path = excluded.archive_path,
                   provider = excluded.provider,
                   agent_session_id = excluded.agent_session_id,
                   bytes_in = excluded.bytes_in,
                   bytes_out = excluded.bytes_out,
                   sha256 = excluded.sha256,
                   archived_at = excluded.archived_at",
                params![
                    text(&row.original_path),
                    text(&row.archive_path),
                    row.provider,
                    row.agent_session_id,
                    row.bytes_in as i64,
                    row.bytes_out as i64,
                    row.sha256,
                    row.archived_at,
                ],
            )
            .map(|_| ())
            .map_err(sql)
    }

    pub fn remove_archive(&self, original_path: &Path) -> Result<(), String> {
        self.conn
            .execute(
                "DELETE FROM archives WHERE original_path = ?1",
                [text(original_path)],
            )
            .map(|_| ())
            .map_err(sql)
    }

    pub(super) fn archive_rows(&self, filter: &str, key: &str) -> Result<Vec<ArchiveRow>, String> {
        let mut statement = self
            .conn
            .prepare(&format!(
                "SELECT original_path, archive_path, provider, agent_session_id,
                        bytes_in, bytes_out, sha256, archived_at
                 FROM archives {filter} ORDER BY archived_at, original_path"
            ))
            .map_err(sql)?;
        let map = |row: &rusqlite::Row<'_>| -> rusqlite::Result<ArchiveRow> {
            Ok(ArchiveRow {
                original_path: PathBuf::from(row.get::<_, String>(0)?),
                archive_path: PathBuf::from(row.get::<_, String>(1)?),
                provider: row.get(2)?,
                agent_session_id: row.get(3)?,
                bytes_in: row.get::<_, i64>(4)?.max(0) as u64,
                bytes_out: row.get::<_, i64>(5)?.max(0) as u64,
                sha256: row.get(6)?,
                archived_at: row.get(7)?,
            })
        };
        let rows = if filter.is_empty() {
            statement.query_map([], map).map_err(sql)?
        } else {
            statement.query_map([key], map).map_err(sql)?
        };
        rows.collect::<Result<Vec<_>, _>>().map_err(sql)
    }

    /// Every archived transcript.
    pub fn archives(&self) -> Result<Vec<ArchiveRow>, String> {
        self.archive_rows("", "")
    }
}
