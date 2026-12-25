//! Finishing command temporaries and noting a closed session.

use super::*;

impl Broker {
    /// End a command's run (dropping its guard) and check the session's
    /// finished runs against the request thresholds.
    pub(crate) fn finish_command_temp(
        &self,
        session_id: i64,
        temp: Option<crate::command_temp::CommandTemp>,
    ) {
        if let Some(temp) = temp {
            drop(temp);
            self.request_retirement_for_command_temps(session_id);
        }
    }

    /// Request the checkout retirement run (the same request finish and
    /// close make) when a run finished past a threshold in this process, or
    /// when `session_id`'s finished runs awaiting removal reach
    /// [`crate::command_temp::RETIREMENT_REQUEST_RUNS`] or
    /// [`crate::command_temp::RETIREMENT_REQUEST_BYTES`]. Nothing is deleted
    /// here; below the thresholds the periodic run takes them.
    pub(crate) fn request_retirement_for_command_temps(&self, session_id: i64) {
        let _span = crate::phase_telemetry::span("command_temp_backlog_check");
        let mut wanted = crate::command_temp::take_retirement_wanted();
        if !wanted && let Some(record) = self.current_scratch_record(session_id) {
            let finished = crate::session_scratch::finished_runs(
                &record,
                crate::command_temp::RETIREMENT_REQUEST_RUNS,
            );
            let bytes = finished
                .iter()
                .map(|run| run.marker.bytes)
                .fold(0_u64, u64::saturating_add);
            wanted = finished.len() >= crate::command_temp::RETIREMENT_REQUEST_RUNS
                || bytes >= crate::command_temp::RETIREMENT_REQUEST_BYTES
                || finished.iter().any(|run| run.marker.large());
        }
        if wanted {
            crate::phase_telemetry::add("command_temp_retirement_requested", Duration::ZERO);
            self.request_checkout_retirement_run();
        }
    }

    /// Replace the session's scratch directory with a fresh one (`start
    /// --reuse`): the old one is marked replaced, so the retirement lane
    /// removes it once no process uses it, and a new one is created.
    pub(crate) fn fresh_session_scratch(&self, session_id: i64) -> SessionScratch {
        let mut replaced = 0_usize;
        let marked = self.update_meta_json(
            SESSION_SCRATCH_RECORDS_KEY,
            |records: &mut ScratchRecords| {
                replaced = 0;
                for record in records.values_mut() {
                    if record.session_id == session_id && !record.superseded {
                        record.superseded = true;
                        replaced += 1;
                    }
                }
            },
        );
        if let Err(error) = marked {
            return SessionScratch::unavailable(format!(
                "cannot replace the previous scratch directory: {error}"
            ));
        }
        if replaced > 0 {
            crate::phase_telemetry::add("session_scratch_superseded", Duration::ZERO);
            self.request_checkout_retirement_run();
        }
        self.ensure_session_scratch(session_id)
    }

    /// A session closed: when it has a scratch directory, ask for a
    /// retirement run so it is removed soon rather than at the next idle run.
    pub(crate) fn note_session_scratch_closed(&self, session_id: i64) {
        if self.current_scratch_record(session_id).is_some() {
            self.request_checkout_retirement_run();
        }
    }
}
