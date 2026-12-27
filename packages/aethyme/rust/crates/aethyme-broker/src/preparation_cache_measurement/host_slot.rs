//! The host-wide measurement slot and interrupted measurements.

use super::*;

/// Back-off after the `failures`-th consecutive failed walk of one store, when
/// it was refused: 10 minutes, doubling, at most a day. A deadline has its own
/// wait ([`deadline_wait_ms`]).
pub(crate) fn retry_delay_ms(failures: u32) -> i64 {
    let doublings = failures.saturating_sub(1).min(16);
    RETRY_AFTER_INTERRUPTION_MS
        .saturating_mul(1_i64 << doublings)
        .min(MAX_RETRY_AFTER_MS)
}

pub(super) fn acquire_host_measurement_slot(directory: Option<&Path>) -> HostMeasurementSlot {
    let Some(directory) = directory else {
        return HostMeasurementSlot::Unavailable;
    };
    if std::fs::create_dir_all(directory).is_err() {
        return HostMeasurementSlot::Unavailable;
    }
    match crate::file_lock::open_lock_file(&directory.join(HOST_LOCK_FILE))
        .and_then(crate::file_lock::ExclusiveFileLock::try_acquire)
    {
        Ok(Some(lock)) => HostMeasurementSlot::Held(lock),
        Ok(None) => HostMeasurementSlot::Busy,
        Err(_) => HostMeasurementSlot::Unavailable,
    }
}

impl Interrupted {
    pub(super) fn new(reason: MeasurementInterruptionReason, detail: Option<String>) -> Self {
        Self {
            reason,
            detail,
            entries: 0,
            bytes: 0,
            store_identity: None,
        }
    }
}

/// Whether a `prepare` of `repository` reports holding the shared cache now:
/// one small directory read beside the host resource database.
pub(super) fn prepare_holds_cache(resource_db_path: Option<&Path>, repository: &str) -> bool {
    resource_db_path.is_some_and(|path| {
        super::super::cache_activity::read_current(path, Some(repository), None, now_ms())
            .iter()
            .any(|record| record.operation.holds_cache())
    })
}
