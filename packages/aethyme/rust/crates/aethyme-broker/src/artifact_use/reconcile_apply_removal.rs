//! Applying a reconciliation plan, which removes markers.

use super::*;

pub(super) fn apply_artifact_use_marker_reconciliation_impl<F>(
    primary_root: &Path,
    checkout_root: &Path,
    selected_session_id: i64,
    cohort: &crate::auto_cleanup::ClosedArtifactCheckoutCohort,
    registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
    confirmed_digest: &str,
    mut after_unlink: F,
) -> io::Result<ArtifactUseReconcileReport>
where
    F: FnMut(&Path, &str),
{
    let claim = ArtifactUseReconcileClaim::acquire(primary_root, checkout_root)?;
    let (plan, records) = claim.plan(selected_session_id, cohort, registry)?;
    if plan.digest != confirmed_digest {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "artifact-use reconciliation plan changed; review digest {} before applying",
                plan.digest
            ),
        ));
    }

    let mut expected_remaining = records;
    let mut outcomes = plan
        .markers
        .iter()
        .map(initial_reconcile_outcome)
        .collect::<Vec<_>>();
    for (planned_index, planned) in plan.markers.iter().enumerate() {
        if !matches!(
            &planned.disposition,
            ArtifactUseReconcileDisposition::RemoveIfConfirmed
        ) {
            continue;
        }
        match attempt_reconcile_marker_removal(
            &claim,
            selected_session_id,
            cohort,
            registry,
            &expected_remaining,
            &planned.filename,
            &mut after_unlink,
        ) {
            Ok(()) => {
                if let Some(index) = expected_remaining
                    .iter()
                    .position(|record| record.filename == planned.filename)
                {
                    expected_remaining.remove(index);
                }
                outcomes[planned_index] = Some(ArtifactUseReconcileMarkerOutcome {
                    filename: planned.filename.clone(),
                    bytes_sha256: planned.bytes_sha256.clone(),
                    outcome: ArtifactUseReconcileOutcomeKind::Removed {
                        directory_sync: ArtifactUseReconcileDirectorySync::Synced,
                    },
                });
            }
            Err(ArtifactUseReconcileAttemptError::MarkerDirectorySyncFailed(reason)) => {
                outcomes[planned_index] = Some(ArtifactUseReconcileMarkerOutcome {
                    filename: planned.filename.clone(),
                    bytes_sha256: planned.bytes_sha256.clone(),
                    outcome: ArtifactUseReconcileOutcomeKind::Removed {
                        directory_sync: ArtifactUseReconcileDirectorySync::Unconfirmed,
                    },
                });
                mark_remaining_candidates_unknown(
                    &plan.markers,
                    &mut outcomes,
                    planned_index + 1,
                    "apply stopped after a marker-directory sync failure",
                );
                return Ok(ArtifactUseReconcileReport {
                    plan_digest: plan.digest,
                    outcomes: finish_reconcile_outcomes(outcomes),
                    stopped: Some(ArtifactUseReconcileApplyStop {
                        kind: ArtifactUseReconcileApplyStopKind::MarkerDirectorySyncFailed,
                        marker_filename: planned.filename.clone(),
                        reason,
                    }),
                });
            }
            Err(error) => {
                let (kind, outcome, reason) = error.into_stop_and_outcome();
                outcomes[planned_index] = Some(ArtifactUseReconcileMarkerOutcome {
                    filename: planned.filename.clone(),
                    bytes_sha256: planned.bytes_sha256.clone(),
                    outcome,
                });
                mark_remaining_candidates_unknown(
                    &plan.markers,
                    &mut outcomes,
                    planned_index + 1,
                    "apply stopped before this candidate was re-proven",
                );
                return Ok(ArtifactUseReconcileReport {
                    plan_digest: plan.digest,
                    outcomes: finish_reconcile_outcomes(outcomes),
                    stopped: Some(ArtifactUseReconcileApplyStop {
                        kind,
                        marker_filename: planned.filename.clone(),
                        reason,
                    }),
                });
            }
        }
    }

    Ok(ArtifactUseReconcileReport {
        plan_digest: plan.digest,
        outcomes: finish_reconcile_outcomes(outcomes),
        stopped: None,
    })
}

fn initial_reconcile_outcome(
    marker: &ArtifactUseReconcileMarker,
) -> Option<ArtifactUseReconcileMarkerOutcome> {
    let outcome = match &marker.disposition {
        ArtifactUseReconcileDisposition::RemoveIfConfirmed => return None,
        ArtifactUseReconcileDisposition::Retain { reason } => {
            ArtifactUseReconcileOutcomeKind::Retained {
                reason: reason.clone(),
            }
        }
        ArtifactUseReconcileDisposition::Unknown { reason } => {
            ArtifactUseReconcileOutcomeKind::Unknown {
                reason: reason.clone(),
            }
        }
    };
    Some(ArtifactUseReconcileMarkerOutcome {
        filename: marker.filename.clone(),
        bytes_sha256: marker.bytes_sha256.clone(),
        outcome,
    })
}

fn finish_reconcile_outcomes(
    outcomes: Vec<Option<ArtifactUseReconcileMarkerOutcome>>,
) -> Vec<ArtifactUseReconcileMarkerOutcome> {
    outcomes
        .into_iter()
        .map(|outcome| outcome.expect("every planned marker receives an apply outcome"))
        .collect()
}

fn mark_remaining_candidates_unknown(
    markers: &[ArtifactUseReconcileMarker],
    outcomes: &mut [Option<ArtifactUseReconcileMarkerOutcome>],
    start: usize,
    reason: &str,
) {
    for (marker, outcome) in markers.iter().zip(outcomes).skip(start) {
        if outcome.is_none() {
            *outcome = Some(ArtifactUseReconcileMarkerOutcome {
                filename: marker.filename.clone(),
                bytes_sha256: marker.bytes_sha256.clone(),
                outcome: ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.to_owned(),
                },
            });
        }
    }
}
