//! Counting rotation recovery in the report.

use super::*;

/// Apply exact progress from a rotation-debt recovery performed under the
/// repository's preparation-cache lease. Return true only when no debt was
/// found and the generic cache candidate may proceed through its own checks.
pub(super) fn account_rotation_recovery(
    recovery: Result<
        crate::preparation::rotation_debt::RecoveryProgress,
        crate::preparation::rotation_debt::RecoveryError,
    >,
    entries_removed: &mut usize,
    bytes_reclaimed: &mut u64,
    filesystem_entries_reclaimed: &mut usize,
    complete: &mut bool,
) -> bool {
    match recovery {
        Ok(progress) => {
            *filesystem_entries_reclaimed =
                filesystem_entries_reclaimed.saturating_add(progress.entries_reclaimed);
            *bytes_reclaimed = bytes_reclaimed.saturating_add(progress.bytes_reclaimed);
            if progress.complete && progress.found_debt {
                if progress.entries_reclaimed > 0 {
                    *entries_removed = entries_removed.saturating_add(1);
                }
                false
            } else if progress.complete {
                true
            } else {
                *complete = false;
                false
            }
        }
        Err(error) => {
            *filesystem_entries_reclaimed =
                filesystem_entries_reclaimed.saturating_add(error.progress.entries_reclaimed);
            *bytes_reclaimed = bytes_reclaimed.saturating_add(error.progress.bytes_reclaimed);
            *complete = false;
            false
        }
    }
}

/// Account for a journal-row recovery while holding the repository lease.
/// A row can disappear between page selection and lease acquisition if a
/// writer completed it first; that is a successful no-op, while any recovery
/// uncertainty keeps the journal lap incomplete.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn account_journal_rotation_recovery(
    recovery: Result<
        crate::preparation::rotation_debt::RecoveryProgress,
        crate::preparation::rotation_debt::RecoveryError,
    >,
    entries_removed: &mut usize,
    bytes_reclaimed: &mut u64,
    filesystem_entries_reclaimed: &mut usize,
) -> bool {
    match recovery {
        Ok(progress) => {
            *filesystem_entries_reclaimed =
                filesystem_entries_reclaimed.saturating_add(progress.entries_reclaimed);
            *bytes_reclaimed = bytes_reclaimed.saturating_add(progress.bytes_reclaimed);
            if progress.complete {
                if progress.found_debt && progress.entries_reclaimed > 0 {
                    *entries_removed = entries_removed.saturating_add(1);
                }
                true
            } else {
                false
            }
        }
        Err(error) => {
            *filesystem_entries_reclaimed =
                filesystem_entries_reclaimed.saturating_add(error.progress.entries_reclaimed);
            *bytes_reclaimed = bytes_reclaimed.saturating_add(error.progress.bytes_reclaimed);
            false
        }
    }
}
