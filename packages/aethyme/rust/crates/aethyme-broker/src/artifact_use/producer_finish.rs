//! Settling a producer, which removes its marker.

use super::*;

impl ArtifactUseProducer {
    /// Clear the marker of a child whose dispatch happened but whose process
    /// identity could not be captured, after the caller killed and reaped it.
    ///
    /// Without an identity the marker file stays `pre_dispatch`, which no
    /// reconciler may remove on the lock alone, so a failed capture used to
    /// leak it. Here the caller proves the child is gone itself: it owns the
    /// child, so a reaped child cannot be recycled into another process, and
    /// its process group (the group the gate created for it, whose id is the
    /// child's PID) must be confirmed absent. Refuses unless both hold;
    /// anything else keeps the marker.
    pub(crate) fn finish_reaped_without_identity(
        &mut self,
        child: &mut std::process::Child,
    ) -> io::Result<()> {
        if self.marker_removed || self.marker.process.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker is settled or already has a process identity",
            ));
        }
        if child.try_wait()?.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "artifact-use command child is not reaped",
            ));
        }
        #[cfg(unix)]
        {
            let group = i32::try_from(child.id()).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "supervised child PID cannot be represented as a process group",
                )
            })?;
            if group <= 1 || !crate::gates::gate_process_group_absent(group) {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "artifact-use process group is present or could not be confirmed absent",
                ));
            }
            self.remove_marker()?;
            crate::phase_telemetry::add(
                "artifact_use_marker_cleared_after_capture_failure",
                Duration::ZERO,
            );
            Ok(())
        }
        #[cfg(not(unix))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "artifact-use process settlement is unavailable on this platform",
            ))
        }
    }

    /// Clear a marker only when dispatch is known not to have occurred.
    pub(crate) fn finish_not_started(&mut self) -> io::Result<()> {
        if self.marker.phase != ArtifactUsePhase::PreDispatch || self.marker.process.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "cannot clear an artifact-use marker after command dispatch",
            ));
        }
        self.remove_marker()
    }

    /// Clear a running marker only after this owned child has exited and its
    /// recorded process group is observed absent. The group observation is
    /// performed here so callers cannot clear with a boolean attestation.
    pub(crate) fn finish_verified_quiescence(
        &mut self,
        child: &mut std::process::Child,
    ) -> io::Result<()> {
        if self.marker.phase != ArtifactUsePhase::Running || self.marker_removed {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker is not an unsettled running producer",
            ));
        }
        let process = self.marker.process.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker has no process identity; retain it as unknown",
            )
        })?;
        let child_pid = i32::try_from(child.id()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "supervised child PID cannot be represented in the artifact-use marker",
            )
        })?;
        if child_pid != process.pid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "artifact-use marker PID does not match the owned child",
            ));
        }
        if child.try_wait()?.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "artifact-use command child is still running",
            ));
        }
        #[cfg(unix)]
        {
            if !crate::gates::gate_process_group_absent(process.process_group) {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "artifact-use process group is present or could not be confirmed absent",
                ));
            }
            self.remove_marker()
        }
        #[cfg(not(unix))]
        {
            let _ = process.process_group;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "artifact-use process settlement is unavailable on this platform",
            ))
        }
    }
}
