//! Whether a transcript has been inactive long enough.

use super::*;

/// Whether `activity_ms` is more than `inactive_days` before `now_ms`. A
/// time in the future counts as recent.
pub(crate) fn inactive_long_enough(now_ms: i64, activity_ms: i64, inactive_days: u32) -> bool {
    let threshold = i64::from(inactive_days).saturating_mul(DAY_MS);
    now_ms.saturating_sub(activity_ms) > threshold
}

/// The modification-time rule alone, used to drop recent files before any
/// tail read or linkage work: the last activity is never older than the
/// modification time.
pub(crate) fn judge_age(
    now_ms: i64,
    modified_ms: Option<i64>,
    inactive_days: u32,
) -> Result<(), SkipReason> {
    let Some(modified) = modified_ms else {
        return Err(SkipReason::MtimeUnreadable);
    };
    if !inactive_long_enough(now_ms, modified, inactive_days) {
        return Err(SkipReason::TooRecent);
    }
    Ok(())
}
