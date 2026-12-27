//! One candidate and the bytes it counts for.

use super::*;

/// One reclaimable directory.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReclaimCandidate {
    pub path: PathBuf,
    /// Measured size; `None` (JSON `null`) when it was not measured -- an
    /// apply never measures, and a whole-root plan stops measuring when its
    /// sizing budget runs out. Never authorization-bearing.
    pub bytes: Option<u64>,
    /// The session worktree this belongs to.
    pub worktree: PathBuf,
    /// False when the session still needs it -- reported, never reclaimed.
    pub reclaimable: bool,
    pub reason: String,
}

/// Total measured bytes the reclaimable candidates would free. Unmeasured
/// candidates contribute nothing, so with any of them this is a lower bound.
pub fn reclaimable_bytes(candidates: &[ReclaimCandidate]) -> u64 {
    candidates
        .iter()
        .filter(|candidate| candidate.reclaimable)
        .filter_map(|candidate| candidate.bytes)
        .sum()
}

/// Total measured bytes of every candidate; a lower bound when any candidate
/// is unmeasured.
pub fn measured_bytes(candidates: &[ReclaimCandidate]) -> u64 {
    candidates
        .iter()
        .filter_map(|candidate| candidate.bytes)
        .sum()
}
