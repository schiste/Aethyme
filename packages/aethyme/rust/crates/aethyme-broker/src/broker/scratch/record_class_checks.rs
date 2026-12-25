//! Classing the records of one pass.

use super::*;

impl Broker {
    /// The class of every record, by key: the sessions' states in one
    /// store read (`BrokerStore::session_statuses`), or one
    /// lookup per record when that read fails (counted), which gives the
    /// same answers.
    pub(super) fn scratch_record_classes<'a>(
        &self,
        records: &'a crate::session_scratch::ScratchRecords,
    ) -> std::collections::BTreeMap<&'a str, RecordClass> {
        let _span = crate::phase_telemetry::span("session_scratch_retire_session_states");
        let ids = records
            .values()
            .map(|record| record.session_id)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let statuses = self.store_ref().session_statuses(&ids).ok();
        if statuses.is_none() {
            crate::phase_telemetry::add(
                "session_scratch_retire_session_states_fallback",
                Duration::ZERO,
            );
        }
        records
            .iter()
            .map(|(key, record)| {
                let status = match &statuses {
                    Some(statuses) => Ok(statuses.get(&record.session_id).copied()),
                    None => self.scratch_session_status(record.session_id),
                };
                (key.as_str(), record_class(record, status))
            })
            .collect()
    }
}
