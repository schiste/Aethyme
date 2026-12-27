//! Time limits applied to activity.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(super) fn busy_cap_reached(now_ms: i64, started_at_ms: u128, cap: Duration) -> Option<bool> {
    let age_ms = u128::try_from(now_ms).ok()?.checked_sub(started_at_ms)?;
    Some(age_ms >= cap.as_millis())
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The tighter of a host cap and a repository cap: a repository can only
/// lower what its host allows.
pub fn tighter(host: Option<u64>, repository: Option<u64>) -> Option<u64> {
    match (host, repository) {
        (Some(host), Some(repository)) => Some(host.min(repository)),
        (host, repository) => host.or(repository),
    }
}
