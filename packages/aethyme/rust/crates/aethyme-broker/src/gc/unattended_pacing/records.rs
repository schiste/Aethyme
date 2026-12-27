//! Recording what pacing saw.

use super::*;

/// Disk-pressure mode lifts the rate limit (freeing space is then the
/// priority) but keeps the priority lowering and the pressure back-off.
pub(crate) fn set_disk_pressure(pressured: bool) {
    with_active((), |pacer| {
        pacer.disk_pressure = pressured;
        if pressured && pacer.rate.limit().is_some() {
            pacer.summary.rate_lifted_for_disk_pressure = true;
        }
    });
}

pub(crate) fn record_priority(priority: BackgroundPriority) {
    with_active((), |pacer| pacer.summary.priority = priority);
}

pub(crate) fn record_config_error(error: Option<String>) {
    with_active((), |pacer| pacer.summary.config_error = error);
}

pub(crate) fn record_requests_coalesced(count: u64) {
    with_active((), |pacer| {
        pacer.summary.requests_coalesced = pacer.summary.requests_coalesced.saturating_add(count);
    });
}
