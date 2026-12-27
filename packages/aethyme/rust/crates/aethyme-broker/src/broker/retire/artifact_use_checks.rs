//! The artifact-use lock retirement takes before a move.

use super::*;

impl Broker {
    /// The artifact-use gate of the retirement decision: a producer holding
    /// the checkout's lock (`Contended`) is a hard stop; markers whose
    /// producer is proved gone (process identity recorded, PID and start
    /// token absent or reused, process group absent, checked twice) do not
    /// stop it; a marker whose producer is not proved gone
    /// (`artifact_use_unproven`: no recorded identity, a live process
    /// group, legacy pre-renumber state) and an inventory that cannot be
    /// read are transient keeps. The reclaimer, when acquired, holds the
    /// producers' lock until it is dropped.
    pub(super) fn retirement_artifact_use_gate(
        &self,
        worktree: &Path,
        deadline: &mut super::super::retire_deadline::Deadline,
    ) -> Result<Option<crate::file_lock::artifact_use::ArtifactUseReclaimer>, RetireOutcome> {
        use crate::file_lock::artifact_use::{ArtifactUseReclaimBlock, ArtifactUseReclaimTry};
        match crate::file_lock::artifact_use::try_artifact_use_reclaimer_past_exited_producers(
            self.main_root(),
            worktree,
        ) {
            Ok((ArtifactUseReclaimTry::Acquired(reclaimer), passed)) => {
                if passed > 0 {
                    crate::phase_telemetry::add(
                        "checkout_retirement_artifact_markers_passed",
                        std::time::Duration::ZERO,
                    );
                }
                Ok(Some(reclaimer))
            }
            Ok((ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::Contended), _)) => {
                crate::phase_telemetry::add(
                    super::super::retire_deadline::hard_stop_counter("artifact_use_contended"),
                    std::time::Duration::ZERO,
                );
                Err(RetireOutcome::Kept("artifact_use_contended"))
            }
            Ok((
                ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::UnknownProducer { .. }),
                _,
            )) => match deadline.transient("artifact_use_unproven") {
                Some(keep) => Err(keep),
                None => Ok(None),
            },
            Ok((
                ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::ProtocolUnavailable),
                _,
            )) if !cfg!(unix) => Ok(None),
            Ok((
                ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::ProtocolUnavailable),
                _,
            ))
            | Err(_) => match deadline.transient("artifact_use_unknown") {
                Some(keep) => Err(keep),
                None => Ok(None),
            },
        }
    }
}
