//! Outcome classes and pending journals.

use super::*;

/// The operation id of a set-aside journal file and its kind.
pub(super) fn set_aside_operation_id(file_name: &str) -> Option<(i64, &'static str)> {
    let (stem, kind) = if let Some(stem) = file_name.strip_suffix(".refused") {
        (stem, "refused")
    } else {
        (file_name.strip_suffix(".conflict")?, "conflict")
    };
    Some((journal_operation_id(stem)?, kind))
}

/// Whether a journal for `operation_id` is waiting to be recorded.
pub(crate) fn outcome_journal_pending(db_path: &Path, operation_id: i64) -> bool {
    outcome_journal_dir(db_path)
        .is_some_and(|dir| dir.join(journal_file_name(operation_id)).is_file())
}

pub(super) fn is_busy(error: &BrokerError) -> bool {
    matches!(
        error,
        BrokerError::Sqlite(error)
            if matches!(
                error.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
            )
    )
}

/// The outcome a status stands for, for comparing an observed result with a
/// recorded one. `None` for states that assert nothing (an unknown outcome is
/// not evidence, so it never conflicts).
pub(super) fn outcome_class(status: OperationStatus) -> Option<&'static str> {
    match status {
        OperationStatus::Succeeded | OperationStatus::ReconciledSucceeded => Some("succeeded"),
        OperationStatus::Failed | OperationStatus::ReconciledFailed => Some("failed"),
        _ => None,
    }
}
