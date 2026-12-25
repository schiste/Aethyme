//! Planning and applying a marker reconciliation.

use super::*;

/// Read-only plan for explicit reconciliation of one closed checkout cohort.
/// The normal reclaimer remains strict and continues to block on every marker.
pub(crate) fn plan_artifact_use_marker_reconciliation(
    primary_root: &Path,
    checkout_root: &Path,
    selected_session_id: i64,
    cohort: &crate::auto_cleanup::ClosedArtifactCheckoutCohort,
    registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
) -> io::Result<ArtifactUseReconcilePlan> {
    let claim = ArtifactUseReconcileClaim::acquire(primary_root, checkout_root)?;
    let (plan, _) = claim.plan(selected_session_id, cohort, registry)?;
    Ok(plan)
}

/// Apply one explicit plan only after rebuilding its complete digest under the
/// lifecycle, registry, layout, and checkout claims. Each candidate is
/// re-read and its PID/start token and group absence are rechecked immediately
/// before unlink. Later evidence or sync failures return typed per-marker
/// progress; no process is signalled and no checkout is removed.
pub(crate) fn apply_artifact_use_marker_reconciliation(
    primary_root: &Path,
    checkout_root: &Path,
    selected_session_id: i64,
    cohort: &crate::auto_cleanup::ClosedArtifactCheckoutCohort,
    registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
    confirmed_digest: &str,
) -> io::Result<ArtifactUseReconcileReport> {
    apply_artifact_use_marker_reconciliation_impl(
        primary_root,
        checkout_root,
        selected_session_id,
        cohort,
        registry,
        confirmed_digest,
        |_, _| {},
    )
}
