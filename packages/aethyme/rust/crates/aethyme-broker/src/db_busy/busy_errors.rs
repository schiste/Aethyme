//! Turn a busy failure into an error that names the holder.

use super::*;

pub(super) fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

/// Attach the wait that just failed to a busy error, when the error is
/// created: how long this thread waited and who held the write lock of that
/// connection's database. The failure is consumed, so a later busy error on
/// this thread never reports it again. Other errors pass through unchanged.
pub(crate) fn with_busy_context(error: rusqlite::Error) -> rusqlite::Error {
    if !is_busy(&error) {
        return error;
    }
    let Some(failure) = LAST_FAILURE.with(|slot| slot.borrow_mut().take()) else {
        return error;
    };
    if failure.at.elapsed() > FAILURE_FRESHNESS {
        return error;
    }
    match error {
        rusqlite::Error::SqliteFailure(code, message) => {
            let base = message.unwrap_or_else(|| code.to_string());
            rusqlite::Error::SqliteFailure(
                code,
                Some(format!("{base}{}", describe_failure(&failure))),
            )
        }
        other => other,
    }
}

fn describe_failure(failure: &BusyFailure) -> String {
    let mut context = format!(" after waiting {} s", failure.waited.as_secs());
    match &failure.holder {
        Some(holder) => {
            context.push_str("; database write lock held by ");
            context.push_str(&holder.describe(crate::clock::epoch_ms()));
        }
        None => context.push_str(
            "; the write-lock holder was not recorded (an older aethyme, or a connection \
             outside the broker)",
        ),
    }
    context
}
