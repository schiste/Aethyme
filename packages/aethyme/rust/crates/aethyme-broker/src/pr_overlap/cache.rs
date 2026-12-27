//! Cached listings and line ranges.

use super::*;

impl Broker {
    /// The committed change of `branch_ref` against the default branch.
    pub(super) fn ranges_for_head(
        &self,
        default: &TrackedDefault,
        head: &str,
    ) -> Option<FileRanges> {
        let _git_scope = crate::phase_telemetry::git_caller("push_overlap");
        let repo = self.repo_handle();
        // Use the captured commit, not a tracking ref that a concurrent fetch
        // can move before the result is stored under this base identity.
        let base = repo.merge_base(&default.commit, head).ok()?;
        if base == head {
            return Some(FileRanges::new());
        }
        parse_unified_diff(&repo.unified_diff_zero(&base, head).ok()?)
    }

    pub(super) fn cached_listing(&self) -> Option<OpenPrListing> {
        let text = self.store_ref().meta_get(OPEN_PRS_KEY).ok()??;
        serde_json::from_str(&text).ok()
    }

    /// Open PR numbers by head branch, from the cached listing only.
    pub(crate) fn cached_open_prs_by_head(&self) -> BTreeMap<String, i64> {
        self.cached_listing()
            .map(|listing| {
                listing
                    .prs
                    .into_iter()
                    .map(|pr| (pr.head, pr.number))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(super) fn cached_ranges(&self, pr: &OpenPr, base_oid: &str) -> Option<FileRanges> {
        let head_oid = pr.head_oid.as_deref()?;
        let text = self.store_ref().meta_get(&ranges_key(pr.number)).ok()??;
        let cached: CachedRanges = serde_json::from_str(&text).ok()?;
        (cached.head_oid == head_oid && cached.base_oid.as_deref() == Some(base_oid))
            .then_some(cached.ranges)
    }
}
