//! Which sessions a transcript is linked to.

use super::*;

impl Index {
    /// Start a transaction the next writes join until it is committed
    /// (dropping it rolls them back).
    pub fn transaction(&self) -> Result<rusqlite::Transaction<'_>, String> {
        self.conn.unchecked_transaction().map_err(sql)
    }

    pub fn add_link(&self, link: &Link, now_ms: i64) -> Result<bool, String> {
        let inserted = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO session_links
                 (broker_db, session_id, agent_session_id, transcript_path, source, recorded_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    text(&link.broker_db),
                    link.session_id,
                    link.agent_session_id.as_deref().unwrap_or(""),
                    link.transcript_path
                        .as_deref()
                        .map(text)
                        .unwrap_or_default(),
                    link.source,
                    now_ms,
                ],
            )
            .map_err(sql)?;
        Ok(inserted > 0)
    }

    /// Broker sessions linked to this agent session id or transcript path.
    pub fn links_for(
        &self,
        agent_session_id: Option<&str>,
        path: &Path,
    ) -> Result<Vec<(PathBuf, i64)>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT DISTINCT broker_db, session_id FROM session_links
                 WHERE (?1 <> '' AND agent_session_id = ?1) OR transcript_path = ?2
                 ORDER BY broker_db, session_id",
            )
            .map_err(sql)?;
        let rows = statement
            .query_map(params![agent_session_id.unwrap_or(""), text(path)], |row| {
                Ok((
                    PathBuf::from(row.get::<_, String>(0)?),
                    row.get::<_, i64>(1)?,
                ))
            })
            .map_err(sql)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sql)
    }

    /// Every broker database a link or backfill has named. Steps from one
    /// name to the next through the primary key: a plain `DISTINCT` reads
    /// every link, and there are hundreds of thousands for a few dozen names.
    pub fn known_broker_dbs(&self) -> Result<Vec<PathBuf>, String> {
        let mut statement = self
            .conn
            .prepare(
                "WITH RECURSIVE linked(broker_db) AS (
                     SELECT min(broker_db) FROM session_links
                     UNION ALL
                     SELECT (SELECT min(broker_db) FROM session_links
                             WHERE broker_db > linked.broker_db)
                     FROM linked WHERE linked.broker_db IS NOT NULL
                 )
                 SELECT broker_db FROM backfill_cursors
                 UNION SELECT broker_db FROM linked WHERE broker_db IS NOT NULL
                 ORDER BY 1",
            )
            .map_err(sql)?;
        let rows = statement
            .query_map([], |row| Ok(PathBuf::from(row.get::<_, String>(0)?)))
            .map_err(sql)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sql)
    }
}
