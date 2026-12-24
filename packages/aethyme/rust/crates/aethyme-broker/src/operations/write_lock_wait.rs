//! Waiting for the write lock.

use super::*;

impl RepositoryWriteLock {
    pub(super) fn acquire(
        main_root: &Path,
        repository: &str,
        operation_id: i64,
        session_id: Option<i64>,
        describe_holder: impl FnMut() -> Result<String, BrokerOpError>,
        queue_wait: QueueWait,
        report_progress: impl FnMut(&str, Duration),
    ) -> Result<Self, BrokerOpError> {
        Self::acquire_with_progress_interval(
            main_root,
            repository,
            (operation_id, session_id),
            describe_holder,
            queue_wait,
            OPERATION_LOCK_PROGRESS_INTERVAL,
            report_progress,
        )
    }

    pub(super) fn acquire_with_progress_interval(
        main_root: &Path,
        repository: &str,
        owner: (i64, Option<i64>),
        describe_holder: impl FnMut() -> Result<String, BrokerOpError>,
        queue_wait: QueueWait,
        progress_interval: Duration,
        report_progress: impl FnMut(&str, Duration),
    ) -> Result<Self, BrokerOpError> {
        Self::acquire_mode(
            main_root,
            repository,
            owner,
            describe_holder,
            queue_wait,
            progress_interval,
            report_progress,
            false,
        )
    }
}
