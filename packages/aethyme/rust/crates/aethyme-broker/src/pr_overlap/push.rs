//! Checking a push against the open pull requests.

use super::*;

impl Broker {
    /// Refresh the open-PR listing and the PR ranges a push needs, then
    /// compare. Called by `broker push` after it published; every failure
    /// degrades to "unknown" and never fails the push.
    ///
    /// Also returns the session's own open PR when this call fetched the
    /// listing and it names one ([`listed_session_pr`]).
    pub(crate) fn check_pr_overlaps_for_push(
        &mut self,
        session_id: i64,
        branch: &str,
        head: &str,
        repository: &str,
        cwd: &Path,
        now_ms: i64,
    ) -> (PrOverlapCheck, Option<ListedSessionPr>) {
        let Some(default) = tracked_default(self.repo_handle()) else {
            return (PrOverlapCheck::default(), None);
        };
        let mut fetched_listing = false;
        let listing = match self.cached_listing() {
            Some(listing)
                if listing.repository.as_deref() == Some(repository)
                    && listing.base == default.branch
                    && listing.fetched_at_ms <= now_ms
                    && now_ms.saturating_sub(listing.fetched_at_ms) < LIST_REUSE_MS =>
            {
                Some(listing)
            }
            _ => {
                let _span = crate::phase_telemetry::span("push_overlap_listing");
                fetched_listing = true;
                self.run_github_read(
                    session_id,
                    repository,
                    format!("pr-overlap:pr-list:{}", default.branch),
                    vec![
                        "pr".into(),
                        "list".into(),
                        "--state".into(),
                        "open".into(),
                        "--base".into(),
                        default.branch.clone(),
                        "--limit".into(),
                        MAX_OPEN_PRS.to_string(),
                        "--json".into(),
                        "number,url,state,headRefName,headRefOid,isDraft".into(),
                    ],
                    cwd,
                )
                .map(|stdout| OpenPrListing {
                    repository: Some(repository.to_owned()),
                    fetched_at_ms: now_ms,
                    base: default.branch.clone(),
                    prs: parse_open_prs(&stdout),
                })
            }
        };
        let Some(listing) = listing else {
            return (
                PrOverlapCheck {
                    listing_unavailable: true,
                    ..Default::default()
                },
                None,
            );
        };
        let session_pr = listed_session_pr(&listing, branch, fetched_listing);
        if let Ok(text) = serde_json::to_string(&listing) {
            // The cache only saves the next command a `gh` call; the check
            // this push reports is already computed.
            crate::warn_unrecorded(
                "cache the open pull request listing",
                self.store_ref().meta_set(OPEN_PRS_KEY, &text),
            );
        }
        let Some(session_ranges) = self.ranges_for_head(&default, head) else {
            return (
                PrOverlapCheck {
                    unknown_prs: listing.prs.iter().map(|pr| pr.number).collect(),
                    listed_at_ms: Some(listing.fetched_at_ms),
                    ..Default::default()
                },
                session_pr,
            );
        };
        let mut gh_budget = MAX_GH_DIFFS_PER_PUSH;
        let mut check = PrOverlapCheck {
            listed_at_ms: Some(listing.fetched_at_ms),
            ..Default::default()
        };
        for pr in listing.prs.iter().filter(|pr| pr.head != branch) {
            let mut pull_request_basis = PrOverlapRangeBasis::TrackedDefaultMergeBase;
            let ranges = match self.cached_ranges(pr, &default.commit) {
                Some(ranges) => Some(ranges),
                None => {
                    let mut fresh = {
                        let _span = crate::phase_telemetry::span("push_overlap_local_diff");
                        self.local_pr_ranges(&default, pr)
                    };
                    // Provider diffs do not prove their base matches our local
                    // tracking ref, so only local diffs may populate this cache.
                    let local_base_verified = fresh.is_some();
                    if fresh.is_none() && gh_budget > 0 {
                        gh_budget -= 1;
                        let _span = crate::phase_telemetry::span("push_overlap_provider_diff");
                        fresh = self
                            .run_github_read(
                                session_id,
                                repository,
                                format!("pr-overlap:pr-diff:{}", pr.number),
                                vec!["pr".into(), "diff".into(), pr.number.to_string()],
                                cwd,
                            )
                            .and_then(|diff| parse_unified_diff(&diff));
                        if fresh.is_some() {
                            pull_request_basis = PrOverlapRangeBasis::ProviderDiff;
                        }
                    }
                    if local_base_verified
                        && let (Some(ranges), Some(head_oid)) = (&fresh, &pr.head_oid)
                        && let Ok(text) = serde_json::to_string(&CachedRanges {
                            head_oid: head_oid.clone(),
                            base_oid: Some(default.commit.clone()),
                            ranges: ranges.clone(),
                        })
                    {
                        crate::warn_unrecorded(
                            "cache an open pull request's changed lines",
                            self.store_ref().meta_set(&ranges_key(pr.number), &text),
                        );
                    }
                    fresh
                }
            };
            match ranges {
                Some(ranges) => {
                    if let Some((files, conflicting_hunks, line_ranges)) =
                        compare(&session_ranges, &ranges, pull_request_basis)
                    {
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
        if let Some(listing) = self.store_ref().meta_get(OPEN_PRS_KEY).ok().flatten() {
            let mut cached_check = check.clone();
            for overlap in &mut cached_check.overlaps {
                overlap.files.truncate(5);
            }
            let recorded = RecordedPrOverlap {
                head: head.into(),
                baseline: default.commit.clone(),
                baseline_ref: default.tracking_ref.clone(),
                listing,
                check: cached_check,
            };
            if let Ok(raw) = serde_json::to_string(&recorded) {
                crate::warn_unrecorded(
                    "record PR overlap check",
                    self.store_ref().meta_set(&checked_key(session_id), &raw),
                );
            }
        }
        (check, session_pr)
    }
}
