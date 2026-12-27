//! Telemetry of one retirement lane.

use super::*;

pub(super) fn duration_ms(duration: Option<Duration>) -> u64 {
    duration.map_or(0, |duration| {
        u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
    })
}

/// Phase-level counters for one maintenance pass (`aethyme broker advanced
/// metrics` and `command-metrics.jsonl`).
pub(super) fn record_lane_telemetry(report: &AutoCleanupReport) {
    let Some(lanes) = report.lanes else {
        return;
    };
    let count = |name: &'static str, times: usize| {
        for _ in 0..times.min(4096) {
            crate::phase_telemetry::add(name, Duration::ZERO);
        }
    };
    count("auto_cleanup_removal_examined", lanes.removal_examined);
    count("auto_cleanup_removal_memo_skips", lanes.removal_memo_skips);
    count(
        "auto_cleanup_removal_db_kept",
        lanes
            .removal_db_in_grace
            .saturating_add(lanes.removal_db_session_open),
    );
    count("auto_cleanup_removal_selected", lanes.removal_selected);
    count("auto_cleanup_removed", report.removed.len());
    count(
        "auto_cleanup_interrupted_removals_resumed",
        report
            .removed
            .iter()
            .filter(|removed| removed.resumed_interrupted_removal > 0)
            .count(),
    );
    count("auto_cleanup_kept", report.kept.len());
    if lanes.capacity_pressure {
        count("auto_cleanup_capacity_pressure", 1);
    }
}
