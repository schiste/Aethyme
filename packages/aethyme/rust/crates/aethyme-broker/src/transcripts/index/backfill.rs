//! How far the backfill of each broker database has read.

use super::*;

impl Index {
    pub fn backfill_cursor(&self, broker_db: &Path) -> Result<i64, String> {
        self.conn
            .query_row(
                "SELECT last_event_id FROM backfill_cursors WHERE broker_db = ?1",
                [text(broker_db)],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map(|cursor| cursor.unwrap_or(0))
            .map_err(sql)
    }

    pub fn set_backfill_cursor(&self, broker_db: &Path, last_event_id: i64) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO backfill_cursors (broker_db, last_event_id) VALUES (?1, ?2)
                 ON CONFLICT(broker_db) DO UPDATE SET last_event_id = excluded.last_event_id",
                params![text(broker_db), last_event_id],
            )
            .map(|_| ())
            .map_err(sql)
    }
}
