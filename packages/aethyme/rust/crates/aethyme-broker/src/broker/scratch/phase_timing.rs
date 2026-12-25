//! When a phase of a pass is due and by when it must end.

use super::*;

/// One by-path listing of `record`'s done container, timed under `span`
/// (one span per listing, so the phase counts give the per-listing
/// latency); an unreadable container is counted.
pub(super) fn list_done_container(
    record: &ScratchRecord,
    span: &'static str,
    report: &mut ScratchRetireReport,
) -> crate::session_scratch::RunsHint {
    let hint = {
        let _span = crate::phase_telemetry::span(span);
        crate::session_scratch::finished_runs_hint(record)
    };
    if hint == crate::session_scratch::RunsHint::Unknown {
        report.listing_unknown += 1;
        crate::phase_telemetry::add("session_scratch_retire_listing_unknown", Duration::ZERO);
    }
    hint
}

/// Whether a pass at `now_ms` measures: a lap is in progress, none ever
/// went round, the last one went round [`SCRATCH_MEASURE_INTERVAL_MS`] ago
/// or more, or the clock went back.
pub(super) fn measure_due(lap: &MeasureLap, now_ms: i64) -> bool {
    lap.started_ms.is_some()
        || lap.last_completed_ms.is_none_or(|completed| {
            now_ms < completed || now_ms - completed >= SCRATCH_MEASURE_INTERVAL_MS
        })
}

/// The finished-runs phase's deadline: the pass's budget from `started`,
/// but never less than half of it from `now` (a closed directory's fresh
/// observation can use the closed share and more), and never past
/// `latest`.
pub(super) fn pending_phase_deadline(
    started: Instant,
    budget: Duration,
    now: Instant,
    latest: Instant,
) -> Instant {
    (started + budget).max(now + budget / 2).min(latest)
}
