//! How long a refusal or an artifact waits.

use super::*;

/// The backoff of a remembered refusal for `code`.
pub(super) fn refusal_backoff_ms(code: &str) -> i64 {
    if code == "recent_file_activity" || code == ACTIVITY_UNKNOWN {
        IDLE_STRIP_FILE_ACTIVITY_BACKOFF_MS
    } else {
        IDLE_STRIP_REFUSAL_BACKOFF_MS
    }
}

/// The time to store with a refusal of `code` seen at `now_ms`: a shorter
/// backoff is stored as an earlier refusal time, so one expiry rule
/// ([`IDLE_STRIP_REFUSAL_BACKOFF_MS`] after the stored time) serves every
/// code and the stored shape stays `[last_activity_at, time]`.
pub(super) fn stored_refusal_time(code: &str, now_ms: i64) -> i64 {
    now_ms.saturating_sub(IDLE_STRIP_REFUSAL_BACKOFF_MS - refusal_backoff_ms(code))
}

/// The host's artifact max age in milliseconds, `None` when it is off or
/// the host state directory is unknown.
pub(in super::super) fn artifact_max_age_ms(host_state: Option<&Path>) -> Option<i64> {
    let (budgets, _) = crate::storage_ledger::Budgets::load(host_state?);
    budgets
        .artifact_max_age()
        .map(|age| i64::try_from(age.as_millis()).unwrap_or(i64::MAX))
}
