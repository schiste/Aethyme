//! In-progress records and host leases.

use super::*;

impl Broker {
    /// What an `in_progress` record means now: `Interrupted` once its host
    /// lease proves the preparer stopped, `InProgress` until then; `None` for
    /// a record in any other state. Each interrupted answer is counted
    /// (`preparation_judged_interrupted`), by the full status and by the
    /// landed lanes' [`Self::preparation_activity`] alike.
    pub(super) fn in_progress_record_state(
        &self,
        record: &PreparationRecord,
    ) -> Option<PreparationState> {
        if record.state != PreparationState::InProgress {
            return None;
        }
        if !self.preparation_host_lease_released(record) {
            return Some(PreparationState::InProgress);
        }
        crate::phase_telemetry::add("preparation_judged_interrupted", std::time::Duration::ZERO);
        Some(PreparationState::Interrupted)
    }

    /// Whether an `in_progress` record's preparer provably stopped: the host
    /// lease it names, at its recorded generation, is `released` and the
    /// lease's recorded holder process is gone. (The success path releases
    /// the lease before it writes `current`; the holder check closes that
    /// window. Writing `current` first would instead leave a `current` record
    /// beside a lease whose release failed.)
    ///
    /// The preparer acquires that lease before it writes the record and holds
    /// it for the whole run (`resource_leases.holder_pid`). It releases it
    /// itself on every exit except unverified command cleanup, which
    /// quarantines the lease instead and keeps the record for an operator; the
    /// host reaper releases a dead holder's lease only once it has proved the
    /// holder gone and only when no named allocation remains. A record with
    /// no lease id, a lease the host database does not hold (a record is never
    /// written before its lease exists, so absence is not evidence of an
    /// ended run), a different generation, an active or quarantined lease, or
    /// any read failure stays in progress.
    fn preparation_host_lease_released(&self, record: &PreparationRecord) -> bool {
        let (Some(lease_id), Some(generation)) = (
            record.host_lease_id.as_deref(),
            record.host_lease_generation,
        ) else {
            return false;
        };
        let Some(path) = self.storage_context().host_resource_db_path.clone() else {
            return false;
        };
        lease_released_in(&path, lease_id, generation)
    }
}
