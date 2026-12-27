//! Searching for the commit that landed content.

use super::*;

/// The largest batch for these paths; never below [`CANDIDATE_BATCH`].
pub(super) fn candidate_batch_max<'p>(paths: impl Iterator<Item = &'p String>) -> usize {
    // A query is an object id (64 at most), a colon, the path and a line
    // end; a missing entry is echoed back with ` missing`.
    let per_candidate = paths.map(|path| path.len() + 74).sum::<usize>().max(1);
    (CANDIDATE_BATCH_BYTES / per_candidate).clamp(CANDIDATE_BATCH, CANDIDATE_BATCH_MAX)
}

/// Find the earliest commit on `branch_tip` that carries the session's work.
///
/// The candidate set is exactly the commits the default branch gained since the
/// session's base. That bound is not a budget but a fact: work cannot have
/// landed before the session branched, so nothing older can be the landing
/// commit. It also means the walk is short in the normal case and terminates
/// without an arbitrary limit.
///
/// Content is tried first; the *earliest* match is taken rather than the latest
/// because that is the commit that carried the work, and every later commit
/// merely inherits it. Patch equivalence is also checked as a candidate source
/// when no commit holds the content (see [`patch_landing`]), but never replaces
/// the exact changed-path tree-entry comparison.
pub fn find_landing(
    repo: &GitRepo,
    content: &SessionContent,
    branch_tip: &str,
    cap: usize,
) -> Result<LandingSearch, BrokerOpError> {
    find_landing_within(repo, content, branch_tip, cap, None)
}

pub(super) fn find_landing_within(
    repo: &GitRepo,
    content: &SessionContent,
    branch_tip: &str,
    cap: usize,
    deadline: Option<std::time::Instant>,
) -> Result<LandingSearch, BrokerOpError> {
    find_landing_within_cached(
        repo,
        content,
        branch_tip,
        cap,
        deadline,
        &mut Default::default(),
    )
}

pub(super) fn find_landing_within_cached(
    repo: &GitRepo,
    content: &SessionContent,
    branch_tip: &str,
    cap: usize,
    deadline: Option<std::time::Instant>,
    patch_cache: &mut crate::git::PatchIdCache,
) -> Result<LandingSearch, BrokerOpError> {
    #[cfg(test)]
    TEST_LANDING_SEARCH_CALLS.with(|calls| calls.set(calls.get().saturating_add(1)));
    let started = Instant::now();
    let budget = crate::git::git_timeout().min(MAX_LANDING_SEARCH_BUDGET);
    let requested_deadline =
        started
            .checked_add(budget)
            .ok_or_else(|| BrokerOpError::RepresentationUnavailable {
                reason: "could not establish a bounded landing-search deadline".into(),
            })?;
    let search_deadline =
        deadline.map_or(requested_deadline, |caller| caller.min(requested_deadline));
    let _git_deadline = crate::git::limit_git_until(search_deadline);
    find_landing_with_limits_cached(
        repo,
        content,
        branch_tip,
        cap,
        LandingSearchLimits {
            deadline: search_deadline,
            query_budget: MAX_LANDING_QUERY_COUNT,
            candidate_list_byte_budget: MAX_LANDING_CANDIDATE_LIST_BYTES,
        },
        patch_cache,
    )
}
