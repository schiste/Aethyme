//! Metadata reads and writes during session retirement.

use super::*;

impl BrokerStore {
    /// Read maintenance state without waiting behind a competing SQLite
    /// writer. A busy result lets the caller keep its bounded request pending
    /// for the next normal wake instead of extending a foreground sweep.
    pub(crate) fn meta_get_for_session_retirement(
        &mut self,
        key: &str,
    ) -> Result<Option<String>, BrokerError> {
        self.conn.busy_timeout(std::time::Duration::ZERO)?;
        let result = self.meta_get(key);
        let result = match result {
            Err(BrokerError::Sqlite(error))
                if matches!(
                    error.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                ) =>
            {
                Err(BrokerError::SessionRetirementDatabaseBusy)
            }
            result => result,
        };
        crate::db_busy::install_handler(&self.conn, &self.path)?;
        result
    }

    /// Compare and update the bounded retirement cursor without waiting for a
    /// competing SQLite writer. A busy result is a deferral; restore the
    /// connection's normal timeout on both success and error.
    pub(crate) fn meta_compare_and_set_for_session_retirement(
        &mut self,
        key: &str,
        expected: Option<&str>,
        value: &str,
    ) -> Result<bool, BrokerError> {
        self.conn.busy_timeout(std::time::Duration::ZERO)?;
        let result = self.meta_compare_and_set(key, expected, value);
        let result = match result {
            Err(BrokerError::Sqlite(error))
                if matches!(
                    error.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                ) =>
            {
                Err(BrokerError::SessionRetirementDatabaseBusy)
            }
            result => result,
        };
        crate::db_busy::install_handler(&self.conn, &self.path)?;
        result
    }
}
