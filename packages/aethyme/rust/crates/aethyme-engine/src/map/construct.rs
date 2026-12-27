//! Building the graph.

use super::*;

impl RepositoryMap {
    pub fn build(root: &Path) -> Result<Self, String> {
        Self::build_with_profile(root).map(|(map, _profile)| map)
    }

    pub fn build_with_profile(root: &Path) -> Result<(Self, RepositoryBuildProfile), String> {
        Self::build_with_profile_and_progress(root, |_| {})
    }

    pub fn build_with_profile_and_progress<F>(
        root: &Path,
        progress: F,
    ) -> Result<(Self, RepositoryBuildProfile), String>
    where
        F: FnMut(&BuildStageProfile),
    {
        Self::build_internal(root, progress, false)
    }
}
