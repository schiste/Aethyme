//! Retry transient open errors, and the store clock.

use super::*;

/// Retries for the fresh-database open race (see [`BrokerStore::open`]).
/// Backoff is 25ms × attempt, so 10 retries bound the wait at ~1.4s —
/// far longer than the one-time WAL switch ever takes.
pub(super) const OPEN_RETRIES: u64 = 10;

/// Errors that racing fresh openers legitimately see while another
/// connection holds the exclusive lock for the journal-mode switch or
/// the first migration. Everything else is real and must propagate.
pub(super) fn is_transient_open_error(err: &BrokerError) -> bool {
    let BrokerError::Sqlite(sqlite_err) = err else {
        return false;
    };
    matches!(
        sqlite_err.sqlite_error_code(),
        Some(
            rusqlite::ErrorCode::DatabaseBusy
                | rusqlite::ErrorCode::DatabaseLocked
                | rusqlite::ErrorCode::SystemIoFailure
        )
    )
}

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
