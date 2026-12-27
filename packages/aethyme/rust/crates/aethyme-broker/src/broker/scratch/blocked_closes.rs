//! What a blocked record skips, and where a pass resumes.

use super::*;

impl Blocked {
    /// Close `record`'s pool or volume after the systemic `failure`; false
    /// when the failure affects the whole process (nothing is closed and
    /// the caller stops the phase).
    pub(super) fn close(&mut self, failure: MoveFailure, record: &ScratchRecord) -> bool {
        match failure.scope() {
            FailureScope::Process => false,
            FailureScope::Pool => {
                crate::phase_telemetry::add("session_scratch_retire_pool_closed", Duration::ZERO);
                self.pools.insert(record.pool.clone());
                true
            }
            FailureScope::Volume => {
                crate::phase_telemetry::add("session_scratch_retire_volume_closed", Duration::ZERO);
                self.devices.insert(record.device);
                true
            }
        }
    }

    /// Whether `record` is in a pool or on a volume closed for this pass:
    /// it is passed (counted, and retried on a later lap).
    pub(super) fn skips(&self, record: &ScratchRecord, report: &mut ScratchRetireReport) -> bool {
        let skip = self.pools.contains(&record.pool) || self.devices.contains(&record.device);
        if skip {
            report.skipped_closed_scope += 1;
            crate::phase_telemetry::add("session_scratch_retire_skipped_closed", Duration::ZERO);
        }
        skip
    }
}

/// The run cursor to keep for a record: the last run judged in this visit,
/// else the cursor the visit started from.
pub(super) fn resume_after(last_judged: Option<&str>, after: Option<&str>) -> Option<String> {
    last_judged.or(after).map(str::to_owned)
}

/// Count one finished command run kept, by reason.
pub(super) fn keep_command_temp(report: &mut ScratchRetireReport, reason: &str) {
    report.command_temps_kept += 1;
    *report
        .command_temps_kept_by_reason
        .entry(reason.to_owned())
        .or_default() += 1;
}
