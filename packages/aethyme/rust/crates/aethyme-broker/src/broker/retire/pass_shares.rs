//! The least time each phase of a run gets, and whether a run leaves work.

use super::*;

/// The least time a retirement run gives the strip pass, the closed lap
/// and the cleaned lap, whatever the phases before them used (bounded by
/// the lane's own deadline).
pub(super) const RETIRE_STRIP_MIN_SHARE: std::time::Duration = std::time::Duration::from_secs(20);

pub(super) const RETIRE_LAP_MIN_SHARE: std::time::Duration = std::time::Duration::from_secs(20);

pub(super) const RETIRE_CLEANED_LAP_MIN_SHARE: std::time::Duration =
    std::time::Duration::from_secs(10);

/// The least time a retirement run gives the park step.
pub(super) const RETIRE_PARK_MIN_SHARE: std::time::Duration = std::time::Duration::from_secs(10);

pub(super) const RETIRE_IDLE_STRIP_MIN_SHARE: std::time::Duration =
    std::time::Duration::from_secs(15);

/// The idle strip's floor while at least [`RETIRE_IDLE_STRIP_BACKLOG_AT`]
/// idle open sessions wait: the pass drains them within a day instead of
/// examining a handful per run (it still yields the disk to foreground work).
pub(super) const RETIRE_IDLE_STRIP_BACKLOG_MIN_SHARE: std::time::Duration =
    std::time::Duration::from_secs(45);

pub(super) const RETIRE_IDLE_STRIP_BACKLOG_AT: usize = 40;

/// Whether the run leaves work for a soon rerun. Laps the live lane process
/// owns are not this run's work: it never judged them, so their
/// incompleteness says nothing about whether another worker run is due. The
/// lane process advances them, and a closed session or trash entry still
/// requests a run at once.
pub(super) fn retirement_run_busy(report: &CheckoutRetirementReport) -> bool {
    let laps_pending = report.closed_stop != "not_reached_lane_process"
        && (!report.lap_complete || !report.cleaned_lap_complete);
    laps_pending || retirement_run_has_other_work(report)
}

/// [`retirement_run_busy`] as it was before lane ownership was excluded.
pub(super) fn retirement_run_busy_ignoring_lane_ownership(
    report: &CheckoutRetirementReport,
) -> bool {
    !report.lap_complete || !report.cleaned_lap_complete || retirement_run_has_other_work(report)
}

pub(super) fn retirement_run_has_other_work(report: &CheckoutRetirementReport) -> bool {
    report.trash.entries_pending > 0
        || report.strip.more_remaining
        || report.idle_strip.strip.more_remaining
        || report.park.more_remaining
        || report.scratch.more_remaining
}
