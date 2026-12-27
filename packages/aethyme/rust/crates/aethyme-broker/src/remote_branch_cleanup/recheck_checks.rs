//! Proving the decision again just before writing.

use super::*;

pub(super) fn item(
    session_id: i64,
    branch: &str,
    outcome: &str,
    reason: &str,
    detail: Option<String>,
) -> CleanupItemReport {
    CleanupItemReport {
        session_id,
        branch: branch.to_string(),
        outcome: outcome.to_string(),
        reason: reason.to_string(),
        detail,
        pr_number: None,
        expected_oid: None,
        retargets: Vec::new(),
    }
}

/// Rules 2, 4, 3 (head side) and 1, re-read immediately before any write:
/// the decision was made from facts read earlier in the run.
pub(super) fn recheck_before_writes<E: CleanupEffects + ?Sized>(
    effects: &E,
    branch: &str,
    expected_oid: &str,
) -> Result<(), Kept> {
    match effects.recheck_sessions(branch) {
        Err(error) => return Err((KeepReason::LookupFailed, Some(error))),
        Ok(Some(kept)) => return Err(kept),
        Ok(None) => {}
    }
    let prs = effects
        .head_pull_requests(branch)
        .map_err(|error| (KeepReason::LookupFailed, Some(error)))?;
    head_rules(&prs, branch, expected_oid).map(|_| ())
}

/// After the retargets, no open pull request may still be based on the
/// branch: a fresh listing must be empty.
pub(super) fn recheck_base_after_retargets<E: CleanupEffects + ?Sized>(
    effects: &E,
    branch: &str,
) -> Result<(), Kept> {
    let prs = effects
        .open_base_pull_requests(branch)
        .map_err(|error| (KeepReason::LookupFailed, Some(error)))?;
    match prs.iter().find(|pr| pr.base_branch == branch) {
        Some(pr) => Err((
            KeepReason::OpenPullRequestUsesBranchAsBase,
            Some(format!("#{}", pr.number)),
        )),
        None => Ok(()),
    }
}
