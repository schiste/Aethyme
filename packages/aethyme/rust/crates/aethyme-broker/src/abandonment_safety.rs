//! The rule that lets the abandonment window close a session before the
//! window of its work class: nothing on the session can be lost.
//!
//! A session closed by the abandonment window keeps its branch, and a
//! checkout that holds uncommitted work is archived before it is retired.
//! That makes closing safe at the class windows (`[cleanup]
//! stale_*_close_after_hours`), which give an agent time to come back. A
//! shorter close, down to `session_abandoned_after_hours`, is allowed only
//! when there is nothing to come back for. Evaluated now, never remembered:
//!
//! - no in-progress merge, rebase, cherry-pick, revert or bisect;
//! - no stash made on the session branch;
//! - every tip (HEAD and the branch) is contained in the default branch, in
//!   the session branch as the remote holds it now (`ls-remote`, never the
//!   local tracking ref, which survives a remote deletion), or in the head
//!   of a merged pull request; the diff base gets no exemption;
//! - no staged change, no unstaged change, no untracked file Git does not
//!   ignore, and no index entry flagged assume-unchanged or skip-worktree
//!   (status cannot see changes to those; such a checkout is not examined).
//!
//! "No exemption for the diff base" is this rule's: a tip equal to the diff
//! base must itself be contained like any other. The work-class computation
//! (`stale_ref_class`, which only picks the class window) is different: it
//! drops a tip equal to the diff base when that base is contained in the
//! upstream default branch or in the primary checkout's HEAD, so a session
//! without commits in a repository with no remote still reads `landed`.
//!
//! The checks run cheapest first and stop at the first that fails. Anything
//! that cannot be read is "not examined", which never allows a close.

use std::time::Duration;

mod check_seam;
mod reasons;
mod safety_checks;
mod safety_verdict;
#[cfg(test)]
use check_seam::FAIL_NEXT_LOOKS;

#[cfg(test)]
pub(crate) use check_seam::SafetyCheck;
#[cfg(not(test))]
use check_seam::SafetyCheck;
#[cfg(test)]
pub(crate) use check_seam::fail_next_looks_for_test;
#[cfg(test)]
pub(crate) use check_seam::neuter_for_test;
#[cfg(test)]
use check_seam::neutered;
#[cfg(not(test))]
use check_seam::neutered;
pub(crate) use reasons::RescueAssessment;
use reasons::TipFindings;
pub(crate) use reasons::UnsafeReason;
use reasons::not_examined;

#[cfg(test)]
mod tests {
    use super::UnsafeReason;

    /// Every reason has its own counter, named after its code.
    #[test]
    fn every_unsafe_reason_names_its_counter_after_its_code() {
        for reason in [
            UnsafeReason::InProgress,
            UnsafeReason::Stash,
            UnsafeReason::HeadNotContained,
            UnsafeReason::BranchNotContained,
            UnsafeReason::Staged,
            UnsafeReason::Unstaged,
            UnsafeReason::Untracked,
            UnsafeReason::Unreadable,
            UnsafeReason::NotExamined,
        ] {
            assert_eq!(
                reason.telemetry_name(),
                format!("session_abandonment_kept_unsafe_{}", reason.code())
            );
        }
    }
}
