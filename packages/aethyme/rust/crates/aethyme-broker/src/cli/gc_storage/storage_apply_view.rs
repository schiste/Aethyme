//! How attribution and an applied storage plan are printed.

use super::*;

pub(in super::super) fn render_storage_attribution(report: &crate::StorageAttributionReport) {
    let attributable = report.roots.iter().filter(|root| root.attributable).count();
    out!(
        "Unmarked worktree roots under {}: {} ({} provably {})",
        report.storage_root.display(),
        report.roots.len(),
        attributable,
        report.repository_key
    );
    for root in &report.roots {
        let state = match (root.attributable, root.marked) {
            (true, true) => "marked",
            (true, false) if report.applied => "unchanged (a marker appeared meanwhile)",
            (true, false) => "attributable",
            (false, _) => "not attributable",
        };
        out!("  {state}: {}", root.root.display());
        out!("      {}", root.reason);
    }
    if !report.applied && attributable > 0 {
        out!(
            "  next: aethyme broker gc storage attribute --apply  (writes {attributable} ownership {}; removes nothing)",
            crate::broker::plural_word(attributable, "marker", "markers")
        );
    } else if report.applied && report.roots.iter().any(|root| root.marked) {
        out!("  next: aethyme broker gc storage plan  (review what the newly owned roots hold)");
    }
}

pub(in super::super) fn render_storage_apply(report: &crate::StorageApplyReport) {
    out!(
        "Host storage apply {}: {} removed, {} reclaimed",
        if report.complete {
            "complete"
        } else {
            "paused"
        },
        report.applied.len(),
        human_bytes(report.reclaimed_bytes),
    );
    for item in &report.applied {
        out!(
            "  removed: {:?} {} ({})",
            item.kind,
            item.path.display(),
            human_bytes(item.reclaimed_bytes),
        );
    }
    for failure in &report.failures {
        out!(
            "  retained: {:?} {} — {}",
            failure.kind,
            failure.path.display(),
            failure.reason,
        );
    }
    if let Some(action) = &report.recovery_action {
        out!("  recovery: {action}");
    }
}
