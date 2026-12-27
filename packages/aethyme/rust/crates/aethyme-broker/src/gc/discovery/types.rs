//! What a discovery collects.

use super::*;

/// What [`Broker::artifact_candidates`] found, and how many worktrees it ran
/// out of budget to scan.
pub(in super::super) struct ArtifactCandidates {
    pub(in super::super) candidates: Vec<GcArtifactCandidate>,
    pub(in super::super) declined: Vec<GcDeclinedArtifact>,
    pub(in super::super) not_scanned: usize,
}

#[derive(Default)]
pub(in super::super) struct ArtifactScan {
    pub(in super::super) classified: Vec<PathBuf>,
    pub(in super::super) declined: Vec<PathBuf>,
}

pub(in super::super) struct BoundedArtifactDiscovery {
    pub(in super::super) classified: Vec<PathBuf>,
    pub(in super::super) complete: bool,
    pub(in super::super) entries_examined: usize,
    /// A subtree was skipped at the depth cap. The lap stays incomplete, but
    /// siblings are still walked: a deep tracked tree must not hide a
    /// shallow build directory beside it.
    pub(in super::super) depth_limited: bool,
}

pub(in super::super) struct IgnoredDirectoryDiscovery {
    pub(in super::super) entries: Vec<crate::git::GitIgnoredPathEntry>,
    pub(in super::super) generic_roots: BTreeSet<PathBuf>,
    pub(in super::super) opaque_roots: BTreeSet<PathBuf>,
    pub(in super::super) complete: bool,
    pub(in super::super) entries_examined: usize,
}
