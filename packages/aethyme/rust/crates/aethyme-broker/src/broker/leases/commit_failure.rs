//! Whose failure a failed session commit is.

use super::*;

impl GuardedCommitCliReport {
    /// Whether `git commit` itself failed (a hook refused, nothing was
    /// staged) while every check of the broker's own passed: that is the
    /// command's result, not a broker failure.
    pub(crate) fn commit_command_failed_alone(&self) -> bool {
        self.post_commit_audit_complete
            && !self.execution.command_success
            && !self.execution.command_timed_out
            && self.execution.ownership_ok
            && self
                .committed_ownership
                .as_ref()
                .is_some_and(|audit| audit.ok)
    }
}
