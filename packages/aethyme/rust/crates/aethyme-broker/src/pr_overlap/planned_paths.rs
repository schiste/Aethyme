//! Overlaps of planned paths with cached pull requests.

use super::*;

impl Broker {
    /// Compare explicit planned paths with cached open-PR changed paths.
    /// Reads only the broker cache; it never inspects Git history or calls GitHub.
    pub(crate) fn cached_planned_path_pr_overlaps(
        &self,
        session: &crate::Session,
        planned_leases: &[crate::Lease],
        now_ms: i64,
    ) -> Option<PlannedPathPrOverlapCheck> {
        let paths = planned_leases
            .iter()
            .map(|lease| lease.path.as_str())
            .collect::<Vec<_>>();
        if paths.is_empty() {
            return None;
        }

        let unavailable = |warning: String, listed_at_ms| PlannedPathPrOverlapCheck {
            cache_available: false,
            overlaps: Vec::new(),
            unknown_prs: Vec::new(),
            listed_at_ms,
            checked_open_pr_limit: MAX_OPEN_PRS,
            listing_may_be_truncated: false,
            warning: Some(warning),
        };
        let Some(default) = tracked_default(self.repo_handle()) else {
            return Some(unavailable(
                "the current default branch is unavailable from local tracking refs".into(),
                None,
            ));
        };
        let Some(listing) = self.cached_listing() else {
            return Some(unavailable(
                "no readable cached open-PR listing is available; refresh it with broker push"
                    .into(),
                None,
            ));
        };
        if listing.base != default.branch {
            return Some(unavailable(
                format!(
                    "the cached PR listing is for base {}, but the local default is {}",
                    listing.base, default.branch
                ),
                Some(listing.fetched_at_ms),
            ));
        }
        if listing.fetched_at_ms > now_ms {
            return Some(unavailable(
                "the cached open-PR listing is dated in the future; refresh it with broker push"
                    .into(),
                Some(listing.fetched_at_ms),
            ));
        }
        if now_ms.saturating_sub(listing.fetched_at_ms) > LIST_STALE_MS {
            return Some(unavailable(
                "the cached open-PR listing is older than 24 hours; refresh it with broker push"
                    .into(),
                Some(listing.fetched_at_ms),
            ));
        }

        let mut check = PlannedPathPrOverlapCheck {
            cache_available: true,
            overlaps: Vec::new(),
            unknown_prs: Vec::new(),
            listed_at_ms: Some(listing.fetched_at_ms),
            checked_open_pr_limit: MAX_OPEN_PRS,
            listing_may_be_truncated: listing.prs.len() >= MAX_OPEN_PRS,
            warning: None,
        };
        for pr in other_open_prs(&listing, &session.branch).take(MAX_OPEN_PRS) {
            let Some(ranges) = self.cached_ranges(pr, &default.commit) else {
                check.unknown_prs.push(pr.number);
                continue;
            };
            let files = ranges
                .keys()
                .filter(|file| {
                    paths
                        .iter()
                        .any(|path| crate::leases::paths_overlap(path, file))
                })
                .cloned()
                .collect::<Vec<_>>();
            if !files.is_empty() {
                check.overlaps.push(PlannedPathPrOverlap {
                    pr: pr.number,
                    url: pr.url.clone(),
                    files,
                });
            }
        }
        Some(check)
    }
}
