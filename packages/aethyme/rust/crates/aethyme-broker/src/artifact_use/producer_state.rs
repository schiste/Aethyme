//! The state of one producer and recording that its process started.

use super::*;

impl ArtifactUseProducer {
    pub(crate) fn is_pre_dispatch(&self) -> bool {
        !self.marker_removed
            && self.marker.phase == ArtifactUsePhase::PreDispatch
            && self.marker.process.is_none()
    }

    pub(crate) fn is_unsettled_running(&self) -> bool {
        !self.marker_removed && self.marker.phase == ArtifactUsePhase::Running
    }

    /// Bind this invocation to the owned child and assigned group immediately
    /// before the supervisor dispatches its command. For inline execution,
    /// the child is the helper whose assigned group the command inherits; a
    /// gate uses the command child directly. If the start token cannot be
    /// read, the durable marker remains unknown to reconciliation after
    /// supervisor death.
    pub(crate) fn mark_process_started(
        &mut self,
        child: &std::process::Child,
        process_group: i32,
    ) -> io::Result<()> {
        if self.marker_removed
            || self.marker.phase != ArtifactUsePhase::PreDispatch
            || self.marker.process.is_some()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use producer already dispatched or its marker was settled",
            ));
        }
        self.marker.phase = ArtifactUsePhase::Running;
        self.marker.process = None;
        let pid = match i32::try_from(child.id()) {
            Ok(pid) if pid > 1 && process_group > 1 => pid,
            _ => {
                self.persist_marker()?;
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "artifact producer child or process group has an invalid identity",
                ));
            }
        };
        #[cfg(test)]
        if FAIL_IDENTITY_CAPTURE.with(std::cell::Cell::get) {
            return Err(io::Error::other(
                "injected process start identity capture failure",
            ));
        }
        self.marker.process = Some(ProcessStartIdentity::capture(pid, process_group)?);
        self.persist_marker()
    }

    /// Whether this producer holds a process identity for its marker: the
    /// identity capture after dispatch succeeded.
    pub(crate) fn has_process_identity(&self) -> bool {
        self.marker.process.is_some()
    }
}
