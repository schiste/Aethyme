//! Reading cache activity of the broker.

use super::*;

impl Broker {
    /// Rotation recoveries recorded on this host by `submit prepare` (#1236).
    /// Read-only and bounded: reads the small records only, creates no state,
    /// and never walks a cache store.
    pub(crate) fn preparation_rotation_recoveries(
        &self,
    ) -> Vec<recovery_state::RotationRecoveryRecord> {
        self.storage_context()
            .host_resource_db_path
            .as_deref()
            .map(|path| recovery_state::read_records(path, now_ms()))
            .unwrap_or_default()
    }

    /// What a running preparation of `session_id` reports doing while it
    /// holds the shared cache. Read-only and bounded, like the records above.
    pub(super) fn preparation_cache_activity(
        &self,
        session_id: i64,
    ) -> Option<cache_activity::PreparationCacheActivity> {
        let path = self.storage_context().host_resource_db_path.as_deref()?;
        let now = now_ms();
        // Session ids are per repository, so confirm the repository, but
        // only once a record names this session: resolving the repository
        // identity can read Git configuration, and status runs often.
        let candidates = cache_activity::read_current(path, None, Some(session_id), now);
        if candidates.is_empty() {
            return None;
        }
        let repository = repository_identity(self);
        candidates
            .into_iter()
            .find(|record| record.repository == repository)
    }

    /// What a waiting session waits on: the fresh record of the session that
    /// holds this repository's shared cache.
    pub(super) fn preparation_cache_waiting_on(
        &self,
        waiter: &cache_activity::PreparationCacheActivity,
    ) -> Option<PreparationCacheWaitingOn> {
        if waiter.operation.holds_cache() {
            return None;
        }
        let path = self.storage_context().host_resource_db_path.as_deref()?;
        let holder = current_cache_holder(path, &waiter.repository, waiter.session_id, now_ms())?;
        Some(PreparationCacheWaitingOn {
            session_id: holder.session_id,
            holder_pid: holder.holder_pid,
            current_operation: holder,
        })
    }
}
