//! When the worker lane last ran and whether it is due.

use super::*;

/// Whether a worker pass is due: no record of the last one, the last one
/// found work or ran out of budget, the record is unreadable, or the
/// interval has passed (a clock that went back counts as passed).
pub(super) fn worker_pass_due(host_dir: &Path, now_ms: i64) -> bool {
    let Some(last) = std::fs::read(host_dir.join(LAST_WORKER_PASS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<LastWorkerPass>(&bytes).ok())
    else {
        return true;
    };
    let interval_ms = i64::try_from(WORKER_PASS_INTERVAL.as_millis()).unwrap_or(i64::MAX);
    !last.idle || now_ms < last.at_ms || now_ms.saturating_sub(last.at_ms) >= interval_ms
}

pub(super) fn record_worker_pass(host_dir: &Path, report: &RunReport, now_ms: i64) {
    let last = LastWorkerPass {
        at_ms: now_ms,
        idle: report.first_run_gate == Gate::Open
            && report.eligible.is_empty()
            && !report.budget_exhausted,
    };
    crate::warn_unrecorded(
        "record the transcripts worker pass",
        serde_json::to_vec(&last)
            .map_err(std::io::Error::other)
            .and_then(|bytes| std::fs::write(host_dir.join(LAST_WORKER_PASS_FILE), bytes)),
    );
}
