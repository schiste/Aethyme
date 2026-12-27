//! Whether a remote branch may be deleted.

use super::*;

pub(super) fn keep(reason: KeepReason, detail: Option<String>) -> BranchDecision {
    BranchDecision::Keep { reason, detail }
}

/// Rules 2 and 4 from the session rows.
pub(crate) fn session_rules(
    all_sessions_cleaned: bool,
    stacked_open_sessions: &[i64],
) -> Option<Kept> {
    if !all_sessions_cleaned {
        return Some((KeepReason::SessionNotCleaned, None));
    }
    if !stacked_open_sessions.is_empty() {
        let ids: Vec<String> = stacked_open_sessions.iter().map(i64::to_string).collect();
        return Some((
            KeepReason::StackedSessionOpen,
            Some(format!("session(s) {}", ids.join(", "))),
        ));
    }
    None
}

/// Rule 3 (head side) and rule 1 against `tip`: no open pull request of any
/// repository uses the branch as head, and this repository's newest merged
/// pull request at exactly `tip` is returned.
pub(super) fn head_rules<'a>(
    prs: &'a [PullRequestFact],
    branch: &str,
    tip: &str,
) -> Result<&'a PullRequestFact, Kept> {
    let named = || prs.iter().filter(|pr| pr.head_branch == branch);
    if let Some(open) = named().find(|pr| pr.state == PullRequestState::Open) {
        return Err((
            KeepReason::OpenPullRequestUsesBranchAsHead,
            Some(format!("#{}", open.number)),
        ));
    }
    let merged =
        || named().filter(|pr| pr.state == PullRequestState::Merged && !pr.cross_repository);
    if merged().next().is_none() {
        return Err((KeepReason::NoMergedPullRequest, None));
    }
    merged()
        .filter(|pr| pr.head_oid == tip)
        .max_by_key(|pr| pr.number)
        .ok_or_else(|| {
            (
                KeepReason::RemoteTipNotMergedHead,
                Some(format!("remote tip {tip}")),
            )
        })
}

/// Apply the four rules to one branch. Pure: the facts are read elsewhere.
pub(crate) fn decide(facts: &BranchFacts) -> BranchDecision {
    if !facts.branch.starts_with(SESSION_BRANCH_PREFIX) {
        return keep(KeepReason::NotASessionBranch, None);
    }
    if let Some((reason, detail)) =
        session_rules(facts.all_sessions_cleaned, &facts.stacked_open_sessions)
    {
        return keep(reason, detail);
    }
    let head_prs = match &facts.head_pull_requests {
        Ok(prs) => prs,
        Err(error) => return keep(KeepReason::LookupFailed, Some(error.clone())),
    };
    let Some(tip) = &facts.remote_tip else {
        let merged = head_prs
            .iter()
            .filter(|pr| {
                pr.head_branch == facts.branch
                    && pr.state == PullRequestState::Merged
                    && !pr.cross_repository
            })
            .max_by_key(|pr| pr.number);
        return BranchDecision::Absent {
            pr_number: merged.map(|pr| pr.number),
        };
    };
    let merged = match head_rules(head_prs, &facts.branch, tip) {
        Ok(merged) => merged,
        Err((reason, detail)) => return keep(reason, detail),
    };
    let base_prs = match &facts.base_pull_requests {
        Ok(prs) => prs,
        Err(error) => return keep(KeepReason::LookupFailed, Some(error.clone())),
    };
    let based: Vec<&PullRequestFact> = base_prs
        .iter()
        .filter(|pr| pr.state == PullRequestState::Open && pr.base_branch == facts.branch)
        .collect();
    // The broker never edits a pull request whose head is in another
    // repository, so a fork's pull request based on the branch keeps it.
    if let Some(fork) = based.iter().find(|pr| pr.cross_repository) {
        return keep(
            KeepReason::ForkPullRequestUsesBranchAsBase,
            Some(format!("#{}", fork.number)),
        );
    }
    BranchDecision::Delete {
        expected_oid: tip.clone(),
        pr_number: merged.number,
        retargets: based
            .iter()
            .map(|pr| PlannedRetarget {
                pull_request: pr.number,
                to: merged.base_branch.clone(),
            })
            .collect(),
    }
}
