//! The database path and its integrity.

use super::*;

impl BrokerStore {
    pub fn db_path(&self) -> &Path {
        &self.path
    }

    /// SQLite integrity check ("ok" when the database is healthy).
    pub fn integrity_check(&self) -> Result<String, BrokerError> {
        Ok(self
            .conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))?)
    }
}
