//! Expiring an old resume record.

use super::*;

/// Whether `resume` is expired at `now_ms` ([`StagingResume::expired`]);
/// when it is, its temporary (a regular file with a trim temporary's name,
/// beside `log`) is removed, unless it was modified within
/// [`STALE_TEMPORARY_MIN_AGE`] (a trim may be staging into it: the
/// stale-temporary sweep removes it later), and the expiry counted.
pub(super) fn expire_resume_if_old(resume: &StagingResume, log: &Path, now_ms: i64) -> bool {
    if !resume.expired(now_ms) {
        return false;
    }
    crate::phase_telemetry::add("command_metrics_trim_resume_expired", Duration::ZERO);
    if let Some(temporary) = resume.temporary_path(log) {
        if modified_at_least(
            &temporary,
            STALE_TEMPORARY_MIN_AGE,
            std::time::SystemTime::now(),
        ) {
            remove_recorded_temporary(&temporary);
        } else {
            crate::phase_telemetry::add(
                "command_metrics_trim_resume_expired_recently_modified",
                Duration::ZERO,
            );
        }
    }
    true
}
