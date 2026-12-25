//! How an applied GC plan is printed.

use super::*;

pub(in super::super) fn render_gc_apply(report: &crate::GcApplyReport) {
    out!(
        "GC apply {}: {} rows, {} files, {} worktrees, {} build caches, {} gate cache entries, {} orphaned roots, {} checkpoint pins released, {} exposures expired, {} reclaimed",
        if report.complete {
            "complete"
        } else {
            "paused"
        },
        report.rows_removed,
        report.files_completed.len(),
        report.sessions_cleaned.len(),
        report.artifacts_reclaimed.len(),
        report.gate_caches_reclaimed.len(),
        report.orphans_removed.len(),
        report.checkpoint_pins_released.len(),
        report.publication_exposures_expired.len(),
        human_bytes(report.reclaimed_bytes),
    );
    for archive in &report.recovery_archives_removed {
        out!("  recovery archive removed: {archive}");
    }
    for entry in &report.environment_caches_reclaimed {
        out!("  environment cache entry evicted: {entry}");
    }
    for skipped in &report.files_skipped {
        out!("  skipped file: {}: {}", skipped.path, skipped.reason);
    }
    for failure in &report.failures {
        out!("  retained: {failure}");
    }
    if let Some(action) = &report.recovery_action {
        out!("  recovery: {action}");
    }
}
