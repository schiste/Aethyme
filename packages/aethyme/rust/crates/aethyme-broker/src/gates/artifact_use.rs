//! Marking artifact use while gates run.

use super::*;

/// Own the per-gate marker from preflight through command settlement. A known
/// not-started path removes it explicitly; Drop is the conservative fallback
/// for early errors and leaves any running/ambiguous marker untouched.
pub(super) struct GateArtifactUseGuard {
    pub(super) producer: Option<crate::file_lock::artifact_use::ArtifactUseProducer>,
    pub(super) no_spawn_proven: bool,
}

impl GateArtifactUseGuard {
    #[cfg(test)]
    pub(super) fn without_marker() -> Self {
        Self {
            producer: None,
            no_spawn_proven: true,
        }
    }

    #[cfg(test)]
    pub(super) fn with_producer(
        producer: crate::file_lock::artifact_use::ArtifactUseProducer,
    ) -> Self {
        Self {
            producer: Some(producer),
            no_spawn_proven: true,
        }
    }

    pub(super) fn producer_mut(
        &mut self,
    ) -> Option<&mut crate::file_lock::artifact_use::ArtifactUseProducer> {
        self.producer.as_mut()
    }
}

impl Drop for GateArtifactUseGuard {
    fn drop(&mut self) {
        if let Err(error) = self.finish_not_started() {
            crate::warn_unrecorded(
                "settle a gate pre-dispatch artifact marker",
                Err::<(), _>(error),
            );
        }
    }
}
