//! Proving that the process of a producer has exited.

use super::*;

/// Whether `marker`'s producer is proved gone (see
/// [`try_artifact_use_reclaimer_past_exited_producers`]).
pub(super) fn producer_proved_exited(marker: &ArtifactUseMarker) -> bool {
    if marker.phase != ArtifactUsePhase::Running {
        return false;
    }
    let Some(process) = marker.process.as_ref() else {
        return false;
    };
    if validate_reconciliation_process_identity(process).is_err() {
        return false;
    }
    #[cfg(unix)]
    {
        if !matches!(
            observe_process_identity(process),
            ProcessIdentityObservation::Absent | ProcessIdentityObservation::Reused
        ) {
            return false;
        }
        let group_absent = crate::gates::gate_process_group_absent(process.process_group);
        process_and_group_proof_allows_removal(observe_process_identity(process), group_absent)
    }
    #[cfg(not(unix))]
    {
        false
    }
}
