//! Opening the host database without taking its write lock for nothing.
//!
//! Every coordinator open used to run the schema statements in an immediate
//! transaction, so each open queued for the one write lock even though the
//! schema had been current for months. An open now records which schema text
//! it applied in `PRAGMA user_version` and later opens by the same schema
//! only read. Binaries that predate this ignore the value and still migrate
//! on every open; two binaries with different schema text each re-apply
//! theirs, which is what every open did before.

use std::time::{Duration, Instant};

use super::*;

#[cfg(test)]
mod tests;

const HOLD_INSERT_TRIGGER: &str = "resource_supervised_hold_capacity_insert";

/// Pause between tries to open a busy database.
const OPEN_RETRY_PAUSE: Duration = Duration::from_millis(500);

/// A positive number naming this binary's schema text.
fn fingerprint() -> i64 {
    let mut hash = Sha256::new();
    for text in [
        SCHEMA,
        wait_queue::RESOURCE_WAITER_SCHEMA,
        SUPERVISED_HOLD_MIGRATION,
    ] {
        hash.update(text.as_bytes());
    }
    let digest = hash.finalize();
    let word = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
    i64::from((word >> 1).max(1))
}

/// Bring the schema up to this binary's, taking the write lock only when the
/// recorded schema text differs.
pub(super) fn ensure(conn: &mut Connection) -> Result<(), HostResourceError> {
    let recorded: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if recorded == fingerprint() {
        return Ok(());
    }
    let _span = crate::phase_telemetry::span("host_resource_schema_apply");
    migrate_writable_schema(conn)
}

/// Inside the migration transaction: replace a hold trigger that an earlier
/// binary created with this binary's text, and record the schema as applied.
/// The earlier text gives the same answer but sums the pool's whole history.
pub(super) fn finish(tx: &rusqlite::Transaction<'_>) -> Result<(), HostResourceError> {
    let start = SUPERVISED_HOLD_MIGRATION
        .find(&format!("CREATE TRIGGER {HOLD_INSERT_TRIGGER}"))
        .unwrap_or_default();
    let text = &SUPERVISED_HOLD_MIGRATION[start..];
    let trigger = text.find("\nEND;").map_or(text, |end| &text[..end + 4]);
    let existing: Option<String> = tx
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='trigger' AND name=?1",
            [HOLD_INSERT_TRIGGER],
            |row| row.get(0),
        )
        .optional()?;
    if existing.is_some_and(|existing| existing != trigger) {
        tx.execute_batch(&format!("DROP TRIGGER {HOLD_INSERT_TRIGGER};\n{trigger};"))?;
    }
    tx.pragma_update(None, "user_version", fingerprint())?;
    Ok(())
}

impl HostResourceError {
    /// SQLite refused because another connection held the lock.
    pub(crate) fn is_busy(&self) -> bool {
        matches!(self, Self::Sqlite(error) if matches!(
            error.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        ))
    }
}

impl HostResourceCoordinator {
    /// Open the database, trying again while it is locked until `wait` has
    /// passed. `between` runs before each further try, so a caller can renew
    /// what it already holds; its error ends the wait.
    pub(crate) fn open_waiting(
        path: &Path,
        wait: Duration,
        mut between: impl FnMut() -> Result<(), HostResourceError>,
    ) -> Result<Self, HostResourceError> {
        let started = Instant::now();
        loop {
            let error = match Self::open(path) {
                Err(error) if error.is_busy() => error,
                other => return other,
            };
            let remaining = wait.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(error);
            }
            between()?;
            let _span = crate::phase_telemetry::span("host_resource_open_retry");
            std::thread::sleep(OPEN_RETRY_PAUSE.min(remaining));
        }
    }
}
