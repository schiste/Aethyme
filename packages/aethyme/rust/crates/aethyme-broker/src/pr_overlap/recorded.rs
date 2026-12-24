//! Overlaps already recorded, and the advice from them.

use super::*;

impl Broker {
    /// Compare a session with the open PRs using only cached listings, cached
    /// PR ranges and local refs. No network: `status` and `start` call this.
    pub(crate) fn cached_pr_overlaps(
        &self,
        session: &crate::Session,
        now_ms: i64,
    ) -> Option<PrOverlapCheck> {
        let default = tracked_default(self.repo_handle())?;
        let listing = self.cached_listing()?;
        if listing.base != default.branch
            || listing.fetched_at_ms > now_ms
            || now_ms.saturating_sub(listing.fetched_at_ms) > LIST_STALE_MS
        {
            return None;
        }
        let head = self
            .repo_handle()
            .resolve_ref(&format!("refs/heads/{}", session.branch))?;
        let session_ranges = self.ranges_for_head(&default, &head)?;
        if session_ranges.is_empty() {
            return None;
        }
        let mut check = PrOverlapCheck {
            listed_at_ms: Some(listing.fetched_at_ms),
            ..Default::default()
        };
        for pr in other_open_prs(&listing, &session.branch) {
            let ranges = self
                .cached_ranges(pr, &default.commit)
                .or_else(|| self.local_pr_ranges(&default, pr));
            match ranges {
                Some(ranges) => {
                    if let Some((files, conflicting_hunks, line_ranges)) = compare(
                        &session_ranges,
                        &ranges,
                        PrOverlapRangeBasis::TrackedDefaultMergeBase,
                    ) {
                        check.overlaps.push(PrOverlap {
                            pr: pr.number,
                            url: pr.url.clone(),
                            files,
                            conflicting_hunks,
                            line_ranges: Some(line_ranges),
                        });
                    }
                }
                None => check.unknown_prs.push(pr.number),
            }
        }
        Some(check)
    }

    /// One `session.pr-overlap` advice row per live session whose change
    /// touches an open PR, from cached data only.
    pub(crate) fn recorded_pr_overlap_advice(
        &self,
        now_ms: i64,
        baseline: &str,
        baseline_ref: &str,
    ) -> Vec<StatusAdvice> {
        let Some(listing_raw) = self.store_ref().meta_get(OPEN_PRS_KEY).ok().flatten() else {
            return Vec::new();
        };
        let Ok(listing) = serde_json::from_str::<OpenPrListing>(&listing_raw) else {
            return Vec::new();
        };
        if listing.fetched_at_ms > now_ms
            || now_ms.saturating_sub(listing.fetched_at_ms) > LIST_STALE_MS
        {
            return Vec::new();
        }
        // A repository without origin/HEAD labels its publication baseline
        // HEAD; use its configured upstream rather than treating that alias
        // as a different default branch or guessing a branch name.
        let actual = if baseline_ref == "HEAD" {
            tracked_default(self.repo_handle())
        } else {
            None
        };
        let baseline = actual
            .as_ref()
            .map(|d| d.commit.as_str())
            .unwrap_or(baseline);
        let baseline_ref = actual
            .as_ref()
            .map(|d| d.tracking_ref.as_str())
            .unwrap_or(baseline_ref);
        let Some(tips) = self.repo_handle().local_branch_tips() else {
            return Vec::new();
        };
        let Ok(sessions) = self.store_ref().live_sessions() else {
            return Vec::new();
        };
        sessions
            .into_iter()
            .filter_map(|session| {
                let raw = self
                    .store_ref()
                    .meta_get(&checked_key(session.id))
                    .ok()
                    .flatten()?;
                let recorded: RecordedPrOverlap = serde_json::from_str(&raw).ok()?;
                if recorded.baseline != baseline
                    || recorded.baseline_ref != baseline_ref
                    || recorded.listing != listing_raw
                    || tips.get(&format!("refs/heads/{}", session.branch)) != Some(&recorded.head)
                {
                    return None;
                }
                let mut row = overlap_advice(session.id, &recorded.check)?;
                row.evidence.push(format!(
                    "recorded at push; PR listing timestamp: {}",
                    listing.fetched_at_ms
                ));
                Some(row)
            })
            .collect()
    }
}
