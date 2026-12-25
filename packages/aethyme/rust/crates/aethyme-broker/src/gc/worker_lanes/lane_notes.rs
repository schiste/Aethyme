//! Which lane last ran.

use super::*;

thread_local! {
    /// The lane outcome of this thread's last artifact sweep pass, read by
    /// the explicit sweep right after its own pass on the same thread.
    pub(in super::super) static LAST_ARTIFACT_SWEEP_LANE: std::cell::Cell<ArtifactSweepLane> =
        const { std::cell::Cell::new(ArtifactSweepLane::Ran) };
}

pub(in super::super) fn note_artifact_sweep_lane(lane: ArtifactSweepLane) {
    LAST_ARTIFACT_SWEEP_LANE.with(|cell| cell.set(lane));
}

pub(in super::super) fn last_artifact_sweep_lane() -> ArtifactSweepLane {
    LAST_ARTIFACT_SWEEP_LANE.with(std::cell::Cell::get)
}
