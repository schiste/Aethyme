//! How a GC sweep is printed.

use super::*;

pub(super) fn render_gc_sweep(report: &crate::ArtifactSweepReport) {
    let noun = if report.directories_reclaimed == 1 {
        "directory"
    } else {
        "directories"
    };
    out!(
        "artifact sweep: reclaimed {} build-output {noun} and {} filesystem entries within {} ms{}",
        report.directories_reclaimed,
        report.entries_reclaimed,
        report.budget_ms,
        if report.disk_pressured {
            " (below configured proactive headroom; pressure-scaled budget)"
        } else {
            ""
        }
    );
    out!("  scope: {} at {}", report.scope, report.at_ms);
    if report.artifact_lane != crate::ArtifactSweepLane::Ran {
        out!(
            "  artifact cache lane did not run: {}",
            report.artifact_lane.as_str()
        );
    }
    let trash = &report.checkout_trash;
    if trash.recorded > 0 || trash.confirmed_this_pass > 0 {
        out!(
            "  checkout trash: {} recorded, {} deletable by the paced deleter, {} unconfirmed ({} stale); {} confirmed by this sweep; {} kept with a changed identity (never deleted)",
            trash.recorded,
            trash.deletable,
            trash.pending,
            trash.stale_pending,
            trash.confirmed_this_pass,
            trash.identity_changed
        );
    }
    if trash.rebound_this_pass > 0 || trash.rebind_refused_this_pass > 0 {
        out!(
            "  checkout trash after a remount: {} entr(y/ies) rebound to the volume's new device number (deleted later with the usual checks); {} refused (each failed its own proof; `rebind_refused` counters name why); {} trash(es) whose rebound rows spanned more than one old device",
            trash.rebound_this_pass,
            trash.rebind_refused_this_pass,
            trash.rebind_proven_old_devices_mixed_this_pass
        );
    }
    out!(
        "  logical file bytes observed during traversal for later-unlinked entries: {} (sizes can change before unlink; physical space recovered is not measured)",
        human_bytes(report.observed_logical_file_bytes)
    );
    if report.preparation_cache_bytes_reclaimed > 0 {
        out!(
            "  preparation-cache bytes reported: {}",
            human_bytes(report.preparation_cache_bytes_reclaimed)
        );
    }
    if report.disk_pressured {
        out!(
            "  proactive headroom threshold: {}",
            human_bytes(report.headroom_threshold_bytes)
        );
    }
    if !report.bytes_accounting_complete {
        out!("  byte accounting: incomplete after a tree-removal error");
    }
    if report.blockers.total > 0 {
        let by_reason = report
            .blockers
            .by_reason
            .iter()
            .map(|(reason, count)| format!("{reason}={count}"))
            .collect::<Vec<_>>()
            .join(", ");
        out!(
            "  blockers: {} total ({by_reason}); {} examples omitted",
            report.blockers.total,
            report.blockers.omitted_examples
        );
        for example in report.blockers.examples.iter().take(5) {
            out!(
                "    {}{}",
                example.reason,
                example
                    .path
                    .as_deref()
                    .map(|path| format!(": {path}"))
                    .unwrap_or_default()
            );
        }
    }
    if report.complete {
        out!("  complete: every eligible artifact cache was visited");
    } else {
        out!("  artifact cache pass paused; run `aethyme broker gc sweep` again to continue");
    }
    match report.legacy_unscoped_state {
        crate::ArtifactSweepLegacyUnscopedState::Clear => {
            out!(
                "  legacy unscoped artifact-sweep state: clear; this lap covers only the current storage context"
            );
        }
        crate::ArtifactSweepLegacyUnscopedState::UnknownPending => {
            out!(
                "  legacy unscoped artifact-sweep state: unknown and still pending; this lap covers only the current storage context"
            );
        }
    }
}
