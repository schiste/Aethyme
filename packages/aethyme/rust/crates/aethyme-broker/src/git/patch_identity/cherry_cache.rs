//! Cherry marks remembered for one pass.

use super::*;

/// Patch identities. Audit and plan callers use one per invocation; the
/// landing search's copy lives inside the `Broker`'s `LandingVerdictCache`,
/// so it lives as long as the Broker. Each map is capped (65,536 entries,
/// about 10-15 MB in the worst case across both) and stops admitting
/// entries once full. Entries are scoped to the repository and are published only after a full,
/// successful Git batch. Empty diffs are cached as `None`.
#[derive(Debug, Default)]
pub(crate) struct PatchIdCache {
    pub(in super::super) entries: std::collections::BTreeMap<(PathBuf, String), Option<String>>,
    /// Changed-path signatures, see [`GitRepo::commits_sharing_changed_paths`].
    pub(in super::super) changed_paths:
        std::collections::BTreeMap<(PathBuf, String), ChangedPathSignature>,
    #[cfg(test)]
    pub(in super::super) hits: usize,
}

#[cfg(test)]
impl PatchIdCache {
    pub(crate) fn hit_count(&self) -> usize {
        self.hits
    }
}

/// Cap retained entries; exceeding it only causes a subsequent re-computation.
pub(super) const MAX_PATCH_ID_CACHE_ENTRIES: usize = 65_536;

/// Digest of the paths one commit changes against its first parent.
pub(super) type ChangedPathSignature = [u8; 32];

impl GitRepo {
    /// Both side-specific results for left...right, as
    /// (left_only, right_only), each newest first.
    ///
    /// Callers that need both directions can share one patch-id stream. When
    /// either side has no commits, neither side can have a patch-equivalent
    /// commit, so the nonempty side is returned as non-equivalent without
    /// generating patches.
    #[cfg(test)]
    pub(crate) fn cherry_marked_both(
        &self,
        left: &str,
        right: &str,
    ) -> Result<PairedCherryMarks, GitError> {
        self.cherry_marked_both_cached(left, right, &mut PatchIdCache::default())
    }

    pub(crate) fn cherry_marked_both_cached(
        &self,
        left: &str,
        right: &str,
        cache: &mut PatchIdCache,
    ) -> Result<PairedCherryMarks, GitError> {
        let range = format!("{left}...{right}");
        let left = self.cherry_side_commits(&range, "--left-only")?;
        let right = self.cherry_side_commits(&range, "--right-only")?;
        if left.is_empty() || right.is_empty() {
            let left = left
                .into_iter()
                .map(|(commit, _)| (commit, false))
                .collect();
            let right = right
                .into_iter()
                .map(|(commit, _)| (commit, false))
                .collect();
            return Ok(PairedCherryMarks {
                left_only: left,
                right_only: right,
            });
        }

        let comparable = self.commits_sharing_changed_paths(&left, &right, cache)?;
        let patch_ids = self.cached_first_parent_patch_ids(&comparable, cache)?;
        let left_patch_ids = left
            .iter()
            .filter_map(|(commit, _)| patch_ids.get(commit).map(String::as_str))
            .collect::<std::collections::HashSet<_>>();
        let right_patch_ids = right
            .iter()
            .filter_map(|(commit, _)| patch_ids.get(commit).map(String::as_str))
            .collect::<std::collections::HashSet<_>>();
        let left = left
            .into_iter()
            .map(|(commit, _)| {
                let equivalent = patch_ids
                    .get(&commit)
                    .is_some_and(|patch_id| right_patch_ids.contains(patch_id.as_str()));
                (commit, equivalent)
            })
            .collect();
        let right = right
            .into_iter()
            .map(|(commit, _)| {
                let equivalent = patch_ids
                    .get(&commit)
                    .is_some_and(|patch_id| left_patch_ids.contains(patch_id.as_str()));
                (commit, equivalent)
            })
            .collect();
        Ok(PairedCherryMarks {
            left_only: left,
            right_only: right,
        })
    }
}
