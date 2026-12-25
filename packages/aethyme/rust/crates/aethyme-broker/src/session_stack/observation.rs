//! What the pull requests say about a parent.

use super::*;

/// The session's own open pull request among `prs`: the newest open one
/// whose head is in this repository. A fork's pull request on the same branch
/// name is never chosen, so it is never edited.
pub(crate) fn own_open_pull_request(prs: Vec<PullRequestFact>) -> Option<PullRequestFact> {
    prs.into_iter()
        .filter(|pr| pr.state == PullRequestState::Open && !pr.cross_repository)
        .max_by_key(|pr| pr.number)
}

/// Decide the parent's state from every pull request whose head is its
/// branch. An open pull request wins (the parent can still merge); then the
/// newest merged one (GitHub's `MERGED` state and merged head, so squash and
/// merge commits are treated alike); then a closed one. With none, a closed
/// parent session is abandoned and an open one simply has no pull request yet.
/// Pull requests from forks that reuse the branch name are ignored.
pub(crate) fn observe_parent(
    prs: &[PullRequestFact],
    parent_branch: &str,
    parent_session_closed: bool,
) -> ParentObservation {
    let newest = |state: PullRequestState| {
        prs.iter()
            .filter(|pr| {
                pr.head_branch == parent_branch && pr.state == state && !pr.cross_repository
            })
            .max_by_key(|pr| pr.number)
            .cloned()
    };
    if let Some(pr) = newest(PullRequestState::Open) {
        return ParentObservation {
            state: ParentState::Open,
            pull_request: Some(pr),
        };
    }
    if let Some(pr) = newest(PullRequestState::Merged) {
        return ParentObservation {
            state: ParentState::Merged,
            pull_request: Some(pr),
        };
    }
    if let Some(pr) = newest(PullRequestState::Closed) {
        return ParentObservation {
            state: ParentState::Closed,
            pull_request: Some(pr),
        };
    }
    ParentObservation {
        state: if parent_session_closed {
            ParentState::Abandoned
        } else {
            ParentState::Open
        },
        pull_request: None,
    }
}

/// The nearest unmerged ancestor branch, starting from `start` (the branch
/// the merged parent landed in). `merged_into(branch)` answers where
/// `branch`'s own pull request merged, or `None` while it is unmerged; a
/// failed lookup aborts the walk, so an unanswered question is never read as
/// "unmerged". The default branch always ends the walk; so does a cycle or a
/// chain deeper than [`MAX_CHAIN_DEPTH`], at the default branch.
pub(crate) fn nearest_unmerged_base(
    start: &str,
    default_branch: &str,
    merged_into: impl Fn(&str) -> Result<Option<String>, String>,
) -> Result<String, String> {
    let mut candidate = start.to_string();
    let mut seen = vec![candidate.clone()];
    for _ in 0..MAX_CHAIN_DEPTH {
        if candidate == default_branch {
            return Ok(candidate);
        }
        match merged_into(&candidate)? {
            None => return Ok(candidate),
            Some(next) if seen.contains(&next) => return Ok(default_branch.to_string()),
            Some(next) => {
                seen.push(next.clone());
                candidate = next;
            }
        }
    }
    Ok(default_branch.to_string())
}

/// Where `branch`'s own pull request merged, read from the provider: the
/// lookup [`nearest_unmerged_base`] walks with.
pub(crate) fn merged_into_via(
    reader: &dyn PullRequestReader,
    repository: &str,
    branch: &str,
) -> Result<Option<String>, String> {
    let prs = reader.pull_requests_with_head(repository, branch)?;
    let observed = observe_parent(&prs, branch, false);
    Ok(if observed.state == ParentState::Merged {
        observed.pull_request.map(|pr| pr.base_branch)
    } else {
        None
    })
}
