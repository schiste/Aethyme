//! How an artifact use reconcile is printed.

use super::*;

pub(super) fn render_artifact_use_reconcile_plan(
    plan: &crate::file_lock::artifact_use::ArtifactUseReconcilePlan,
) {
    out!(
        "Artifact-use marker reconciliation plan {} for session {}:",
        plan.digest,
        plan.selected_session_id
    );
    out!("  checkout: {}", plan.checkout_root.display());
    out!(
        "  closed aliases: {}",
        plan.cohort
            .session_ids()
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    );
    for marker in &plan.markers {
        match &marker.disposition {
            crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::RemoveIfConfirmed => {
                out!(
                    "  candidate: {} (session {}, bytes SHA-256 {})",
                    marker.filename,
                    marker.session_id,
                    marker.bytes_sha256
                );
            }
            crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::Retain { reason } => {
                out!("  retained: {} ({reason})", marker.filename);
            }
            crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::Unknown { reason } => {
                out!("  unknown: {} ({reason})", marker.filename);
            }
        }
    }
    out!(
        "  apply with: aethyme broker gc artifact-use reconcile apply {} --confirm {}",
        plan.selected_session_id,
        plan.digest
    );
}

pub(super) fn render_artifact_use_reconcile_report(
    report: &crate::file_lock::artifact_use::ArtifactUseReconcileReport,
) {
    out!(
        "Artifact-use reconciliation apply for plan {}:",
        report.plan_digest
    );
    for outcome in &report.outcomes {
        match &outcome.outcome {
            crate::file_lock::artifact_use::ArtifactUseReconcileOutcomeKind::Removed {
                directory_sync:
                    crate::file_lock::artifact_use::ArtifactUseReconcileDirectorySync::Synced,
            } => out!("  removed: {} (directory sync confirmed)", outcome.filename),
            crate::file_lock::artifact_use::ArtifactUseReconcileOutcomeKind::Removed {
                directory_sync:
                    crate::file_lock::artifact_use::ArtifactUseReconcileDirectorySync::Unconfirmed,
            } => out!(
                "  removed: {} (directory sync unconfirmed)",
                outcome.filename
            ),
            crate::file_lock::artifact_use::ArtifactUseReconcileOutcomeKind::Retained {
                reason,
            } => {
                out!("  retained: {} ({reason})", outcome.filename);
            }
            crate::file_lock::artifact_use::ArtifactUseReconcileOutcomeKind::Unknown { reason } => {
                out!("  unknown: {} ({reason})", outcome.filename);
            }
        }
    }
    if let Some(stop) = &report.stopped {
        out!(
            "  stopped at {} ({:?}): {}",
            stop.marker_filename,
            stop.kind,
            stop.reason
        );
    }
    out!("  checkout and broker records were not removed");
}
