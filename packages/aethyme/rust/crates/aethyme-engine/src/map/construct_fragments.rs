//! Building the graph.

use super::*;

impl RepositoryMap {
    /// Compatibility spelling for the fragments-only build path.
    ///
    /// Phase 4.7.12 deleted the legacy pass pipeline, so every
    /// `RepositoryMap` build now consumes the committed
    /// `.aethyme/graph` store. Missing fragments are a hard error.
    pub fn build_from_fragments(root: &Path) -> Result<(Self, RepositoryBuildProfile), String> {
        Self::build_internal(root, |_| {}, true)
    }

    /// Default-facing build API. The `no_cache` argument is retained
    /// for CLI compatibility; parse-store caching was deleted in
    /// 4.7.11 and the pass pipeline was deleted in 4.7.12.
    pub fn build_with_fragment_preference<F>(
        root: &Path,
        _no_cache: bool,
        progress: F,
    ) -> Result<(Self, RepositoryBuildProfile), String>
    where
        F: FnMut(&BuildStageProfile),
    {
        Self::build_internal(root, progress, false)
    }

    pub(super) fn build_internal<F>(
        root: &Path,
        mut progress: F,
        _no_cache: bool,
    ) -> Result<(Self, RepositoryBuildProfile), String>
    where
        F: FnMut(&BuildStageProfile),
    {
        let total_started = Instant::now();
        let mut stages = Vec::new();

        #[cfg(test)]
        ensure_test_fragments(root)?;

        let started = Instant::now();
        let map = Self::populate_from_fragments(root)?;
        push_stage(
            &mut stages,
            "populate_from_fragments",
            started.elapsed().as_millis(),
            &mut progress,
        );
        let profile = map.derive_build_profile(total_started.elapsed().as_millis(), stages);
        Ok((map, profile))
    }
}
