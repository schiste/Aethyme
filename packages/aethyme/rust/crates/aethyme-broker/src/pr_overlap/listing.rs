//! The open pull requests other than the one being pushed.

use super::*;

/// The session's open pull request from `listing`, so `push` can skip its
/// separate `gh pr list --head` lookup.
///
/// Only a listing fetched by this same push qualifies: a cached one may
/// predate the PR closing or leaving draft, and the draft flag decides whether
/// a review runs. Only positive evidence counts -- an absent PR may still be
/// open against another base or beyond the listing's cap, so absence falls
/// back to the lookup -- and only with a reported draft flag. A fork's pull
/// request with the same branch name is not the session's, and one GitHub did
/// not place is left to the lookup.
pub(super) fn listed_session_pr(
    listing: &OpenPrListing,
    branch: &str,
    fetched_by_this_push: bool,
) -> Option<ListedSessionPr> {
    if !fetched_by_this_push {
        return None;
    }
    let mut matches = listing
        .prs
        .iter()
        .filter(|pr| pr.head == branch && pr.cross_repository != Some(true));
    let pr = matches.next()?;
    if matches.next().is_some() || pr.url.is_empty() || pr.cross_repository.is_none() {
        return None;
    }
    Some(ListedSessionPr {
        number: pr.number,
        url: pr.url.clone(),
        draft: pr.draft?,
        listed_at_ms: listing.fetched_at_ms,
    })
}

pub(super) fn other_open_prs<'a>(
    listing: &'a OpenPrListing,
    session_branch: &'a str,
) -> impl Iterator<Item = &'a OpenPr> + 'a {
    listing
        .prs
        .iter()
        .filter(move |pr| pr.head != session_branch)
}

impl Broker {
    /// Make the cached open-PR listing unusable after a coordinated command
    /// may have changed which PRs are open or which base/head the listing
    /// describes. This typed sentinel is deliberately stale and has no base,
    /// so the next overlap check refreshes it through the normal bounded path.
    pub(crate) fn invalidate_cached_open_pr_listing(&self) {
        crate::warn_unrecorded(
            "invalidate the cached open pull request listing",
            self.store_ref()
                .meta_set(OPEN_PRS_KEY, INVALIDATED_OPEN_PRS),
        );
    }
}
